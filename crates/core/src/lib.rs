//! Shared, native Rust algorithms for the pinned LinuxQQ wire profile.
//! Host platform and protocol profile are deliberately separate concepts.
pub mod codec;
pub mod contacts;
pub mod crypto;
pub mod file_upload;
pub mod forward;
pub mod history;
pub mod interactions;
pub mod login;
pub mod media;
pub mod message;
pub mod message_actions;
pub mod oidb;
pub mod profile;
pub mod security;
pub mod signing;
pub mod sso;
pub mod web;

use serde::Serialize;
pub const PROFILE: &str = "linux-x64-3.2.35-54395";
/// Persisted device format compatibility; no wrapper or signing implementation is bundled.
pub const WRAPPER_SHA256: &str = "dc5209e20002735e31a20c9cded0a807d1db4779277dec66c9221ea28a870328";
pub const QUA: &str = "V1_LNX_NQ_3.2.35_54395_GW_B";

/// Only stable, non-sensitive codes cross public/log boundaries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Error {
    pub code: &'static str,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code)
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;
pub fn check(ok: bool, code: &'static str) -> Result<()> {
    if ok { Ok(()) } else { Err(Error { code }) }
}
pub fn random<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0; N];
    getrandom::fill(&mut out).map_err(|_| Error {
        code: "ENTROPY_UNAVAILABLE",
    })?;
    Ok(out)
}
pub fn clock_micros() -> Result<u64> {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| Error {
            code: "CLOCK_INVALID",
        })?
        .as_micros();
    check(n / 1_000_000 <= u32::MAX as u128, "CLOCK_INVALID")?;
    Ok(n as u64)
}
