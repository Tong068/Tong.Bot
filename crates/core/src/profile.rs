//! Pinned QQ wire identities. These describe the simulated client, never the host.
use crate::{Error, Result, check};
use serde::{Deserialize, Serialize};
pub mod mac_signature;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Profile {
    #[default]
    #[serde(rename = "linux-x64-3.2.35-54395")]
    Linux,
    #[serde(rename = "linux-x64-3.2.36-55173")]
    Linux55173,
    #[serde(rename = "macos-x64-7.0.3-54395")]
    Mac,
}
impl Profile {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            crate::PROFILE => Ok(Self::Linux),
            "linux-x64-3.2.36-55173" => Ok(Self::Linux55173),
            "macos-x64-7.0.3-54395" => Ok(Self::Mac),
            _ => Err(Error {
                code: "PROFILE_UNSUPPORTED",
            }),
        }
    }
    pub const fn id(self) -> &'static str {
        match self {
            Self::Linux => crate::PROFILE,
            Self::Linux55173 => "linux-x64-3.2.36-55173",
            Self::Mac => "macos-x64-7.0.3-54395",
        }
    }
    pub const fn qua(self) -> &'static str {
        match self {
            Self::Linux => crate::QUA,
            Self::Linux55173 => "V1_LNX_NQ_3.2.36_55173_GW_B",
            Self::Mac => "V1_MAC_NQ_7.0.3_54395_GW_B",
        }
    }
    pub const fn version(self) -> &'static str {
        match self {
            Self::Linux => "3.2.35-54395",
            Self::Linux55173 => "3.2.36-55173",
            Self::Mac => "7.0.3-54395",
        }
    }
    pub const fn os(self) -> &'static str {
        match self {
            Self::Linux | Self::Linux55173 => "Linux",
            Self::Mac => "Mac",
        }
    }
    pub const fn kernel(self) -> &'static str {
        match self {
            Self::Linux | Self::Linux55173 => "Linux",
            Self::Mac => "22.6.0",
        }
    }
    pub const fn app_id(self) -> u32 {
        match self {
            Self::Linux | Self::Linux55173 => 1600001615,
            Self::Mac => 1600001602,
        }
    }
    pub const fn sub_app_id(self) -> u32 {
        match self {
            Self::Linux => 537403759,
            // Official v12 EncodeReqHead observation; NOT package appid_linux.
            Self::Linux55173 => 537404842,
            Self::Mac => 537403747,
        }
    }
    pub const fn sso_version(self) -> u32 {
        match self {
            Self::Linux | Self::Linux55173 => 19,
            Self::Mac => 5,
        }
    }
    pub const fn app_client_version(self) -> u16 {
        13172
    }
    pub const fn nt_platform(self) -> u64 {
        match self {
            Self::Linux | Self::Linux55173 => 7,
            Self::Mac => 5,
        }
    }
    pub fn needs_signature(self, mode: u8, command: &str) -> Result<bool> {
        if self.is_linux() {
            check(crate::sso::valid_command(command), "SSO_COMMAND")?;
            return match mode {
                0 => Ok(false),
                1 => Ok(true),
                2 => Ok(self.signed_commands().lines().any(|v| v == command)),
                _ => Err(Error {
                    code: "SIGNING_POLICY_UNSUPPORTED",
                }),
            };
        }
        check(crate::sso::valid_command(command), "SSO_COMMAND")?;
        // Mac's native required set is independent of Linux reserve tag25.
        Ok(MAC_REQUIRED.lines().any(|s| s == command))
    }
    pub const ALL: [Self; 3] = [Self::Linux, Self::Linux55173, Self::Mac];
    pub const fn is_linux(self) -> bool {
        matches!(self, Self::Linux | Self::Linux55173)
    }
    pub const fn wrapper_sha256(self) -> &'static str {
        match self {
            Self::Linux => crate::WRAPPER_SHA256,
            Self::Linux55173 => "81e4fc55328996902706dedecddb145114a74bf805702632ac6685027bd23c77",
            Self::Mac => "",
        }
    }
    pub const fn signed_commands(self) -> &'static str {
        match self {
            Self::Linux => crate::sso::SIGNED_COMMANDS,
            Self::Linux55173 => include_str!("sso/signed_commands_55173.txt"),
            Self::Mac => MAC_REQUIRED,
        }
    }
}
pub const MAC_REQUIRED: &str = include_str!("sso/mac_required.txt");
pub const MAC_SHORT: &str = include_str!("sso/mac_short.txt");
