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
    let account = Account::with_test_peer(account, peer.address);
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
