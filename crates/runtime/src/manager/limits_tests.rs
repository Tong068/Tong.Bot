use super::*;
use crate::core::profile::Profile;

fn seed_registry(root: &Path, count: usize, devices: bool) {
    let store = Store::acquire(root).unwrap();
    let accounts: Vec<_> = (0..count)
        .map(|index| Record {
            id: uuid::Uuid::from_u128(index as u128 + 1),
            uin: (u32::MAX - index as u32).to_string(),
            // Escaping doubles the longest permitted label in the JSON file.
            label: "\\".repeat(128),
            profile: Profile::Linux,
            pending_login: false,
            transfer_suspended: false,
            packet_debug: false,
            roster_cache: true,
        })
        .collect();
    if devices {
        for record in &accounts {
            let path = crate::store::private_directory(&root.join(record.id.to_string())).unwrap();
            let device = Device::generate("synthetic-kernel").unwrap();
            std::fs::write(
                path.join("device.json"),
                serde_json::to_vec(&device).unwrap(),
            )
            .unwrap();
        }
    }
    let registry = Registry {
        selected: accounts.last().map(|record| record.id),
        accounts,
    };
    let data = serde_json::to_vec(&registry).unwrap();
    assert!(data.len() > 1024 * 1024);
    store.write("accounts.json", &data).unwrap();
}

#[tokio::test]
async fn creation_accepts_3000_accounts_reopens_and_rejects_3001() {
    let temp = tempfile::tempdir().unwrap();
    for (index, profile) in [None, Some(Profile::Linux), Some(Profile::Mac)]
        .into_iter()
        .enumerate()
    {
        let root = temp.path().join(format!(".private/accounts-{index}"));
        seed_registry(&root, 2999, false);
        let manager = Manager::open(&root, Events::new(), false).unwrap();
        let create = || async {
            match profile {
                Some(profile) => {
                    manager
                        .add_pending_profile("last".into(), "synthetic-kernel", None, profile)
                        .await
                }
                None => {
                    manager
                        .add("12345678".into(), "last".into(), "synthetic-kernel")
                        .await
                }
            }
        };
        let id = create().await.unwrap();
        assert_eq!(manager.records().await.len(), 3000);
        let before = std::fs::read(root.join("accounts.json")).unwrap();
        assert_eq!(create().await.unwrap_err().code, "ACCOUNT_LIMIT");
        assert_eq!(std::fs::read(root.join("accounts.json")).unwrap(), before);
        drop(manager);

        let reopened = Manager::open(&root, Events::new(), false).unwrap();
        assert_eq!(reopened.records().await.len(), 3000);
        let last = reopened.record_by_id(id).await.unwrap();
        assert_eq!(last.profile, profile.unwrap_or(Profile::Linux));
        assert_eq!(last.pending_login, profile.is_some());
    }
}

#[tokio::test]
async fn import_accepts_3000_accounts_and_rejects_3001_without_changing_state() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/accounts");
    seed_registry(&root, 2999, true);
    let manager = Manager::open(&root, Events::new(), false).unwrap();
    let data = transfer::fixture();
    let key = "synthetic instance capacity key";
    let bundle = transfer::encrypt(&data, key).unwrap();
    let id = manager
        .import(bundle.clone(), Zeroizing::new(key.into()), true)
        .await
        .unwrap();
    assert_eq!(manager.records().await.len(), 3000);
    assert!(manager.accounts.lock().await.is_empty());
    let before = std::fs::read(root.join("accounts.json")).unwrap();
    assert_eq!(
        manager
            .import(bundle, Zeroizing::new(key.into()), true)
            .await
            .unwrap_err()
            .code,
        "ACCOUNT_LIMIT"
    );
    assert_eq!(std::fs::read(root.join("accounts.json")).unwrap(), before);
    drop(manager);

    let reopened = Manager::open(&root, Events::new(), false).unwrap();
    assert_eq!(reopened.records().await.len(), 3000);
    assert_eq!(reopened.record_by_id(id).await.unwrap().uin, data.uin);
}

#[test]
fn opening_registry_with_3001_accounts_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/accounts");
    seed_registry(&root, 3001, false);
    assert_eq!(
        Manager::open(&root, Events::new(), false)
            .err()
            .unwrap()
            .code,
        "ACCOUNT_LIMIT"
    );
}
