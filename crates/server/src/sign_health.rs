//! Non-blocking, shared signing probes. Configuration revisions fence stale work.
use super::*;

#[derive(Default)]
pub(super) struct Health {
    revision: Option<u64>,
    checking: bool,
    checked: Option<Instant>,
    checked_at: Option<u64>,
    error: Option<&'static str>,
}

pub(super) async fn status(app: Arc<App>) -> Value {
    let settings = app.settings.lock().await;
    let revision = settings.as_ref().map(|s| s.revision);
    let endpoint = app
        .manager
        .as_ref()
        .expect("protocol client")
        .endpoint
        .read()
        .await
        .clone();
    let mut health = app.sign_health.lock().await;
    if health.revision != revision {
        *health = Health {
            revision,
            ..Default::default()
        };
    }
    let configured = endpoint.is_some();
    let transport = endpoint.as_ref().map(|e| e.transport_path());
    let due = health
        .checked
        .is_none_or(|at| at.elapsed() >= Duration::from_secs(15));
    if configured && due && !health.checking {
        health.checking = true;
        let app = app.clone();
        let endpoint = endpoint.clone().unwrap();
        tokio::spawn(async move {
            let request_id = Uuid::new_v4().to_string();
            let result = tokio::select! {
                _ = app.stop.cancelled() => return,
                result = tokio::time::timeout(Duration::from_secs(10), endpoint.capabilities(&request_id)) => result,
            };
            let error = match result {
                Ok(Ok(_)) => None,
                Ok(Err(error)) => Some(error.code),
                Err(_) => Some("SIGNING_SERVER_TIMEOUT"),
            };
            let mut health = app.sign_health.lock().await;
            if health.revision != revision {
                return;
            }
            health.checking = false;
            health.checked = Some(Instant::now());
            health.checked_at = Some(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64,
            );
            health.error = error;
            app.events.publish(
                "sign-health",
                json!({"state":if error.is_none() {"healthy"} else {"unhealthy"}}),
            );
        });
    }
    let healthy = configured && health.checked.is_some() && health.error.is_none();
    let state = if !configured {
        "unconfigured"
    } else if health.checking {
        "checking"
    } else if healthy {
        "healthy"
    } else {
        "unhealthy"
    };
    json!({"configured":configured,"healthy":healthy,"state":state,"checkedAt":health.checked_at,
        "error":health.error,"hostOs":std::env::consts::OS,"hostArch":std::env::consts::ARCH,
        "profiles":[{"profile":core::PROFILE,"available":healthy,"transport":transport}]})
}
