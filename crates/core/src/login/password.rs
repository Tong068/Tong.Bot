use super::easy::{LoginHeader, LoginResponse, SessionKey, Tickets, UNUSUAL_DEVICE};
use crate::{
    Error, Result, check,
    codec::{self, bytes, sized16},
    crypto::tea_encrypt,
    message_actions::{nested, rows, text},
    profile::Profile,
};
use md5::{Digest, Md5};
use zeroize::Zeroizing;

pub const PASSWORD: &str = "trpc.login.ecdh.EcdhService.SsoNTLoginPasswordLogin";
pub const SALT_LIST: &str = "trpc.login.ecdh.EcdhService.SsoNTLoginGetSaltList";
pub const AUTH_NEW_DEVICE: &str = "trpc.login.ecdh.EcdhService.SsoNTLoginAuthNewDevice";
pub const NEW_DEVICE: &str = "trpc.login.ecdh.EcdhService.SsoNTLoginPasswordLoginNewDevice";
pub const UNUSUAL: &str = "trpc.login.ecdh.EcdhService.SsoNTLoginPasswordLoginUnusualDevice";

pub struct Login {
    profile: Profile,
    uin: u32,
    country_code: Option<u32>,
    digest: Zeroizing<[u8; 16]>,
    guid: [u8; 16],
    a1: Zeroizing<Vec<u8>>,
    base_a1: Zeroizing<Vec<u8>>,
    cookie: Zeroizing<Vec<u8>>,
    long_cookie: Zeroizing<Vec<u8>>,
}

pub struct Captcha {
    pub ticket: Zeroizing<String>,
    pub randstr: Zeroizing<String>,
    pub sid: Zeroizing<String>,
}

pub enum Request<'a> {
    Password(Option<&'a Captcha>),
    SaltList {
        encrypt_uin: Option<&'a [u8]>,
        verify_sign: Option<&'a [u8]>,
    },
    AuthNewDevice(&'a [u8]),
    DevicePassword(&'a [u8]),
    NewDevice(&'a [u8]),
    Unusual(&'a [u8]),
}

impl Request<'_> {
    pub fn operation(&self) -> (&'static str, &'static str) {
        match self {
            Self::Password(None) => ("password", PASSWORD),
            Self::Password(Some(_)) => ("captcha_continue", PASSWORD),
            Self::SaltList { .. } => ("get_salt_list", SALT_LIST),
            Self::AuthNewDevice(_) => ("auth_new_device", AUTH_NEW_DEVICE),
            Self::DevicePassword(_) => ("password", PASSWORD),
            Self::NewDevice(_) => ("new_device", NEW_DEVICE),
            Self::Unusual(_) => ("unusual_device", UNUSUAL),
        }
    }
}

pub struct Authenticated {
    pub tickets: Tickets,
    pub uid: String,
    pub nickname: Option<String>,
}

pub enum DeviceChallenge {
    NewDevice {
        urls: Vec<String>,
        signature: Option<Zeroizing<String>>,
        uin_token: Option<Zeroizing<String>>,
    },
    AccountProtection(Vec<String>),
}

pub enum Reply {
    Accepted(Authenticated),
    SaltList {
        salt: u64,
        cookie: Option<Zeroizing<Vec<u8>>>,
        a1: Option<Zeroizing<Vec<u8>>>,
    },
    Captcha(String),
    Verify(DeviceChallenge),
    DeviceAuthorized(Zeroizing<Vec<u8>>),
    Unusual(Zeroizing<Vec<u8>>),
    Rejected {
        code: &'static str,
        remote_code: u64,
    },
}

fn optional(fields: &[codec::Field], tag: u32) -> Result<Vec<codec::Field>> {
    codec::decode(codec::blob(fields, tag)?.unwrap_or_default(), 64)
}

fn url(fields: &[codec::Field], tag: u32) -> Result<Option<String>> {
    let Some(value) = codec::blob(fields, tag)?.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    check(value.len() <= 8192, "LOGIN_CHALLENGE_INVALID")?;
    Ok(Some(String::from_utf8(value.to_vec()).map_err(|_| {
        Error {
            code: "LOGIN_CHALLENGE_INVALID",
        }
    })?))
}

fn verification_links(error: &[codec::Field]) -> Result<Vec<String>> {
    let mut links = Vec::new();
    if let Some(link) = url(error, 5)? {
        links.push(link);
    }
    for field in error.iter().filter(|field| field.number == 7) {
        let codec::Value::Bytes(button) = &field.value else {
            return Err(Error {
                code: "LOGIN_CHALLENGE_INVALID",
            });
        };
        let button = codec::decode(button, 16)?;
        if let Some(link) = url(&button, 2)? {
            links.push(link);
        }
    }
    Ok(links)
}

fn salt_list_reply(fields: &[codec::Field]) -> Result<Reply> {
    let body = optional(fields, 2)?;
    let salts = optional(&body, 2)?;
    let mut salt = if salts.is_empty() {
        None
    } else {
        rows(&salts, 1)?
            .first()
            .and_then(|row| codec::scalar(row, 2).ok().flatten())
    };
    if salt.is_none() {
        salt = match rows(&body, 1)?.first() {
            Some(item) => codec::scalar(item, 2)?,
            None => codec::scalar(&body, 1).ok().flatten(),
        };
    }
    let salt = salt.filter(|salt| *salt != 0).ok_or(Error {
        code: "LOGIN_CHALLENGE_INVALID",
    })?;
    let context = optional(&body, 1)
        .ok()
        .and_then(|wrapper| optional(&wrapper, 4).ok());
    let (cookie, a1) = match context {
        Some(context) => (
            codec::blob(&context, 2)?
                .filter(|value| !value.is_empty() && value.len() <= 32768)
                .map(|value| Zeroizing::new(value.to_vec())),
            codec::blob(&context, 3)?
                .filter(|value| !value.is_empty() && value.len() <= 32768)
                .map(|value| Zeroizing::new(value.to_vec())),
        ),
        None => (None, None),
    };
    Ok(Reply::SaltList { salt, cookie, a1 })
}

fn device_challenge(error: &[codec::Field], body: &[codec::Field]) -> Result<Reply> {
    let urls = verification_links(error)?;
    let protect = optional(body, 3)?;
    let token = |tag| -> Result<Option<Zeroizing<String>>> {
        let Some(bytes) = codec::blob(&protect, tag)?.filter(|bytes| !bytes.is_empty()) else {
            return Ok(None);
        };
        check(bytes.len() <= 4096, "LOGIN_CHALLENGE_INVALID")?;
        Ok(std::str::from_utf8(bytes)
            .ok()
            .filter(|value| !value.chars().any(char::is_control))
            .map(|value| Zeroizing::new(value.to_owned())))
    };
    Ok(Reply::Verify(DeviceChallenge::NewDevice {
        urls,
        signature: token(1)?,
        uin_token: token(4)?,
    }))
}

pub fn rejection(code: u64) -> &'static str {
    match code {
        140022013 | 150022029 => "LOGIN_PASSWORD_INVALID",
        140022009 => "LOGIN_PASSWORD_REFUSED",
        140022005 | 140022007 | 140022017 | 140022019 => "LOGIN_ACCOUNT_PROTECTED",
        140022012 => "LOGIN_COOKIE_INVALID",
        150022004 => "LOGIN_CHALLENGE_COOKIE_EXPIRED",
        150022039 => "LOGIN_COOKIE_EXPIRED",
        150022040 => "LOGIN_COOKIE_LIMIT",
        150022005 => "LOGIN_CAPTCHA_REJECTED",
        150022006 | 150022026 => "LOGIN_SMS_INVALID",
        150022007 => "LOGIN_SMS_EXPIRED",
        140022006 | 150022008 | 150022022 | 150022023 => "LOGIN_RATE_LIMITED",
        150022024 => "LOGIN_SMS_REFUSED",
        150022048 => "LOGIN_UPLINK_SMS_PENDING",
        150022049 => "LOGIN_UPLINK_SMS_REJECTED",
        _ => "LOGIN_PASSWORD_REJECTED",
    }
}

fn client_a1(
    profile: Profile,
    uin: u32,
    guid: [u8; 16],
    digest: &[u8; 16],
    salt: u64,
    timestamp: u32,
) -> Result<Zeroizing<Vec<u8>>> {
    let mut input = Zeroizing::new([0u8; 24]);
    input[..16].copy_from_slice(digest);
    input[16..].copy_from_slice(&salt.to_be_bytes());
    let key = Zeroizing::new(<[u8; 16]>::from(Md5::digest(*input)));
    let mut plain = Zeroizing::new(Vec::with_capacity(128));
    plain.extend(4u16.to_be_bytes());
    plain.extend(crate::random::<4>()?);
    plain.extend(0u32.to_be_bytes());
    plain.extend(profile.app_id().to_be_bytes());
    plain.extend(8001u32.to_be_bytes());
    plain.extend(salt.to_be_bytes());
    plain.extend(timestamp.to_be_bytes());
    plain.extend(0u32.to_be_bytes());
    plain.push(1);
    plain.extend_from_slice(digest);
    plain.extend(crate::random::<16>()?);
    plain.extend(0u32.to_be_bytes());
    plain.push(1);
    plain.extend(guid);
    plain.extend(1u32.to_be_bytes());
    plain.extend(1u32.to_be_bytes());
    plain.extend(sized16(uin.to_string())?);
    Ok(Zeroizing::new(tea_encrypt(&plain, &key)?))
}

impl Login {
    pub fn new(
        profile: Profile,
        uin: u32,
        guid: [u8; 16],
        password: Zeroizing<String>,
        timestamp: u32,
    ) -> Result<Self> {
        check(uin > 0, "ACCOUNT_UIN_INVALID")?;
        check(
            !password.is_empty() && password.len() <= 256 && !password.contains('\0'),
            "LOGIN_PASSWORD_REQUIRED",
        )?;
        let digest = Zeroizing::new(<[u8; 16]>::from(Md5::digest(password.as_bytes())));
        drop(password);
        let a1 = client_a1(profile, uin, guid, &digest, u64::from(uin), timestamp)?;
        Ok(Self {
            profile,
            uin,
            country_code: None,
            digest,
            guid,
            base_a1: a1.clone(),
            a1,
            cookie: Zeroizing::default(),
            long_cookie: Zeroizing::default(),
        })
    }

    /// Rebuild the ClientA1 with the salt returned by SsoNTLoginGetSaltList.
    pub fn resalt(&mut self, salt: u64, timestamp: u32) -> Result<()> {
        self.a1 = if salt == u64::from(self.uin) {
            self.base_a1.clone()
        } else {
            client_a1(
                self.profile,
                self.uin,
                self.guid,
                &self.digest,
                salt,
                timestamp,
            )?
        };
        Ok(())
    }

    pub fn clear_challenge(&mut self) {
        self.country_code = None;
        self.cookie = Zeroizing::default();
    }

    pub fn adopt_cookie(&mut self, cookie: &[u8]) {
        self.cookie = Zeroizing::new(cookie.to_vec());
    }

    pub fn clear_cookie(&mut self) {
        self.cookie = Zeroizing::default();
    }

    pub fn request(
        &self,
        key: &SessionKey,
        name: &str,
        os_version: &str,
        request: Request<'_>,
    ) -> Result<Vec<u8>> {
        // LinuxQQ 54395 uses the same UIN header for the initial password,
        // captcha and new-device requests. The latter carries the challenge
        // cookie, not the phone account's country code or a long-term cookie.
        let header = if self.profile == Profile::Linux
            && matches!(request, Request::Password(_) | Request::NewDevice(_))
        {
            LoginHeader {
                linux_password_version: Some(os_version),
                country_code: None,
                cookie: &self.cookie,
                long_cookie: if matches!(request, Request::Password(None)) {
                    &self.long_cookie
                } else {
                    &[]
                },
            }
        } else {
            LoginHeader {
                country_code: self.country_code,
                cookie: &self.cookie,
                long_cookie: &self.long_cookie,
                ..Default::default()
            }
        };
        let mut body = Zeroizing::new(Vec::new());
        let captcha = match request {
            Request::SaltList {
                encrypt_uin,
                verify_sign,
            } => {
                if let Some(encrypt_uin) = encrypt_uin.filter(|value| !value.is_empty()) {
                    check(encrypt_uin.len() <= 4096, "LOGIN_CHALLENGE_INVALID")?;
                    body.extend(bytes(2, encrypt_uin));
                }
                if let Some(verify_sign) = verify_sign.filter(|value| !value.is_empty()) {
                    check(verify_sign.len() <= 32768, "LOGIN_CHALLENGE_INVALID")?;
                    body.extend(bytes(3, verify_sign));
                }
                None
            }
            Request::Password(captcha) => {
                body.extend(bytes(1, &*self.a1));
                captcha
            }
            Request::AuthNewDevice(proof) => {
                check(
                    !proof.is_empty() && proof.len() <= 32768,
                    "LOGIN_CHALLENGE_INVALID",
                )?;
                body.extend(bytes(1, proof));
                body.extend(bytes(2, &*self.a1));
                None
            }
            Request::DevicePassword(proof) => {
                check(
                    !proof.is_empty() && proof.len() <= 32768,
                    "LOGIN_CHALLENGE_INVALID",
                )?;
                body.extend(bytes(1, &*self.a1));
                body.extend(bytes(3, proof));
                body.extend(bytes(5, bytes(1, [1])));
                None
            }
            Request::NewDevice(proof) | Request::Unusual(proof) => {
                check(
                    !proof.is_empty() && proof.len() <= 32768,
                    "LOGIN_CHALLENGE_INVALID",
                )?;
                if matches!(request, Request::Unusual(_)) {
                    body.extend(bytes(1, &*self.a1));
                    body.extend(bytes(2, proof));
                } else {
                    body.extend(bytes(1, proof));
                }
                None
            }
        };
        if let Some(proof) = captcha {
            check(
                !proof.ticket.is_empty()
                    && proof.ticket.len() <= 8192
                    && !proof.randstr.is_empty()
                    && proof.randstr.len() <= 256
                    && !proof.sid.is_empty()
                    && proof.sid.len() <= 1024,
                "LOGIN_CAPTCHA_INVALID",
            )?;
            let iframe = Zeroizing::new(
                [
                    bytes(1, proof.ticket.as_bytes()),
                    bytes(2, proof.randstr.as_bytes()),
                    bytes(3, proof.sid.as_bytes()),
                ]
                .concat(),
            );
            body.extend(bytes(2, &*iframe));
        }
        key.encode(self.profile, self.uin, &self.guid, name, &body, header)
    }

    pub fn response(&mut self, key: &SessionKey, command: &str, wire: &[u8]) -> Result<Reply> {
        let LoginResponse {
            fields,
            head,
            verified_header_uin,
        } = key.decode_response(wire, self.uin)?;
        let error = optional(&head, 4)?;
        let code = codec::scalar(&error, 1)?.unwrap_or_default();
        check(
            codec::scalar(&error, 8)?.unwrap_or_default() == 0,
            "LOGIN_PASSWORD_REJECTED",
        )?;
        if code == 140022010 && command == PASSWORD {
            self.clear_challenge();
        }
        if let Some(country) = codec::scalar(&optional(&head, 1)?, 2)?.filter(|value| *value != 0) {
            self.country_code = Some(country.try_into().map_err(|_| Error {
                code: "LOGIN_CHALLENGE_INVALID",
            })?);
        }
        for (tag, slot) in [(5, &mut self.cookie), (8, &mut self.long_cookie)] {
            if let Some(value) =
                codec::blob(&optional(&head, tag)?, 1)?.filter(|value| !value.is_empty())
            {
                check(value.len() <= 32768, "LOGIN_CHALLENGE_INVALID")?;
                *slot = Zeroizing::new(value.to_vec());
            }
        }
        let body = optional(&fields, 2)?;
        match code {
            0 => {
                if command == SALT_LIST {
                    return salt_list_reply(&fields);
                }
                if command == AUTH_NEW_DEVICE {
                    let signature = codec::blob(&body, 1)?
                        .filter(|value| !value.is_empty() && value.len() <= 32768)
                        .ok_or(Error {
                            code: "LOGIN_CHALLENGE_INVALID",
                        })?;
                    return Ok(Reply::DeviceAuthorized(Zeroizing::new(signature.to_vec())));
                }
                let account_tag = match command {
                    PASSWORD => 4,
                    NEW_DEVICE => 3,
                    UNUSUAL => 2,
                    _ => {
                        return Err(Error {
                            code: "SSO_LIFECYCLE_COMMAND",
                        });
                    }
                };
                let account = optional(&body, account_tag)?;
                // New-device success can carry only UID and profile in body.3.
                // Only a matching account in this authenticated reply can supply
                // an omitted number. An explicit value always takes precedence.
                let mut number = codec::scalar(&account, 1)?;
                if command == NEW_DEVICE && number.is_none() {
                    number = verified_header_uin.map(u64::from);
                }
                let uin = number.filter(|number| *number != 0).ok_or(Error {
                    code: "LOGIN_RESULT_ACCOUNT_MISSING",
                })?;
                check(uin == u64::from(self.uin), "LOGIN_RESULT_ACCOUNT_MISMATCH")?;
                let uid = text(&account, 2)?;
                check(
                    uid.starts_with("u_")
                        && uid.len() > 2
                        && uid.len() <= 128
                        && uid
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte)),
                    "SESSION_UID_INVALID",
                )?;
                let nickname = codec::blob(&optional(&account, 3)?, 1)?
                    .filter(|name| !name.is_empty() && name.len() <= 255)
                    .and_then(|name| std::str::from_utf8(name).ok())
                    .map(str::to_owned);
                Ok(Reply::Accepted(Authenticated {
                    tickets: SessionKey::tickets(&body)?,
                    uid,
                    nickname,
                }))
            }
            140022008 => {
                let link = match url(&error, 5)? {
                    Some(link) => link,
                    None => url(&optional(&body, 2)?, 3)?.ok_or(Error {
                        code: "LOGIN_CHALLENGE_INVALID",
                    })?,
                };
                Ok(Reply::Captcha(link))
            }
            140022007 if command == PASSWORD => {
                self.clear_challenge();
                let urls = verification_links(&error)?;
                if urls.is_empty() {
                    return Ok(Reply::Rejected {
                        code: rejection(code),
                        remote_code: code,
                    });
                }
                Ok(Reply::Verify(DeviceChallenge::AccountProtection(urls)))
            }
            140022010 if command == PASSWORD => device_challenge(&error, &body),
            UNUSUAL_DEVICE if command == PASSWORD => {
                let protect = nested(&body, 3)?;
                let signature = codec::blob(&protect, 2)?
                    .filter(|value| !value.is_empty() && value.len() <= 32768)
                    .ok_or(Error {
                        code: "LOGIN_CHALLENGE_INVALID",
                    })?;
                Ok(Reply::Unusual(Zeroizing::new(signature.to_vec())))
            }
            _ => {
                self.clear_challenge();
                Ok(Reply::Rejected {
                    code: match (command, code) {
                        (AUTH_NEW_DEVICE | NEW_DEVICE, 140022002) => {
                            "LOGIN_NEW_DEVICE_SYSTEM_FAILED"
                        }
                        (_, 140022002) => "LOGIN_SYSTEM_FAILED",
                        _ => rejection(code),
                    },
                    remote_code: code,
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambiguous_sms_labels_and_device_credentials_never_trigger_downlink() {
        let link = "https://accounts.qq.com/safe/verify?sig=fixture";
        for (word, target, protect) in [
            ("短信验证码", "", false),
            ("主动发送短信", "", false),
            ("获取短信验证码", "", false),
            ("获取短信验证码", link, false),
            ("接收短信验证码", "", true),
            ("接收短信验证码", "", false),
        ] {
            let button = bytes(7, [bytes(1, word), bytes(2, target)].concat());
            let error = codec::decode(&button, 8).unwrap();
            let body = if protect {
                codec::decode(&bytes(3, bytes(1, "device")), 8).unwrap()
            } else {
                vec![]
            };
            assert!(matches!(
                device_challenge(&error, &body),
                Ok(Reply::Verify(_))
            ));
        }
    }

    #[test]
    fn qq_cookie_rejections_are_distinct_from_local_challenge_expiry() {
        for (remote, expected) in [
            (140022012, "LOGIN_COOKIE_INVALID"),
            (150022004, "LOGIN_CHALLENGE_COOKIE_EXPIRED"),
            (150022039, "LOGIN_COOKIE_EXPIRED"),
            (150022040, "LOGIN_COOKIE_LIMIT"),
            (150022048, "LOGIN_UPLINK_SMS_PENDING"),
            (150022049, "LOGIN_UPLINK_SMS_REJECTED"),
        ] {
            assert_eq!(rejection(remote), expected);
        }
    }

    #[test]
    fn client_a1_binds_password_to_account_device_and_profile() {
        let uin = 12345678u32;
        let guid = [42; 16];
        let digest = Md5::digest(b"test-password");
        let key = Md5::digest([&digest[..], &[0; 4], &uin.to_be_bytes()].concat()).into();
        for profile in [Profile::Linux, Profile::Mac] {
            let login = Login::new(
                profile,
                uin,
                guid,
                Zeroizing::new("test-password".to_owned()),
                1234,
            )
            .unwrap();
            let plain = crate::crypto::tea_decrypt(&login.a1, &key).unwrap();
            let mut reader = codec::Reader::new(&plain);
            assert_eq!(reader.u16().unwrap(), 4);
            reader.bytes(4).unwrap();
            assert_eq!(reader.u32().unwrap(), 0);
            assert_eq!(reader.u32().unwrap(), profile.app_id());
            assert_eq!(reader.u32().unwrap(), 8001);
            assert_eq!(reader.u64().unwrap(), u64::from(uin));
            assert_eq!(reader.u32().unwrap(), 1234);
            assert_eq!(reader.u32().unwrap(), 0);
            assert_eq!(reader.u8().unwrap(), 1);
            assert_eq!(reader.bytes(16).unwrap(), &digest[..]);
            reader.bytes(16).unwrap();
            assert_eq!(reader.u32().unwrap(), 0);
            assert_eq!(reader.u8().unwrap(), 1);
            assert_eq!(reader.bytes(16).unwrap(), guid);
            assert_eq!(reader.u32().unwrap(), 1);
            assert_eq!(reader.u32().unwrap(), 1);
            assert_eq!(reader.sized16().unwrap(), b"12345678");
            reader.end().unwrap();
        }
    }

    #[test]
    fn salt_list_rebuilds_client_a1_with_the_server_salt() {
        let uin = 12345678u32;
        let guid = [7; 16];
        let digest = <[u8; 16]>::from(Md5::digest(b"test-password"));
        let salt = 0x1122_3344_5566_7788u64;
        let key: [u8; 16] = Md5::digest([&digest[..], &salt.to_be_bytes()].concat()).into();
        let a1 = client_a1(Profile::Linux, uin, guid, &digest, salt, 1234).unwrap();
        let plain = crate::crypto::tea_decrypt(&a1, &key).unwrap();
        let mut reader = codec::Reader::new(&plain);
        assert_eq!(reader.u16().unwrap(), 4);
        reader.bytes(4).unwrap();
        assert_eq!(reader.u32().unwrap(), 0);
        assert_eq!(reader.u32().unwrap(), Profile::Linux.app_id());
        assert_eq!(reader.u32().unwrap(), 8001);
        assert_eq!(reader.u64().unwrap(), salt);
        assert_eq!(reader.u32().unwrap(), 1234);
        assert_eq!(reader.u32().unwrap(), 0);
        assert_eq!(reader.u8().unwrap(), 1);
        assert_eq!(reader.bytes(16).unwrap(), &digest[..]);
        reader.bytes(16).unwrap();
        assert_eq!(reader.u32().unwrap(), 0);
        assert_eq!(reader.u8().unwrap(), 1);
        assert_eq!(reader.bytes(16).unwrap(), guid);
        assert_eq!(reader.u32().unwrap(), 1);
        assert_eq!(reader.u32().unwrap(), 1);
        assert_eq!(reader.sized16().unwrap(), b"12345678");
        reader.end().unwrap();
    }

    #[test]
    fn salt_list_reads_salts_from_the_second_body_field_and_adopts_the_context_cookie() {
        let salt = 0x1122_3344_5566_7788u64;
        let context = [bytes(2, b"login-cookie"), bytes(3, b"a1-signature")].concat();
        let wrapper = bytes(4, &context);
        let row = [bytes(1, b"raw-salt"), codec::uint(2, salt)].concat();
        let salts = bytes(1, &row);
        let body = [bytes(1, &wrapper), bytes(2, &salts)].concat();
        let fields = codec::decode(&bytes(2, &body), 16).unwrap();
        match salt_list_reply(&fields).unwrap() {
            Reply::SaltList {
                salt: got,
                cookie,
                a1,
            } => {
                assert_eq!(got, salt);
                assert_eq!(cookie.as_deref().unwrap(), b"login-cookie");
                assert_eq!(a1.as_deref().unwrap(), b"a1-signature");
            }
            _ => panic!("expected a salt list reply"),
        }
    }
}
