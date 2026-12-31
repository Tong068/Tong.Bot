use super::record::{single_line, text};
use serde_json::{Map, Value, json};
use tracing::{
    Event, Subscriber,
    field::{Field, Visit},
};
use tracing_subscriber::{
    fmt::{FmtContext, FormatEvent, FormatFields, format::Writer},
    registry::LookupSpan,
};

#[derive(Default)]
struct Fields(Map<String, Value>);
impl Visit for Fields {
    fn record_str(&mut self, f: &Field, v: &str) {
        self.0.insert(f.name().into(), json!(v));
    }
    fn record_u64(&mut self, f: &Field, v: u64) {
        self.0.insert(f.name().into(), json!(v));
    }
    fn record_i64(&mut self, f: &Field, v: i64) {
        self.0.insert(f.name().into(), json!(v));
    }
    fn record_bool(&mut self, f: &Field, v: bool) {
        self.0.insert(f.name().into(), json!(v));
    }
    fn record_debug(&mut self, f: &Field, v: &dyn std::fmt::Debug) {
        self.0.insert(f.name().into(), json!(format!("{v:?}")));
    }
}
pub struct Readable;
impl<S, N> FormatEvent<S, N> for Readable
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(
        &self,
        ctx: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &Event<'_>,
    ) -> std::fmt::Result {
        let mut fields = Fields::default();
        event.record(&mut fields);
        let d = Value::Object(fields.0);
        let op = text(&d, "operation");
        let category = text(&d, "category");
        let category = match category.as_str() {
            "account" => "账号",
            "login" => "登录",
            "message" => "消息",
            "signing" => "签名",
            "onebot" => "OneBot",
            "http" => "HTTP",
            "protocol" => "协议",
            "system" => "系统",
            _ if op.contains("sign") => "签名",
            _ if op.contains("login") => "登录",
            _ => "系统",
        };
        let now = time::OffsetDateTime::now_utc();
        write!(
            writer,
            "{:02}:{:02}:{:02}.{:03}Z ",
            now.hour(),
            now.minute(),
            now.second(),
            now.millisecond()
        )?;
        let level = event.metadata().level().as_str();
        if writer.has_ansi_escapes() {
            let color = match level {
                "ERROR" => 31,
                "WARN" => 33,
                "INFO" => 32,
                _ => 90,
            };
            write!(writer, "\x1b[{color}m{level:5}\x1b[0m ")?;
        } else {
            write!(writer, "{level:5} ")?;
        }
        let account = text(&d, "account_name");
        let id = text(&d, "account_id");
        let uin = super::record::number(&d, "uin");
        if !account.is_empty() || uin != 0 || !id.is_empty() {
            let owner = if uin != 0 {
                uin.to_string()
            } else {
                id.chars().take(8).collect()
            };
            write!(
                writer,
                "[{}{}{}] ",
                single_line(&account, 80),
                if account.is_empty() || owner.is_empty() {
                    ""
                } else {
                    "·"
                },
                owner
            )?;
        } else if let Some(scope) = ctx.event_scope() {
            // Safe fields only are installed by the account/request entry points.
            for span in scope.from_root() {
                let extensions = span.extensions();
                if let Some(fields) =
                    extensions.get::<tracing_subscriber::fmt::FormattedFields<N>>()
                {
                    if !fields.is_empty() {
                        write!(writer, "[{}] ", single_line(fields, 200))?;
                    }
                }
            }
        }
        write!(writer, "[{category}] ")?;
        let message = text(&d, "message");
        let fallback = match op.as_str() {
            "startup" => "服务已启动",
            "shutdown" => "服务正在关闭",
            "failure" => "服务运行失败",
            "login-timing" => "登录阶段完成",
            "connection-close" => "连接已关闭",
            "log-level" => "日志等级已更新",
            "owner-release" => "账号资源已释放",
            "http-request" => "HTTP 请求完成",
            "alive" => "连接心跳成功",
            "event-drop" => "事件超过大小限制，已丢弃",
            _ => op.as_str(),
        };
        if d["direction"] == "in" || d["direction"] == "out" {
            write!(
                writer,
                "{} ",
                if d["direction"] == "in" {
                    "recv from:"
                } else {
                    "send to:"
                }
            )?;
            let chat = single_line(&text(&d, "chat_name"), 80);
            let peer = super::record::number(&d, "chat_id");
            let sender = single_line(&text(&d, "sender_name"), 80);
            let sender_id = super::record::number(&d, "sender_id");
            if d["chat_type"] == "group" {
                write!(
                    writer,
                    "[Group: {}({peer})",
                    if chat.is_empty() { "未知群" } else { &chat }
                )?;
                if d["direction"] == "in" {
                    write!(
                        writer,
                        ", Member: {}({sender_id})",
                        if sender.is_empty() {
                            "未知成员"
                        } else {
                            &sender
                        }
                    )?;
                }
                write!(writer, "] ")?;
            } else {
                write!(
                    writer,
                    "[Private: {}({peer})] ",
                    if sender.is_empty() { "用户" } else { &sender }
                )?;
            }
        }
        let content = text(&d, "content");
        let message = if content.is_empty() { message } else { content };
        write!(
            writer,
            "{}",
            single_line(
                if message.is_empty() {
                    fallback
                } else {
                    &message
                },
                1600
            )
        )?;
        for key in [
            "code",
            "domain",
            "diagnostic_code",
            "remote_code",
            "remote_api_code",
            "remote_request_id",
            "http_status",
            "platform",
            "action",
            "timeout",
            "remote_state",
            "request_id",
            "parent_request_id",
            "duration_ms",
            "phase",
            "elapsed_ms",
            "host",
            "address",
            "version",
            "generation",
            "stage",
            "sms_flow",
            "sms_method",
            "sms_prompt",
            "sms_url_escaped",
            "route",
            "status",
            "attempt",
            "delivery",
            "dropped_log_lines",
        ] {
            if let Some(v) = d
                .get(key)
                .filter(|v| !v.is_null() && v.as_str() != Some(""))
            {
                let v = v
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.to_string());
                write!(writer, " · {key}={}", single_line(&v, 180))?;
            }
        }
        if matches!(level, "DEBUG" | "TRACE") {
            write!(writer, " · {}", event.metadata().target())?;
        }
        writeln!(writer)
    }
}
