use std::sync::{Mutex, OnceLock};
use tracing_subscriber::{EnvFilter, layer::SubscriberExt, util::SubscriberInitExt};
mod record;
#[cfg(test)]
mod tests;
mod text;
pub(crate) use record::LogGate;
pub use record::{LogRecord, single_line};
pub const LOG_CAPACITY: usize = 2000;
tokio::task_local! { pub static REQUEST_ID: String; }
tokio::task_local! { pub static PARENT_REQUEST_ID: String; }
pub fn request_id() -> String {
    REQUEST_ID
        .try_with(Clone::clone)
        .unwrap_or_else(|_| uuid::Uuid::new_v4().to_string())
}
static RELOAD: OnceLock<
    tracing_subscriber::reload::Handle<EnvFilter, tracing_subscriber::Registry>,
> = OnceLock::new();
static LEVEL: Mutex<String> = Mutex::new(String::new());
static DROPPED: OnceLock<tracing_appender::non_blocking::ErrorCounter> = OnceLock::new();
pub fn level() -> String {
    let v = LEVEL.lock().unwrap();
    if v.is_empty() {
        "info".into()
    } else {
        v.clone()
    }
}
pub fn dropped() -> usize {
    DROPPED.get().map_or(0, |c| c.dropped_lines())
}
pub fn set_level(level: &str) -> crate::core::Result<()> {
    crate::core::check(
        ["trace", "debug", "info", "warn", "error"].contains(&level),
        "LOG_LEVEL_INVALID",
    )?;
    RELOAD
        .get()
        .ok_or(crate::core::Error {
            code: "LOG_RELOAD_UNAVAILABLE",
        })?
        .reload(filter(level))
        .map_err(|_| crate::core::Error {
            code: "LOG_RELOAD_FAILED",
        })?;
    *LEVEL.lock().unwrap() = level.into();
    tracing::info!(operation = "log-level", code = "LOG_LEVEL_CHANGED", level);
    Ok(())
}
fn filter(value: &str) -> EnvFilter {
    let mut f = EnvFilter::try_new(value).unwrap_or_else(|_| EnvFilter::new("info"));
    for directive in [
        "hyper=warn",
        "h2=warn",
        "reqwest=warn",
        "rustls=warn",
        "tungstenite=warn",
        "tokio_tungstenite=warn",
    ] {
        f = f.add_directive(directive.parse().unwrap());
    }
    f
}
/// Non-blocking, bounded stdout writer. Guard is retained until shutdown drains.
pub fn init() -> Result<tracing_appender::non_blocking::WorkerGuard, Box<dyn std::error::Error>> {
    let configured = std::env::var("RUST_LOG").unwrap_or_else(|_| "info".into());
    *LEVEL.lock().unwrap() =
        if ["trace", "debug", "info", "warn", "error"].contains(&configured.as_str()) {
            configured.clone()
        } else {
            "custom".into()
        };
    let (filter, handle) = tracing_subscriber::reload::Layer::new(filter(&configured));
    let (writer, guard) = tracing_appender::non_blocking::NonBlockingBuilder::default()
        .buffered_lines_limit(4096)
        .lossy(true)
        .finish(std::io::stdout());
    let _ = DROPPED.set(writer.error_counter());
    use std::io::IsTerminal;
    let terminal = std::io::stdout().is_terminal();
    let format = std::env::var("TONG_LOG_FORMAT").unwrap_or_else(|_| "text".into());
    let json = match format.as_str() {
        "auto" => !terminal,
        "json" => true,
        "text" => false,
        _ => return Err("TONG_LOG_FORMAT must be auto, text or json".into()),
    };
    let subscriber = tracing_subscriber::registry().with(filter);
    if json {
        subscriber
            .with(
                tracing_subscriber::fmt::layer()
                    .json()
                    .with_writer(writer)
                    .with_current_span(true)
                    .with_span_list(true)
                    .with_target(true),
            )
            .try_init()?;
    } else {
        subscriber
            .with(
                tracing_subscriber::fmt::layer()
                    .event_format(text::Readable)
                    .with_ansi(terminal && std::env::var_os("NO_COLOR").is_none())
                    .with_writer(writer),
            )
            .try_init()?;
    }
    let _ = RELOAD.set(handle);
    Ok(guard)
}
