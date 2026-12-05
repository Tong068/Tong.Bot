//! External signing API response types. This crate does not generate signatures.
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Signature {
    pub sign_hex: String,
    pub token_hex: String,
    pub extra_hex: String,
}
pub fn valid_device(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
