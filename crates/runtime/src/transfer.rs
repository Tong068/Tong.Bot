//! Portable, password-authenticated account migration. No signing-service secrets.
use crate::{
    account::Session,
    core::{self, Error, Result, check},
    device::Device,
};
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

pub const FORMAT: &str = "Tong/account-transfer/v1";
const KDF: &str = "argon2id-m19456-t2-p1";
const AAD: &[u8] = b"Tong/account-transfer/v1|argon2id-m19456-t2-p1|aes-256-gcm";
pub const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
const MAX_PLAIN_BYTES: usize = 1152 * 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Envelope {
    pub format: String,
    pub kdf: String,
    pub salt_hex: String,
    pub nonce_hex: String,
    pub ciphertext_base64: String,
}

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountData {
    pub format: String,
    pub transfer_id: String,
    pub exported_at: u64,
    pub source_stopped: bool,
    pub uin: String,
    pub label: String,
    // Preserve the original ticket bytes and all persisted device sources.
    pub device_json: String,
    pub session_json: String,
}
impl AccountData {
    pub fn validate(&self) -> Result<Device> {
        check(
            self.format == FORMAT
                && self.source_stopped
                && self.exported_at > 0
                && uuid::Uuid::parse_str(&self.transfer_id).is_ok(),
            "TRANSFER_FORMAT_INVALID",
        )?;
        crate::manager::valid_uin(&self.uin)?;
        crate::manager::valid_label(&self.label)?;
        check(self.device_json.len() <= 16 * 1024, "TRANSFER_SIZE_LIMIT")?;
        let device: Device = serde_json::from_str(&self.device_json).map_err(|_| Error {
            code: "DEVICE_STATE_INVALID",
        })?;
        device.validate()?;
        let session = Session::parse(self.session_json.as_bytes())?;
        check(
            session.profile == device.profile,
            "SESSION_PROFILE_MISMATCH",
        )?;
        check(!device.device_id.is_empty(), "DEVICE_IDENTITY_UNBOUND")?;
        check(session.signing_mode.is_some(), "SIGNING_POLICY_MISSING")?;
        check(
            session.uin == self.uin
                && session.device_id == device.device_id
                && session.device_name == device.device_name,
            "SESSION_BINDING_MISMATCH",
        )?;
        Ok(device)
    }
}
pub fn valid_password(password: &str) -> Result<()> {
    check(
        password.chars().count() >= 8 && password.len() <= 256,
        "TRANSFER_PASSWORD_INVALID",
    )
}
fn key(password: &str, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
    valid_password(password)?;
    let mut key = Zeroizing::new([0; 32]);
    let params = Params::new(19456, 2, 1, Some(32)).map_err(|_| Error {
        code: "TRANSFER_CRYPTO_FAILED",
    })?;
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, key.as_mut())
        .map_err(|_| Error {
            code: "TRANSFER_CRYPTO_FAILED",
        })?;
    Ok(key)
}
pub fn encrypt(data: &AccountData, password: &str) -> Result<Envelope> {
    valid_password(password)?;
    data.validate()?;
    let plain = Zeroizing::new(serde_json::to_vec(data).map_err(|_| Error {
        code: "TRANSFER_FORMAT_INVALID",
    })?);
    check(plain.len() <= MAX_PLAIN_BYTES, "TRANSFER_SIZE_LIMIT")?;
    let salt = core::random::<16>()?;
    let nonce = core::random::<12>()?;
    let key = key(password, &salt)?;
    let cipher = Aes256Gcm::new_from_slice(key.as_ref()).map_err(|_| Error {
        code: "TRANSFER_CRYPTO_FAILED",
    })?;
    let ciphertext = cipher
        .encrypt(
            &Nonce::from(nonce),
            Payload {
                msg: &plain,
                aad: AAD,
            },
        )
        .map_err(|_| Error {
            code: "TRANSFER_CRYPTO_FAILED",
        })?;
    Ok(Envelope {
        format: FORMAT.into(),
        kdf: KDF.into(),
        salt_hex: hex::encode(salt),
        nonce_hex: hex::encode(nonce),
        ciphertext_base64: STANDARD.encode(ciphertext),
    })
}
pub fn decrypt(envelope: &Envelope, password: &str) -> Result<AccountData> {
    valid_password(password)?;
    // Fixed parameters prohibit attacker-selected KDF memory/time costs.
    check(
        envelope.format == FORMAT && envelope.kdf == KDF,
        "TRANSFER_VERSION_UNSUPPORTED",
    )?;
    check(
        envelope.salt_hex.len() == 32 && envelope.nonce_hex.len() == 24,
        "TRANSFER_FORMAT_INVALID",
    )?;
    check(
        envelope.ciphertext_base64.len() <= MAX_FILE_BYTES - 1024,
        "TRANSFER_SIZE_LIMIT",
    )?;
    let salt = hex::decode(&envelope.salt_hex).map_err(|_| Error {
        code: "TRANSFER_FORMAT_INVALID",
    })?;
    let nonce: [u8; 12] = hex::decode(&envelope.nonce_hex)
        .map_err(|_| Error {
            code: "TRANSFER_FORMAT_INVALID",
        })?
        .try_into()
        .map_err(|_| Error {
            code: "TRANSFER_FORMAT_INVALID",
        })?;
    let ciphertext = STANDARD
        .decode(&envelope.ciphertext_base64)
        .map_err(|_| Error {
            code: "TRANSFER_FORMAT_INVALID",
        })?;
    check(
        (16..=MAX_PLAIN_BYTES + 16).contains(&ciphertext.len()),
        "TRANSFER_SIZE_LIMIT",
    )?;
    let key = key(password, &salt)?;
    let cipher = Aes256Gcm::new_from_slice(key.as_ref()).map_err(|_| Error {
        code: "TRANSFER_CRYPTO_FAILED",
    })?;
    let plain = Zeroizing::new(
        cipher
            .decrypt(
                &Nonce::from(nonce),
                Payload {
                    msg: &ciphertext,
                    aad: AAD,
                },
            )
            .map_err(|_| Error {
                code: "TRANSFER_AUTHENTICATION_FAILED",
            })?,
    );
    let data: AccountData = serde_json::from_slice(&plain).map_err(|_| Error {
        code: "TRANSFER_FORMAT_INVALID",
    })?;
    data.validate()?;
    Ok(data)
}

#[cfg(test)]
pub(crate) fn fixture() -> AccountData {
    use core::codec;
    let mut device = Device::generate("synthetic-kernel").unwrap();
    device.machine_id.clear();
    let key = hex::encode([9u8; 16]);
    let uid = hex::encode(codec::bytes(
        9,
        codec::bytes(11, codec::bytes(1, "u_synthetic")),
    ));
    let session = serde_json::json!({"schema":1,"format":"Tong/session/v1","profile":core::PROFILE,"phase":"tickets-issued","deviceId":device.device_id,"deviceName":device.device_name,"ssoAppId":537403759,"uin":"12345678","authenticated":false,"registered":false,"d2":"01","d2Key":key,"tgt":"02","ticketTlvs":{"323":"01","773":key,"266":"02","1347":uid},"outerTlvs":{},"signingMode":2});
    AccountData {
        format: FORMAT.into(),
        transfer_id: uuid::Uuid::new_v4().to_string(),
        exported_at: 1,
        source_stopped: true,
        uin: "12345678".into(),
        label: "synthetic transfer".into(),
        device_json: serde_json::to_string(&device).unwrap(),
        session_json: serde_json::to_string_pretty(&session).unwrap(),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authenticated_portable_roundtrip_and_rejections() {
        let data = fixture();
        let one = encrypt(&data, "synthetic password").unwrap();
        let two = encrypt(&data, "synthetic password").unwrap();
        assert_ne!(one.ciphertext_base64, two.ciphertext_base64);
        let restored = decrypt(&one, "synthetic password").unwrap();
        assert_eq!(restored.device_json, data.device_json);
        assert_eq!(restored.session_json, data.session_json);
        assert!(!serde_json::to_string(&one).unwrap().contains("12345678"));
        assert_eq!(
            decrypt(&one, "incorrect password").err().unwrap().code,
            "TRANSFER_AUTHENTICATION_FAILED"
        );
        let mut bad = one.clone();
        let mut bytes = STANDARD.decode(&bad.ciphertext_base64).unwrap();
        bytes[0] ^= 1;
        bad.ciphertext_base64 = STANDARD.encode(bytes);
        assert_eq!(
            decrypt(&bad, "synthetic password").err().unwrap().code,
            "TRANSFER_AUTHENTICATION_FAILED"
        );
        bad = one.clone();
        bad.kdf = "unbounded-cost".into();
        assert_eq!(
            decrypt(&bad, "synthetic password").err().unwrap().code,
            "TRANSFER_VERSION_UNSUPPORTED"
        );
        let mut mismatched = fixture();
        mismatched.uin = "12345679".into();
        assert_eq!(
            encrypt(&mismatched, "synthetic password")
                .err()
                .unwrap()
                .code,
            "SESSION_BINDING_MISMATCH"
        );
        assert!(encrypt(&data, "short").is_err());
    }
}
