use crate::{
    Error, Result, check,
    codec::{self, Reader, sized32},
    crypto::{tea_decrypt, tea_encrypt},
    signing::Signature,
};
use std::io::Read;
pub mod config_push;
pub mod mac;
pub mod sync;
pub const ALIVE: &str = "Heartbeat.Alive";
pub const REGISTER: &str = "trpc.qq_new_tech.status_svc.StatusService.Register";
pub const D2_HEARTBEAT: &str = "trpc.qq_new_tech.status_svc.StatusService.SsoHeartBeat";
pub const PUSH: &str = "trpc.msg.olpush.OlPushService.MsgPush";
pub const ACK: &str = "trpc.msg.olpush.OlPushService.SsoPushAck";
pub const SEND: &str = "MessageSvc.PbSendMsg";

/// Fixed 54395 manager + provider sets, independent of implemented business APIs.
pub const SIGNED_COMMANDS: &str = include_str!("sso/signed_commands.txt");
/// SnowLuma.native's complete Linux send admission list, retained for provenance.
/// Raw SSO dispatch, like the reference raw flag, does not restrict to this list.
pub const NATIVE_COMMANDS: &str = include_str!("sso/native_commands.txt");
pub fn valid_command(command: &str) -> bool {
    !command.is_empty()
        && command.len() <= 512
        && command
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:/-".contains(&b))
}
pub fn needs_signature(mode: u8, command: &str) -> Result<bool> {
    check(valid_command(command), "SSO_COMMAND")?;
    match mode {
        0 => Ok(false),
        1 => Ok(true),
        2 => Ok(SIGNED_COMMANDS.lines().any(|v| v == command)),
        _ => Err(Error {
            code: "SIGNING_POLICY_UNSUPPORTED",
        }),
    }
}
/// Login, transport maintenance and security callbacks retain their own owners.
pub fn ordinary_command(command: &str) -> Result<()> {
    check(valid_command(command), "SSO_COMMAND")?;
    check(
        !command.starts_with("wtlogin")
            && !command.starts_with("trpc.login.")
            && !command.starts_with("trpc.o3.")
            && !matches!(
                command,
                ALIVE
                    | REGISTER
                    | D2_HEARTBEAT
                    | ACK
                    | PUSH
                    | sync::REQUEST
                    | sync::PUSH
                    | sync::PARAMS
                    | "ConfigPushSvc.PushReq"
                    | "ConfigPushSvc.PushResp"
            ),
        "SSO_LIFECYCLE_COMMAND",
    )
}

#[derive(Clone)]
pub struct Response {
    /// Monotonic receive order assigned by a single connection, never a wire field.
    pub received_order: u64,
    pub protocol: u32,
    pub encryption: u8,
    pub packet_type: u8,
    pub sequence: u32,
    pub command: String,
    pub return_code: i32,
    pub uin: String,
    pub error_message: Vec<u8>,
    pub session_id: Vec<u8>,
    pub reserve: Vec<u8>,
    pub body: Vec<u8>,
    pub error_trailer: Vec<u8>,
}
pub fn decode(frame: &[u8], key: Option<&[u8; 16]>) -> Result<Response> {
    check(frame.len() <= 16 * 1024 * 1024, "SSO_BODY_LIMIT")?;
    let mut r = Reader::new(frame);
    check(r.u32()? as usize == frame.len(), "SSO_LENGTH")?;
    let protocol = r.u32()?;
    check(protocol == 12 || protocol == 13, "SSO_VERSION")?;
    let encryption = r.u8()?;
    let packet_type = r.u8()?;
    let uin = String::from_utf8(r.sized32()?.to_vec()).map_err(|_| Error { code: "SSO_UIN" })?;
    check(uin.bytes().all(|b| b.is_ascii_digit()), "SSO_UIN")?;
    let encrypted = r.bytes(r.remaining())?;
    use std::borrow::Cow;
    let plain = match encryption {
        0 => Cow::Borrowed(encrypted),
        2 => Cow::Owned(tea_decrypt(encrypted, &[0; 16])?),
        1 => Cow::Owned(tea_decrypt(
            encrypted,
            key.ok_or(Error {
                code: "SSO_KEY_UNAVAILABLE",
            })?,
        )?),
        _ => {
            return Err(Error {
                code: "SSO_KEY_UNAVAILABLE",
            });
        }
    };
    let mut r = Reader::new(&plain);
    let mut h = Reader::new(r.sized32()?);
    let sequence = h.u32()?;
    let return_code = h.u32()? as i32;
    let error_message = h.sized32()?.to_vec();
    let command = String::from_utf8(h.sized32()?.to_vec()).map_err(|_| Error {
        code: "SSO_COMMAND",
    })?;
    check(
        !command.is_empty()
            && command.len() <= 512
            && command
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.:/-".contains(&b)),
        "SSO_COMMAND",
    )?;
    let session_id = h.sized32()?.to_vec();
    let compression = h.u32()?;
    let reserve = h.sized32()?.to_vec();
    if h.remaining() == 4 {
        h.u32()?;
    }
    h.end()?;
    let body = r.sized32()?;
    let error_trailer = if return_code != 0 && r.remaining() == 4 {
        let b = r.bytes(4)?;
        check(b == 4u32.to_be_bytes(), "SSO_ERROR_TRAILER")?;
        b.to_vec()
    } else {
        vec![]
    };
    r.end()?;
    let body = if compression & 1 != 0 {
        let mut inflated = Vec::new();
        flate2::read::ZlibDecoder::new(body)
            .take(16 * 1024 * 1024 + 1)
            .read_to_end(&mut inflated)
            .map_err(|_| Error {
                code: "SSO_COMPRESSION",
            })?;
        check(inflated.len() <= 16 * 1024 * 1024, "SSO_BODY_LIMIT")?;
        inflated
    } else {
        body.to_vec()
    };
    Ok(Response {
        received_order: 0,
        protocol,
        encryption,
        packet_type,
        sequence,
        command,
        return_code,
        uin,
        error_message,
        session_id,
        reserve,
        body,
        error_trailer,
    })
}
pub fn reserve(
    device: &str,
    connection_time: u64,
    uid: Option<&str>,
    login: bool,
) -> Result<Vec<u8>> {
    check(crate::signing::valid_device(device), "DEVICE_INVALID")?;
    let mut b = codec::bytes(12, device);
    if login {
        b.extend(codec::bytes(13, [0]));
        let ids = crate::random::<24>()?;
        b.extend(codec::bytes(
            15,
            format!(
                "00-{}-{}-00",
                hex::encode(&ids[..16]),
                hex::encode(&ids[16..])
            ),
        ));
    }
    if let Some(uid) = uid {
        check(
            !uid.is_empty()
                && uid.len() <= 128
                && uid
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
            "SESSION_UID_INVALID",
        )?;
        b.extend(codec::bytes(16, uid));
    }
    b.extend(codec::bytes(
        23,
        [
            codec::bytes(1, "client_conn_seq"),
            codec::bytes(2, connection_time.to_string()),
        ]
        .concat(),
    ));
    Ok(b)
}
pub fn reserve_for(
    profile: crate::profile::Profile,
    device: &str,
    connection_time: u64,
    uid: Option<&str>,
    login: bool,
) -> Result<Vec<u8>> {
    if profile == crate::profile::Profile::Linux {
        return reserve(device, connection_time, uid, login);
    }
    check(crate::signing::valid_device(device), "DEVICE_INVALID")?;
    let ids = crate::random::<24>()?;
    let mut b = codec::bytes(
        15,
        format!(
            "01-{}-{}-01",
            hex::encode(&ids[..16]),
            hex::encode(&ids[16..])
        ),
    );
    if let Some(uid) = uid {
        check(
            !uid.is_empty()
                && uid.len() <= 128
                && uid
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
            "SESSION_UID_INVALID",
        )?;
        b.extend(codec::bytes(16, uid));
    }
    if uid.is_none() {
        // Mac's SsoPacker serializes the initial empty Uid explicitly.
        b.extend(codec::bytes(16, ""));
    }
    Ok(b)
}
/// Echo the push's trans_info entries (reserve tag 23) on its one-way ACK.
/// Keep generated identity/trace fields, never copy signatures or response status.
pub fn push_ack_reserve(base: &[u8], push: &[u8]) -> Result<Vec<u8>> {
    check(push.len() <= 65536, "SSO_RESERVE_LIMIT")?;
    let entries = codec::decode(push, 1000)?;
    let mut out = Vec::new();
    for field in codec::decode(base, 1000)? {
        if field.number == 23 {
            continue;
        }
        match field.value {
            codec::Value::UInt(v) => out.extend(codec::uint(field.number, v)),
            codec::Value::Bytes(v) => out.extend(codec::bytes(field.number, v)),
            _ => {
                return Err(Error {
                    code: "SSO_RESERVED_FIELD",
                });
            }
        }
    }
    for field in entries.into_iter().filter(|f| f.number == 23) {
        let codec::Value::Bytes(value) = field.value else {
            return Err(Error {
                code: "SSO_RESERVED_FIELD",
            });
        };
        out.extend(codec::bytes(23, value));
    }
    Ok(out)
}
pub fn alive(seq: u32, device: &str, connection_time: u64, uid: Option<&str>) -> Result<Vec<u8>> {
    alive_for(
        crate::profile::Profile::Linux,
        seq,
        device,
        connection_time,
        uid,
    )
}
pub fn alive_for(
    profile: crate::profile::Profile,
    seq: u32,
    device: &str,
    connection_time: u64,
    uid: Option<&str>,
) -> Result<Vec<u8>> {
    alive_identity(profile, seq, device, connection_time, uid, "")
}
pub fn alive_mac(
    seq: u32,
    device: &str,
    connection_time: u64,
    uid: Option<&str>,
    uin: u32,
) -> Result<Vec<u8>> {
    alive_identity(
        crate::profile::Profile::Mac,
        seq,
        device,
        connection_time,
        uid,
        &uin.to_string(),
    )
}
fn alive_identity(
    profile: crate::profile::Profile,
    seq: u32,
    device: &str,
    connection_time: u64,
    uid: Option<&str>,
    uin: &str,
) -> Result<Vec<u8>> {
    let reserve = [
        reserve_for(profile, device, connection_time, uid, false)?,
        if profile == crate::profile::Profile::Linux {
            codec::uint(26, 101)
        } else {
            vec![]
        },
    ]
    .concat();
    let h = [sized32(ALIVE), sized32([]), sized32(reserve)].concat();
    Ok(sized32(
        [
            13u32.to_be_bytes().to_vec(),
            vec![0],
            seq.to_be_bytes().to_vec(),
            vec![0],
            sized32(uin),
            sized32(h),
            sized32(4u32.to_be_bytes()),
        ]
        .concat(),
    ))
}
pub fn check_alive(r: &Response) -> Result<()> {
    check_alive_identity(r, None)
}
pub fn check_alive_mac(r: &Response, uin: u32) -> Result<()> {
    check_alive_identity(r, Some(uin))
}
fn check_alive_identity(r: &Response, uin: Option<u32>) -> Result<()> {
    check(
        r.command == ALIVE
            && r.protocol == 13
            && r.encryption == 0
            && (r.uin.is_empty()
                || r.uin == "0"
                || uin.is_some_and(|uin| r.uin == uin.to_string()))
            && r.return_code == 0
            && r.error_message.is_empty()
            && r.error_trailer.is_empty()
            && r.body == 4u32.to_be_bytes(),
        "HEARTBEAT_REJECTED",
    )
}
pub struct Request<'a> {
    pub command: &'a str,
    pub sequence: u32,
    pub body: &'a [u8],
    pub app_id: u32,
    pub device: &'a str,
    pub reserve: &'a [u8],
    pub family: u8,
}
pub struct Tickets<'a> {
    pub uin: &'a str,
    pub d2: &'a [u8],
    pub key: &'a [u8; 16],
    pub tgt: &'a [u8],
    pub session_id: &'a [u8],
}
fn security(r: &Request<'_>, signature: &Signature) -> Result<Vec<u8>> {
    let decode = |s: &str| {
        hex::decode(s).map_err(|_| Error {
            code: "SIGNATURE_INVALID",
        })
    };
    let sign = decode(&signature.sign_hex)?;
    let extra = decode(&signature.extra_hex)?;
    let token = decode(&signature.token_hex)?;
    if r.app_id == crate::profile::Profile::Mac.sub_app_id() {
        // Feature2 can disable only the signature bytes; retain token and extra.
        if !sign.is_empty() {
            crate::profile::mac_signature::validate(&sign, sign.len())?;
        }
    } else {
        check(sign.len() == 48, "SIGNATURE_EMPTY")?;
    }
    check(!extra.is_empty(), "SIGNATURE_EMPTY")?;
    Ok(codec::bytes(
        24,
        [
            codec::bytes(1, sign),
            if token.is_empty() {
                vec![]
            } else {
                codec::bytes(2, token)
            },
            codec::bytes(3, extra),
        ]
        .concat(),
    ))
}
pub fn encode_login(r: &Request<'_>, signature: &Signature) -> Result<Vec<u8>> {
    encode_login_with_uin(r, 0, signature)
}
/// Mac QR starts anonymously; after confirmation A1 carries the bound account
/// in both OICQ and the zero-key SSO envelope. Linux retains its existing envelope.
pub fn encode_login_with_uin(r: &Request<'_>, uin: u32, signature: &Signature) -> Result<Vec<u8>> {
    check(
        r.command == "wtlogin.login" || r.command == "wtlogin.trans_emp",
        "SIGNATURE_UNSUPPORTED",
    )?;
    if wire_profile(r) == crate::profile::Profile::Mac
        || (r.command == "wtlogin.trans_emp" && uin != 0)
    {
        encode_v12_identity(r, None, security(r, signature)?, &uin.to_string())
    } else {
        encode_v12(r, None, security(r, signature)?)
    }
}
pub fn encode_authenticated(
    r: &Request<'_>,
    tickets: &Tickets<'_>,
    mode: u8,
    signature: Option<&Signature>,
) -> Result<Vec<u8>> {
    let profile = wire_profile(r);
    let required = profile.needs_signature(mode, r.command)?;
    check(!required || signature.is_some(), "SIGNATURE_REQUIRED")?;
    let sec = signature
        .map(|s| security(r, s))
        .transpose()?
        .unwrap_or_default();
    check(
        tickets.uin.parse::<u32>().ok().is_some_and(|v| v > 0)
            && !tickets.d2.is_empty()
            && !tickets.tgt.is_empty(),
        "SSO_SESSION_INVALID",
    )?;
    encode_v12(r, Some(tickets), sec)
}
fn wire_profile(r: &Request<'_>) -> crate::profile::Profile {
    if r.app_id == crate::profile::Profile::Mac.sub_app_id() {
        crate::profile::Profile::Mac
    } else {
        crate::profile::Profile::Linux
    }
}
fn encode_v12(r: &Request<'_>, t: Option<&Tickets<'_>>, sec: Vec<u8>) -> Result<Vec<u8>> {
    encode_v12_identity(r, t, sec, "")
}
/// NT easy-login uses a fresh zero-key envelope with an explicit account, never
/// the saved D2 encryption key. Ordinary business cannot call this path.
pub fn encode_nt_login(r: &Request<'_>, uin: u32, signature: &Signature) -> Result<Vec<u8>> {
    check(
        uin > 0
            && matches!(
                r.command,
                crate::login::easy::KEY_EXCHANGE
                    | crate::login::easy::EASY_LOGIN
                    | crate::login::password::PASSWORD
                    | crate::login::password::SALT_LIST
                    | crate::login::password::AUTH_NEW_DEVICE
                    | crate::login::password::NEW_DEVICE
                    | crate::login::password::UNUSUAL
            ),
        "SSO_LIFECYCLE_COMMAND",
    )?;
    encode_v12_identity(r, None, security(r, signature)?, &uin.to_string())
}
/// SDK-generated security/O3 tasks may use the cold connection before QQ login.
pub fn encode_sign_task(r: &Request<'_>, uin: u32, signature: &Signature) -> Result<Vec<u8>> {
    check(
        matches!(
            r.command,
            crate::security::REPORT | crate::security::ESTABLISH | crate::security::ACCESS
        ) || (wire_profile(r) == crate::profile::Profile::Mac
            && crate::security::mac_channel_command(r.command)),
        "SSO_LIFECYCLE_COMMAND",
    )?;
    encode_v12_identity(r, None, security(r, signature)?, &uin.to_string())
}
pub fn encode_mac_nt_login(
    r: &Request<'_>,
    uin: u32,
    tgt: &[u8],
    signature: &Signature,
) -> Result<Vec<u8>> {
    check(
        wire_profile(r) == crate::profile::Profile::Mac
            && uin > 0
            && !tgt.is_empty()
            && matches!(
                r.command,
                crate::login::easy::KEY_EXCHANGE
                    | crate::login::easy::EASY_LOGIN
                    | crate::login::easy::UNUSUAL_LOGIN
            ),
        "SSO_LIFECYCLE_COMMAND",
    )?;
    encode_v12_data(r, None, security(r, signature)?, &uin.to_string(), tgt)
}
fn encode_v12_identity(
    r: &Request<'_>,
    t: Option<&Tickets<'_>>,
    sec: Vec<u8>,
    login_uin: &str,
) -> Result<Vec<u8>> {
    encode_v12_data(r, t, sec, login_uin, &[])
}
fn encode_v12_data(
    r: &Request<'_>,
    t: Option<&Tickets<'_>>,
    sec: Vec<u8>,
    login_uin: &str,
    login_tgt: &[u8],
) -> Result<Vec<u8>> {
    check(
        crate::signing::valid_device(r.device) && r.family <= 3,
        "SSO_INPUT_INVALID",
    )?;
    check(
        !codec::decode(r.reserve, 1000)?
            .iter()
            .any(|f| f.number == 24 || f.number == 26),
        "SSO_RESERVED_FIELD",
    )?;
    let profile = wire_profile(r);
    let reserve = [
        r.reserve,
        sec.as_slice(),
        &if profile == crate::profile::Profile::Linux {
            codec::uint(26, 101)
        } else {
            vec![]
        },
    ]
    .concat();
    let mut family = vec![0; 10];
    family.extend([r.family, 0]);
    if profile == crate::profile::Profile::Mac {
        family = vec![0; 12];
        family[0] = 2;
    }
    let header = [
        r.sequence.to_be_bytes().to_vec(),
        r.app_id.to_be_bytes().to_vec(),
        2052u32.to_be_bytes().to_vec(),
        family,
        sized32(t.map_or(login_tgt, |v| v.tgt)),
        sized32(r.command),
        sized32(t.map_or(&[][..], |v| v.session_id)),
        sized32(r.device),
        sized32([]),
        if profile == crate::profile::Profile::Mac {
            let v = profile.version().as_bytes();
            [((v.len() + 2) as u16).to_be_bytes().to_vec(), v.to_vec()].concat()
        } else {
            vec![0, 2]
        },
        sized32(reserve),
    ]
    .concat();
    let encrypted = tea_encrypt(
        &[sized32(header), sized32(r.body)].concat(),
        t.map_or(&[0; 16], |v| v.key),
    )?;
    Ok(sized32(
        [
            12u32.to_be_bytes().to_vec(),
            vec![if t.is_some() { 1 } else { 2 }],
            sized32(t.map_or(&[][..], |v| v.d2)),
            vec![0],
            sized32(t.map_or(login_uin, |v| v.uin)),
            encrypted,
        ]
        .concat(),
    ))
}
pub fn require_d2(r: &Response, uin: &str) -> Result<()> {
    check(
        r.encryption == 1 && r.uin == uin,
        "SSO_AUTHENTICATION_MISMATCH",
    )?;
    check(
        r.return_code == 0 && r.error_message.is_empty() && r.error_trailer.is_empty(),
        "SSO_REJECTED",
    )
}
pub fn observe_policy(mode: &mut u8, reserve: &[u8]) -> Result<()> {
    if let Some(v) = codec::scalar(&codec::decode(reserve, 1000)?, 25)? {
        check(v <= 2, "SIGNING_POLICY_UNSUPPORTED")?;
        *mode = v as u8;
    }
    Ok(())
}
pub fn heartbeat(trigger: u64) -> Vec<u8> {
    [
        codec::uint(1, 1),
        codec::bytes(2, [codec::uint(1, 0), codec::uint(2, 0)].concat()),
        codec::uint(3, 0),
        codec::uint(4, trigger),
    ]
    .concat()
}
pub fn heartbeat_interval(body: &[u8], field: u32) -> Result<u64> {
    let n = codec::scalar(&codec::decode(body, 1000)?, field)?.unwrap_or(0);
    check(n <= u32::MAX as u64, "STATUS_RESPONSE_FORMAT")?;
    Ok(n.clamp(120, 500))
}
pub fn registration_interval(body: &[u8]) -> Result<u64> {
    let fields = codec::decode(body, 1000)?;
    check(
        fields.iter().any(|f| (1..=8).contains(&f.number)),
        "REGISTER_RESPONSE_EMPTY",
    )?;
    let code = codec::scalar(&fields, 1)?.unwrap_or(0);
    check(
        code <= u32::MAX as u64 || (code as i64) < 0,
        "STATUS_RESPONSE_FORMAT",
    )?;
    codec::blob(&fields, 2)?;
    codec::scalar(&fields, 3)?;
    for n in [4, 5, 6, 7, 8] {
        check(
            codec::scalar(&fields, n)?.is_none_or(|v| v <= u32::MAX as u64),
            "STATUS_RESPONSE_FORMAT",
        )?;
    }
    check(code as i32 == 0, "REGISTER_REJECTED")?;
    Ok(codec::scalar(&fields, 4)?.unwrap_or(0).clamp(120, 500))
}

#[cfg(test)]
mod task_wire_tests {
    use super::*;
    #[test]
    fn mac_disabled_signature_keeps_token_extra_and_linux_validation() {
        let mut request = Request {
            command: SEND,
            sequence: 42,
            body: b"body",
            app_id: crate::profile::Profile::Mac.sub_app_id(),
            device: "1234567890abcdef1234567890abcdef",
            reserve: &[],
            family: 1,
        };
        let signature = Signature {
            sign_hex: String::new(),
            token_hex: "aabb".into(),
            extra_hex: "120166".into(),
        };
        let fields = codec::decode(&security(&request, &signature).unwrap(), 16).unwrap();
        let sec = codec::decode(codec::blob(&fields, 24).unwrap().unwrap(), 16).unwrap();
        assert_eq!(codec::blob(&sec, 1).unwrap(), Some(&b""[..]));
        assert_eq!(codec::blob(&sec, 2).unwrap(), Some(&[0xaa, 0xbb][..]));
        assert_eq!(codec::blob(&sec, 3).unwrap(), Some(&[0x12, 1, 0x66][..]));
        for command in [crate::security::A2_ESTABLISH, crate::security::A2_ACCESS] {
            request.command = command;
            assert!(encode_sign_task(&request, 12345678, &signature).is_ok());
            assert!(ordinary_command(command).is_err());
        }
        request.app_id = crate::profile::Profile::Linux.sub_app_id();
        assert!(security(&request, &signature).is_err());
        let linux = Signature {
            sign_hex: "11".repeat(48),
            ..signature
        };
        assert!(encode_sign_task(&request, 12345678, &linux).is_err());
    }
    #[test]
    fn cold_sdk_tasks_preserve_identity_body_command_and_signature() {
        for command in [
            crate::security::REPORT,
            crate::security::ESTABLISH,
            crate::security::ACCESS,
        ] {
            for uin in [0, 12345678] {
                let sig = Signature {
                    sign_hex: "11".repeat(48),
                    token_hex: "aabb".into(),
                    extra_hex: "120166".into(),
                };
                let wire = encode_sign_task(
                    &Request {
                        command,
                        sequence: 42,
                        body: &[1, 2, 3],
                        app_id: 537403759,
                        device: "1234567890abcdef1234567890abcdef",
                        reserve: &[],
                        family: 1,
                    },
                    uin,
                    &sig,
                )
                .unwrap();
                let mut outer = Reader::new(&wire);
                let mut outer = Reader::new(outer.sized32().unwrap());
                assert_eq!(outer.u32().unwrap(), 12);
                assert_eq!(outer.u8().unwrap(), 2);
                assert!(outer.sized32().unwrap().is_empty());
                assert_eq!(outer.u8().unwrap(), 0);
                assert_eq!(outer.sized32().unwrap(), uin.to_string().as_bytes());
                let plain = tea_decrypt(outer.bytes(outer.remaining()).unwrap(), &[0; 16]).unwrap();
                let mut payload = Reader::new(&plain);
                let mut head = Reader::new(payload.sized32().unwrap());
                assert_eq!(head.u32().unwrap(), 42);
                head.bytes(20).unwrap();
                head.sized32().unwrap();
                assert_eq!(head.sized32().unwrap(), command.as_bytes());
                head.sized32().unwrap();
                head.sized32().unwrap();
                head.sized32().unwrap();
                head.bytes(2).unwrap();
                let reserve = codec::decode(head.sized32().unwrap(), 100).unwrap();
                let sec = codec::decode(codec::blob(&reserve, 24).unwrap().unwrap(), 100).unwrap();
                assert_eq!(codec::blob(&sec, 1).unwrap().unwrap(), &[0x11; 48]);
                assert_eq!(codec::blob(&sec, 2).unwrap().unwrap(), &[0xaa, 0xbb]);
                assert_eq!(codec::blob(&sec, 3).unwrap().unwrap(), &[0x12, 1, 0x66]);
                assert_eq!(payload.sized32().unwrap(), &[1, 2, 3]);
                payload.end().unwrap();
            }
        }
    }
}
