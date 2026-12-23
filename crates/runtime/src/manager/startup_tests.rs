use super::*;
use crate::core as test_core;
use crate::core::{
    self,
    codec::{Reader, sized32, uint as u},
    sso,
};
use std::{net::SocketAddr, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinSet,
};

#[allow(dead_code)]
#[path = "../../tests/support/tong.rs"]
mod fixture;

struct Peer {
    address: SocketAddr,
    commands: Arc<std::sync::Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Peer {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Peer {
    async fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let commands = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = commands.clone();
        let task = tokio::spawn(async move {
            let mut peers = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let (peer, _) = accepted.unwrap();
                        peers.spawn(serve_peer(peer, log.clone()));
                    }
                    completed = peers.join_next(), if !peers.is_empty() => {
                        completed.unwrap().unwrap();
                    }
                }
            }
        });
        Self {
            address,
            commands,
            task,
        }
    }
}
async fn serve_peer(mut peer: TcpStream, log: Arc<std::sync::Mutex<Vec<String>>>) {
    while let Ok(size) = peer.read_u32().await {
        let mut raw = vec![0; size as usize - 4];
        if peer.read_exact(&mut raw).await.is_err() {
            break;
        }
        let mut r = Reader::new(&raw);
        let protocol = r.u32().unwrap();
        let encryption = r.u8().unwrap();
        let (seq, command) = if protocol == 13 {
            let seq = r.u32().unwrap();
            r.u8().unwrap();
            r.sized32().unwrap();
            let mut header = Reader::new(r.sized32().unwrap());
            (
                seq,
                String::from_utf8(header.sized32().unwrap().to_vec()).unwrap(),
            )
        } else {
            assert_eq!(protocol, 12);
            r.sized32().unwrap();
            r.u8().unwrap();
            r.sized32().unwrap();
            let plain = core::crypto::tea_decrypt(
                r.bytes(r.remaining()).unwrap(),
                if encryption == 1 { &[9; 16] } else { &[0; 16] },
            )
            .unwrap();
            let mut body = Reader::new(&plain);
            let mut header = Reader::new(body.sized32().unwrap());
            let seq = header.u32().unwrap();
            header.u32().unwrap();
            header.bytes(16).unwrap();
            header.sized32().unwrap();
            (
                seq,
                String::from_utf8(header.sized32().unwrap().to_vec()).unwrap(),
            )
        };
        log.lock().unwrap().push(command.clone());
        let body = match command.as_str() {
            sso::ALIVE => 4u32.to_be_bytes().to_vec(),
            sso::REGISTER => u(4, 120),
            sso::D2_HEARTBEAT => u(3, 120),
            fixture::SECURITY | fixture::ACCESS => vec![1, 2, 3],
            fixture::KEY | fixture::EASY => panic!("saved sessions must not log in again"),
            _ => u(1, 0),
        };
        let alive = command == sso::ALIVE;
        let security = matches!(command.as_str(), fixture::SECURITY | fixture::ACCESS);
        let header = [
            seq.to_be_bytes().to_vec(),
            vec![0; 4],
            sized32([]),
            sized32(&command),
            sized32([]),
            vec![0; 4],
            sized32([]),
        ]
        .concat();
        let plain = [sized32(header), sized32(body)].concat();
        let encrypted = if alive {
            plain
        } else {
            core::crypto::tea_encrypt(&plain, if security { &[0; 16] } else { &[9; 16] }).unwrap()
        };
        let packet = sized32(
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
                    fixture::UIN.to_string()
                }),
                encrypted,
            ]
            .concat(),
        );
        if peer.write_all(&packet).await.is_err() {
            break;
        }
    }
}

async fn seed(manager: &Manager, uin: &str, tickets: bool) -> uuid::Uuid {
    let id = manager
        .add(uin.into(), "startup fixture".into(), "fixture")
        .await
        .unwrap();
    if tickets {
        let data = transfer::fixture();
        let mut session: Value = serde_json::from_str(&data.session_json).unwrap();
        session["uin"] = json!(uin);
        let store = Store::acquire(&manager.store.root.join(id.to_string())).unwrap();
        store
            .write("device.json", data.device_json.as_bytes())
            .unwrap();
        store
            .write("session-state.json", &serde_json::to_vec(&session).unwrap())
            .unwrap();
    }
    id
}
async fn attach(
    manager: &Manager,
    id: uuid::Uuid,
    endpoint: &Endpoint,
    peer: &Peer,
) -> Arc<Account> {
    let record = manager.record_by_id(id).await.unwrap();
    let account = if record.pending_login {
        Account::with_remote_pending(
            manager.store.root.join(id.to_string()),
            manager.events.scoped(&id.to_string()),
            false,
            endpoint.clone(),
        )
    } else {
        Account::with_remote(
            manager.store.root.join(id.to_string()),
            manager.events.scoped(&id.to_string()),
            false,
            endpoint.clone(),
            record.uin,
        )
    };
    let account = Account::for_profile(account, record.profile);
    let account = Account::with_test_peer(account, peer.address);
    let account = Account::with_manager(account, manager.self_ref.clone(), id);
    manager.accounts.lock().await.insert(id, account.clone());
    account
}
async fn wait_status(account: &Account, predicate: impl Fn(&crate::account::Status) -> bool) {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if predicate(&account.status().await) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}
fn running(root: &Path) -> Vec<uuid::Uuid> {
    let Some(bytes) = crate::store::read_private(root, "startup-state.json").unwrap() else {
        return vec![];
    };
    serde_json::from_value(serde_json::from_slice::<Value>(&bytes).unwrap()["running"].clone())
        .unwrap()
}

async fn wait_startup_scheduler(manager: &Manager) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if manager.scheduler_finished().await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restart_restores_saved_login_and_explicit_stop_disables_the_next_restart() {
    let signer = fixture::fixture().await;
    let endpoint = Endpoint::new_tong(&signer.url, "fixture").unwrap();
    let peer = Peer::new().await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/accounts");
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    manager.set_endpoint(endpoint.clone()).await.unwrap();
    let id = seed(&manager, "12345678", true).await;
    let account = attach(&manager, id, &endpoint, &peer).await;
    manager.start(Some(id), false).await.unwrap();
    // The legacy client may have started these ids before the boot scheduler.
    manager.restore_running().await;
    wait_startup_scheduler(&manager).await;
    wait_status(&account, |s| s.online).await;
    assert_eq!(
        peer.commands
            .lock()
            .unwrap()
            .iter()
            .filter(|command| command.as_str() == sso::REGISTER)
            .count(),
        1
    );
    assert!(
        !manager
            .events
            .recent_logs()
            .iter()
            .any(|event| event.code == "ACCOUNT_ALREADY_RUNNING")
    );
    let tickets = std::fs::read(root.join(id.to_string()).join("session-state.json")).unwrap();
    assert_eq!(running(&root), vec![id]);
    manager.close().await.unwrap();
    assert_eq!(running(&root), vec![id]);

    let reopened = Manager::open(&root, Events::new(), false).unwrap();
    reopened.set_endpoint(endpoint.clone()).await.unwrap();
    let restored = attach(&reopened, id, &endpoint, &peer).await;
    reopened.restore_running().await;
    reopened.restore_running().await;
    wait_status(&restored, |s| s.online).await;
    assert_eq!(
        tickets,
        std::fs::read(root.join(id.to_string()).join("session-state.json")).unwrap()
    );
    assert_eq!(
        peer.commands
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.as_str() == sso::REGISTER)
            .count(),
        2
    );
    assert!(
        !signer
            .state
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|(_, body, _)| body["flow"]["kind"] == "qr")
    );
    reopened.stop(Some(id)).await.unwrap();
    assert!(running(&root).is_empty());
    reopened.close().await.unwrap();

    let last = Manager::open(&root, Events::new(), false).unwrap();
    last.set_endpoint(endpoint.clone()).await.unwrap();
    last.restore_running().await;
    last.close().await.unwrap();
    assert!(last.accounts.lock().await.is_empty());
    assert_eq!(
        peer.commands
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.as_str() == sso::REGISTER)
            .count(),
        2
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_waits_for_signer_then_recovers_without_qr() {
    let signer = fixture::fixture().await;
    let endpoint = Endpoint::new_tong(&signer.url, "fixture").unwrap();
    let peer = Peer::new().await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/accounts");
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    let id = seed(&manager, "12345678", true).await;
    super::login_tests::verify(&manager, id);
    {
        // Simulate QR success followed by shutdown before the UI's next poll.
        let mut registry = manager.registry.lock().await;
        registry.accounts[0].pending_login = true;
        registry.accounts[0].uin = "900000000".into();
        manager
            .store
            .write("accounts.json", &serde_json::to_vec(&*registry).unwrap())
            .unwrap();
    }
    manager.remember_running(id, true).await.unwrap();
    manager.close().await.unwrap();
    let reopened = Manager::open(&root, Events::new(), false).unwrap();
    reopened.set_endpoint(endpoint.clone()).await.unwrap();
    let account = attach(&reopened, id, &endpoint, &peer).await;
    signer.state.lock().unwrap().unavailable = true;
    reopened.restore_running().await;
    wait_status(&account, |s| {
        s.running && s.code == "SIGNING_SERVER_DISCONNECTED"
    })
    .await;
    signer.state.lock().unwrap().unavailable = false;
    wait_status(&account, |s| s.online).await;
    let record = reopened.record_by_id(id).await.unwrap();
    assert!(!record.pending_login);
    assert_eq!(record.uin, "12345678");
    reopened.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_and_retrying_accounts_can_be_stopped_and_shutdown_retains_other_intent() {
    let signer = fixture::fixture().await;
    signer.state.lock().unwrap().unavailable = true;
    let endpoint = Endpoint::new_tong(&signer.url, "fixture").unwrap();
    let peer = Peer::new().await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/accounts");
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    manager.set_endpoint(endpoint.clone()).await.unwrap();
    let mut ids = Vec::new();
    for index in 0..7 {
        let id = seed(&manager, &(12345678 + index).to_string(), true).await;
        manager.remember_running(id, true).await.unwrap();
        ids.push(id);
    }
    ids.sort();
    let mut accounts = Vec::new();
    for id in &ids {
        accounts.push(attach(&manager, *id, &endpoint, &peer).await);
    }
    manager.restore_running().await;
    for account in &accounts[..5] {
        wait_status(account, |s| {
            s.running && s.code == "SIGNING_SERVER_DISCONNECTED"
        })
        .await;
    }
    assert!(!accounts[5].status().await.running);
    manager.stop(Some(ids[6])).await.unwrap();
    manager.stop(Some(ids[0])).await.unwrap();
    wait_status(&accounts[5], |s| s.running).await;
    assert!(!accounts[0].status().await.running);
    assert!(!accounts[6].status().await.running);
    tokio::time::timeout(Duration::from_secs(3), manager.close())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(running(&root), ids[1..6]);
    for account in accounts {
        assert!(!account.status().await.running);
    }
    assert_eq!(
        manager.start(Some(ids[1]), false).await.unwrap_err().code,
        "SERVICE_STOPPING"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_or_missing_tickets_do_not_start_qr_or_block_another_account() {
    let signer = fixture::fixture().await;
    let endpoint = Endpoint::new_tong(&signer.url, "fixture").unwrap();
    let peer = Peer::new().await;
    let temp = tempfile::tempdir().unwrap();
    let manager =
        Manager::open(&temp.path().join(".private/accounts"), Events::new(), false).unwrap();
    manager.set_endpoint(endpoint.clone()).await.unwrap();
    let good = seed(&manager, "12345678", true).await;
    let missing = seed(&manager, "12345679", false).await;
    let bad = seed(&manager, "12345680", true).await;
    crate::store::write_private(
        &manager.store.root.join(bad.to_string()),
        "session-state.json",
        b"invalid",
    )
    .unwrap();
    assert_eq!(
        manager.start(Some(bad), false).await.unwrap_err().code,
        "SESSION_STATE_FORMAT"
    );
    assert!(running(&manager.store.root).is_empty());
    for id in [good, missing, bad] {
        manager.remember_running(id, true).await.unwrap();
    }
    let account = attach(&manager, good, &endpoint, &peer).await;
    manager.restore_running().await;
    wait_status(&account, |s| s.online).await;
    for id in [missing, bad] {
        assert!(running(&manager.store.root).contains(&id));
        assert!(
            !manager
                .account(Some(id))
                .await
                .unwrap()
                .status()
                .await
                .running
        );
        assert!(
            !manager
                .store
                .root
                .join(id.to_string())
                .join("qrcode.png")
                .exists()
        );
    }
    assert!(
        !signer
            .state
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|(_, body, _)| body["flow"]["kind"] == "qr")
    );
    manager.close().await.unwrap();
}

#[tokio::test]
async fn legacy_corrupt_and_future_policies_never_guess_login_intent() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/accounts");
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    let id = seed(&manager, "12345678", true).await;
    manager.restore_running().await;
    manager.close().await.unwrap();
    assert!(!root.join("startup-state.json").exists());
    for bytes in [
        b"broken".to_vec(),
        serde_json::to_vec(&json!({"version":2,"running":[id]})).unwrap(),
    ] {
        crate::store::write_private(&root, "startup-state.json", &bytes).unwrap();
        let events = Events::new();
        let reopened = Manager::open(&root, events.clone(), false).unwrap();
        reopened.restore_running().await;
        reopened.close().await.unwrap();
        assert!(
            events
                .recent_logs()
                .iter()
                .any(|e| e.code == "ACCOUNT_STARTUP_STATE_INVALID")
        );
        assert!(reopened.accounts.lock().await.is_empty());
    }
}

#[tokio::test]
async fn logout_delete_and_transfer_clear_intent_without_requiring_a_signer() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/accounts");
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    let id = seed(&manager, "12345678", true).await;
    manager.remember_running(id, true).await.unwrap();
    let bundle = manager
        .export(
            id,
            Zeroizing::new("synthetic startup password".into()),
            true,
        )
        .await
        .unwrap();
    assert!(running(&root).is_empty());
    manager.resume_local(id, true).await.unwrap();
    assert!(running(&root).is_empty());
    let target = Manager::open(&temp.path().join(".private/target"), Events::new(), false).unwrap();
    let imported = target
        .import(
            bundle,
            Zeroizing::new("synthetic startup password".into()),
            true,
        )
        .await
        .unwrap();
    assert!(running(&target.store.root).is_empty());
    target.remember_running(imported, true).await.unwrap();
    target.logout(imported).await.unwrap();
    assert!(running(&target.store.root).is_empty());
    assert!(
        !target
            .store
            .root
            .join(imported.to_string())
            .join("session-state.json")
            .exists()
    );
    manager.remember_running(id, true).await.unwrap();
    manager.delete(id).await.unwrap();
    assert!(running(&root).is_empty());
    manager.close().await.unwrap();
    target.close().await.unwrap();
}

#[tokio::test]
async fn suspended_legacy_intent_is_cleared_when_resuming_local_ownership() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/accounts");
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    let id = seed(&manager, "12345678", true).await;
    manager.remember_running(id, true).await.unwrap();
    {
        // A previous binary may have exported while unaware of the sidecar.
        let mut registry = manager.registry.lock().await;
        registry.accounts[0].transfer_suspended = true;
        manager
            .store
            .write("accounts.json", &serde_json::to_vec(&*registry).unwrap())
            .unwrap();
    }
    manager.close().await.unwrap();
    let reopened = Manager::open(&root, Events::new(), false).unwrap();
    reopened.restore_running().await;
    reopened.resume_local(id, true).await.unwrap();
    assert!(running(&root).is_empty());
    assert!(reopened.accounts.lock().await.is_empty());
    reopened.close().await.unwrap();
    let last = Manager::open(&root, Events::new(), false).unwrap();
    last.restore_running().await;
    last.close().await.unwrap();
    assert!(last.accounts.lock().await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn intent_write_failure_does_not_leave_an_unrecorded_account_running() {
    let signer = fixture::fixture().await;
    let endpoint = Endpoint::new_tong(&signer.url, "fixture").unwrap();
    let peer = Peer::new().await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/accounts");
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    manager.set_endpoint(endpoint.clone()).await.unwrap();
    let id = seed(&manager, "12345678", true).await;
    let account = attach(&manager, id, &endpoint, &peer).await;
    std::fs::create_dir(root.join("startup-state.json")).unwrap();
    assert_eq!(
        manager.start(Some(id), false).await.unwrap_err().code,
        "STATE_SYMLINK"
    );
    assert!(!account.status().await.running);
    manager.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_still_disconnects_on_persistence_failure_and_retries_the_write() {
    let signer = fixture::fixture().await;
    let endpoint = Endpoint::new_tong(&signer.url, "fixture").unwrap();
    let peer = Peer::new().await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/accounts");
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    manager.set_endpoint(endpoint.clone()).await.unwrap();
    let id = seed(&manager, "12345678", true).await;
    let account = attach(&manager, id, &endpoint, &peer).await;
    manager.start(Some(id), false).await.unwrap();
    wait_status(&account, |s| s.online).await;
    let policy = root.join("startup-state.json");
    std::fs::remove_file(&policy).unwrap();
    std::fs::create_dir(&policy).unwrap();
    assert_eq!(
        manager.stop(Some(id)).await.unwrap_err().code,
        "STATE_SYMLINK"
    );
    assert!(!account.status().await.running);
    manager.restore_running().await;
    std::fs::remove_dir(&policy).unwrap();
    manager.stop(Some(id)).await.unwrap();
    assert!(policy.is_file());
    assert!(running(&root).is_empty());
    manager.close().await.unwrap();
    assert_eq!(
        peer.commands
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.as_str() == sso::REGISTER)
            .count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn renew_qr_rejects_running_suspended_and_closing_accounts() {
    let signer = fixture::fixture().await;
    let endpoint = Endpoint::new_tong(&signer.url, "fixture").unwrap();
    let peer = Peer::new().await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/accounts");
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    manager.set_endpoint(endpoint.clone()).await.unwrap();
    let id = seed(&manager, "12345678", true).await;
    let account = attach(&manager, id, &endpoint, &peer).await;
    let account_root = root.join(id.to_string());
    let saved = crate::store::read_private(&account_root, "session-state.json").unwrap();
    let device = crate::store::read_private(&account_root, "device.json").unwrap();
    manager.start(Some(id), false).await.unwrap();
    wait_status(&account, |s| s.online).await;
    assert_eq!(
        manager.renew_qr(id).await.unwrap_err().code,
        "ACCOUNT_ALREADY_ONLINE"
    );
    assert!(account.status().await.online);
    manager.stop(Some(id)).await.unwrap();
    manager.registry.lock().await.accounts[0].transfer_suspended = true;
    assert_eq!(
        manager.renew_qr(id).await.unwrap_err().code,
        "ACCOUNT_TRANSFER_SUSPENDED"
    );
    assert!(running(&root).is_empty());
    assert_eq!(
        crate::store::read_private(&account_root, "session-state.json").unwrap(),
        saved
    );
    assert_eq!(
        crate::store::read_private(&account_root, "device.json").unwrap(),
        device
    );
    manager.registry.lock().await.accounts[0].transfer_suspended = false;
    manager.close().await.unwrap();
    assert_eq!(
        manager.renew_qr(id).await.unwrap_err().code,
        "SERVICE_STOPPING"
    );
}

#[cfg(feature = "synthetic-peer")]
#[tokio::test]
async fn renew_qr_keeps_saved_owner_and_records_intent_without_restoring_old_tickets() {
    // This feature rejects QR before any network operation. Observing that error
    // proves renewal reached the fresh-login path rather than saved-ticket restore.
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/accounts");
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    manager
        .set_endpoint(Endpoint::new_tong("http://127.0.0.1:9", "fixture").unwrap())
        .await
        .unwrap();
    let id = seed(&manager, "12345678", true).await;
    let account_root = root.join(id.to_string());
    let saved = crate::store::read_private(&account_root, "session-state.json").unwrap();
    let device = crate::store::read_private(&account_root, "device.json").unwrap();
    crate::store::write_private(&account_root, "onebot.json", b"{\"connections\":{}}").unwrap();
    let connections = crate::store::read_private(&account_root, "onebot.json").unwrap();
    assert_eq!(
        manager.start(Some(id), true).await.unwrap_err().code,
        "QR_EXISTING_OWNER_STATE"
    );
    manager.renew_qr(id).await.unwrap();
    let account = manager.account(Some(id)).await.unwrap();
    wait_status(&account, |s| !s.running).await;
    assert_eq!(account.status().await.code, "SYNTHETIC_LOGIN_DISABLED");
    assert_eq!(running(&root), vec![id]);
    assert_eq!(manager.record_by_id(id).await.unwrap().uin, "12345678");
    assert_eq!(
        crate::store::read_private(&account_root, "session-state.json").unwrap(),
        saved
    );
    assert_eq!(
        crate::store::read_private(&account_root, "device.json").unwrap(),
        device
    );
    assert_eq!(
        crate::store::read_private(&account_root, "onebot.json").unwrap(),
        connections
    );
    manager.stop(Some(id)).await.unwrap();
    assert!(running(&root).is_empty());

    std::fs::remove_file(root.join("startup-state.json")).unwrap();
    std::fs::create_dir(root.join("startup-state.json")).unwrap();
    assert_eq!(
        manager.renew_qr(id).await.unwrap_err().code,
        "STATE_SYMLINK"
    );
    assert!(!account.status().await.running);
    manager.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn packet_debug_captures_login_and_changes_live_without_reconnecting() {
    let signer = fixture::fixture().await;
    let endpoint = Endpoint::new_tong(&signer.url, "fixture").unwrap();
    let peer = Peer::new().await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/accounts");
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    manager.set_endpoint(endpoint.clone()).await.unwrap();
    let id = seed(&manager, "12345678", true).await;
    let normal = seed(&manager, "12345679", false).await;
    let account = attach(&manager, id, &endpoint, &peer).await;
    manager.set_packet_debug(id, true).await.unwrap();
    manager.start(Some(id), false).await.unwrap();
    wait_status(&account, |s| s.online).await;
    let generation = account.status().await.generation;
    account.packet_debug().flush().unwrap();
    let initial = account.packet_debug().status()["packets"].as_u64().unwrap();
    assert!(initial > 0, "login must already be captured");
    manager.set_packet_debug(id, false).await.unwrap();
    let stopped = account.packet_debug().status()["packets"].as_u64().unwrap();
    account
        .request("Debug.Fixture".into(), vec![1, 2, 3])
        .await
        .unwrap();
    assert_eq!(account.packet_debug().status()["packets"], stopped);
    manager.set_packet_debug(id, true).await.unwrap();
    account
        .request("Debug.Fixture".into(), vec![4, 5, 6])
        .await
        .unwrap();
    account.packet_debug().flush().unwrap();
    assert!(account.packet_debug().status()["packets"].as_u64().unwrap() > stopped);
    assert_eq!(account.status().await.generation, generation);
    assert!(account.status().await.online);
    assert!(!root.join(normal.to_string()).join("packet-debug").exists());
    assert!(!manager.record_by_id(normal).await.unwrap().packet_debug);

    // A registry write failure must roll the live switch back too.
    let registry = std::fs::read(root.join("accounts.json")).unwrap();
    std::fs::remove_file(root.join("accounts.json")).unwrap();
    std::fs::create_dir(root.join("accounts.json")).unwrap();
    assert_eq!(
        manager.set_packet_debug(id, false).await.unwrap_err().code,
        "STATE_SYMLINK"
    );
    assert!(manager.record_by_id(id).await.unwrap().packet_debug);
    assert_eq!(account.packet_debug().status()["enabled"], true);
    assert!(account.status().await.online);
    std::fs::remove_dir(root.join("accounts.json")).unwrap();
    manager.store.write("accounts.json", &registry).unwrap();
    manager.stop(Some(id)).await.unwrap();
    assert_eq!(account.packet_debug().status()["recording"], false);
    // Restart reopens the same account recorder without changing the persisted setting.
    manager.start(Some(id), false).await.unwrap();
    wait_status(&account, |s| s.online).await;
    assert_eq!(account.packet_debug().status()["recording"], true);
    manager.close().await.unwrap();
    drop(account);
    drop(manager);
    let reopened = Manager::open(&root, Events::new(), false).unwrap();
    assert!(reopened.record_by_id(id).await.unwrap().packet_debug);
    assert!(!reopened.record_by_id(normal).await.unwrap().packet_debug);
    reopened.close().await.unwrap();
}

#[tokio::test]
async fn packet_debug_defaults_off_and_failed_enable_preserves_config() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/accounts");
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    let id = seed(&manager, "12345678", false).await;
    let record = manager.record_by_id(id).await.unwrap();
    let mut legacy = serde_json::to_value(&record).unwrap();
    legacy.as_object_mut().unwrap().remove("packetDebug");
    assert!(
        !serde_json::from_value::<Record>(legacy)
            .unwrap()
            .packet_debug
    );
    manager
        .set_endpoint(Endpoint::new_tong("http://127.0.0.1:9", "fixture").unwrap())
        .await
        .unwrap();
    let account = manager.account(Some(id)).await.unwrap();
    std::fs::write(
        root.join(id.to_string()).join("packet-debug"),
        b"not a directory",
    )
    .unwrap();
    assert!(manager.set_packet_debug(id, true).await.is_err());
    assert!(!manager.record_by_id(id).await.unwrap().packet_debug);
    assert_eq!(account.packet_debug().status()["enabled"], false);
    manager.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn packet_debug_change_finishes_when_its_caller_is_cancelled() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/accounts");
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    let id = seed(&manager, "12345678", false).await;
    let operation = manager.operation.lock().await;
    let caller_manager = manager.clone();
    let caller = tokio::spawn(async move { caller_manager.set_packet_debug(id, true).await });
    tokio::time::timeout(Duration::from_secs(2), async {
        while Arc::strong_count(&manager) < 3 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    caller.abort();
    let _ = caller.await;
    drop(operation);
    tokio::time::timeout(Duration::from_secs(2), async {
        while !manager.record_by_id(id).await.unwrap().packet_debug {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let saved: Value =
        serde_json::from_slice(&std::fs::read(root.join("accounts.json")).unwrap()).unwrap();
    assert_eq!(saved["accounts"][0]["packetDebug"], true);
    manager.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn qq_online_blocks_a_new_instance_but_offline_history_does_not() {
    let signer = fixture::fixture().await;
    let endpoint = Endpoint::new_tong(&signer.url, "fixture").unwrap();
    let peer = Peer::new().await;
    let temp = tempfile::tempdir().unwrap();
    let manager = Manager::open(&temp.path().join(".private"), Events::new(), false).unwrap();
    manager.set_endpoint(endpoint.clone()).await.unwrap();
    let first = seed(&manager, "12345678", true).await;
    let second =
        super::login_tests::pending(&manager, "12345678", crate::core::profile::Profile::Linux)
            .await;
    super::login_tests::verify(&manager, second);
    manager.snapshot().await;
    let account = attach(&manager, first, &endpoint, &peer).await;
    manager.start(Some(first), false).await.unwrap();
    wait_status(&account, |s| s.online).await;
    assert_eq!(
        manager
            .claim_login(second, "12345678")
            .await
            .err()
            .unwrap()
            .code,
        "ACCOUNT_ALREADY_ONLINE"
    );
    assert_eq!(manager.record("12345678").await.unwrap().id, first);
    manager.stop(Some(first)).await.unwrap();
    drop(manager.claim_login(second, "12345678").await.unwrap());
    assert_eq!(manager.records().await.len(), 2);
    assert!(!manager.record_by_id(first).await.unwrap().pending_login);
    manager.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_restart_replaces_a_retry_but_invalid_requests_leave_it_running() {
    let signer = fixture::fixture().await;
    signer.state.lock().unwrap().unavailable = true;
    let endpoint = Endpoint::new_tong(&signer.url, "fixture").unwrap();
    let peer = Peer::new().await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/accounts");
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    manager.set_endpoint(endpoint.clone()).await.unwrap();
    let id = seed(&manager, "12345678", true).await;
    let account = attach(&manager, id, &endpoint, &peer).await;
    manager.start(Some(id), false).await.unwrap();
    wait_status(&account, |s| {
        s.running && s.code == "SIGNING_SERVER_DISCONNECTED"
    })
    .await;
    let first = manager.login_claims.lock().unwrap().active["12345678"];
    let previous = account.status().await.login_attempt_id.unwrap();
    let error = manager
        .login_password(id, "87654321", Zeroizing::new("test-only".into()))
        .await
        .unwrap_err();
    assert_eq!(error.code, "LOGIN_ACCOUNT_MISMATCH");
    assert_eq!(
        manager.login_claims.lock().unwrap().active["12345678"],
        first
    );
    assert!(account.status().await.running);

    signer.state.lock().unwrap().unavailable = false;
    manager.start(Some(id), false).await.unwrap();
    wait_status(&account, |s| s.online).await;
    assert!(manager.login_claims.lock().unwrap().active["12345678"].0 > first.0);
    let current = account.status().await.login_attempt_id.unwrap();
    assert_ne!(previous, current);
    assert_eq!(
        manager.cancel_attempt(id, previous).await.unwrap_err().code,
        "LOGIN_ATTEMPT_CHANGED"
    );
    assert_eq!(
        manager.cancel_attempt(id, current).await.unwrap_err().code,
        "ACCOUNT_ALREADY_ONLINE"
    );
    assert!(
        manager.snapshot().await["accounts"][0]["lastLoginAt"]
            .as_u64()
            .is_some()
    );
    assert_eq!(running(&root), vec![id]);
    assert_eq!(
        manager.start(Some(id), false).await.unwrap_err().code,
        "ACCOUNT_ALREADY_ONLINE"
    );
    assert!(account.status().await.online);
    manager.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_linux_login_stops_mac_restore_without_inheriting_its_device_or_tickets() {
    use crate::core::profile::Profile;
    // 本地签名端只接收连接，不返回结果，使恢复任务一直处于未上线状态。
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = Endpoint::new_tong(
        &format!("http://{}", listener.local_addr().unwrap()),
        "fixture",
    )
    .unwrap();
    let peer = Peer::new().await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/accounts");
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    manager.set_endpoint(endpoint.clone()).await.unwrap();
    let mac = super::login_tests::pending(&manager, "12345678", Profile::Mac).await;
    super::login_tests::verify(&manager, mac);
    manager.snapshot().await;
    let old = attach(&manager, mac, &endpoint, &peer).await;
    let mac_root = root.join(mac.to_string());
    let saved = std::fs::read(mac_root.join("session-state.json")).unwrap();
    manager.remember_running(mac, true).await.unwrap();
    manager.restore_running().await;
    let _held = tokio::time::timeout(Duration::from_secs(3), listener.accept())
        .await
        .unwrap()
        .unwrap();
    assert!(old.status().await.running && !old.status().await.online);

    let linux = manager
        .add_pending("Linux".into(), "fixture", None)
        .await
        .unwrap();
    let new = attach(&manager, linux, &endpoint, &peer).await;
    let linux_root = root.join(linux.to_string());
    let device = std::fs::read(linux_root.join("device.json")).unwrap();
    manager
        .login_password(linux, "12345678", Zeroizing::new("test-only".into()))
        .await
        .unwrap();
    wait_startup_scheduler(&manager).await;
    assert!(!old.status().await.running);
    assert_eq!(running(&root), vec![linux]);
    assert_eq!(
        std::fs::read(mac_root.join("session-state.json")).unwrap(),
        saved
    );
    assert_eq!(
        std::fs::read(linux_root.join("device.json")).unwrap(),
        device
    );
    assert!(!linux_root.join("session-state.json").exists());
    assert_eq!(
        manager.record_by_id(linux).await.unwrap().profile,
        Profile::Linux
    );
    assert_eq!(
        manager.record_by_id(mac).await.unwrap().profile,
        Profile::Mac
    );
    if cfg!(feature = "synthetic-peer") {
        wait_status(&new, |s| !s.running).await;
        assert_eq!(new.status().await.code, "SYNTHETIC_LOGIN_DISABLED");
    } else {
        assert!(new.status().await.running);
        assert_eq!(
            manager.login_claims.lock().unwrap().active["12345678"].1,
            linux
        );
    }
    manager.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn online_before_registry_refresh_also_protects_against_new_password_and_qr() {
    let signer = fixture::fixture().await;
    let endpoint = Endpoint::new_tong(&signer.url, "fixture").unwrap();
    let peer = Peer::new().await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/accounts");
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    manager.set_endpoint(endpoint.clone()).await.unwrap();
    let id = seed(&manager, "12345678", true).await;
    manager.registry.lock().await.accounts[0].pending_login = true;
    let account = attach(&manager, id, &endpoint, &peer).await;
    manager.start(Some(id), false).await.unwrap();
    wait_status(&account, |s| s.online).await;
    assert!(manager.record_by_id(id).await.unwrap().pending_login);
    let other = manager
        .add_pending("new".into(), "fixture", None)
        .await
        .unwrap();
    let error = manager
        .login_password(other, "12345678", Zeroizing::new("test-only".into()))
        .await
        .unwrap_err();
    assert_eq!(error.code, "ACCOUNT_ALREADY_ONLINE");
    let mut qr = manager
        .begin_login_locked(other, None, false)
        .await
        .unwrap();
    assert_eq!(
        qr.confirm("12345678").await.unwrap_err().code,
        "ACCOUNT_ALREADY_ONLINE"
    );
    assert!(account.status().await.online);
    assert_eq!(running(&root), vec![id]);
    manager.close().await.unwrap();
}
