use super::*;
use crate::Events;
use serde_json::json;
use std::sync::{Arc, Mutex};

#[test]
fn unsupported_capability_probe_and_push_diagnostics_are_distinct_from_operation_errors() {
    let events = Events::new();
    events.publish(
        "onebot",
        json!({"action":"get_guild_service_profile","outcome":"failed","code":"UNKNOWN_ACTION"}),
    );
    events.publish(
        "onebot",
        json!({"action":"send_msg","outcome":"failed","code":"SSO_REJECTED"}),
    );
    events.publish("message-status",json!({"state":"message-unsupported","code":"MESSAGE_TYPE_UNSUPPORTED","messageType":528,"messageSubType":350,"raw":"secret"}));
    let logs = events.recent_logs();
    assert_eq!(logs[0].level, "WARN");
    assert!(logs[0].summary.contains("get_guild_service_profile"));
    assert_eq!(logs[1].level, "ERROR");
    assert!(logs[2].summary.contains("subtype=350"));
    assert!(!serde_json::to_string(&logs).unwrap().contains("secret"));
}

#[test]
fn account_changes_are_readable_and_repeated_heartbeats_do_not_evict_logs() {
    let events = Events::new();
    let account = events.scoped("one");
    account.set_log_identity("123456", "测试账号");
    for _ in 0..200 {
        account.publish(
            "account",
            json!({"state":"online-verified","code":"D2_AUTHENTICATED"}),
        );
    }
    assert_eq!(events.recent_logs().len(), 1);
    account.publish("account", json!({"state":"reconnecting","code":"CONNECTION_CLOSED","attempt":1,"maxAttempts":3,"retryAfterSeconds":1}));
    let logs = events.recent_logs();
    assert_eq!(logs[1].level, "WARN");
    assert_eq!(logs[1].account, 123456);
    assert!(logs[1].summary.contains("1s 后第 1/3 次重连"));
    account.publish(
        "account",
        json!({"state":"stopped","code":"CONNECT_FAILED"}),
    );
    assert_eq!(events.recent_logs().last().unwrap().level, "ERROR");
}

#[test]
fn private_peer_direction_and_privacy_are_preserved() {
    let events = Events::new().scoped("one");
    events.publish("message", json!({"uin":"111","senderUin":"222","recipientUin":"111","kind":"private","senderName":"用户\n伪造","text":null,"logLine":null,"token":"secret","segments":[{"text":"secret"}]}));
    let log = events.recent_logs().pop().unwrap();
    assert_eq!(log.account, 111);
    assert_eq!(log.chat_id, 222);
    assert_eq!(log.direction, "in");
    assert_eq!(log.summary, "收到消息（正文未记录）");
    let raw = serde_json::to_string(&log).unwrap();
    assert!(!raw.contains("secret"));
    assert!(!log.sender_name.contains('\n'));
}

#[test]
fn sending_outcomes_never_claim_recipient_delivery() {
    let events = Events::new();
    for (delivery, level, summary) in [
        ("server-accepted", "INFO", "消息已获服务端确认"),
        ("not-sent", "ERROR", "消息未发送"),
        ("server-rejected", "ERROR", "消息被服务端拒绝"),
        ("unknown", "WARN", "消息发送结果未知"),
    ] {
        events.publish("message-send", json!({"delivery":delivery,"chatType":"group","chatId":"987","requestId":delivery,"parentRequestId":"http-one","durationMs":12}));
        let log = events.recent_logs().pop().unwrap();
        assert_eq!(log.level, level);
        assert!(log.summary.starts_with(summary));
        assert_eq!(log.direction, "out");
        assert_eq!(log.chat_id, 987);
        assert_eq!(log.parent_request_id, "http-one");
    }
}

#[test]
fn repeated_warnings_report_counts_and_recovery_per_account() {
    let make = |id: &str| {
        let events = Events::new().scoped(id);
        events.publish(
            "sign-http",
            json!({"code":"SIGNING_SERVER_DISCONNECTED","route":"sign","stage":"connect"}),
        );
        events.recent_logs().pop().unwrap()
    };
    let mut gate = LogGate::default();
    assert!(gate.admit(&mut make("one"), 0));
    assert!(!gate.admit(&mut make("one"), 10));
    assert!(gate.admit(&mut make("two"), 11));
    let mut summary = make("one");
    assert!(gate.admit(&mut summary, 30_000));
    assert_eq!(summary.repeat_count, 2);
    assert!(summary.summary.contains("2 次"));
    assert!(!gate.admit(&mut make("one"), 30_001));
    let mut recovery = make("one");
    recovery.code = "RECOVERED".into();
    recovery.level = "INFO";
    recovery.summary = "恢复".into();
    assert!(gate.admit(&mut recovery, 30_002));
    assert_eq!(recovery.repeat_count, 1);
}

#[tokio::test]
async fn request_context_reaches_events_without_overwriting_message_identity() {
    let events = Events::new();
    REQUEST_ID
        .scope("http-id".into(), async {
            events.publish(
                "signing",
                json!({"outcome":"failed","code":"SIGNING_SERVER_DISCONNECTED"}),
            );
            events.publish(
                "message-send",
                json!({"requestId":"message-id","delivery":"unknown"}),
            );
        })
        .await;
    let logs = events.recent_logs();
    assert_eq!(logs[0].request_id, "http-id");
    assert_eq!(logs[1].request_id, "message-id");
}

#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);
impl std::io::Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn sms_interruption_prints_only_allowlisted_diagnostics() {
    let buffer = Buffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .event_format(super::text::Readable)
        .with_writer(buffer.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        let events = Events::new();
        events.publish(
            "login-rejected",
            json!({"code":"LOGIN_SMS_INTERRUPTED","stage":"get_security_sms",
                "smsFlow":"nt","smsMethod":"receive","remoteCode":4,"prompt":"private-message",
                "remoteState":2,"smsPrompt":"request_failed","smsUrlEscaped":false,
                "title":"private-title","sign":"private-sign","sms":"private-sms"}),
        );
        events.publish(
            "login-rejected",
            json!({"code":"LOGIN_SMS_INTERRUPTED","stage":"get_security_sms",
                "smsFlow":"private-flow","remoteState":123456,"smsPrompt":"private-message","smsUrlEscaped":"private-url"}),
        );
        let logs = json!(events.recent_logs()).to_string();
        assert!(!logs.contains("private-"));
        assert!(!logs.contains("\"remoteState\":123456"));
    });
    let output = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
    assert!(output.contains("stage=get_security_sms"), "{output}");
    assert!(output.contains("sms_flow=nt"), "{output}");
    assert!(output.contains("sms_method=receive"), "{output}");
    assert!(output.contains("remote_code=4"), "{output}");
    assert!(output.contains("remote_state=2"), "{output}");
    assert!(output.contains("sms_prompt=request_failed"), "{output}");
    assert!(output.contains("sms_url_escaped=false"), "{output}");
    assert!(!output.contains("private-"));
}

#[test]
fn cookie_failure_logs_domain_and_remote_code_without_credentials() {
    let buffer = Buffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .event_format(super::text::Readable)
        .with_writer(buffer.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        let events = Events::new();
        events.publish(
            "onebot",
            json!({"action":"get_cookies","outcome":"failed",
            "code":"WEB_DOMAIN_DENIED","domain":"aq.qq.com","remoteCode":1003,
            "cookies":"private-cookie","clientKey":"private-key"}),
        );
        let log = events.recent_logs().pop().unwrap();
        assert_eq!(log.details["domain"], "aq.qq.com");
        assert_eq!(log.details["remoteCode"], 1003);
        assert!(
            log.hint
                .as_deref()
                .unwrap()
                .contains("domain no permission")
        );
        assert!(!serde_json::to_string(&log).unwrap().contains("private-"));
    });
    let output = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
    assert!(output.contains("domain=aq.qq.com"), "{output}");
    assert!(output.contains("remote_code=1003"), "{output}");
    assert!(!output.contains("private-"));
}
impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Buffer {
    type Writer = Self;
    fn make_writer(&'a self) -> Self {
        self.clone()
    }
}

#[test]
fn text_formatter_is_one_line_and_json_retains_diagnostic_fields() {
    let buffer = Buffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .event_format(super::text::Readable)
        .with_writer(buffer.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        tracing::warn!(
            operation = "message",
            category = "message",
            account_name = "账号",
            uin = 123u64,
            code = "TEST",
            request_id = "request",
            message = "你好\n\u{1b}[31m伪造"
        );
    });
    let output = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
    assert_eq!(output.lines().count(), 1);
    assert!(!output.contains('\u{1b}'));
    assert!(output.contains("[账号·123] [消息] 你好\\n"));
    assert!(output.contains("request_id=request"));
    let buffer = Buffer::default();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_writer(buffer.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        let events = Events::new();
        events.publish(
            "message-send",
            json!({"requestId":"send-one","delivery":"unknown","code":"REQUEST_TIMEOUT"}),
        );
    });
    let value: serde_json::Value = serde_json::from_slice(&buffer.0.lock().unwrap()).unwrap();
    assert_eq!(value["fields"]["request_id"], "send-one");
    assert_eq!(value["level"], "WARN");
    assert!(
        value["fields"]["message"]
            .as_str()
            .unwrap()
            .contains("结果未知")
    );
}

#[test]
fn unparsed_message_details_retain_only_numeric_field_ids() {
    let events = Events::new();
    events.publish("message", json!({"kind":"group","logSummary":"[图片][未解析消息]","completeText":false,"unsupportedFields":[37,99,"private-token",{"raw":"private-payload"}]}));
    let log = events.recent_logs().pop().unwrap();
    assert_eq!(log.details["unsupportedFields"], json!([37, 99]));
    assert!(!serde_json::to_string(&log).unwrap().contains("private-"));
}

#[test]
fn terminal_message_uses_icqq_group_and_image_tokens() {
    let buffer = Buffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .event_format(super::text::Readable)
        .with_writer(buffer.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        Events::new().publish("message", json!({"uin":"111","senderUin":"222","groupUin":"333","kind":"group","senderName":"张三","groupName":"测试群","text":"","logSummary":"[图片]","logContent":"{image:ABCDEF}"}));
    });
    let line = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
    assert!(
        line.contains("recv from: [Group: 测试群(333), Member: 张三(222)] {image:ABCDEF}"),
        "{line}"
    );
}

#[test]
fn signing_rejections_print_diagnostics_and_only_merge_identical_causes() {
    let buffer = Buffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .event_format(super::text::Readable)
        .with_writer(buffer.clone())
        .finish();
    let events = Events::new().scoped("one");
    let id = uuid::Uuid::new_v4();
    let mut data = json!({"stage":"remote-rejection", "code":"SIGNING_DEVICE_BUSY",
        "remoteCode":"DEVICE_SIGNING_BUSY", "remoteApiCode":2409, "httpStatus":409,
        "remoteRequestId":id, "platform":"linux", "route":"context-action", "attempt":1,
        "action":"next", "reason":"设备签名上下文已被占用", "body":"private-response"});
    tracing::subscriber::with_default(subscriber, || events.publish("sign-http", data.clone()));
    let output = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
    for field in [
        "设备签名上下文已被占用",
        "remote_code=DEVICE_SIGNING_BUSY",
        "remote_api_code=2409",
        "http_status=409",
        "route=context-action",
        "action=next",
        "platform=linux",
        "attempt=1",
        &format!("remote_request_id={id}"),
    ] {
        assert!(output.contains(field), "{output}");
    }
    assert!(!output.contains("private-"));
    data["attempt"] = json!(2);
    data["remoteRequestId"] = json!(uuid::Uuid::new_v4());
    events.publish("sign-http", data.clone());
    assert_eq!(events.recent_logs().len(), 1);
    for (key, value) in [
        ("remoteCode", json!("DEVICE_OWNER_BUSY")),
        ("action", json!("close")),
        ("remoteApiCode", json!(1409)),
        ("httpStatus", json!(400)),
        ("platform", json!("macos")),
    ] {
        let count = events.recent_logs().len();
        data[key] = value;
        events.publish("sign-http", data.clone());
        assert_eq!(events.recent_logs().len(), count + 1, "{key}");
    }
}
