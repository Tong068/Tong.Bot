use std::sync::{Mutex, OnceLock};
use tracing_subscriber::{EnvFilter, layer::SubscriberExt, util::SubscriberInitExt};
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
    for directive in ["hyper=warn", "h2=warn", "reqwest=warn", "rustls=warn"] {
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
    tracing_subscriber::registry()
        .with(filter)
        .with(
            tracing_subscriber::fmt::layer()
                .json()
                .with_writer(writer)
                .with_current_span(false)
                .with_span_list(false)
                .with_target(true),
        )
        .try_init()?;
    let _ = RELOAD.set(handle);
    Ok(guard)
}
