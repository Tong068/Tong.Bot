use serde_json::json;
use tong_runtime::{
    Events,
    account::Session,
    core::{self, profile::Profile},
    device::Device,
    manager::Manager,
    store::Store,
    transfer,
};
use zeroize::Zeroizing;
fn session(d: &Device) -> serde_json::Value {
    let p = Profile::parse(&d.profile).unwrap();
    let key = hex::encode([9; 16]);
    let uid = hex::encode(core::codec::bytes(
        9,
        core::codec::bytes(11, core::codec::bytes(1, "u_synthetic")),
    ));
    json!({"schema":1,"format":"Tong/session/v1","profile":p,"phase":"tickets-issued","deviceId":d.device_id,"deviceName":d.device_name,"ssoAppId":p.sub_app_id(),"uin":"12345678","authenticated":false,"registered":false,"d2":"01","d2Key":key,"tgt":"02","ticketTlvs":{"262":"03","323":"01","773":key,"266":"02","1347":uid},"outerTlvs":{},"signingMode":2})
}
fn verified_session(store: &Store, device: &Device) {
    // Model a completed historical login, not merely issued/restorable tickets.
    store
        .write(
            "session-state.json",
            &serde_json::to_vec(&session(device)).unwrap(),
        )
        .unwrap();
    store
        .write(
            "login-success.json",
            &serde_json::to_vec(&json!({
                "version":1,"uin":"12345678","profile":device.profile,
                "deviceId":device.device_id,"deviceName":device.device_name
            }))
            .unwrap(),
        )
        .unwrap();
}

#[tokio::test]
async fn profiles_persist_restart_and_mac_transfer_preserves_owned_device_without_starting() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/source");
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    let linux = manager
        .add_pending("Linux synthetic".into(), "test-kernel", None)
        .await
        .unwrap();
    let mac = manager
        .add_pending_profile("Mac synthetic".into(), "22.6.0", None, Profile::Mac)
        .await
        .unwrap();
    let record = manager.record_by_id(mac).await.unwrap();
    let device_root = manager.root_for(&record);
    let store = Store::acquire(&device_root).unwrap();
    let mut device = Device::load(&store).unwrap();
    assert!(device.device_id.is_empty());
    let label = device.sdk_device_label.clone();
    device
        .bind_sdk_guid(&store, "0123456789abcdef0123456789abcdef")
        .unwrap();
    verified_session(&store, &device);
    drop(store);
    let snapshot = manager.snapshot().await;
    assert_eq!(snapshot["accounts"][0]["profile"], Profile::Linux.id());
    assert_eq!(snapshot["accounts"][1]["profile"], Profile::Mac.id());
    assert_eq!(snapshot["accounts"][1]["status"]["online"], false);
    assert_eq!(snapshot["accounts"][1]["status"]["tokenReady"], false);
    assert_eq!(snapshot["accounts"][1]["hasSession"], true);
    drop(manager);
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    assert_eq!(
        manager.record_by_id(linux).await.unwrap().profile,
        Profile::Linux
    );
    assert_eq!(
        manager.record_by_id(mac).await.unwrap().profile,
        Profile::Mac
    );
    let encrypted = manager
        .export(mac, Zeroizing::new("synthetic password".into()), true)
        .await
        .unwrap();
    let payload = transfer::decrypt(&encrypted, "synthetic password").unwrap();
    assert_eq!(payload.validate().unwrap().sdk_device_label, label);
    assert_eq!(payload.validate().unwrap().profile, Profile::Mac.id());
    let target = Manager::open(&temp.path().join(".private/target"), Events::new(), false).unwrap();
    let id = target
        .import(encrypted, Zeroizing::new("synthetic password".into()), true)
        .await
        .unwrap();
    let record = target.record_by_id(id).await.unwrap();
    assert_eq!(record.profile, Profile::Mac);
    let snapshot = target.snapshot().await;
    assert_eq!(snapshot["accounts"][0]["profile"], Profile::Mac.id());
    assert_eq!(snapshot["accounts"][0]["status"]["running"], false);
    assert_eq!(snapshot["accounts"][0]["hasSession"], true);
}
#[test]
fn cross_profile_devices_sessions_and_tickets_are_rejected_without_rewriting_data() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::acquire(&temp.path().join(".private/device")).unwrap();
    let linux = Device::generate("synthetic-kernel").unwrap();
    let mut mac = Device::generate_profile(Profile::Mac, "22.6.0").unwrap();
    store
        .write("device.json", &serde_json::to_vec(&mac).unwrap())
        .unwrap();
    mac.bind_sdk_guid(&store, "0123456789abcdef0123456789abcdef")
        .unwrap();
    let before = store.read("device.json").unwrap().unwrap();
    assert!(
        mac.bind_sdk_guid(&store, "ffffffffffffffffffffffffffffffff")
            .is_err()
    );
    assert_eq!(before, store.read("device.json").unwrap().unwrap());
    let mut value = session(&mac);
    value["ssoAppId"] = json!(537403759);
    assert!(Session::parse(&serde_json::to_vec(&value).unwrap()).is_err());
    let mut fake = linux.clone();
    fake.profile = Profile::Mac.id().into();
    assert!(fake.validate().is_err());
    let mut fake = mac.clone();
    fake.profile = Profile::Linux.id().into();
    assert!(fake.validate().is_err());
    let data = transfer::AccountData {
        format: transfer::FORMAT.into(),
        transfer_id: uuid::Uuid::new_v4().to_string(),
        exported_at: 1,
        source_stopped: true,
        uin: "12345678".into(),
        label: "synthetic".into(),
        device_json: serde_json::to_string(&mac).unwrap(),
        session_json: session(&linux).to_string(),
    };
    assert_eq!(
        data.validate().err().unwrap().code,
        "SESSION_PROFILE_MISMATCH"
    );
}

#[tokio::test]
async fn same_uin_across_profiles_binds_preserves_tickets_and_reopens() {
    let temp = tempfile::tempdir().unwrap();
    let manager =
        Manager::open(&temp.path().join(".private/accounts"), Events::new(), false).unwrap();
    let linux = manager
        .add("12345678".into(), "existing Linux".into(), "fixture")
        .await
        .unwrap();
    let mac = manager
        .add_pending_profile("pending Mac".into(), "22.6.0", None, Profile::Mac)
        .await
        .unwrap();
    let before = manager.record_by_id(mac).await.unwrap();
    let store = Store::acquire(&manager.root_for(&before)).unwrap();
    let mut device = Device::load(&store).unwrap();
    device
        .bind_sdk_guid(&store, "0123456789abcdef0123456789abcdef")
        .unwrap();
    let tickets = serde_json::to_vec(&session(&device)).unwrap();
    verified_session(&store, &device);
    drop(store);
    let snapshot = manager.snapshot().await;
    let row = snapshot["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == mac.to_string())
        .unwrap();
    assert!(row["storageCode"].is_null());
    assert_eq!(row["hasSession"], true);
    assert_eq!(row["device"]["name"], device.device_name);
    assert!(!manager.record_by_id(mac).await.unwrap().pending_login);
    assert_eq!(manager.record_by_id(mac).await.unwrap().uin, "12345678");
    assert_eq!(manager.record_by_id(linux).await.unwrap().uin, "12345678");
    assert_eq!(
        tong_runtime::store::read_private(&manager.root_for(&before), "session-state.json")
            .unwrap()
            .unwrap(),
        tickets
    );
    assert_eq!(
        manager.record("12345678").await.err().unwrap().code,
        "ACCOUNT_SELECTION_REQUIRED"
    );
    assert_eq!(
        manager
            .add("12345678".into(), "duplicate Linux".into(), "fixture")
            .await
            .err()
            .unwrap()
            .code,
        "ACCOUNT_ALREADY_EXISTS"
    );
    drop(manager);
    let manager =
        Manager::open(&temp.path().join(".private/accounts"), Events::new(), false).unwrap();
    assert_eq!(manager.record_by_id(mac).await.unwrap().uin, "12345678");
    assert_eq!(manager.record_by_id(linux).await.unwrap().uin, "12345678");
    assert!(manager.snapshot().await["accounts"][1]["storageCode"].is_null());
    let encrypted = manager
        .export(mac, Zeroizing::new("synthetic password".into()), true)
        .await
        .unwrap();
    let target = Manager::open(&temp.path().join(".private/target"), Events::new(), false).unwrap();
    target
        .add("12345678".into(), "existing Linux".into(), "fixture")
        .await
        .unwrap();
    let preview = target
        .preview_import(
            encrypted.clone(),
            Zeroizing::new("synthetic password".into()),
        )
        .await
        .unwrap();
    assert!(preview["existingAccountId"].is_null());
    let imported = target
        .import(
            encrypted.clone(),
            Zeroizing::new("synthetic password".into()),
            true,
        )
        .await
        .unwrap();
    assert_eq!(
        target
            .preview_import(
                encrypted.clone(),
                Zeroizing::new("synthetic password".into())
            )
            .await
            .unwrap()["existingAccountId"],
        imported.to_string()
    );
    assert_eq!(
        target
            .import(encrypted, Zeroizing::new("synthetic password".into()), true)
            .await
            .err()
            .unwrap()
            .code,
        "ACCOUNT_ALREADY_EXISTS"
    );
}

#[tokio::test]
async fn verified_offline_instances_of_same_profile_can_keep_the_same_uin() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/accounts");
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    for name in ["first", "second"] {
        let id = manager
            .add_pending(name.into(), "fixture", None)
            .await
            .unwrap();
        let store =
            Store::acquire(&manager.root_for(&manager.record_by_id(id).await.unwrap())).unwrap();
        let device = Device::load(&store).unwrap();
        verified_session(&store, &device);
    }
    let snapshot = manager.snapshot().await;
    assert_eq!(snapshot["accounts"][0]["pendingLogin"], false);
    assert_eq!(snapshot["accounts"][1]["pendingLogin"], false);
    for row in snapshot["accounts"].as_array().unwrap() {
        assert_eq!(row["uin"], "12345678");
        assert!(row["storageCode"].is_null());
        assert_eq!(row["hasSession"], true);
        assert_eq!(row["status"]["online"], false);
    }
    assert_eq!(
        manager.record("12345678").await.err().unwrap().code,
        "ACCOUNT_SELECTION_REQUIRED"
    );
    drop(manager);
    assert!(Manager::open(&root, Events::new(), false).is_ok());
}

#[test]
fn same_qq_onebot_and_activity_feeds_are_isolated_by_instance() {
    let events = Events::new();
    let linux = events.scoped("linux-instance");
    let mac = events.scoped("mac-instance");
    let mut linux_events = linux.onebot_events("12345678");
    let mut mac_events = mac.onebot_events("12345678");
    let mut legacy = events.onebot_events("12345678");
    let mut linux_activity = linux.activity("12345678").subscribe();
    let mut mac_activity = mac.activity("placeholder").subscribe();
    let mut console = events.subscribe_activity();
    mac.publish_onebot(
        "12345678",
        json!({"self_id":12345678,"post_type":"message"}),
    );
    assert_eq!(mac_events.try_recv().unwrap()["self_id"], 12345678);
    assert!(linux_events.try_recv().is_err());
    assert!(legacy.try_recv().is_err());
    assert!(linux_activity.try_recv().is_err());
    assert_eq!(
        mac_activity.try_recv().unwrap()["accountId"],
        "mac-instance"
    );
    assert_eq!(console.try_recv().unwrap()["accountId"], "mac-instance");
}
#[tokio::test]
async fn legacy_registry_only_defaults_to_linux_when_saved_device_agrees() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/registry");
    let m = Manager::open(&root, Events::new(), false).unwrap();
    let id = m
        .add_pending("legacy".into(), "legacy-kernel", None)
        .await
        .unwrap();
    drop(m);
    let store = Store::acquire(&root).unwrap();
    let mut registry: serde_json::Value =
        serde_json::from_slice(&store.read("accounts.json").unwrap().unwrap()).unwrap();
    registry["accounts"][0]
        .as_object_mut()
        .unwrap()
        .remove("profile");
    store
        .write("accounts.json", &serde_json::to_vec(&registry).unwrap())
        .unwrap();
    drop(store);
    let m = Manager::open(&root, Events::new(), false).unwrap();
    assert_eq!(m.record_by_id(id).await.unwrap().profile, Profile::Linux);
    assert!(m.snapshot().await["accounts"][0]["storageCode"].is_null());
    let root = m.root_for(&m.record_by_id(id).await.unwrap());
    drop(m);
    let store = Store::acquire(&root).unwrap();
    let mac = Device::generate_profile(Profile::Mac, "22.6.0").unwrap();
    store
        .write("device.json", &serde_json::to_vec(&mac).unwrap())
        .unwrap();
    drop(store);
    let m = Manager::open(
        temp.path().join(".private/registry").as_path(),
        Events::new(),
        false,
    )
    .unwrap();
    assert_eq!(
        m.snapshot().await["accounts"][0]["storageCode"],
        "DEVICE_PROFILE_MISMATCH"
    );
}

#[tokio::test]
async fn issued_tickets_do_not_prove_first_login_or_bind_pending_identity() {
    let temp = tempfile::tempdir().unwrap();
    let manager =
        Manager::open(&temp.path().join(".private/accounts"), Events::new(), false).unwrap();
    let id = manager
        .add_pending("tickets only".into(), "fixture", None)
        .await
        .unwrap();
    let record = manager.record_by_id(id).await.unwrap();
    let store = Store::acquire(&manager.root_for(&record)).unwrap();
    let device = Device::load(&store).unwrap();
    store
        .write(
            "session-state.json",
            &serde_json::to_vec(&session(&device)).unwrap(),
        )
        .unwrap();
    drop(store);
    let snapshot = manager.snapshot().await;
    assert_eq!(snapshot["accounts"][0]["pendingLogin"], true);
    assert_eq!(snapshot["accounts"][0]["hasSession"], true);
    assert!(snapshot["accounts"][0]["uin"].is_null());
    assert_eq!(manager.record_by_id(id).await.unwrap().uin, record.uin);
}
