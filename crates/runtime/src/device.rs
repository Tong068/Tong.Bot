//! Persistent, account-local protocol identity. No host/client detection.
use crate::{
    core::{self, Result, check},
    store::Store,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Device {
    pub format: String,
    pub profile: String,
    pub wrapper_sha256: String,
    pub device_id: String,
    pub device_name: String,
    pub mac: String,
    /// Persisted account source. Empty preserves a known absent/empty machine-id
    /// when importing our own legacy device; it must not rotate its saved GUID.
    pub machine_id: String,
    pub protocol_os: String,
    pub os_version: String,
}
impl Device {
    pub fn generate(os_version: &str) -> Result<Self> {
        let mut mac = core::random::<6>()?;
        mac[0] = (mac[0] | 2) & 0xfe;
        let device_id = hex::encode(core::random::<16>()?);
        let d = Self {
            format: "Tong/account-device/v2".into(),
            profile: core::PROFILE.into(),
            wrapper_sha256: core::WRAPPER_SHA256.into(),
            device_name: format!("Tong-{}", &device_id[..12]),
            device_id,
            mac: mac
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<Vec<_>>()
                .join("-"),
            machine_id: hex::encode(core::random::<16>()?),
            protocol_os: "Linux".into(),
            os_version: os_version.into(),
        };
        d.validate()?;
        Ok(d)
    }
    pub fn validate(&self) -> Result<()> {
        check(
            self.format == "Tong/account-device/v2"
                && self.profile == core::PROFILE
                && self.wrapper_sha256 == core::WRAPPER_SHA256
                && core::signing::valid_device(&self.device_id)
                && (self.machine_id.is_empty() || core::signing::valid_device(&self.machine_id))
                && self.protocol_os == "Linux"
                && !self.os_version.is_empty()
                && self.os_version.len() <= 128
                && self
                    .os_version
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
                && !self.device_name.is_empty()
                && self.device_name.len() <= 64
                && self
                    .device_name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
                && self.mac.len() == 17
                && self.mac.split('-').count() == 6
                && self
                    .mac
                    .split('-')
                    .all(|s| s.len() == 2 && s.bytes().all(|b| b.is_ascii_hexdigit())),
            "DEVICE_STATE_INVALID",
        )
    }
    pub fn load(store: &Store) -> Result<Self> {
        let b = store.read("device.json")?.ok_or(core::Error {
            code: "ACCOUNT_DEVICE_MISSING",
        })?;
        let d: Self = serde_json::from_slice(&b).map_err(|_| core::Error {
            code: "DEVICE_STATE_INVALID",
        })?;
        d.validate()?;
        Ok(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_missing_machine_id_preserves_device_binding() {
        let mut device = Device::generate("synthetic-kernel").unwrap();
        let guid = device.device_id.clone();
        let mac = device.mac.clone();
        device.machine_id.clear();
        device.device_name = "Tong68".into();
        device.validate().unwrap();
        let restored: Device =
            serde_json::from_slice(&serde_json::to_vec(&device).unwrap()).unwrap();
        restored.validate().unwrap();
        assert_eq!(restored.device_id, guid);
        assert_eq!(restored.mac, mac);
        assert!(restored.machine_id.is_empty());
        for invalid in ["-1", "unknown", " ", "0011"] {
            device.machine_id = invalid.into();
            assert!(device.validate().is_err());
        }
    }
    #[test]
    fn account_identity_is_independent_and_survives_restart() {
        let t = tempfile::tempdir().unwrap();
        let a = Store::acquire(&t.path().join(".private/a")).unwrap();
        let b = Store::acquire(&t.path().join(".private/b")).unwrap();
        let da = Device::generate("synthetic-test-kernel").unwrap();
        let db = Device::generate("synthetic-test-kernel").unwrap();
        assert_ne!(da.device_id, db.device_id);
        assert_ne!(da.machine_id, db.machine_id);
        assert_ne!(da.mac, db.mac);
        a.write("device.json", &serde_json::to_vec(&da).unwrap())
            .unwrap();
        b.write("device.json", &serde_json::to_vec(&db).unwrap())
            .unwrap();
        let root = a.root.clone();
        drop(a);
        assert_eq!(
            Device::load(&Store::acquire(&root).unwrap())
                .unwrap()
                .device_id,
            da.device_id
        );
        assert_eq!(Device::load(&b).unwrap().device_id, db.device_id);
    }
}
