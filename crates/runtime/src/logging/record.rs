//! Public log DTOs contain summaries and allowlisted diagnostics, never wire objects.
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::{borrow::Cow, collections::BTreeMap};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogRecord {
    pub event_id: String,
    pub time: String,
    pub instance_id: String,
    pub account: u64,
    pub account_name: String,
    pub level: &'static str,
    pub category: &'static str,
    pub operation: String,
    pub direction: &'static str,
    pub kind: &'static str,
    pub chat_type: String,
    pub chat_id: u64,
    pub chat_name: String,
    pub sender_id: u64,
    pub sender_name: String,
    pub summary: String,
    pub content: Option<String>,
    pub code: String,
    pub hint: Option<Cow<'static, str>>,
    pub request_id: String,
    pub parent_request_id: String,
    pub duration_ms: Option<u64>,
    pub repeat_count: u64,
    pub details: Map<String, Value>,
}

pub fn text(value: &Value, key: &str) -> String {
    value[key].as_str().map(str::to_owned).unwrap_or_default()
}
pub fn number(value: &Value, key: &str) -> u64 {
    value[key]
        .as_u64()
        .or_else(|| value[key].as_str()?.parse().ok())
        .unwrap_or(0)
}
pub fn single_line(value: &str, limit: usize) -> String {
    let mut out = String::new();
    for (i, c) in value.chars().enumerate() {
        if i == limit {
            out.push('…');
            break;
        }
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control()
                || matches!(c, '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') =>
            {
                out.extend(c.escape_unicode())
            }
            c => out.push(c),
        }
    }
    out
}
pub fn timestamp(at: u64) -> String {
    time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(at) * 1_000_000)
        .ok()
        .and_then(|v| {
            v.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_default()
}
pub fn hint(code: &str) -> Option<&'static str> {
    match code {
        "SIGNING_SERVER_DISCONNECTED" => Some("检查签名服务是否运行以及网络是否可达。"),
        "SIGNING_HTTP_OUTCOME_UNKNOWN" => Some("签名服务的执行结果尚未确认，等待原请求核对结果。"),
        "SIGNING_CONTEXT_EXPIRED" => Some("签名会话已过期，正在尝试恢复。"),
        "SIGNING_REMOTE_REJECTED" => {
            Some("根据时间、操作和签名服务请求 ID，在 Tong.sign 日志中核对拒绝原因。")
        }
        "SIGNING_DEVICE_BUSY" => Some("停止使用同一设备的旧实例，或等待签名服务释放设备。"),
        "SIGNING_DEVICE_STORE_BUSY" | "SIGNING_STORE_ERROR" => {
            Some("检查签名服务的设备存储、权限和占用情况。")
        }
        "SIGNING_QUOTA_REQUIRED" | "SIGNING_QUOTA_EXCEEDED" => {
            Some("请在 Tong.sign 用户页面核对账号额度和绑定。")
        }
        "SIGNING_UNAUTHORIZED" => Some("检查签名服务地址和访问密钥。"),
        "SIGNING_IDENTITY_MISMATCH" => Some("核对登录账号与签名设备绑定的账号是否一致。"),
        "SIGNING_GENERATION_MISMATCH"
        | "SIGNING_PENDING_REQUEST"
        | "SIGNING_LOGIN_STATE"
        | "SIGNING_LOGIN_REQUIRED" => Some("请对照签名服务日志检查同一会话的操作顺序。"),
        "LOGIN_CHALLENGE_EXPIRED" => Some("获取最新验证或重新登录。"),
        "QR_EXPIRED" | "QR_UNAVAILABLE" => Some("重新获取二维码并完成扫码确认。"),
        "LOGIN_QR_REQUIRED" | "TONG_SIGN_FRESH_QR_REQUIRED" => Some("在账号页面重新扫码登录。"),
        "LOGIN_NEW_DEVICE_SYSTEM_FAILED" | "LOGIN_SYSTEM_FAILED" => {
            Some("QQ 返回系统错误（140022002），请稍后重试或改用扫码登录。")
        }
        "SSO_AUTHENTICATION_MISMATCH" => {
            Some("登录态未通过认证，请在账号页面选择“重新扫码登录”，使用原 QQ 账号扫码确认。")
        }
        "ACCOUNT_OFFLINE" | "ONLINE_STATE" => Some("等待账号上线后再执行此操作。"),
        "WEB_DOMAIN_DENIED" => {
            Some("QQ 拒绝签发该域名票据（1003: domain no permission），其他域名不受影响。")
        }
        "CONNECT_FAILED" | "CONNECT_TIMEOUT" => Some("检查 QQ 服务器连接和网络状态。"),
        "REQUEST_TIMEOUT" => Some("请求未及时返回；发送结果未知时先核实消息，避免重复发送。"),
        "ONEBOT_WS_WRITE_TIMEOUT" | "ONEBOT_WS_EVENT_GAP" => {
            Some("检查机器人应用是否持续读取 WebSocket 数据，以及网络是否拥塞。")
        }
        _ => None,
    }
}
fn state_summary(state: &str) -> &str {
    match state {
        "restoring" => "正在恢复登录态",
        "fetching-qr" => "正在生成二维码",
        "waiting-for-scan" => "等待扫码",
        "waiting-for-confirmation" => "已扫码，等待手机确认",
        "waiting-for-captcha" => "等待人机验证",
        "waiting-for-device-choice" => "等待选择新设备验证方式",
        "waiting-for-uplink-sms" => "等待用户用绑定手机发送短信",
        "waiting-for-sms-request" => "等待用户选择短信验证方式",
        "waiting-for-sms-action" => "短信验证未完成，等待用户选择下一步",
        "waiting-for-verify-uin" => "等待用户核对登录 QQ 号",
        "waiting-for-sms" => "等待短信验证码",
        "waiting-for-device" => "等待 QQ 新设备验证",
        "authenticating" => "正在登录认证",
        "tickets-issued" => "登录凭据已签发",
        "connecting" => "正在连接 QQ 服务器",
        "registering" => "正在注册上线",
        "registered-awaiting-heartbeat" => "注册成功，等待心跳确认",
        "online-verified" => "账号已上线",
        "reconnecting" => "连接中断，正在重连",
        "restoring-signature" => "正在恢复签名服务",
        "stopped" => "账号已停止",
        "connected" => "连接已建立",
        "disconnected" => "连接已断开",
        "listening" => "已开始监听",
        _ => state,
    }
}

impl LogRecord {
    pub(crate) fn from_event(event: &crate::Event) -> Option<Self> {
        let d = &event.data;
        let mut log = Self {
            event_id: event.id.clone(),
            time: timestamp(event.at),
            instance_id: text(d, "accountId"),
            account: number(d, "uin"),
            account_name: single_line(&text(d, "accountName"), 80),
            level: "INFO",
            category: "system",
            operation: event.kind.clone(),
            direction: "system",
            kind: "lifecycle",
            chat_type: String::new(),
            chat_id: 0,
            chat_name: String::new(),
            sender_id: 0,
            sender_name: String::new(),
            summary: String::new(),
            content: None,
            code: text(d, "code"),
            hint: None,
            request_id: text(d, "requestId"),
            parent_request_id: text(d, "parentRequestId"),
            duration_ms: d["durationMs"].as_u64(),
            repeat_count: 0,
            details: Map::new(),
        };
        match event.kind.as_str() {
            "message" => {
                log.category = "message";
                log.kind = "message";
                log.direction = "in";
                log.code = "MESSAGE_RECEIVED".into();
                log.chat_type = text(d, "kind");
                log.chat_id = if log.chat_type == "group" {
                    number(d, "groupUin")
                } else {
                    let sender = number(d, "senderUin");
                    if sender == log.account {
                        number(d, "recipientUin")
                    } else {
                        sender
                    }
                };
                log.chat_name = single_line(&text(d, "groupName"), 80);
                log.sender_id = number(d, "senderUin");
                log.sender_name = single_line(&text(d, "senderName"), 80);
                log.content = d["logContent"].as_str().map(|s| single_line(s, 1400));
                log.summary = match d["logSummary"].as_str().or_else(|| d["text"].as_str()) {
                    Some("") => "收到非文本消息".into(),
                    Some(v) => single_line(v, 1000),
                    None => "收到消息（正文未记录）".into(),
                };
                if d["logSummary"].is_null() && d["text"].is_string() && d["completeText"] == false
                {
                    log.summary.push_str("[未解析消息]");
                }
            }
            "message-send" => {
                log.category = "message";
                log.kind = "message";
                log.direction = "out";
                log.chat_type = text(d, "chatType");
                log.chat_id = number(d, "chatId");
                let delivery = text(d, "delivery");
                log.summary = match delivery.as_str() {
                    "server-accepted" => "消息已获服务端确认",
                    "not-sent" => {
                        log.level = "ERROR";
                        "消息未发送"
                    }
                    "server-rejected" => {
                        log.level = "ERROR";
                        "消息被服务端拒绝"
                    }
                    _ => {
                        log.level = "WARN";
                        "消息发送结果未知，请先核实，避免重复发送"
                    }
                }
                .into();
                if let Some(content) = d["text"].as_str().filter(|v| !v.is_empty()) {
                    log.summary
                        .push_str(&format!("：{}", single_line(content, 1000)));
                }
            }
            "login-sms-failed" => {
                log.category = "login";
                log.summary = match log.code.as_str() {
                    "LOGIN_SMS_UNAVAILABLE" => "本次没有可用的短信验证方式",
                    "LOGIN_SMS_RESPONSE_INVALID" => "无法确认短信验证回包",
                    _ => "短信验证未完成",
                }
                .into();
            }
            "login-sms-verified" => {
                log.category = "login";
                log.summary = "短信验证已通过，正在继续登录".into();
                if d["smsFlow"] == "nt"
                    && let Some(bytes @ 1..=32768) = d["proofBytes"].as_u64()
                {
                    log.summary.push_str(&format!(" · 续登字段 {bytes} 字节"));
                    log.details.insert("proofBytes".into(), bytes.into());
                }
            }
            "login-sms-context" => {
                log.category = "login";
                log.summary = format!(
                    "短信验证上下文 · uinInfoCount={} · hasEncryptUin={} · hasCookie={}",
                    number(d, "uinInfoCount"),
                    d["hasEncryptUin"].as_bool().unwrap_or(false),
                    d["hasCookie"].as_bool().unwrap_or(false),
                );
            }
            "login-sms-shape" => {
                log.category = "login";
                log.summary = format!(
                    "{} · {}",
                    text(d, "operation"),
                    single_line(&text(d, "shape"), 1200)
                );
            }
            "login-response-invalid" => {
                log.category = "login";
                log.level = "WARN";
                log.summary = match d["stage"].as_str() {
                    Some("new_device") => "新设备续登回包校验失败",
                    Some("unusual_device") => "设备确认后的登录回包校验失败",
                    _ => "密码登录回包校验失败",
                }
                .into();
            }
            "login-rejected" => {
                log.category = "login";
                log.level = "WARN";
                log.summary = match d["stage"].as_str() {
                    _ if log.code == "LOGIN_NEW_DEVICE_SYSTEM_FAILED" => {
                        "QQ 在新设备登录阶段返回系统错误"
                    }
                    _ if log.code == "LOGIN_SYSTEM_FAILED" => "QQ 登录返回系统错误",
                    _ if log.code == "LOGIN_SMS_INTERRUPTED" => "QQ 已中断本次短信验证",
                    _ if log.code == "LOGIN_SMS_CONTINUE" => "QQ 要求进一步验证身份",
                    _ if log.code == "LOGIN_SMS_RETRYABLE" => "QQ 提示短信验证可重试",
                    Some("query_verify_list" | "query_verify_method") => {
                        "QQ 未返回可用的短信验证方式"
                    }
                    Some("check_verify_type") => "QQ 未确认所选短信验证方式",
                    Some("submit_verify_uin") => "QQ 未通过账号核对",
                    Some("get_security_sms") => "QQ 拒绝获取短信验证信息",
                    Some("check_security_sms") => "QQ 未通过短信验证",
                    Some("captcha_continue") => "QQ 拒绝人机验证后的登录请求",
                    Some("new_device" | "unusual_device") => "QQ 拒绝设备确认后的登录请求",
                    _ => "QQ 拒绝密码登录",
                }
                .into();
            }
            "account" | "login" => {
                let state = text(d, "state");
                if state.is_empty() {
                    return None;
                }
                log.category = if matches!(
                    state.as_str(),
                    "connecting" | "reconnecting" | "online-verified" | "stopped"
                ) {
                    "account"
                } else {
                    "login"
                };
                log.summary = state_summary(&state).into();
                if state == "stopped"
                    && !matches!(log.code.as_str(), "ACCOUNT_STOPPED" | "ABORTED" | "")
                {
                    log.level = "ERROR";
                    log.summary = "账号运行失败，已停止".into();
                } else if state == "reconnecting" {
                    log.level = "WARN";
                    if let Some(attempt) = d["attempt"].as_u64() {
                        log.summary = format!(
                            "连接中断，{}s 后第 {attempt}/{} 次重连",
                            number(d, "retryAfterSeconds"),
                            number(d, "maxAttempts")
                        );
                    }
                } else if state == "restoring-signature" && log.code != "SAVED_SESSION_VERIFIED" {
                    log.level = "WARN";
                }
            }
            "signing" | "sign-http" => {
                log.category = "signing";
                let failed = event.kind == "sign-http" || d["outcome"] == "failed";
                log.level = if failed { "WARN" } else { "DEBUG" };
                log.summary = if failed {
                    "签名服务请求失败"
                } else {
                    "签名请求成功"
                }
                .into();
                if let Some(stage) = d["stage"].as_str() {
                    log.summary = match stage {
                        "connect" => "无法连接签名服务",
                        "request" => "签名服务请求未确认",
                        "remote-rejection" => d["reason"].as_str().unwrap_or("签名服务拒绝了请求"),
                        "response-json" => "签名服务响应格式异常",
                        "rate-limited" => "签名服务限制了请求频率",
                        "response-encoding" => "签名服务紧凑响应解码失败",
                        _ => "读取签名服务响应失败",
                    }
                    .into();
                }
            }
            "message-status" => {
                log.category = "protocol";
                let state = text(d, "state");
                log.level = if matches!(
                    state.as_str(),
                    "push-acknowledged"
                        | "push-ack-written"
                        | "roster-cache-invalidated"
                        | "config-push-received"
                        | "group-app-update"
                ) {
                    "DEBUG"
                } else {
                    "WARN"
                };
                log.summary = match state.as_str() {
                    "push-acknowledged" => "消息推送已确认",
                    "push-ack-written" => "推送确认已写出",
                    "push-ack-unconfirmed" => "消息推送确认结果未知",
                    "message-unsupported" => "收到暂不支持的消息类型",
                    "onebot-message-unavailable" => "消息未能转换为 OneBot 事件",
                    "config-push-unapplied" => "服务器配置推送暂未应用",
                    "online-devices-unavailable" => "在线设备列表更新失败",
                    "roster-cache-invalidated" => "联系人资料同步已使缓存失效",
                    "group-app-update" => "收到群应用状态同步通知",
                    "config-push-received" => "服务器配置推送已接收，保留当前接入配置",
                    _ => "消息处理状态更新",
                }
                .into();
                if state == "message-unsupported" {
                    for (key, label) in [
                        ("messageType", "type"),
                        ("messageSubType", "subtype"),
                        ("c2cCommand", "c2c"),
                    ] {
                        if let Some(value) = d[key].as_u64() {
                            log.summary.push_str(&format!(" · {label}={value}"));
                        }
                    }
                    if let Some(operations) = d["noticeOperations"].as_array() {
                        let operations: Vec<_> = operations
                            .iter()
                            .filter_map(Value::as_u64)
                            .take(128)
                            .collect();
                        log.summary
                            .push_str(&format!(" · operations={operations:?}"));
                    }
                    if let Some(shape) = d["pushShape"].as_str() {
                        log.summary
                            .push_str(&format!(" · {}", single_line(shape, 1024)));
                    }
                }
            }
            "request" => {
                log.category = "http";
                let status = number(d, "status");
                if status == 0 {
                    return None;
                }
                log.level = if status >= 500 {
                    "ERROR"
                } else if status >= 400 {
                    "WARN"
                } else if d["method"] == "GET" {
                    "DEBUG"
                } else {
                    "INFO"
                };
                log.summary = format!("{} {} · HTTP {status}", text(d, "method"), text(d, "route"));
            }
            "onebot" => {
                log.category = "onebot";
                log.level = if d["outcome"] == "failed" && d["code"] == "UNKNOWN_ACTION" {
                    "WARN"
                } else if d["outcome"] == "failed" {
                    "ERROR"
                } else if d["state"] == "disconnected" {
                    "WARN"
                } else if d["readOnly"] == true {
                    "DEBUG"
                } else {
                    "INFO"
                };
                log.summary = if let Some(action) = d["action"].as_str() {
                    format!(
                        "OneBot {action} {}",
                        if d["outcome"] == "failed" {
                            "执行失败"
                        } else {
                            "执行完成"
                        }
                    )
                } else {
                    match log.code.as_str() {
                        "ONEBOT_WS_WRITE_TIMEOUT" => "OneBot WebSocket 写入超时，已断开连接".into(),
                        "ONEBOT_WS_EVENT_GAP" => "OneBot WebSocket 事件积压，已断开连接".into(),
                        _ => format!("OneBot {}", state_summary(&text(d, "state"))),
                    }
                };
            }
            "system" => {
                log.summary = text(d, "summary");
                if log.summary.is_empty() {
                    return None;
                }
            }
            "accounts-changed" => {
                log.category = "account";
                log.summary = match log.code.as_str() {
                    "ACCOUNT_CREATED" => "账号实例已创建",
                    "ACCOUNT_DELETED" => "账号实例已移除",
                    "ACCOUNT_IDENTITY_BOUND" => "已绑定 QQ 账号",
                    "ACCOUNT_RENAMED" => "账号名称已更新",
                    "ACCOUNT_LOGGED_OUT" => "账号已退出登录",
                    "ACCOUNT_IMPORTED" => "账号登录态已导入",
                    "ACCOUNT_EXPORTED" => "账号已停止，登录态已导出",
                    "ACCOUNT_LOCAL_RESUMED" => "账号已解除迁移暂停",
                    _ => return None,
                }
                .into();
            }
            _ => return None,
        }
        log.summary = single_line(&log.summary, 1400);
        log.hint = hint(&log.code).map(Cow::Borrowed);
        if event.kind == "sign-http" && log.code == "SIGNING_REMOTE_REJECTED" {
            log.hint = d["diagnosticCode"]
                .as_str()
                .and_then(hint)
                .map(Cow::Borrowed)
                .or(log.hint);
        }
        // 账号终态保留上游的对账提醒，并补上具体的存储排查步骤。
        let rejection = &d["signingRejection"];
        if event.kind == "account"
            && rejection["code"] == log.code
            && rejection["diagnosticCode"] == "SIGNING_STORE_ERROR"
            && rejection["remoteCode"] == "STATE_IO"
            && let Some(reason) = rejection["reason"].as_str()
            && reason != crate::remote::SigningRejection::STORE_FALLBACK
        {
            let advice = log.hint.as_deref().unwrap_or_default();
            log.hint = Some(Cow::Owned(single_line(&format!("{advice}{reason}"), 1400)));
        }
        for key in [
            "state",
            "generation",
            "attempt",
            "maxAttempts",
            "retryAfterSeconds",
            "delivery",
            "method",
            "route",
            "status",
            "stage",
            "smsMethod",
            "httpStatus",
            "diagnosticCode",
            "remoteCode",
            "domain",
            "remoteApiCode",
            "remoteRequestId",
            "platform",
            "command",
            "sequence",
            "completeText",
            "profile",
            "action",
            "transport",
            "messageSequence",
            "messageType",
            "messageSubType",
            "c2cCommand",
            "timeout",
            "configType",
        ] {
            if let Some(v) = d.get(key).filter(|v| !v.is_null()) {
                if let Some(v) = v.as_str() {
                    log.details.insert(key.into(), json!(single_line(v, 256)));
                } else if v.is_boolean() || v.is_number() {
                    log.details.insert(key.into(), v.clone());
                }
            }
        }
        if matches!(
            event.kind.as_str(),
            "login-rejected" | "login-sms-failed" | "login-sms-verified"
        ) && let Some(flow @ ("mobile" | "nt")) = d["smsFlow"].as_str()
        {
            log.details.insert("smsFlow".into(), flow.into());
        }
        if matches!(event.kind.as_str(), "login-rejected" | "login-sms-verified")
            && let Some(state @ (1 | 2)) = d["remoteState"].as_u64()
        {
            log.details.insert("remoteState".into(), state.into());
        }
        if event.kind == "login-rejected" {
            if let Some(prompt @ ("request_failed" | "available" | "filtered" | "absent")) =
                d["smsPrompt"].as_str()
            {
                log.details.insert("smsPrompt".into(), prompt.into());
            }
            if let Some(escaped) = d["smsUrlEscaped"].as_bool() {
                log.details.insert("smsUrlEscaped".into(), escaped.into());
            }
        }
        if let Some(fields) = d["unsupportedFields"].as_array() {
            let fields: Vec<_> = fields.iter().filter_map(Value::as_u64).take(512).collect();
            if !fields.is_empty() {
                log.details
                    .insert("unsupportedFields".into(), json!(fields));
            }
        }
        if let Some(details) = d["unsupportedDetails"].as_array() {
            let details: Vec<_> = details
                .iter()
                .take(32)
                .map(|detail| {
                    let mut result = Map::new();
                    for key in ["field", "wire", "length", "longTextFlag", "residLength"] {
                        if let Some(value) = detail[key].as_u64() {
                            result.insert(key.into(), value.into());
                        }
                    }
                    Value::Object(result)
                })
                .collect();
            if !details.is_empty() {
                log.summary
                    .push_str(&format!(" · flags={}", json!(details)));
                log.details
                    .insert("unsupportedDetails".into(), json!(details));
            }
        }
        Some(log)
    }

    pub fn emit(&self) {
        let signing = |key: &str| {
            self.details
                .get(key)
                .filter(|_| self.operation == "sign-http")
        };
        // QQ 登录和域名票据用数字，签名服务用已识别的协议名称。保留结构化日志的原始类型。
        let number = self.details.get("remoteCode").and_then(Value::as_u64);
        let remote_code: Option<&dyn tracing::Value> = match (&number, signing("remoteCode")) {
            (Some(n), _) => Some(n),
            (_, Some(Value::String(name))) => Some(name),
            _ => None,
        };
        macro_rules! emit {
            ($level:ident) => { tracing::$level!(target: "tong_runtime::activity", operation = %self.operation, code = %self.code,
                category = self.category, account_id = %self.instance_id, uin = self.account, account_name = %self.account_name,
                request_id = %self.request_id, parent_request_id = %self.parent_request_id, event_id = %self.event_id, direction = self.direction,
                chat_type = %self.chat_type, chat_id = self.chat_id, chat_name = %self.chat_name,
                sender_id = self.sender_id, sender_name = %self.sender_name,
                duration_ms = self.duration_ms, repeat_count = self.repeat_count,
                domain = self.details.get("domain").and_then(serde_json::Value::as_str).unwrap_or(""),
                remote_code,
                diagnostic_code = signing("diagnosticCode").and_then(serde_json::Value::as_str),
                remote_api_code = signing("remoteApiCode").and_then(serde_json::Value::as_i64),
                remote_request_id = signing("remoteRequestId").and_then(serde_json::Value::as_str),
                http_status = signing("httpStatus").and_then(serde_json::Value::as_u64),
                route = signing("route").and_then(serde_json::Value::as_str),
                action = signing("action").and_then(serde_json::Value::as_str),
                platform = signing("platform").and_then(serde_json::Value::as_str),
                attempt = signing("attempt").and_then(serde_json::Value::as_u64),
                timeout = signing("timeout").and_then(serde_json::Value::as_bool),
                remote_state = self.details.get("remoteState").and_then(serde_json::Value::as_u64),
                stage = self.details.get("stage").and_then(serde_json::Value::as_str),
                sms_flow = self.details.get("smsFlow").and_then(serde_json::Value::as_str),
                sms_method = self.details.get("smsMethod").and_then(serde_json::Value::as_str),
                sms_prompt = self.details.get("smsPrompt").and_then(serde_json::Value::as_str),
                sms_url_escaped = self.details.get("smsUrlEscaped").and_then(serde_json::Value::as_bool),
                details = %serde_json::Value::Object(self.details.clone()), content = self.content.as_deref().unwrap_or(""), message = %self.summary) };
        }
        match self.level {
            "ERROR" => emit!(error),
            "WARN" => emit!(warn),
            "DEBUG" => emit!(debug),
            _ => emit!(info),
        }
    }
}

#[derive(Default)]
pub(crate) struct LogGate {
    entries: BTreeMap<String, GateEntry>,
}
struct GateEntry {
    fingerprint: String,
    at: u64,
    suppressed: u64,
}
impl LogGate {
    /// Keep business events intact. Only their human-facing projection is coalesced.
    pub fn admit(&mut self, record: &mut LogRecord, at: u64) -> bool {
        if record.operation == "onebot" && record.details.contains_key("action") {
            return true;
        }
        if !matches!(
            record.operation.as_str(),
            "account" | "login" | "sign-http" | "onebot"
        ) {
            return true;
        }
        let key = format!(
            "{}:{}:{}:{}",
            record.instance_id,
            record.operation,
            record.details.get("transport").unwrap_or(&Value::Null),
            record.details.get("route").unwrap_or(&Value::Null)
        );
        let mut fingerprint = format!("{}:{}:{}", record.level, record.code, record.summary);
        if record.operation == "sign-http" {
            // 追踪编号和尝试次数每次都可能变化，不参与同类告警去重。
            for field in [
                "platform",
                "action",
                "stage",
                "httpStatus",
                "diagnosticCode",
                "remoteApiCode",
                "remoteCode",
                "timeout",
            ] {
                fingerprint.push(':');
                if let Some(value) = record.details.get(field) {
                    fingerprint.push_str(&value.to_string());
                }
            }
        }
        if let Some(previous) = self.entries.get_mut(&key) {
            if previous.fingerprint == fingerprint {
                previous.suppressed += 1;
                if !matches!(record.level, "WARN" | "ERROR")
                    || at.saturating_sub(previous.at) < 30_000
                {
                    return false;
                }
                record.repeat_count = previous.suppressed;
                record
                    .summary
                    .push_str(&format!("（期间另有 {} 次相同记录）", previous.suppressed));
            } else if previous.suppressed > 0 {
                record.repeat_count = previous.suppressed;
                record
                    .summary
                    .push_str(&format!("（此前合并 {} 次重复记录）", previous.suppressed));
            }
        }
        if self.entries.len() >= 256 && !self.entries.contains_key(&key) {
            if let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, v)| v.at)
                .map(|(k, _)| k.clone())
            {
                self.entries.remove(&oldest);
            }
        }
        self.entries.insert(
            key,
            GateEntry {
                fingerprint,
                at,
                suppressed: 0,
            },
        );
        true
    }
}
