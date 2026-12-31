use super::signing_fixture as fixture;
use super::*;
use crate::core::codec::{Reader, bytes as b, sized32, uint as u};
use crate::core::login::easy::{EASY_LOGIN, KEY_EXCHANGE};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
const DEVICE: &str = "1234567890abcdef1234567890abcdef";
#[cfg(not(feature = "synthetic-peer"))]
#[path = "password_tests.rs"]
mod password_tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    FreshToken,
    CachedToken,
    PresenceRetry,
    PresenceRejected,
    PeriodicHeartbeat,
    Expired,
    InvalidHeartbeat,
    EasyRejected,
    MissingA1,
    WrongAccount,
    WrongDevice,
    Malformed,
    EmptyHeartbeat,
    GenericRejection,
    CancelRegister,
    CancelInitialize,
    DisconnectRegister,
    ReconnectOnline,
    RestartSigner,
    SecurityRejected,
    ReconnectRejected,
    BusinessRejected,
}
impl Case {
    fn fallback(self) -> bool {
        matches!(
            self,
            Self::Expired | Self::InvalidHeartbeat | Self::EasyRejected | Self::MissingA1
        )
    }
    fn online(self) -> bool {
        matches!(
            self,
            Self::FreshToken
                | Self::CachedToken
                | Self::PresenceRetry
                | Self::PresenceRejected
                | Self::PeriodicHeartbeat
                | Self::Expired
                | Self::InvalidHeartbeat
                | Self::DisconnectRegister
                | Self::ReconnectOnline
                | Self::RestartSigner
                | Self::BusinessRejected
        )
    }
}

async fn wait_for(account: &Account, online: bool) {
    timeout(Duration::from_secs(12), async {
        loop {
            let status = account.status().await;
            if if online {
                status.online
            } else {
                !status.running && status.state == "stopped"
            } {
                return;
            }
            assert!(
                status.running || !online,
                "unexpected stop: {}",
                status.code
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap();
}

async fn advance_clock(seconds: u64) {
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(seconds)).await;
    tokio::time::resume();
}

async fn run_case(case: Case) {
    let f = fixture::fixture().await;
    f.state.lock().unwrap().cached_token = case == Case::CachedToken;
    if case == Case::PresenceRetry {
        f.state.lock().unwrap().lost = Some("presence-heartbeat".into());
    }
    if case == Case::PresenceRejected {
        f.state.lock().unwrap().reject =
            Some(("presence".into(), 409, "GENERATION_OR_CONNECTION_MISMATCH"));
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/account");
    let store = Store::acquire(&root).unwrap();
    let mut value = super::session_tests::session_fixture();
    value["d2Key"] = hex::encode(KEY).into();
    value["ticketTlvs"]["773"] = value["d2Key"].clone();
    if case.fallback() && case != Case::MissingA1 {
        value["ticketTlvs"]["262"] = "03".into();
    }
    let mut device = crate::device::Device::generate("fixture").unwrap();
    device.device_id = DEVICE.into();
    device.device_name = value["deviceName"].as_str().unwrap().into();
    if case == Case::WrongDevice {
        device.device_id = "2234567890abcdef1234567890abcdef".into();
    }
    store
        .write("device.json", &serde_json::to_vec(&device).unwrap())
        .unwrap();
    let saved = serde_json::to_vec(&value).unwrap();
    store.write("session-state.json", &saved).unwrap();
    drop(store);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = crate::remote::Endpoint::new_tong(&f.url, "fixture").unwrap();
    let mut account = Account::with_remote(
        root.clone(),
        Events::new(),
        false,
        endpoint,
        fixture::UIN.to_string(),
    );
    Arc::get_mut(&mut account).unwrap().address = listener.local_addr().unwrap().to_string();
    let observer = account.clone();
    let sign_state = f.state.clone();
    let peer = tokio::spawn(async move {
        let mut commands = Vec::<String>::new();
        if case == Case::WrongDevice {
            return commands;
        }
        let (mut peer, _) = listener.accept().await.unwrap();
        if case == Case::CancelInitialize {
            sign_state.lock().unwrap().delay = Some("connect".into());
            observer.cancel.lock().await.cancel();
            return commands;
        }
        let mut generation = 0;
        let mut refreshed = false;
        let mut online_once = false;
        loop {
            let (seq, cmd, body) = request(&mut peer).await;
            commands.push(cmd.clone());
            let mut code = 0;
            let mut uin = fixture::UIN;
            let reply = match cmd.as_str() {
                sso::ALIVE => 4u32.to_be_bytes().to_vec(),
                KEY_EXCHANGE => key_exchange(&body),
                EASY_LOGIN => {
                    refreshed = case != Case::EasyRejected;
                    easy_reply(&body, case == Case::EasyRejected)
                }
                sso::REGISTER => {
                    assert!(!observer.status().await.online);
                    if generation == 0 && case == Case::CancelRegister {
                        observer.cancel.lock().await.cancel();
                        break;
                    }
                    if generation == 0 && case == Case::DisconnectRegister {
                        drop(peer);
                        peer = listener.accept().await.unwrap().0;
                        generation += 1;
                        continue;
                    }
                    if generation == 0 && case.fallback() && case != Case::InvalidHeartbeat {
                        code = -10001;
                    }
                    if case == Case::GenericRejection {
                        code = -10119;
                    }
                    if online_once && case == Case::ReconnectRejected {
                        code = -10001;
                    }
                    if case == Case::WrongAccount {
                        uin = 87654321;
                    }
                    if case == Case::Malformed {
                        vec![0xff]
                    } else {
                        u(4, 120)
                    }
                }
                sso::D2_HEARTBEAT => {
                    if case == Case::PeriodicHeartbeat
                        && generation == 0
                        && observer.status().await.heartbeat_count == 2
                    {
                        advance_clock(16).await;
                        assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
                        peer = listener.accept().await.unwrap().0;
                        generation += 1;
                        continue;
                    }
                    if generation == 0 && case == Case::InvalidHeartbeat {
                        code = -10003;
                    }
                    if case == Case::EmptyHeartbeat {
                        vec![]
                    } else {
                        u(3, 120)
                    }
                }
                fixture::SECURITY | fixture::ACCESS => {
                    assert!(!observer.status().await.online || refreshed);
                    if case == Case::SecurityRejected {
                        code = -1;
                    }
                    vec![1, 2, 3]
                }
                sso::SEND => {
                    assert!(observer.status().await.online);
                    if case == Case::BusinessRejected {
                        code = -10001;
                    }
                    u(1, 0)
                }
                _ => panic!("unexpected {cmd} in {case:?}"),
            };
            if case == Case::RestartSigner && generation == 0 && cmd == sso::D2_HEARTBEAT {
                sign_state.lock().unwrap().restart();
            }
            peer.write_all(&response_as(seq, &cmd, reply, uin, code))
                .await
                .unwrap();
            if case == Case::EasyRejected && cmd == EASY_LOGIN {
                break;
            }
            if generation == 0
                && case.fallback()
                && (cmd == sso::REGISTER && case != Case::InvalidHeartbeat
                    || cmd == sso::D2_HEARTBEAT && case == Case::InvalidHeartbeat)
            {
                if case == Case::MissingA1 {
                    break;
                }
                // Fallback closes the old socket before starting a fresh owner.
                assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
                drop(peer);
                peer = listener.accept().await.unwrap().0;
                generation += 1;
                continue;
            }
            if matches!(
                case,
                Case::WrongAccount | Case::Malformed | Case::GenericRejection
            ) && cmd == sso::REGISTER
                || matches!(case, Case::EmptyHeartbeat) && cmd == sso::D2_HEARTBEAT
            {
                break;
            }
            if case == Case::RestartSigner && generation == 0 && cmd == sso::D2_HEARTBEAT {
                assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
                drop(peer);
                peer = listener.accept().await.unwrap().0;
                generation += 1;
                continue;
            }
            if case == Case::SecurityRejected && cmd == fixture::SECURITY
                || case == Case::ReconnectRejected && online_once && cmd == sso::REGISTER
            {
                break;
            }
            if matches!(case, Case::ReconnectOnline | Case::ReconnectRejected)
                && !online_once
                && cmd == fixture::SECURITY
            {
                wait_for(&observer, true).await;
                online_once = true;
                drop(peer);
                peer = listener.accept().await.unwrap().0;
                generation += 1;
                continue;
            }
            if cmd == sso::SEND {
                // Keep socket alive until explicit shutdown.
                let _ = peer.read(&mut [0]).await;
                break;
            }
        }
        commands
    });
    let start = account.start().await;
    if case == Case::WrongDevice {
        assert_eq!(start.err().unwrap().code, "SESSION_BINDING_MISMATCH");
    } else {
        start.unwrap();
    }
    if case.online() {
        wait_for(&account, true).await;
        if case == Case::PeriodicHeartbeat {
            advance_clock(125).await;
            timeout(Duration::from_secs(5), async {
                while !f.state.lock().unwrap().calls.iter().any(|(path, body, _)| {
                    path == "/api/tong/v1/presence"
                        && body["generation"] == 2
                        && body["cmd"] == sso::D2_HEARTBEAT
                }) {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(account.status().await.heartbeat_count, 2);
            advance_clock(125).await;
        }
        if matches!(case, Case::ReconnectOnline | Case::PeriodicHeartbeat) {
            timeout(Duration::from_secs(25), async {
                loop {
                    let s = account.status().await;
                    if s.generation >= 2 && s.online {
                        break;
                    }
                    assert!(s.running && !peer.is_finished(), "{case:?}: {}", s.code);
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
            })
            .await
            .unwrap();
        }
        // Synthetic local peer only: verifies a signed business packet on wire.
        let result = account.request(sso::SEND.into(), u(1, 1)).await;
        if case == Case::BusinessRejected {
            assert_eq!(result.err().unwrap().code, "SSO_REJECTED");
            assert!(account.status().await.online);
        } else {
            result.unwrap();
        }
        account.stop().await.unwrap();
    } else {
        wait_for(&account, false).await;
        account.stop().await.unwrap();
    }
    let commands = timeout(Duration::from_secs(3), peer)
        .await
        .unwrap()
        .unwrap();
    let login_count = usize::from(case.fallback() && case != Case::MissingA1);
    eprintln!(
        "local counts {case:?}: register={} heartbeat={} security={} key_exchange={} easy_login={} business={}",
        commands.iter().filter(|c| *c == sso::REGISTER).count(),
        commands.iter().filter(|c| *c == sso::D2_HEARTBEAT).count(),
        commands
            .iter()
            .filter(|c| *c == fixture::SECURITY || *c == fixture::ACCESS)
            .count(),
        commands.iter().filter(|c| *c == KEY_EXCHANGE).count(),
        commands.iter().filter(|c| *c == EASY_LOGIN).count(),
        commands.iter().filter(|c| *c == sso::SEND).count()
    );
    assert_eq!(
        commands.iter().filter(|c| *c == KEY_EXCHANGE).count(),
        login_count,
        "{case:?}"
    );
    assert_eq!(
        commands.iter().filter(|c| *c == EASY_LOGIN).count(),
        login_count,
        "{case:?}"
    );
    if case == Case::CachedToken {
        assert!(!commands.iter().any(|c| c == fixture::SECURITY));
    }
    if matches!(case, Case::FreshToken | Case::CachedToken) {
        assert_eq!(commands.iter().filter(|c| *c == sso::REGISTER).count(), 1);
        assert_eq!(
            commands.iter().filter(|c| *c == sso::D2_HEARTBEAT).count(),
            1
        );
    }
    if case == Case::MissingA1 {
        assert_eq!(account.status().await.code, "EASY_LOGIN_A1_MISSING");
    }
    assert!(
        !f.state
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|(_, v, _)| v["action"]["op"] == "complete_login" && login_count == 0)
    );
    assert_presence(case, &f.state.lock().unwrap());
    if !matches!(case, Case::Expired | Case::InvalidHeartbeat) {
        assert_eq!(
            crate::store::read_private(&root, "session-state.json")
                .unwrap()
                .unwrap(),
            saved,
            "{case:?}"
        );
    }
}

fn assert_presence(case: Case, state: &fixture::State) {
    let reports = state
        .calls
        .iter()
        .filter(|(path, _, _)| path == "/api/tong/v1/presence")
        .map(|(_, event, key)| {
            (
                event["cmd"].as_str().unwrap(),
                event["outcome"].as_str().unwrap(),
                event["generation"].as_u64().unwrap(),
                event["connection_generation"].as_u64().unwrap(),
                key.as_str(),
            )
        })
        .collect::<Vec<_>>();
    let registered = (sso::REGISTER, "success", 1, 1, "1");
    let confirmed = (sso::D2_HEARTBEAT, "success", 1, 1, "2");
    let rejected = (sso::REGISTER, "failed", 1, 1, "1");
    let failed = (sso::D2_HEARTBEAT, "failed", 1, 1, "2");
    let expected = match case {
        Case::FreshToken | Case::CachedToken | Case::PresenceRejected | Case::BusinessRejected => {
            vec![registered, confirmed]
        }
        Case::PresenceRetry => vec![registered, confirmed, confirmed],
        Case::PeriodicHeartbeat => vec![
            registered,
            confirmed,
            (sso::D2_HEARTBEAT, "success", 2, 1, "1"),
            (sso::D2_HEARTBEAT, "failed", 2, 1, "2"),
            (sso::REGISTER, "success", 2, 2, "1"),
            (sso::D2_HEARTBEAT, "success", 2, 2, "2"),
        ],
        Case::WrongAccount | Case::CancelRegister | Case::CancelInitialize | Case::WrongDevice => {
            vec![]
        }
        Case::GenericRejection | Case::Malformed | Case::MissingA1 => vec![rejected],
        Case::EmptyHeartbeat => vec![registered, failed],
        Case::InvalidHeartbeat => vec![
            registered,
            failed,
            (sso::REGISTER, "success", 2, 1, "1"),
            (sso::D2_HEARTBEAT, "success", 2, 1, "2"),
        ],
        Case::ReconnectOnline => vec![
            registered,
            confirmed,
            (sso::REGISTER, "success", 2, 2, "1"),
            (sso::D2_HEARTBEAT, "success", 2, 2, "2"),
        ],
        Case::ReconnectRejected => {
            vec![registered, confirmed, (sso::REGISTER, "failed", 2, 2, "1")]
        }
        _ => return,
    };
    assert_eq!(reports, expected, "{case:?}");
}

#[tokio::test]
async fn presence_follows_periodic_heartbeat_timeout_and_new_connection() {
    run_case(Case::PeriodicHeartbeat).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn linux_saved_success_and_failure_matrix() {
    if std::env::var_os("TONG_TEST_TIMING").is_some() {
        let _ = tracing_subscriber::fmt()
            .with_test_writer()
            .with_ansi(false)
            .with_max_level(tracing::Level::INFO)
            .try_init();
    }
    for case in [
        Case::FreshToken,
        Case::CachedToken,
        Case::PresenceRetry,
        Case::PresenceRejected,
        Case::Expired,
        Case::InvalidHeartbeat,
        Case::EasyRejected,
        Case::MissingA1,
        Case::WrongAccount,
        Case::WrongDevice,
        Case::Malformed,
        Case::EmptyHeartbeat,
        Case::GenericRejection,
        Case::CancelRegister,
        Case::CancelInitialize,
        Case::DisconnectRegister,
        Case::ReconnectOnline,
        Case::RestartSigner,
        Case::SecurityRejected,
        Case::ReconnectRejected,
        Case::BusinessRejected,
    ] {
        eprintln!("local loopback case: {case:?}");
        timeout(Duration::from_secs(20), run_case(case))
            .await
            .expect("case deadline");
    }
}
const KEY: [u8; 16] = [9; 16];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Restart {
    Business,
    Idle,
    HealthErrors,
    Outage,
    Cancel,
    Rejected,
}

async fn online_restart(mode: Restart) {
    let f = fixture::fixture().await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/account");
    let store = Store::acquire(&root).unwrap();
    let mut value = super::session_tests::session_fixture();
    value["d2Key"] = hex::encode(KEY).into();
    value["ticketTlvs"]["773"] = value["d2Key"].clone();
    let mut device = crate::device::Device::generate("fixture").unwrap();
    device.device_id = DEVICE.into();
    device.device_name = value["deviceName"].as_str().unwrap().into();
    store
        .write("device.json", &serde_json::to_vec(&device).unwrap())
        .unwrap();
    let saved = serde_json::to_vec(&value).unwrap();
    store.write("session-state.json", &saved).unwrap();
    drop(store);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = crate::remote::Endpoint::new_tong(&f.url, "fixture").unwrap();
    let mut account = Account::with_remote(
        root.clone(),
        Events::new(),
        false,
        endpoint,
        fixture::UIN.to_string(),
    );
    Arc::get_mut(&mut account).unwrap().address = listener.local_addr().unwrap().to_string();
    let commands = Arc::new(std::sync::Mutex::new(Vec::new()));
    let received = commands.clone();
    let shutdown = CancellationToken::new();
    let stopped = shutdown.clone();
    let peer = tokio::spawn(async move {
        let mut generation = 0;
        loop {
            let mut peer = tokio::select! { _=stopped.cancelled()=>break, accepted=listener.accept()=>accepted.unwrap().0 };
            generation += 1;
            loop {
                let mut probe = [0];
                let n = tokio::select! { _=stopped.cancelled()=>return, n=peer.peek(&mut probe)=>n.unwrap() };
                if n == 0 {
                    break;
                }
                let (seq, cmd, _) = request(&mut peer).await;
                received.lock().unwrap().push(cmd.clone());
                let body = match cmd.as_str() {
                    sso::ALIVE => 4u32.to_be_bytes().to_vec(),
                    sso::REGISTER => u(4, 120),
                    sso::D2_HEARTBEAT => u(3, 120),
                    fixture::SECURITY | fixture::ACCESS => vec![1, 2, 3],
                    sso::SEND => u(1, 0),
                    _ => panic!("unexpected {cmd} during {mode:?}"),
                };
                let code = if mode == Restart::Rejected && generation > 1 && cmd == sso::REGISTER {
                    -10001
                } else {
                    0
                };
                peer.write_all(&response_as(seq, &cmd, body, fixture::UIN, code))
                    .await
                    .unwrap();
            }
        }
    });
    account.start().await.unwrap();
    wait_for(&account, true).await;
    for cycle in 0..if mode == Restart::Business { 2 } else { 1 } {
        let generation = account.status().await.generation;
        if mode == Restart::HealthErrors {
            // Exhaust one shared poll and fail the first direct retirement probe.
            f.state.lock().unwrap().health_errors = [500, 429, 500, 429].into();
            advance_clock(16).await;
        } else if matches!(mode, Restart::Outage | Restart::Cancel) {
            f.state.lock().unwrap().unavailable = true;
        } else {
            f.state.lock().unwrap().restart();
        }
        if !matches!(mode, Restart::Idle | Restart::HealthErrors) {
            assert!(account.request(sso::SEND.into(), u(1, 1)).await.is_err());
            assert_eq!(
                commands
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|c| *c == sso::SEND)
                    .count(),
                cycle
            );
        }
        if matches!(mode, Restart::Outage | Restart::Cancel) {
            tokio::time::sleep(Duration::from_secs(8)).await;
            let status = account.status().await;
            assert!(
                status.running && !status.online,
                "{mode:?}: {}",
                status.code
            );
            if mode == Restart::Cancel {
                timeout(Duration::from_secs(2), account.stop())
                    .await
                    .unwrap()
                    .unwrap();
                break;
            }
            f.state.lock().unwrap().unavailable = false;
        }
        if mode == Restart::Rejected {
            wait_for(&account, false).await;
            assert_eq!(account.status().await.code, "SSO_REJECTED");
            break;
        }
        timeout(Duration::from_secs(35), async {
            loop {
                let status = account.status().await;
                assert!(status.running, "{mode:?}: {}", status.code);
                if status.online && status.generation > generation {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("automatic recovery deadline");
        assert!(f.state.lock().unwrap().health_errors.is_empty());
        assert!(account.status().await.token_ready);
        account.request(sso::SEND.into(), u(1, 1)).await.unwrap();
    }
    account.stop().await.unwrap();
    shutdown.cancel();
    peer.await.unwrap();
    assert_eq!(
        crate::store::read_private(&root, "session-state.json")
            .unwrap()
            .unwrap(),
        saved
    );
    let commands = commands.lock().unwrap();
    assert!(
        !commands
            .iter()
            .any(|c| c == KEY_EXCHANGE || c == EASY_LOGIN)
    );
}

#[tokio::test]
async fn health_http_failures_recover_without_stopping_the_account() {
    online_restart(Restart::HealthErrors).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn online_signer_restart_and_outage_recover_without_restarting_bot() {
    for mode in [
        Restart::Business,
        Restart::Idle,
        Restart::Outage,
        Restart::Cancel,
        Restart::Rejected,
    ] {
        eprintln!("online recovery {mode:?}");
        timeout(Duration::from_secs(55), online_restart(mode))
            .await
            .unwrap();
    }
}

async fn request(peer: &mut tokio::net::TcpStream) -> (u32, String, Vec<u8>) {
    let n = peer.read_u32().await.unwrap() as usize;
    let mut raw = vec![0; n - 4];
    peer.read_exact(&mut raw).await.unwrap();
    let mut r = Reader::new(&raw);
    let protocol = r.u32().unwrap();
    let encryption = r.u8().unwrap();
    if protocol == 13 {
        let seq = r.u32().unwrap();
        r.u8().unwrap();
        r.sized32().unwrap();
        let mut h = Reader::new(r.sized32().unwrap());
        return (
            seq,
            String::from_utf8(h.sized32().unwrap().to_vec()).unwrap(),
            vec![],
        );
    }
    assert_eq!(protocol, 12);
    r.sized32().unwrap();
    r.u8().unwrap();
    assert_eq!(r.sized32().unwrap(), fixture::UIN.to_string().as_bytes());
    let plain = core::crypto::tea_decrypt(
        r.bytes(r.remaining()).unwrap(),
        if encryption == 1 { &KEY } else { &[0; 16] },
    )
    .unwrap();
    let mut r = Reader::new(&plain);
    let mut h = Reader::new(r.sized32().unwrap());
    let seq = h.u32().unwrap();
    assert_eq!(h.u32().unwrap(), 537403759);
    h.bytes(16).unwrap();
    h.sized32().unwrap();
    let command = String::from_utf8(h.sized32().unwrap().to_vec()).unwrap();
    h.sized32().unwrap();
    assert_eq!(h.sized32().unwrap(), DEVICE.as_bytes());
    h.sized32().unwrap();
    let n = h.u16().unwrap() as usize;
    h.bytes(n - 2).unwrap(); // Linux account header omits the client version.
    let reserve = codec::decode(h.sized32().unwrap(), 128).unwrap();
    if command == sso::SEND {
        let sig = codec::decode(codec::blob(&reserve, 24).unwrap().unwrap(), 32).unwrap();
        assert_eq!(codec::blob(&sig, 1).unwrap().unwrap().len(), 48);
        assert_eq!(codec::blob(&sig, 2).unwrap().unwrap(), &[0xaa, 0xbb]);
    }
    h.end().unwrap();
    (seq, command, r.sized32().unwrap().to_vec())
}
fn response_as(seq: u32, command: &str, body: Vec<u8>, uin: u32, code: i32) -> Vec<u8> {
    let alive = command == sso::ALIVE;
    let security = matches!(
        command,
        core::security::ESTABLISH
            | core::security::ACCESS
            | core::login::easy::KEY_EXCHANGE
            | core::login::easy::EASY_LOGIN
            | core::login::password::PASSWORD
            | core::login::password::SALT_LIST
            | core::login::password::AUTH_NEW_DEVICE
            | core::login::password::NEW_DEVICE
    );
    let head = [
        seq.to_be_bytes().to_vec(),
        code.to_be_bytes().to_vec(),
        sized32([]),
        sized32(command),
        sized32([]),
        vec![0; 4],
        sized32([]),
    ]
    .concat();
    let plain = [sized32(head), sized32(body)].concat();
    let encrypted = if alive {
        plain
    } else {
        core::crypto::tea_encrypt(&plain, if security { &[0; 16] } else { &KEY }).unwrap()
    };
    sized32(
        [
            if alive { 13u32 } else { 12u32 }.to_be_bytes().to_vec(),
            vec![
                if alive {
                    0
                } else if security {
                    2
                } else {
                    1
                },
                0,
            ],
            sized32(if alive {
                String::new()
            } else {
                uin.to_string()
            }),
            encrypted,
        ]
        .concat(),
    )
}
pub(super) fn key_exchange(body: &[u8]) -> Vec<u8> {
    use p256::{PublicKey, SecretKey, elliptic_curve::sec1::ToEncodedPoint};
    let fields = codec::decode(body, 64).unwrap();
    let public = PublicKey::from_sec1_bytes(codec::blob(&fields, 1).unwrap().unwrap()).unwrap();
    let secret = SecretKey::from_slice(&[7; 32]).unwrap();
    let shared = p256::ecdh::diffie_hellman(secret.to_nonzero_scalar(), public.as_affine());
    let key: [u8; 32] = (*shared.raw_secret_bytes()).into();
    [
        b(
            1,
            core::security::encrypt(
                &key,
                &[1; 12],
                &[b(1, [9; 32]), b(2, "test-session"), u(3, 600)].concat(),
            )
            .unwrap(),
        ),
        b(3, secret.public_key().to_encoded_point(false).as_bytes()),
    ]
    .concat()
}
fn easy_reply(body: &[u8], rejected: bool) -> Vec<u8> {
    let fields = codec::decode(body, 64).unwrap();
    assert_eq!(codec::blob(&fields, 1).unwrap().unwrap(), b"test-session");
    let plain =
        core::security::decrypt(&[9; 32], codec::blob(&fields, 3).unwrap().unwrap()).unwrap();
    let fields = codec::decode(&plain, 64).unwrap();
    let tickets = codec::decode(codec::blob(&fields, 2).unwrap().unwrap(), 32).unwrap();
    assert_eq!(
        codec::blob(&tickets, 1).unwrap().unwrap(),
        &[3],
        "fallback uses the original A1"
    );
    let mut head = b(1, b(1, fixture::UIN.to_string()));
    if rejected {
        head.extend(b(4, u(1, 1)));
    }
    let plain = [
        b(1, head),
        b(
            2,
            b(
                1,
                [b(3, "new-A1"), b(4, "new-A2"), b(5, "new-D2"), b(6, KEY)].concat(),
            ),
        ),
    ]
    .concat();
    b(
        3,
        core::security::encrypt(&[9; 32], &[2; 12], &plain).unwrap(),
    )
}
