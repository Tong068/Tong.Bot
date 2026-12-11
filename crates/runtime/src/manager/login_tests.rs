use super::*;
use crate::account::{Session, login_success};

pub(super) async fn pending(
    manager: &Manager,
    uin: &str,
    profile: crate::core::profile::Profile,
) -> uuid::Uuid {
    let id = manager
        .add_pending_profile("QR fixture".into(), "fixture", None, profile)
        .await
        .unwrap();
    let store = Store::acquire(&manager.store.root.join(id.to_string())).unwrap();
    let mut device = Device::load(&store).unwrap();
    if profile == crate::core::profile::Profile::Mac {
        device
            .bind_sdk_guid(&store, "1234567890abcdef1234567890abcdef")
            .unwrap();
    }
    let mut session: Value = serde_json::from_str(&transfer::fixture().session_json).unwrap();
    session["uin"] = json!(uin);
    session["profile"] = json!(profile.id());
    session["ssoAppId"] = json!(profile.sub_app_id());
    session["deviceId"] = json!(device.device_id);
    session["deviceName"] = json!(device.device_name);
    let bytes = serde_json::to_vec(&session).unwrap();
    Session::parse(&bytes).unwrap();
    store.write("session-state.json", &bytes).unwrap();
    id
}
pub(super) fn verify(manager: &Manager, id: uuid::Uuid) {
    let store = Store::acquire(&manager.store.root.join(id.to_string())).unwrap();
    let session = Session::parse(&store.read("session-state.json").unwrap().unwrap()).unwrap();
    login_success::record(&store, &session).unwrap();
}
fn row(snapshot: &Value, id: uuid::Uuid) -> &Value {
    snapshot["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == id.to_string())
        .unwrap()
}

#[tokio::test]
async fn failed_tickets_do_not_bind_or_block_a_new_login_even_after_restart() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/accounts");
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    let first = pending(&manager, "12345678", crate::core::profile::Profile::Linux).await;
    let second = pending(&manager, "12345678", crate::core::profile::Profile::Linux).await;
    let snapshot = manager.snapshot().await;
    for id in [first, second] {
        assert_eq!(row(&snapshot, id)["pendingLogin"], true);
        assert!(row(&snapshot, id)["uin"].is_null());
        assert!(row(&snapshot, id)["storageCode"].is_null());
        assert_eq!(row(&snapshot, id)["hasSession"], true);
    }
    drop(manager.claim_login(first, "12345678").await.unwrap());
    let login = manager.claim_login(second, "12345678").await.unwrap();
    verify(&manager, second);
    let snapshot = manager.snapshot().await;
    assert_eq!(row(&snapshot, second)["uin"], "12345678");
    assert_eq!(row(&snapshot, second)["pendingLogin"], false);
    assert_eq!(row(&snapshot, first)["pendingLogin"], true);
    assert!(row(&snapshot, first)["storageCode"].is_null());
    drop(login);
    manager.close().await.unwrap();
    let reopened = Manager::open(&root, Events::new(), false).unwrap();
    assert!(reopened.record_by_id(first).await.unwrap().pending_login);
    assert!(!reopened.record_by_id(second).await.unwrap().pending_login);
    drop(reopened.claim_login(first, "12345678").await.unwrap());
    reopened.close().await.unwrap();
}

#[tokio::test]
async fn concurrent_login_claims_release_on_failure_and_task_cancellation() {
    let temp = tempfile::tempdir().unwrap();
    let manager = Manager::open(&temp.path().join(".private"), Events::new(), false).unwrap();
    let first = pending(&manager, "12345678", crate::core::profile::Profile::Linux).await;
    let second = pending(&manager, "12345678", crate::core::profile::Profile::Linux).await;
    let login = manager.claim_login(first, "12345678").await.unwrap();
    assert_eq!(
        manager
            .claim_login(second, "12345678")
            .await
            .err()
            .unwrap()
            .code,
        "ACCOUNT_LOGIN_IN_PROGRESS"
    );
    drop(login);
    let owner = manager.clone();
    let (ready, waiting) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let _login = owner.claim_login(second, "12345678").await.unwrap();
        ready.send(()).unwrap();
        std::future::pending::<()>().await;
    });
    waiting.await.unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    drop(manager.claim_login(first, "12345678").await.unwrap());
    assert!(manager.login_claims.lock().unwrap().is_empty());
    manager.close().await.unwrap();
}

#[tokio::test]
async fn offline_history_never_blocks_new_login_or_gets_deleted_or_rebound() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private");
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    let first = pending(&manager, "12345678", crate::core::profile::Profile::Linux).await;
    verify(&manager, first);
    manager.snapshot().await;
    let old_record = serde_json::to_value(manager.record_by_id(first).await.unwrap()).unwrap();
    let path = root.join(first.to_string());
    let before = std::fs::read(path.join("session-state.json")).unwrap();
    let device = std::fs::read(path.join("device.json")).unwrap();
    crate::store::write_private(&path, "onebot.json", b"{\"connections\":[]}").unwrap();
    let second = pending(&manager, "12345678", crate::core::profile::Profile::Linux).await;
    let login = manager.claim_login(second, "12345678").await.unwrap();
    verify(&manager, second);
    let snapshot = manager.snapshot().await;
    for id in [first, second] {
        assert_eq!(row(&snapshot, id)["uin"], "12345678");
        assert_eq!(row(&snapshot, id)["pendingLogin"], false);
        assert!(row(&snapshot, id)["storageCode"].is_null());
    }
    assert_eq!(
        serde_json::to_value(manager.record_by_id(first).await.unwrap()).unwrap(),
        old_record
    );
    assert_eq!(
        std::fs::read(path.join("session-state.json")).unwrap(),
        before
    );
    assert_eq!(std::fs::read(path.join("device.json")).unwrap(), device);
    assert!(path.join("onebot.json").is_file());
    drop(login);
    manager.close().await.unwrap();
    let reopened = Manager::open(&root, Events::new(), false).unwrap();
    assert_eq!(reopened.records().await.len(), 2);
    assert_eq!(
        reopened.record("12345678").await.err().unwrap().code,
        "ACCOUNT_SELECTION_REQUIRED"
    );
    drop(reopened.claim_login(second, "12345678").await.unwrap());
    reopened.close().await.unwrap();
}

#[tokio::test]
async fn explicit_offline_owner_does_not_block_scanning() {
    let temp = tempfile::tempdir().unwrap();
    let manager = Manager::open(&temp.path().join(".private"), Events::new(), false).unwrap();
    let old = manager
        .add("12345678".into(), "explicit".into(), "fixture")
        .await
        .unwrap();
    let new = pending(&manager, "12345678", crate::core::profile::Profile::Linux).await;
    drop(manager.claim_login(new, "12345678").await.unwrap());
    assert!(!manager.record_by_id(old).await.unwrap().pending_login);
    manager.close().await.unwrap();
}

#[tokio::test]
async fn the_live_login_slot_is_qq_scoped_not_instance_or_profile_scoped() {
    let temp = tempfile::tempdir().unwrap();
    let manager = Manager::open(&temp.path().join(".private"), Events::new(), false).unwrap();
    let linux = pending(&manager, "12345678", crate::core::profile::Profile::Linux).await;
    let mac = pending(&manager, "12345678", crate::core::profile::Profile::Mac).await;
    let first = manager.claim_login(linux, "12345678").await.unwrap();
    assert_eq!(
        manager
            .claim_login(mac, "12345678")
            .await
            .err()
            .unwrap()
            .code,
        "ACCOUNT_LOGIN_IN_PROGRESS"
    );
    drop(first);
    drop(manager.claim_login(mac, "12345678").await.unwrap());
    manager.close().await.unwrap();
}

#[cfg(feature = "synthetic-peer")]
#[tokio::test]
async fn failed_qr_retry_clears_the_image_and_keeps_the_instance_reusable() {
    let temp = tempfile::tempdir().unwrap();
    let manager = Manager::open(&temp.path().join(".private"), Events::new(), false).unwrap();
    manager
        .set_endpoint(Endpoint::new_tong("http://127.0.0.1:9", "fixture").unwrap())
        .await
        .unwrap();
    let first = pending(&manager, "12345678", crate::core::profile::Profile::Linux).await;
    let root = manager.store.root.join(first.to_string());
    crate::store::write_private(&root, "qrcode.png", b"stale QR").unwrap();
    for _ in 0..2 {
        manager.start(Some(first), true).await.unwrap();
        let account = manager.account(Some(first)).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while account.status().await.running {
                tokio::task::yield_now().await;
            }
            account.stop().await.unwrap();
        })
        .await
        .unwrap();
        assert_eq!(account.status().await.code, "SYNTHETIC_LOGIN_DISABLED");
        assert_eq!(account.qr().await.err().unwrap().code, "QR_UNAVAILABLE");
        assert!(!root.join("qrcode.png").exists());
        assert!(!root.join("login-success.json").exists());
        assert_eq!(row(&manager.snapshot().await, first)["pendingLogin"], true);
    }
    let second = pending(&manager, "12345678", crate::core::profile::Profile::Linux).await;
    drop(manager.claim_login(second, "12345678").await.unwrap());
    assert_eq!(manager.records().await.len(), 2);
    manager.close().await.unwrap();
}
