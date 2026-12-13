use super::*;
use crate::core::codec;
use base64::Engine;
use channel::{Channel, Operation};
use percent_encoding::percent_decode_str;
use serde::Deserialize;
use serde_json::Value;
use zeroize::ZeroizeOnDrop;

mod channel;

const INVALID: Error = Error {
    code: "LOGIN_SMS_RESPONSE_INVALID",
};
const UPLINK: u8 = 3;
const DOWNLINK: u8 = 4;
const UIN_UPLINK: u8 = 15;
const CONTINUE: u64 = 2;
const RETRYABLE: u64 = 3;
const BREAK: u64 = 4;

fn method_name(method: u8) -> Option<&'static str> {
    match method {
        DOWNLINK => Some("receive"),
        UPLINK => Some("uplink"),
        UIN_UPLINK => Some("uin_uplink"),
        _ => None,
    }
}

pub(super) enum Outcome {
    Phone(Option<&'static str>),
    Passed(device::DeviceProof),
}

pub(super) struct Proof {
    pub verify_sign: Zeroizing<Vec<u8>>,
    pub encrypt_uin: Option<Zeroizing<Vec<u8>>>,
    pub cookie: Option<Zeroizing<Vec<u8>>>,
}

pub(super) enum Source<'a> {
    Mobile(&'a str),
    Desktop(&'a str),
}

enum Identity {
    Mobile(LoginSig),
    Desktop(Zeroizing<String>),
}

impl Identity {
    fn query(&self) -> Operation {
        match self {
            Self::Mobile(_) => Operation::Query,
            Self::Desktop(_) => Operation::QueryMethod,
        }
    }

    fn flow(&self) -> &'static str {
        match self {
            Self::Mobile(_) => "mobile",
            Self::Desktop(_) => "nt",
        }
    }
}

pub(super) fn signature_parameter(url: &Url) -> Result<Zeroizing<String>> {
    let raw = Zeroizing::new(LoginSig::raw_parameter(url, "sig")?);
    let decoded = percent_decode_str(&raw)
        .decode_utf8()
        .map_err(|_| INVALID)?;
    check(valid_text(&decoded, 4096), INVALID.code)?;
    Ok(Zeroizing::new(decoded.into_owned()))
}

fn desktop_signature(link: &str, account: u32, method: u8) -> Result<Zeroizing<String>> {
    let url = qq_url(link).map_err(|_| INVALID)?;
    check(
        url.host_str() == Some("accounts.qq.com")
            && url.path().trim_end_matches('/') == "/safe/nt/verify"
            && url.fragment().is_none()
            && parameter(&url, "uin").map_err(|_| INVALID)?.as_str() == account.to_string(),
        INVALID.code,
    )?;
    for (name, expected) in [("type", method), ("login_type", 3)] {
        if url.query_pairs().any(|(key, _)| key == name) {
            check(
                parameter(&url, name).map_err(|_| INVALID)?.as_str() == expected.to_string(),
                INVALID.code,
            )?;
        }
    }
    signature_parameter(&url).map_err(|_| INVALID)
}

#[derive(Clone, Serialize, ZeroizeOnDrop)]
struct LoginSig {
    #[serde(skip_serializing_if = "Option::is_none")]
    uin: Option<u32>,
    uin_token: String,
    sig: String,
}

impl LoginSig {
    fn raw_parameter(url: &Url, name: &str) -> Result<String> {
        parameter(url, name)?;
        url.query()
            .unwrap_or_default()
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find_map(|(key, value)| (key == name).then(|| value.to_owned()))
            .ok_or(Error {
                code: "LOGIN_CHALLENGE_INVALID",
            })
    }

    fn parse(link: &str, account: u32) -> Result<Self> {
        let url = qq_url(link)?;
        check(
            url.host_str() == Some("accounts.qq.com")
                && matches!(
                    url.path().trim_end_matches('/'),
                    "/safe/verify"
                        | "/safe/phone/verify"
                        | "/safe/up/sms/verify"
                        | "/safe/uin/up/sms/verify"
                ),
            "LOGIN_CHALLENGE_INVALID",
        )?;
        let mut token = None;
        let mut uin = None;
        for (name, _) in url.query_pairs() {
            match name.as_ref() {
                "uin-token" | "uin_token" => {
                    check(token.is_none(), "LOGIN_CHALLENGE_INVALID")?;
                    token = Some(Self::raw_parameter(&url, &name)?);
                }
                "uin" => {
                    let value = parameter(&url, "uin")?
                        .parse::<u32>()
                        .map_err(|_| INVALID)?;
                    check(
                        value == 0 || value == account,
                        "LOGIN_VERIFICATION_ACCOUNT_MISMATCH",
                    )?;
                    uin = Some(value);
                }
                _ => {}
            }
        }
        Ok(Self {
            uin: Some(uin.unwrap_or(if token.is_some() { 0 } else { account })),
            uin_token: token.unwrap_or_default(),
            sig: Self::raw_parameter(&url, "sig")?,
        })
    }

    fn for_method(&self, method: Option<u8>) -> Result<Self> {
        if method == Some(DOWNLINK) {
            return Ok(self.clone());
        }
        fn decode(value: &str) -> Result<String> {
            let text = percent_decode_str(value).decode_utf8().map_err(|_| Error {
                code: "LOGIN_CHALLENGE_INVALID",
            })?;
            check(
                !text.chars().any(char::is_control),
                "LOGIN_CHALLENGE_INVALID",
            )?;
            Ok(text.into_owned())
        }
        let read = |value: &str| {
            if method.is_some() && value.contains('+') {
                decode(&Zeroizing::new(value.replace('+', " ")))
            } else {
                decode(value)
            }
        };
        let sig = Zeroizing::new(read(&self.sig)?);
        Ok(Self {
            uin: self.uin,
            uin_token: read(&self.uin_token)?,
            sig: decode(&sig)?,
        })
    }

    fn has_url_escapes(&self) -> bool {
        self.sig.contains(['%', '+']) || self.uin_token.contains(['%', '+'])
    }
}

#[derive(Serialize)]
#[serde(untagged)]
enum Signature<'a> {
    Mobile(LoginSig),
    Desktop { uin: u32, sig: &'a str },
}

#[derive(Serialize)]
struct Message<'a> {
    busi_type: u8,
    scene_type: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    login_time: Option<u64>,
    login_sig: Signature<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    device: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    verify_type: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    verify_uin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sign: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<&'a str>,
}

#[derive(Deserialize, Default, zeroize::Zeroize)]
struct Status {
    #[serde(deserialize_with = "reply_state")]
    state: u32,
    #[serde(default)]
    code: u64,
    prompt: Option<String>,
    title: Option<String>,
}

fn reply_state<'de, D: serde::Deserializer<'de>>(input: D) -> std::result::Result<u32, D::Error> {
    match u32::deserialize(input)? {
        state @ (1 | 2) => Ok(state),
        _ => Err(serde::de::Error::custom("invalid verification state")),
    }
}

impl Status {
    fn message(&self) -> Option<String> {
        [self.prompt.as_deref(), self.title.as_deref()]
            .into_iter()
            .flatten()
            .find_map(safe_message)
    }

    fn prompt_kind(&self, message: Option<&str>) -> &'static str {
        match message {
            Some(
                "请求失败，请稍后重试或选择其他验证方式"
                | "请求失败，请稍后重试或选择其他验证方式。",
            ) => "request_failed",
            Some(_) => "available",
            None if [self.prompt.as_deref(), self.title.as_deref()]
                .into_iter()
                .flatten()
                .any(|text| !text.trim().is_empty()) =>
            {
                "filtered"
            }
            None => "absent",
        }
    }
}

#[derive(Default, Deserialize, zeroize::Zeroize)]
#[serde(default)]
struct Phone {
    phone: String,
    sign: String,
}

fn phone_info<'de, D: serde::Deserializer<'de>>(input: D) -> std::result::Result<Phone, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Info {
        Details(Phone),
        Hint(String),
    }
    Ok(match Info::deserialize(input)? {
        Info::Details(details) => details,
        Info::Hint(phone) => Phone {
            phone,
            ..Phone::default()
        },
    })
}

#[derive(Default, Deserialize, zeroize::Zeroize)]
#[serde(default)]
struct Data {
    result: Status,
    verify_list: Vec<u32>,
    verify_url: String,
    #[serde(deserialize_with = "phone_info")]
    sms_phone: Phone,
    masked_phone: String,
    send_to: String,
    sms: String,
    sign: String,
    verify_sign: String,
    verify_status: Option<u8>,
    resend_interval: Option<u64>,
    #[serde(alias = "ret_code")]
    retcode: i64,
    #[serde(alias = "uinInfoList")]
    #[zeroize(skip)]
    uin_info_list: Vec<Value>,
    #[serde(alias = "loginContext")]
    #[zeroize(skip)]
    login_context: Value,
}

#[derive(Default)]
struct LoginContext {
    cookie: Option<Zeroizing<Vec<u8>>>,
    encrypt_uin: Option<Zeroizing<Vec<u8>>>,
}

#[derive(Deserialize)]
struct Response {
    #[serde(alias = "ret_code")]
    retcode: Option<i64>,
    data: Option<Data>,
    #[serde(flatten)]
    direct: Data,
}

fn valid_text(value: &str, max: usize) -> bool {
    !value.trim().is_empty()
        && value.len() <= max
        && !value.chars().any(|ch| {
            ch.is_control() || matches!(ch, '\u{00ad}' | '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        })
}

// The desktop web callback runs atob before passing newDeviceLoginSig to
// the native binding. Preserve the decoded bytes, including NULs and high bits.
fn desktop_proof(value: &str) -> Result<Zeroizing<Vec<u8>>> {
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};

    let engine = if value.ends_with('=') {
        STANDARD
    } else {
        STANDARD_NO_PAD
    };
    let mut bytes = Zeroizing::new(Vec::with_capacity(value.len()));
    engine.decode_vec(value, &mut bytes).map_err(|_| INVALID)?;
    check(!bytes.is_empty(), INVALID.code)?;
    Ok(bytes)
}

fn shape(value: &Value, depth: usize) -> String {
    if depth > 4 {
        return "…".into();
    }
    match value {
        Value::Object(fields) => {
            let mut out = String::from("{");
            for (index, (name, value)) in fields.iter().enumerate() {
                if index >= 32 {
                    out.push_str(",…");
                    break;
                }
                if index != 0 {
                    out.push(',');
                }
                // JSON object keys can also contain account data. Only log
                // the fixed schema names used by the verification service.
                out.push_str(match name.as_str() {
                    "data" | "result" | "state" | "code" | "retcode" | "ret_code" | "prompt"
                    | "title" | "verify_list" | "verify_url" | "verify_status" | "verify_sign"
                    | "sms_phone" | "phone" | "masked_phone" | "sms" | "send_to" | "sign"
                    | "resend_interval" | "uin_info_list" | "uinInfoList" | "uin_info"
                    | "uinInfo" | "login_context" | "loginContext" | "cookie" | "login_cookie"
                    | "loginCookie" | "encrypt_uin" | "encryptUin" | "uin" | "account"
                    | "mask_uin" | "maskUin" => name,
                    _ => "?",
                });
                out.push(':');
                out.push_str(&shape(value, depth + 1));
            }
            out.push('}');
            out
        }
        Value::Array(items) => {
            let mut out = String::from("[");
            if let Some(first) = items.first() {
                out.push_str(&shape(first, depth + 1));
            }
            if items.len() > 1 {
                out.push(';');
                out.push_str(&items.len().to_string());
            }
            out.push(']');
            out
        }
        Value::String(text) => format!("s{}", text.len()),
        Value::Number(_) => "n".into(),
        Value::Bool(_) => "b".into(),
        Value::Null => "0".into(),
    }
}

fn safe_message(raw: &str) -> Option<String> {
    if !valid_text(raw, 512) || raw.chars().count() > 128 {
        return None;
    }
    let mut message = String::new();
    let mut chars = raw.trim().chars().peekable();
    let mut has_text = false;
    while let Some(ch) = chars.next() {
        match ch {
            '\u{4e00}'..='\u{9fff}' => {
                message.push(ch);
                has_text = true;
            }
            'Q' if chars.next_if_eq(&'Q').is_some() => message.push_str("QQ"),
            '0'..='9' | '０'..='９' | '*' | '+' | '-' => {
                if !message.ends_with('…') {
                    message.push('…');
                }
            }
            _ if " ，。！？、：；（）《》“”【】…,.!?()".contains(ch) => {
                message.push(ch)
            }
            _ => return None,
        }
    }
    has_text.then_some(message)
}

fn masked_phone(raw: &str) -> Option<String> {
    if !valid_text(raw, 40)
        || !raw
            .bytes()
            .all(|byte| byte.is_ascii_digit() || b"+*- ".contains(&byte))
    {
        return None;
    }
    let digits: String = raw.chars().filter(char::is_ascii_digit).collect();
    if raw.contains('*') && (1..=7).contains(&digits.len()) {
        return Some(raw.to_owned());
    }
    (digits.len() >= 7).then(|| format!("****{}", &digits[digits.len() - 4..]))
}

impl Data {
    fn decode_blob(value: &Value) -> Option<Zeroizing<Vec<u8>>> {
        match value {
            Value::String(raw) => {
                let text = raw.trim();
                if text.is_empty() || text.len() > 65536 {
                    return None;
                }
                for engine in [
                    &base64::engine::general_purpose::STANDARD,
                    &base64::engine::general_purpose::URL_SAFE,
                    &base64::engine::general_purpose::URL_SAFE_NO_PAD,
                ] {
                    if let Ok(bytes) = engine.decode(text) {
                        return Some(Zeroizing::new(bytes));
                    }
                }
                if text.len() % 2 == 0 {
                    if let Ok(bytes) = hex::decode(text) {
                        return Some(Zeroizing::new(bytes));
                    }
                }
                Some(Zeroizing::new(text.as_bytes().to_vec()))
            }
            Value::Array(items) => {
                let mut bytes = Zeroizing::new(Vec::with_capacity(items.len()));
                for item in items {
                    let byte = item.as_u64().filter(|byte| *byte <= 255)?;
                    bytes.push(byte as u8);
                }
                Some(bytes)
            }
            Value::Object(fields) => ["bytes", "data", "value"]
                .into_iter()
                .find_map(|name| fields.get(name))
                .and_then(Self::decode_blob),
            _ => None,
        }
    }

    fn context_from_blob(bytes: &[u8]) -> Option<LoginContext> {
        let fields = codec::decode(bytes, 32).ok()?;
        let cookie = codec::blob(&fields, 1)
            .ok()
            .flatten()
            .filter(|value| !value.is_empty() && value.len() <= 32768)
            .map(|value| Zeroizing::new(value.to_vec()));
        let encrypt_uin = codec::blob(&fields, 4)
            .ok()
            .flatten()
            .filter(|value| !value.is_empty() && value.len() <= 4096)
            .map(|value| Zeroizing::new(value.to_vec()));
        (cookie.is_some() || encrypt_uin.is_some()).then_some(LoginContext {
            cookie,
            encrypt_uin,
        })
    }

    fn context_from_json(fields: &serde_json::Map<String, Value>) -> Option<LoginContext> {
        let mut context = LoginContext::default();
        for name in ["encrypt_uin", "encryptUin"] {
            if let Some(value) = fields.get(name) {
                context.encrypt_uin = Self::decode_blob(value);
                if context.encrypt_uin.is_some() {
                    break;
                }
            }
        }
        for name in ["cookie", "login_cookie", "loginCookie"] {
            if let Some(value) = fields.get(name) {
                context.cookie = Self::decode_blob(value);
                if context.cookie.is_some() {
                    break;
                }
            }
        }
        if context.cookie.is_none() && context.encrypt_uin.is_none() {
            for name in ["uin_info", "uinInfo", "login_context", "loginContext"] {
                let Some(value) = fields.get(name) else {
                    continue;
                };
                let nested = match value {
                    Value::Object(fields) => Self::context_from_json(fields),
                    _ => Self::decode_blob(value).and_then(|bytes| Self::context_from_blob(&bytes)),
                };
                if let Some(nested) = nested {
                    return Some(nested);
                }
            }
            return None;
        }
        Some(context)
    }

    fn context_from_item(item: &Value) -> Option<LoginContext> {
        match item {
            Value::Object(fields) => Self::context_from_json(fields),
            _ => Self::decode_blob(item).and_then(|bytes| Self::context_from_blob(&bytes)),
        }
    }

    fn mask_matches(mask: &str, uin: u32) -> bool {
        let mask = mask.trim();
        let account = uin.to_string();
        if mask.chars().all(|ch| ch.is_ascii_digit()) {
            return mask == account;
        }
        let parts: Vec<&str> = mask
            .split('*')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        !parts.is_empty()
            && parts
                .first()
                .is_some_and(|prefix| account.starts_with(prefix))
            && parts.last().is_some_and(|suffix| account.ends_with(suffix))
    }

    fn context(&self, uin: u32) -> Option<LoginContext> {
        let direct = match &self.login_context {
            Value::Null => None,
            Value::Object(fields) => Self::context_from_json(fields),
            value => Self::decode_blob(value).and_then(|bytes| Self::context_from_blob(&bytes)),
        };
        if direct.is_some() {
            return direct;
        }
        let mut single = None;
        for item in &self.uin_info_list {
            let parsed = Self::context_from_item(item);
            let mask = item
                .get("mask_uin")
                .or_else(|| item.get("maskUin"))
                .and_then(Value::as_str);
            let direct = item
                .get("uin")
                .or_else(|| item.get("account"))
                .and_then(|value| {
                    value
                        .as_u64()
                        .and_then(|value| u32::try_from(value).ok())
                        .or_else(|| value.as_str()?.parse().ok())
                });
            let matches =
                direct == Some(uin) || mask.is_some_and(|mask| Self::mask_matches(mask, uin));
            if matches {
                if let Some(context) = parsed {
                    return Some(context);
                }
            } else if direct.is_some() || mask.is_some() {
                continue;
            }
            if single.is_none() {
                single = parsed;
            }
        }
        (self.uin_info_list.len() == 1).then_some(single).flatten()
    }

    fn parse(bytes: &[u8], operation: Operation) -> Result<Zeroizing<Self>> {
        let reply = serde_json::from_slice::<Response>(bytes).map_err(|_| INVALID)?;
        check(reply.retcode.unwrap_or_default() == 0, "LOGIN_SMS_REFUSED")?;
        let data = if let Some(data) = reply.data {
            check(
                reply.retcode.is_some() && reply.direct.result.state == 0,
                INVALID.code,
            )?;
            data
        } else {
            reply.direct
        };
        let data = Zeroizing::new(data);
        check(data.retcode == 0, "LOGIN_SMS_REFUSED")?;
        check(
            data.result.state != 0
                || (operation == Operation::QueryMethod
                    && !data.verify_list.is_empty()
                    && !data.verify_url.is_empty()),
            INVALID.code,
        )?;
        Ok(data)
    }

    fn resend_at(&self) -> Result<u64> {
        let delay = self.resend_interval.unwrap_or(60).clamp(1, 180);
        Ok((core::clock_micros()? / 1000).saturating_add(delay * 1000))
    }

    fn uplink(
        &self,
        phone: Option<String>,
        retry_at: u64,
        message: Option<String>,
    ) -> Result<Prompt> {
        let digits = self.send_to.strip_prefix('+').unwrap_or(&self.send_to);
        check(
            (3..=32).contains(&digits.len())
                && digits.bytes().all(|byte| byte.is_ascii_digit())
                && valid_text(&self.sms, 4096),
            INVALID.code,
        )?;
        Ok(Prompt::UplinkSms {
            phone_num: masked_phone(&self.masked_phone).or(phone),
            send_to: self.send_to.clone(),
            sms: self.sms.clone(),
            retry_at,
            message,
        })
    }
}

struct VerificationSession {
    identity: Identity,
    channel: Channel,
    expires_at: u64,
    stage: &'static str,
}

impl VerificationSession {
    fn ensure_current(&self) -> Result<()> {
        check(
            core::clock_micros()? / 1000 < self.expires_at,
            "LOGIN_CHALLENGE_EXPIRED",
        )
    }

    async fn request(
        &mut self,
        attempt: &mut Attempt<'_>,
        operation: Operation,
        method: Option<u8>,
        sign: Option<&str>,
        code: Option<&str>,
    ) -> Result<Zeroizing<Data>> {
        self.ensure_current()?;
        let (busi_type, scene_type, login_sig) = match &self.identity {
            Identity::Mobile(sig) => (7, 9, Signature::Mobile(sig.for_method(method)?)),
            Identity::Desktop(sig) => (
                1,
                3,
                Signature::Desktop {
                    uin: attempt.uin,
                    sig,
                },
            ),
        };
        let message = Message {
            busi_type,
            scene_type,
            login_time: (operation == Operation::QueryMethod).then_some(attempt.started),
            login_sig,
            device: (operation == Operation::Query).then(|| json!({})),
            verify_type: method,
            verify_uin: (operation == Operation::VerifyUin).then(|| attempt.uin.to_string()),
            sign,
            code,
        };
        let clear = Zeroizing::new(serde_json::to_vec(&message).map_err(|_| INVALID)?);
        drop(message);
        let body = self.channel.encode(operation, &clear)?;
        drop(clear);
        let (stage, command, _) = operation.request();
        self.stage = stage;
        let data = match attempt.send(stage, command, &body).await {
            Ok(wire) => self
                .channel
                .decode(operation, &wire)
                .map_err(|error| match error.code {
                    "LOGIN_CHALLENGE_EXPIRED" | "LOGIN_SMS_REFUSED" => error,
                    _ => INVALID,
                })
                .and_then(|clear| {
                    if let Ok(value) = serde_json::from_slice::<Value>(&clear) {
                        attempt.ui.events.publish(
                            "login-sms-shape",
                            json!({
                                "code":"LOGIN_SMS_SHAPE",
                                "operation":stage,
                                "shape":shape(&value, 0),
                            }),
                        );
                    }
                    Data::parse(&clear, operation)
                }),
            Err(Error {
                code: "LOGIN_SSO_REJECTED",
            }) => Err(Error {
                code: "LOGIN_SMS_REFUSED",
            }),
            Err(error) => return Err(error),
        };
        attempt
            .signer
            .login_completed(json!({"kind":"verification_progress"}))
            .await?;
        self.ensure_current()?;
        let data = data?;
        if let Some(expires) = self.channel.expires_at() {
            self.expires_at = self.expires_at.min(expires);
        }
        Ok(data)
    }

    async fn exchange(
        &mut self,
        attempt: &mut Attempt<'_>,
        operation: Operation,
        method: Option<u8>,
        sign: Option<&str>,
        code: Option<&str>,
    ) -> Result<Option<Zeroizing<Data>>> {
        loop {
            let data = self.request(attempt, operation, method, sign, code).await?;
            let remote = data.result.code;
            if operation == Operation::QueryMethod && data.result.state == 0 {
                return Ok(Some(data));
            }
            if data.result.state == 1
                && remote != BREAK
                && !(matches!(operation, Operation::Check | Operation::CheckType)
                    && remote == CONTINUE)
            {
                return Ok(Some(data));
            }
            if operation == Operation::Check
                && data.result.state == 2
                && matches!(
                    (method, remote),
                    (_, RETRYABLE)
                        | (Some(DOWNLINK), 150022006 | 150022026)
                        | (Some(UPLINK | UIN_UPLINK), 150022048)
                )
            {
                return Ok(Some(data));
            }
            let sms_method = method.and_then(method_name);
            let reason = match remote {
                BREAK => "LOGIN_SMS_INTERRUPTED",
                CONTINUE => "LOGIN_SMS_CONTINUE",
                RETRYABLE => "LOGIN_SMS_RETRYABLE",
                _ => match login::password::rejection(remote) {
                    "LOGIN_PASSWORD_REJECTED" if matches!(method, Some(UPLINK | UIN_UPLINK)) => {
                        "LOGIN_UPLINK_SMS_REJECTED"
                    }
                    "LOGIN_PASSWORD_REJECTED" => "LOGIN_SMS_REFUSED",
                    reason => reason,
                },
            };
            let message = data.result.message();
            let escaped = match &self.identity {
                Identity::Mobile(sig) if method == Some(DOWNLINK) => Some(sig.has_url_escapes()),
                _ => None,
            };
            attempt.ui.events.publish(
                "login-rejected",
                json!({
                    "stage":self.stage,"smsMethod":sms_method,"remoteCode":remote,"code":reason,
                    "remoteState":data.result.state,"smsPrompt":data.result.prompt_kind(message.as_deref()),
                    "smsFlow":self.identity.flow(),"smsUrlEscaped":escaped,
                }),
            );
            if !matches!(remote, CONTINUE | RETRYABLE | BREAK)
                && !matches!(reason, "LOGIN_SMS_REFUSED" | "LOGIN_UPLINK_SMS_REJECTED")
            {
                return Err(Error { code: reason });
            }
            let retry_at = if operation == Operation::Get && remote == RETRYABLE {
                Some(data.resend_at()?).filter(|time| *time < self.expires_at)
            } else {
                None
            };
            let issue = Prompt::SmsIssue {
                stage: self.stage,
                method: sms_method,
                remote_code: remote,
                message,
                retry_at,
            };
            drop(data);
            match attempt.ask_until(issue, None, self.expires_at).await? {
                Answer::Phone => return Ok(None),
                Answer::RetrySms if retry_at.is_some() => continue,
                _ => return Err(INVALID),
            }
        }
    }

    async fn select_method(
        &self,
        attempt: &mut Attempt<'_>,
        phone_num: Option<String>,
        uplink: Option<u8>,
        receive: bool,
    ) -> Result<Option<u8>> {
        let prompt = Prompt::SmsRequest {
            phone_num,
            uplink: uplink.is_some(),
            receive,
        };
        match attempt.ask_until(prompt, None, self.expires_at).await? {
            Answer::RequestUplink if uplink.is_some() => Ok(uplink),
            Answer::SendSms if receive => Ok(Some(DOWNLINK)),
            Answer::Phone => Ok(None),
            _ => Err(INVALID),
        }
    }

    async fn run(&mut self, attempt: &mut Attempt<'_>) -> Result<Outcome> {
        let query = self.identity.query();
        let desktop = query == Operation::QueryMethod;
        let Some(list) = self.exchange(attempt, query, None, None, None).await? else {
            return Ok(Outcome::Phone(None));
        };
        let receive = list.verify_list.contains(&u32::from(DOWNLINK));
        let uplink_type = if list.verify_list.contains(&u32::from(UPLINK)) {
            Some(UPLINK)
        } else if matches!(&self.identity, Identity::Mobile(sig) if !sig.uin_token.is_empty())
            && list.verify_list.contains(&u32::from(UIN_UPLINK))
        {
            Some(UIN_UPLINK)
        } else {
            None
        };
        let uplink = uplink_type.is_some();
        if !(receive || uplink) || (!desktop && !valid_text(&list.sms_phone.sign, 4096)) {
            return Err(Error {
                code: "LOGIN_SMS_UNAVAILABLE",
            });
        }
        let mut phone_num = masked_phone(&list.sms_phone.phone);
        let single_desktop = desktop && !(receive && uplink);
        let method = if !receive {
            uplink_type.ok_or(INVALID)?
        } else if single_desktop {
            DOWNLINK
        } else {
            let Some(selected) = self
                .select_method(attempt, phone_num.clone(), uplink_type, receive)
                .await?
            else {
                return Ok(Outcome::Phone(None));
            };
            selected
        };
        if method == UIN_UPLINK {
            let prompt = Prompt::VerifyUin {
                expected: attempt.uin,
            };
            match attempt.ask_until(prompt, None, self.expires_at).await? {
                Answer::VerifyUin { .. } => {}
                Answer::Phone => return Ok(Outcome::Phone(None)),
                _ => return Err(INVALID),
            }
            let Identity::Mobile(sig) = &mut self.identity else {
                return Err(INVALID);
            };
            sig.uin = None;
            let Some(result) = self
                .exchange(attempt, Operation::VerifyUin, Some(method), None, None)
                .await?
            else {
                return Ok(Outcome::Phone(None));
            };
            check(result.verify_status != Some(3), "LOGIN_RATE_LIMITED")?;
            check(result.verify_status == Some(1), "LOGIN_SMS_UNAVAILABLE")?;
        }
        let initialized = if desktop {
            self.identity =
                Identity::Desktop(desktop_signature(&list.verify_url, attempt.uin, method)?);
            let Some(checked) = self
                .exchange(attempt, Operation::CheckType, Some(method), None, None)
                .await?
            else {
                return Ok(Outcome::Phone(None));
            };
            check(valid_text(&checked.sms_phone.sign, 4096), INVALID.code)?;
            phone_num = masked_phone(&checked.sms_phone.phone).or(phone_num);
            if single_desktop
                && self
                    .select_method(attempt, phone_num.clone(), uplink_type, receive)
                    .await?
                    .is_none()
            {
                return Ok(Outcome::Phone(None));
            }
            checked
        } else {
            list
        };
        loop {
            let Some(info) = self
                .exchange(
                    attempt,
                    Operation::Get,
                    Some(method),
                    Some(&initialized.sms_phone.sign),
                    None,
                )
                .await?
            else {
                return Ok(Outcome::Phone(None));
            };
            check(valid_text(&info.sign, 4096), INVALID.code)?;
            let resend_at = info.resend_at()?;
            let mut retry_at = 0;
            let mut message = None;
            loop {
                let prompt = if method != DOWNLINK {
                    info.uplink(phone_num.clone(), retry_at, message)?
                } else {
                    Prompt::Sms {
                        phone_num: masked_phone(&info.masked_phone).or_else(|| phone_num.clone()),
                        resend_at,
                        invalid: retry_at != 0,
                        message,
                    }
                };
                let answer = attempt.ask_until(prompt, None, self.expires_at).await?;
                let code = match &answer {
                    Answer::CheckUplink if method != DOWNLINK => None,
                    Answer::Sms { code } if method == DOWNLINK => Some(code.as_str()),
                    Answer::SendSms if method == DOWNLINK => break,
                    Answer::Phone => return Ok(Outcome::Phone(None)),
                    _ => return Err(INVALID),
                };
                let Some(result) = self
                    .exchange(
                        attempt,
                        Operation::Check,
                        Some(method),
                        Some(&info.sign),
                        code,
                    )
                    .await?
                else {
                    return Ok(Outcome::Phone(None));
                };
                if result.result.state == 1 {
                    check(
                        matches!(result.result.code, 0 | 1)
                            && valid_text(&result.verify_sign, 32768),
                        INVALID.code,
                    )?;
                    let verified = if desktop {
                        device::DeviceProof::Succeed(desktop_proof(&result.verify_sign)?)
                    } else {
                        let context = result.context(attempt.uin);
                        attempt.ui.events.publish(
                            "login-sms-context",
                            json!({
                                "code":"LOGIN_SMS_CONTEXT","stage":self.stage,
                                "uinInfoCount":result.uin_info_list.len(),
                                "hasEncryptUin":context.as_ref().is_some_and(|value| value.encrypt_uin.is_some()),
                                "hasCookie":context.as_ref().is_some_and(|value| value.cookie.is_some()),
                            }),
                        );
                        let LoginContext {
                            encrypt_uin,
                            cookie,
                        } = context.unwrap_or_default();
                        device::DeviceProof::Mobile(Proof {
                            verify_sign: Zeroizing::new(result.verify_sign.as_bytes().to_vec()),
                            encrypt_uin,
                            cookie,
                        })
                    };
                    let proof_bytes = match &verified {
                        device::DeviceProof::Succeed(bytes) => Some(bytes.len()),
                        device::DeviceProof::Mobile(_) => None,
                    };
                    attempt.ui.events.publish(
                        "login-sms-verified",
                        json!({
                            "code":"LOGIN_SMS_VERIFIED","stage":self.stage,
                            "smsFlow":self.identity.flow(),"smsMethod":method_name(method),
                            "remoteCode":result.result.code,"remoteState":result.result.state,
                            "proofBytes":proof_bytes,
                        }),
                    );
                    return Ok(Outcome::Passed(verified));
                }
                message = result.result.message();
                retry_at = core::clock_micros()? / 1000 + 5_000;
            }
        }
    }
}

impl Attempt<'_> {
    pub(super) async fn verify_sms(
        &mut self,
        source: Source<'_>,
        expires_at: &mut u64,
    ) -> Result<Outcome> {
        let identity = match source {
            Source::Mobile(url) => Identity::Mobile(LoginSig::parse(url, self.uin)?),
            Source::Desktop(sig) => {
                check(valid_text(sig, 4096), "LOGIN_CHALLENGE_INVALID")?;
                Identity::Desktop(Zeroizing::new(sig.to_owned()))
            }
        };
        let mut session = VerificationSession {
            stage: identity.query().request().0,
            identity,
            channel: Channel::new()?,
            expires_at: *expires_at,
        };
        let outcome = session.run(self).await;
        *expires_at = session.expires_at;
        match outcome {
            Err(error)
                if matches!(
                    error.code,
                    "LOGIN_SMS_UNAVAILABLE"
                        | "LOGIN_SMS_REFUSED"
                        | "LOGIN_SMS_RESPONSE_INVALID"
                        | "LOGIN_COOKIE_INVALID"
                        | "LOGIN_UPLINK_SMS_REJECTED"
                ) =>
            {
                self.ui.events.publish(
                    "login-phone-fallback",
                    json!({"stage":session.stage,"code":error.code,"smsFlow":session.identity.flow()}),
                );
                Ok(Outcome::Phone(Some(error.code)))
            }
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::codec::{bytes, uint};

    #[test]
    fn desktop_page_is_bound_to_the_account_scene_and_selected_method() {
        let link = "https://accounts.qq.com/safe/nt/verify?uin=12345678&sig=abc%2B+%2F%3D";
        let valid = format!("{link}&type=4&login_type=3");
        assert_eq!(
            desktop_signature(&valid, 12345678, DOWNLINK)
                .unwrap()
                .as_str(),
            "abc++/="
        );
        assert!(desktop_signature(&valid, 12345679, DOWNLINK).is_err());
        assert!(desktop_signature(&valid, 12345678, UPLINK).is_err());
        for invalid in [
            link.replace("https://", "http://"),
            link.replace("accounts.qq.com", "other.qq.com"),
            link.replace("nt/verify", "verify"),
            format!("{link}&login_type=4"),
            format!("{link}&type=4&type=3"),
            format!("{link}&sig=other"),
            format!("{link}&uin=12345678"),
            format!("{link}#fragment"),
            format!("{link}%FF"),
        ] {
            assert!(desktop_signature(&invalid, 12345678, DOWNLINK).is_err());
        }
    }

    #[test]
    fn only_method_discovery_accepts_unwrapped_metadata_without_a_verification_result() {
        let mut reply = json!({
            "verify_list":[4],
            "verify_url":"https://accounts.qq.com/safe/nt/verify?uin=12345678&sig=fixture",
            "sms_phone":"138****1234"
        });
        let bytes = serde_json::to_vec(&reply).unwrap();
        let list = Data::parse(&bytes, Operation::QueryMethod).unwrap();
        assert_eq!(list.sms_phone.phone, "138****1234");
        assert_eq!(list.result.state, 0);
        for operation in [
            Operation::Query,
            Operation::CheckType,
            Operation::Get,
            Operation::Check,
        ] {
            assert!(Data::parse(&bytes, operation).is_err());
        }
        reply["result"] = json!({"state":0});
        assert!(Data::parse(&serde_json::to_vec(&reply).unwrap(), Operation::QueryMethod).is_err());
        for rejected in [
            json!({"ret_code":4,"data":{"result":{"state":1}}}),
            json!({"ret_code":0,"data":{"ret_code":4,"result":{"state":1}}}),
            json!({"ret_code":0,"retcode":0,"data":{"result":{"state":1}}}),
        ] {
            let wire = serde_json::to_vec(&rejected).unwrap();
            assert!(Data::parse(&wire, Operation::CheckType).is_err());
        }
    }

    #[test]
    fn sms_login_fields_match_the_selected_page_and_preserve_literal_plus() {
        for name in ["uin-token", "uin_token"] {
            let value = "a%252Bb%2Fplus+end%3D";
            let link = format!("https://accounts.qq.com/safe/verify?{name}={value}&sig={value}");
            let raw = LoginSig::parse(&link, 12345678).unwrap();
            assert!(raw.has_url_escapes());
            let query = raw.for_method(None).unwrap();
            assert_eq!(query.sig, "a+b/plus+end=");
            assert_eq!(query.uin_token, "a%2Bb/plus+end=");
            let receive = raw.for_method(Some(DOWNLINK)).unwrap();
            assert_eq!(receive.sig, value);
            assert_eq!(receive.uin_token, value);
            for method in [UPLINK, UIN_UPLINK] {
                let uplink = raw.for_method(Some(method)).unwrap();
                assert_eq!(uplink.sig, "a+b/plus end=");
                assert_eq!(uplink.uin_token, "a%2Bb/plus end=");
            }
        }
    }

    #[test]
    fn sms_url_fields_reject_ambiguous_names_and_invalid_decoded_text() {
        for query in [
            "sig=one&sig=two",
            "sig=one&%73ig=two",
            "sig=one&uin-token=one&uin_token=two",
            "sig=%0A",
            "sig=%250D",
            "sig=%FF",
        ] {
            let link = format!("https://accounts.qq.com/safe/verify?{query}");
            assert!(
                LoginSig::parse(&link, 12345678)
                    .and_then(|raw| raw.for_method(None))
                    .is_err()
            );
        }
    }

    #[test]
    fn sms_messages_are_short_plain_text_without_numbers_or_credentials() {
        assert_eq!(
            safe_message("请用手机 QQ 验证，绑定号码为 +86-138****5678。").as_deref(),
            Some("请用手机 QQ 验证，绑定号码为 …。")
        );
        for unsafe_text in [
            "https://accounts.qq.com/safe/verify?sig=secret",
            "验证失败，签名token123",
            "请重新登录\n验证成功",
            "请\u{202e}重试",
            "<b>验证失败</b>",
            "１２３４５６",
            "123456",
            &"请".repeat(129),
        ] {
            assert_eq!(safe_message(unsafe_text), None);
        }
        let status = Status {
            prompt: Some("请访问 https://example.invalid".into()),
            title: Some("请稍后重试".into()),
            ..Status::default()
        };
        assert_eq!(status.message().as_deref(), Some("请稍后重试"));
        assert_eq!(status.prompt_kind(status.message().as_deref()), "available");
        let filtered = Status {
            title: None,
            ..status
        };
        assert_eq!(
            filtered.prompt_kind(filtered.message().as_deref()),
            "filtered"
        );
        assert_eq!(Status::default().prompt_kind(None), "absent");
    }

    #[test]
    fn untrusted_numbers_and_invisible_commands_are_not_copyable() {
        let mut data = Data {
            sms: "0007".into(),
            ..Data::default()
        };
        for number in [
            "",
            "12",
            "+",
            "+123#456",
            "123;456",
            "123?body=text",
            "12\n34",
            "１２３",
            &"1".repeat(33),
        ] {
            data.send_to = number.to_owned();
            assert!(data.uplink(None, 0, None).is_err());
        }
        data.send_to = "+001234".into();
        for message in [
            "",
            "  ",
            "\u{202e}123",
            "1\n2",
            "1\u{200b}2",
            "\u{feff}",
            &"x".repeat(4097),
        ] {
            data.sms = message.to_owned();
            assert!(data.uplink(None, 0, None).is_err());
        }
        data.sms = "0012 +&测".into();
        assert!(data.uplink(None, 0, None).is_ok());
        assert_eq!(masked_phone("+86 13812345678").as_deref(), Some("****5678"));
        assert_eq!(masked_phone("13812345678*").as_deref(), Some("****5678"));
        assert!(masked_phone("untrusted").is_none());
    }

    #[test]
    fn desktop_sms_decodes_base64_once_and_rejects_invalid_input() {
        assert!(desktop_proof("AP+A").unwrap().as_slice() == [0, 255, 128]);
        assert!(desktop_proof("WVdKag==").unwrap().as_slice() == b"YWJj");
        assert!(desktop_proof("AAE").unwrap().as_slice() == [0, 1]);
        // An initial "0x" can also be two legitimate Base64 characters.
        assert!(desktop_proof("0xAA").unwrap().as_slice() == [211, 16, 0]);
        for malformed in ["", "A", "AA=A", "%2F", "login-proof", "0x00ff!"] {
            assert!(desktop_proof(malformed).is_err());
        }
    }

    #[test]
    fn sms_diagnostics_hide_unknown_keys_and_all_values() {
        let input = json!({"data":{"private-key":"private-value","verify_sign":"sample"}});
        assert_eq!(shape(&input, 0), "{data:{?:s13,verify_sign:s6}}");
    }

    #[test]
    fn sms_replies_require_one_unambiguous_result() {
        for body in [
            json!({}),
            json!({"result":{"state":0}}),
            json!({"retcode":1,"result":{"state":1}}),
            json!({"retcode":0,"data":{"retcode":1,"result":{"state":1}}}),
            json!({"retcode":0,"result":{"state":1},"data":{"result":{"state":2}}}),
            json!({"retcode":0,"data":"invalid","result":{"state":1}}),
        ] {
            assert!(Data::parse(&serde_json::to_vec(&body).unwrap(), Operation::Get).is_err());
        }
    }

    #[test]
    fn login_context_supplies_encrypt_uin_and_cookie_for_the_salt_request() {
        let blob = [
            bytes(1, b"login-cookie"),
            uint(2, 1),
            bytes(3, b"a1-signature"),
            bytes(4, b"encrypted-uin"),
        ]
        .concat();
        let value = json!({
            "uin_info_list": [{
                "uin_info": base64::engine::general_purpose::STANDARD.encode(&blob),
                "mask_uin": "320****001",
            }]
        });
        let data: Data = serde_json::from_value(value).unwrap();
        let context = data.context(3_200_000_001).unwrap();
        assert_eq!(
            context.cookie.as_ref().map(|value| value.as_slice()),
            Some(&b"login-cookie"[..])
        );
        assert_eq!(
            context.encrypt_uin.as_ref().map(|value| value.as_slice()),
            Some(&b"encrypted-uin"[..])
        );
        assert!(data.context(3_200_000_002).is_none());
    }

    #[test]
    fn login_context_accepts_direct_encrypt_uin_fields() {
        let data: Data = serde_json::from_value(json!({
            "uinInfoList": [{
                "encryptUin": base64::engine::general_purpose::STANDARD.encode(b"direct-uin"),
                "cookie": base64::engine::general_purpose::STANDARD.encode(b"direct-cookie"),
            }]
        }))
        .unwrap();
        let context = data.context(12345678).unwrap();
        assert_eq!(
            context.encrypt_uin.as_ref().map(|value| value.as_slice()),
            Some(&b"direct-uin"[..])
        );
        assert_eq!(
            context.cookie.as_ref().map(|value| value.as_slice()),
            Some(&b"direct-cookie"[..])
        );
    }
}
