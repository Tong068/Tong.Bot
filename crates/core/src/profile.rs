//! Pinned QQ wire identities. These describe the simulated client, never the host.
use crate::{Error, Result, check};
use serde::{Deserialize, Serialize};
pub mod mac_signature;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Profile {
    #[default]
    #[serde(rename = "linux-x64-3.2.35-54395")]
    Linux,
    #[serde(rename = "macos-x64-7.0.3-54395")]
    Mac,
}
impl Profile {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            crate::PROFILE => Ok(Self::Linux),
            "macos-x64-7.0.3-54395" => Ok(Self::Mac),
            _ => Err(Error {
                code: "PROFILE_UNSUPPORTED",
            }),
        }
    }
    pub const fn id(self) -> &'static str {
        match self {
            Self::Linux => crate::PROFILE,
            Self::Mac => "macos-x64-7.0.3-54395",
        }
    }
    pub const fn qua(self) -> &'static str {
        match self {
            Self::Linux => crate::QUA,
            Self::Mac => "V1_MAC_NQ_7.0.3_54395_GW_B",
        }
    }
    pub const fn version(self) -> &'static str {
        match self {
            Self::Linux => "3.2.35-54395",
            Self::Mac => "7.0.3-54395",
        }
    }
    pub const fn os(self) -> &'static str {
        match self {
            Self::Linux => "Linux",
            Self::Mac => "Mac",
        }
    }
    pub const fn kernel(self) -> &'static str {
        match self {
            Self::Linux => "Linux",
            Self::Mac => "22.6.0",
        }
    }
    pub const fn app_id(self) -> u32 {
        match self {
            Self::Linux => 1600001615,
            Self::Mac => 1600001602,
        }
    }
    pub const fn sub_app_id(self) -> u32 {
        match self {
            Self::Linux => 537403759,
            Self::Mac => 537403747,
        }
    }
    pub const fn sso_version(self) -> u32 {
        match self {
            Self::Linux => 19,
            Self::Mac => 5,
        }
    }
    pub const fn app_client_version(self) -> u16 {
        13172
    }
    pub const fn nt_platform(self) -> u64 {
        match self {
            Self::Linux => 7,
            Self::Mac => 5,
        }
    }
    pub fn needs_signature(self, mode: u8, command: &str) -> Result<bool> {
        if self == Self::Linux {
            return crate::sso::needs_signature(mode, command);
        }
        check(crate::sso::valid_command(command), "SSO_COMMAND")?;
        // Mac's native required set is independent of Linux reserve tag25.
        Ok(MAC_REQUIRED.lines().any(|s| s == command))
    }
}
pub const MAC_REQUIRED: &str = include_str!("sso/mac_required.txt");
pub const MAC_SHORT: &str = include_str!("sso/mac_short.txt");
