use super::*;
use std::{collections::HashMap, path::PathBuf, sync::Mutex as SyncMutex, time::SystemTime};

#[derive(Clone)]
pub(super) struct View {
    pub device: Value,
    pub session_uin: Option<String>,
    pub session_verified: bool,
    pub last_login_at: Option<u64>,
    pub code: Option<&'static str>,
}
#[derive(Clone, PartialEq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
}
#[derive(PartialEq)]
struct Key {
    device: Option<Stamp>,
    session: Option<Stamp>,
    success: Option<Stamp>,
    profile: crate::core::profile::Profile,
    uin: String,
    pending: bool,
}
#[derive(Default)]
pub(super) struct Cache(SyncMutex<HashMap<uuid::Uuid, (Key, View)>>);
fn stamp(root: &Path, name: &str) -> Result<Option<Stamp>> {
    let path = crate::store::target(root, name)?;
    match std::fs::metadata(path) {
        Ok(m) => Ok(Some(Stamp {
            len: m.len(),
            modified: m.modified().ok(),
            created: m.created().ok(),
        })),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(Error { code: "STATE_IO" }),
    }
}
fn read(root: &Path, record: &Record) -> Result<View> {
    use sha2::{Digest, Sha256};
    let bytes = crate::store::read_private(root, "device.json")?.ok_or(Error {
        code: "ACCOUNT_DEVICE_MISSING",
    })?;
    let device: Device = serde_json::from_slice(&bytes).map_err(|_| Error {
        code: "DEVICE_STATE_INVALID",
    })?;
    device.validate()?;
    check(
        device.profile == record.profile.id(),
        "DEVICE_PROFILE_MISMATCH",
    )?;
    let mut session_uin = None;
    let mut session_verified = false;
    if let Some(bytes) = crate::store::read_private(root, "session-state.json")? {
        let session = crate::account::Session::parse(&bytes)?;
        check(
            session.profile == device.profile
                && (record.pending_login || session.uin == record.uin)
                && session.device_id == device.device_id
                && session.device_name == device.device_name,
            "SESSION_BINDING_MISMATCH",
        )?;
        check(session.signing_mode.is_some(), "SIGNING_POLICY_MISSING")?;
        session_verified = crate::account::login_success::verified(root, &session)?;
        session_uin = Some(session.uin);
    }
    let fingerprint = hex::encode(Sha256::digest(device.device_id.as_bytes()));
    Ok(View {
        device: json!({"name":device.device_name,"guidHex":device.device_id,"fingerprint":&fingerprint[..12],"protocolOs":device.protocol_os,"osVersion":device.os_version}),
        session_uin,
        session_verified,
        last_login_at: None,
        code: None,
    })
}
impl Cache {
    pub fn load(&self, root: PathBuf, records: &[Record]) -> HashMap<uuid::Uuid, View> {
        let mut cache = self.0.lock().unwrap();
        cache.retain(|id, _| records.iter().any(|r| r.id == *id));
        records
            .iter()
            .map(|record| {
                let root = root.join(record.id.to_string());
                let key = (|| {
                    Ok(Key {
                        device: stamp(&root, "device.json")?,
                        session: stamp(&root, "session-state.json")?,
                        success: stamp(&root, "login-success.json")?,
                        profile: record.profile,
                        uin: record.uin.clone(),
                        pending: record.pending_login,
                    })
                })();
                let value = match key {
                    Ok(key) => {
                        if let Some((old, view)) = cache.get(&record.id)
                            && old == &key
                        {
                            return (record.id, view.clone());
                        }
                        match read(&root, record) {
                            Ok(mut view) => {
                                if view.session_verified {
                                    view.last_login_at = key
                                        .success
                                        .as_ref()
                                        .and_then(|s| s.modified)
                                        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                                        .map(|d| d.as_millis() as u64);
                                }
                                cache.insert(record.id, (key, view.clone()));
                                Ok(view)
                            }
                            Err(error) => Err(error),
                        }
                    }
                    Err(error) => Err(error),
                }
                .unwrap_or_else(|e: Error| {
                    cache.remove(&record.id);
                    View {
                        device: Value::Null,
                        session_uin: None,
                        session_verified: false,
                        last_login_at: None,
                        code: Some(e.code),
                    }
                });
                (record.id, value)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn snapshot_cache_observes_replacement_removal_and_corruption() {
        let temp = tempfile::tempdir().unwrap();
        let manager = Manager::open(&temp.path().join(".private"), Events::new(), false).unwrap();
        let id = manager
            .add("12345678".into(), "fixture".into(), "6.1.0")
            .await
            .unwrap();
        let before = manager.snapshot().await;
        assert_eq!(manager.snapshot().await, before);
        let root = manager.store.root.join(id.to_string());
        let mut device: Device = serde_json::from_slice(
            &crate::store::read_private(&root, "device.json")
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        device.device_name = "new-name".into();
        crate::store::write_private(&root, "device.json", &serde_json::to_vec(&device).unwrap())
            .unwrap();
        assert_eq!(
            manager.snapshot().await["accounts"][0]["device"]["name"],
            "new-name"
        );
        crate::store::write_private(&root, "session-state.json", b"invalid").unwrap();
        assert_eq!(
            manager.snapshot().await["accounts"][0]["storageCode"],
            "SESSION_STATE_FORMAT"
        );
        crate::store::remove_private(&root, "session-state.json").unwrap();
        assert!(manager.snapshot().await["accounts"][0]["storageCode"].is_null());
        crate::store::remove_private(&root, "device.json").unwrap();
        assert_eq!(
            manager.snapshot().await["accounts"][0]["storageCode"],
            "ACCOUNT_DEVICE_MISSING"
        );
    }
    #[tokio::test]
    async fn delete_closes_pooled_database_handles() {
        let temp = tempfile::tempdir().unwrap();
        let manager = Manager::open(&temp.path().join(".private"), Events::new(), false).unwrap();
        let id = manager
            .add("12345678".into(), "fixture".into(), "6.1.0")
            .await
            .unwrap();
        let record = manager.record_by_id(id).await.unwrap();
        let root = manager.root_for(&record);
        crate::messages::recent_local(&root, 10).unwrap();
        manager.delete(id).await.unwrap();
        assert!(!root.exists());
    }
}
