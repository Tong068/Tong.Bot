mod admin;
mod api_json;
use api_json::ApiJson;
mod debug;
mod onebot;
pub mod onebot_net;
mod settings;
mod sign_health;
mod static_ui;
/// Executable OneBot registry with the local implementation and evidence boundary.
pub fn onebot_catalog() -> Value {
    onebot::catalog()
}
/// Generated paging fixture; absent from normal production builds.
#[cfg(feature = "synthetic-peer")]
pub fn synthetic_history_profile(
    count: u32,
    text_bytes: usize,
) -> impl std::future::Future<Output = Result<Value, Value>> {
    onebot::profile_history(count, text_bytes)
}
use axum::{
    Json, Router,
    body::{Bytes, to_bytes},
    extract::{MatchedPath, Path, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{
        IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::{any, get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    convert::Infallible,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::sync::{Mutex as AsyncMutex, Semaphore};
use tokio_util::sync::CancellationToken;
use tong_runtime::{
    Events,
    core::{self, Error},
    manager::Manager,
    store,
};
use uuid::Uuid;

#[derive(Clone)]
pub struct Config {
    pub private_dir: PathBuf,
    pub ui_dir: PathBuf,
    pub log_messages: bool,
    pub max_requests: usize,
}
pub struct App {
    face_operations: AsyncMutex<std::collections::HashMap<Uuid, Arc<AsyncMutex<()>>>>,
    interaction_operations: AsyncMutex<std::collections::HashMap<Uuid, Arc<AsyncMutex<()>>>>,
    lifecycle: std::sync::atomic::AtomicBool,
    pub restart_accounts: Arc<AsyncMutex<Option<Vec<Uuid>>>>,
    adapters: onebot_net::Adapters,
    uploads: Arc<debug::Uploads>,
    connection_gate: Arc<AsyncMutex<()>>,
    settings: AsyncMutex<Option<settings::SignConfig>>,
    music_settings: AsyncMutex<settings::music::MusicConfig>,
    sign_health: AsyncMutex<sign_health::Health>,
    config: Config,
    events: Events,
    http_slots: Arc<Semaphore>,
    pub manager: Option<Arc<Manager>>,
    admin: Option<Arc<admin::AdminAuth>>,
    pub stop: CancellationToken,
    reaper: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
}
#[derive(Clone)]
pub struct RequestId(pub String);
#[derive(Debug)]
pub struct ApiError(pub &'static str, pub u16);
impl From<Error> for ApiError {
    fn from(e: Error) -> Self {
        Self(
            e.code,
            match e.code {
                "ACCOUNT_NOT_FOUND" => 404,
                "SIGN_PROFILE_UNAVAILABLE"
                | "SIGNING_SERVER_DISCONNECTED"
                | "SIGNING_SERVER_TIMEOUT" => 503,
                "SESSION_STORE_BUSY"
                | "ACCOUNT_ALREADY_RUNNING"
                | "ACCOUNT_ALREADY_ONLINE"
                | "ACCOUNT_LOGIN_IN_PROGRESS"
                | "LOGIN_CHALLENGE_EXPIRED"
                | "LOGIN_CHALLENGE_MISMATCH"
                | "LOGIN_ACCOUNT_MISMATCH"
                | "LOGIN_QR_REQUIRED"
                | "ACCOUNT_ALREADY_EXISTS"
                | "ACCOUNT_DEVICE_ALREADY_EXISTS"
                | "ACCOUNT_TRANSFER_SUSPENDED"
                | "ACCOUNT_SESSION_MISSING" => 409,
                "TRANSFER_BUSY" | "LOGIN_SMS_COOLDOWN" | "LOGIN_UPLINK_SMS_COOLDOWN" => 429,
                _ => 422,
            },
        )
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            StatusCode::from_u16(self.1).unwrap(),
            Json(json!({"error":{"code":self.0,"message":self.0}})),
        )
            .into_response()
    }
}
type ApiResult<T> = Result<T, ApiError>;
pub fn open_client(mut config: Config) -> core::Result<Arc<App>> {
    core::check(
        config.max_requests >= 2 && config.max_requests <= 128,
        "SERVICE_CONFIG_INVALID",
    )?;
    let root = store::private_directory(&config.private_dir)?;
    config.private_dir = root.clone();
    let events = Events::new();
    let manager = Some(Manager::open(
        &root.join("accounts"),
        events.clone(),
        config.log_messages,
    )?);
    let admin = Some(Arc::new(admin::AdminAuth::open(&root)?));
    let settings = settings::load(&root)?;
    let music_settings = settings::music::load(&root)?;
    if let Some(saved) = &settings {
        *manager
            .as_ref()
            .unwrap()
            .endpoint
            .try_write()
            .expect("new manager") = Some(saved.endpoint()?);
    }
    let app = Arc::new(App {
        face_operations: Default::default(),
        interaction_operations: Default::default(),
        lifecycle: Default::default(),
        restart_accounts: Default::default(),
        adapters: Default::default(),
        uploads: Default::default(),
        connection_gate: Default::default(),
        settings: AsyncMutex::new(settings),
        music_settings: AsyncMutex::new(music_settings),
        sign_health: Default::default(),
        http_slots: Arc::new(Semaphore::new(config.max_requests)),
        config,
        events,
        manager,
        admin,
        stop: CancellationToken::new(),
        reaper: std::sync::Mutex::new(None),
    });
    let weak = Arc::downgrade(&app);
    let stop = app.stop.clone();
    let reaper = tokio::spawn(async move {
        loop {
            tokio::select! {_=stop.cancelled()=>break,_=tokio::time::sleep(Duration::from_secs(30))=>{
                let Some(app)=weak.upgrade()else{break};
                app.uploads.reap();
                app.events.reap_idle();
                let _ = tokio::task::spawn_blocking(tong_runtime::messages::reap_idle).await;
            }}
        }
    });
    *app.reaper.lock().unwrap() = Some(reaper);
    onebot_net::Adapters::watch(&app);
    Ok(app)
}
impl App {
    pub fn log_started(&self, address: std::net::SocketAddr) {
        self.events.publish("system", json!({"code":"TONG_BOT_READY","summary":format!("Tong.Bot {} 已启动，监听 {}", env!("CARGO_PKG_VERSION"), address)}));
    }
    /// `route` is the router's matched template; never pass the raw URI here.
    pub fn record_web_request(
        &self,
        id: &str,
        method: &str,
        route: &str,
        status: u16,
        duration_ms: u64,
        code: &str,
    ) {
        // Reading/maintaining this feed must not itself create missed events
        // between the browser's authentication check and its SSE subscription.
        // The HTTP middleware still records these requests through tracing.
        if method == "GET"
            && matches!(
                route,
                "/admin/api/session"
                    | "/admin/api/events"
                    | "/admin/api/debug/activity"
                    | "/admin/api/logs"
                    | "/admin/api/streams/status"
            )
        {
            return;
        }
        let method = match method {
            "GET" | "POST" | "DELETE" | "HEAD" | "PUT" | "PATCH" | "OPTIONS" => method,
            _ => "OTHER",
        };
        self.events.publish("request", json!({"requestId":id,"method":method,"route":route,"status":status,"durationMs":duration_ms,"code":code}));
    }
    fn manager(&self) -> ApiResult<&Arc<Manager>> {
        self.manager
            .as_ref()
            .ok_or(ApiError("CLIENT_ROLE_REQUIRED", 409))
    }
    pub async fn status(&self) -> Value {
        match &self.manager {
            Some(m) => m.snapshot().await,
            None => json!({"role":"protocol-client","accounts":[]}),
        }
    }

    pub async fn close(&self) -> core::Result<()> {
        self.stop.cancel();
        let reaper = self.reaper.lock().unwrap().take();
        if let Some(reaper) = reaper {
            let _ = reaper.await;
        }
        self.adapters.close().await;
        self.events.publish(
            "system",
            json!({"code":"SHUTDOWN_STARTED","summary":"服务正在关闭，等待账号任务结束"}),
        );
        let result = match &self.manager {
            Some(m) => m.close().await,
            None => Ok(()),
        };
        tracing::info!(
            operation = "shutdown",
            stage = "complete",
            code = "CLOSED",
            dropped_log_lines = tong_runtime::logging::dropped()
        );
        result
    }
}
pub fn router(app: Arc<App>) -> Router {
    let ui_dir = app.config.ui_dir.clone();
    let api = Router::new()
        .merge(admin::routes())
        .route("/healthz", get(|| async { ApiJson(json!({"alive":true})) }))
        .route("/readyz", get(ready))
        .route("/v1/capabilities", get(capabilities))
        .route("/v1", any(admin_not_found))
        .route("/v1/", any(admin_not_found))
        .route("/v1/{*path}", any(admin_not_found))
        // The old browser API has no handlers. Keep a not-found boundary so
        // unknown /api requests cannot fall through to the admin SPA.
        .route("/api", any(admin_not_found))
        .route("/api/", any(admin_not_found))
        .route("/api/{*path}", any(admin_not_found))
        .route("/admin/api", any(admin_not_found))
        .route("/admin/api/{*path}", any(admin_not_found))
        .layer(axum::extract::DefaultBodyLimit::max(
            onebot::ACTION_BODY_BYTES,
        ))
        .layer(middleware::from_fn_with_state(app.clone(), boundary))
        .layer(middleware::from_fn_with_state(app.clone(), admin::guard))
        .with_state(app.clone());
    api.nest_service("/admin", static_ui::router(ui_dir.clone()))
        .fallback_service(static_ui::router(ui_dir))
}
fn route_label(request: &Request) -> String {
    request
        .extensions()
        .get::<MatchedPath>()
        .map_or("unmatched", |v| v.as_str())
        .to_string()
}
async fn boundary(State(app): State<Arc<App>>, mut request: Request, next: Next) -> Response {
    let started = Instant::now();
    let id = request
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| Uuid::parse_str(v).ok())
        .unwrap_or_else(Uuid::new_v4)
        .to_string();
    let method = request.method().as_str().to_string();
    let route = route_label(&request);
    let path = request.uri().path().to_owned();
    let browser_api = path.starts_with("/admin/api/");
    let known_api =
        browser_api || path.starts_with("/v1/") || path == "/healthz" || path == "/readyz";
    let permit = app.http_slots.clone().try_acquire_owned();
    let checked = (|| -> ApiResult<()> {
        if permit.is_err() {
            return Err(ApiError("HTTP_BUSY", 503));
        }
        if app.stop.is_cancelled() {
            return Err(ApiError("SERVICE_STOPPING", 503));
        }
        // Browser same-origin only, before authentication. Never log supplied Origin/Host/URL.
        if request
            .headers()
            .get("sec-fetch-site")
            .is_some_and(|v| v == "cross-site")
        {
            return Err(ApiError("ORIGIN_REJECTED", 403));
        }
        if !browser_api && let Some(origin) = request.headers().get(header::ORIGIN) {
            let host = request
                .headers()
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let expected = format!("http://{host}");
            let tls = format!("https://{host}");
            if origin.as_bytes() != expected.as_bytes() && origin.as_bytes() != tls.as_bytes() {
                return Err(ApiError("ORIGIN_REJECTED", 403));
            }
        }
        if request.uri().query().is_some() && route != "/admin/api/events" {
            return Err(ApiError("QUERY_UNSUPPORTED", 400));
        }
        if method == "POST"
            && !matches!(
                route.as_str(),
                "/admin/api/debug/upload" | "/admin/api/migration/preview"
            )
            && request
                .headers()
                .get(header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                != Some("0")
            && request.headers().get(header::CONTENT_LENGTH).is_some()
            && request
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_none_or(|s| !s.starts_with("application/json"))
        {
            return Err(ApiError("CONTENT_TYPE_UNSUPPORTED", 415));
        }
        Ok(())
    })();
    request.extensions_mut().insert(RequestId(id.clone()));
    let is_stream = matches!(
        route.as_str(),
        "/admin/api/events" | "/admin/api/debug/activity" | "/admin/api/debug/call-stream"
    );
    let raw_response = matches!(
        route.as_str(),
        "/admin/api/instances/{id}/qr" | "/admin/api/instances/{id}/export"
    );
    let action = matches!(
        route.as_str(),
        "/admin/api/debug/call" | "/admin/api/debug/call-stream"
    );
    let connection_list = method == "GET"
        && matches!(
            route.as_str(),
            "/admin/api/onebot/connections" | "/admin/api/onebot/defaults" | "/admin/api/nodes"
        );
    let response_limit = if connection_list {
        usize::MAX
    } else if action {
        96 * 1024 * 1024
    } else {
        4 * 1024 * 1024
    };
    let mut response = match checked {
        Err(e) => e.into_response(),
        Ok(()) => match tokio::time::timeout(
            Duration::from_secs(if action {
                onebot::ACTION_TIMEOUT_SECONDS + 10
            } else {
                20
            }),
            tong_runtime::logging::REQUEST_ID.scope(
                id.clone(),
                api_json::CONTEXT.scope((id.clone(), response_limit), next.run(request)),
            ),
        )
        .await
        {
            Ok(r) => r,
            Err(_) => ApiError("HTTP_TIMEOUT", 504).into_response(),
        },
    };
    let status = response.status();
    let mut code = if status.is_success() {
        "OK".to_string()
    } else {
        "HTTP_ERROR".to_string()
    };
    if let Some(serialized) = response.extensions_mut().remove::<api_json::Serialized>() {
        if !serialized.0.is_empty() {
            code = serialized.0;
        }
        if code == "HTTP_RESPONSE_LIMIT" {
            *response.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
        }
    } else if known_api && ((!is_stream && !raw_response) || !status.is_success()) {
        let (parts, body) = response.into_parts();
        let data = to_bytes(body, response_limit).await;
        response = match data {
            Ok(data) => {
                let mut value = serde_json::from_slice::<Value>(&data).unwrap_or_else(|_| {
                    let code = match status.as_u16() {
                        400 => "INVALID_REQUEST",
                        404 => "ROUTE_NOT_FOUND",
                        405 => "METHOD_NOT_ALLOWED",
                        413 => "BODY_TOO_LARGE",
                        415 => "CONTENT_TYPE_UNSUPPORTED",
                        _ => "HTTP_RESPONSE_INVALID",
                    };
                    json!({"error":{"code":code,"message":code}})
                });
                if let Some(c) = value.pointer("/error/code").and_then(Value::as_str) {
                    code = c.to_string();
                }
                if let Some(o) = value.as_object_mut() {
                    o.insert("requestId".into(), json!(id));
                }
                (parts, Json(value)).into_response()
            }
            Err(_) => ApiError("HTTP_RESPONSE_LIMIT", 500).into_response(),
        };
    }
    let status = response.status().as_u16();
    let duration_ms = started.elapsed().as_millis() as u64;
    app.record_web_request(&id, &method, &route, status, duration_ms, &code);
    if method == "GET"
        && matches!(
            route.as_str(),
            "/admin/api/session"
                | "/admin/api/events"
                | "/admin/api/debug/activity"
                | "/admin/api/logs"
                | "/admin/api/streams/status"
        )
    {
        tracing::debug!(request_id=%id,method,route,status,duration_ms,code,operation="http-request");
    }
    let h = response.headers_mut();
    h.insert("x-request-id", HeaderValue::from_str(&id).unwrap());
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    h.insert("x-frame-options", HeaderValue::from_static("DENY"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    if status == 401 {
        h.insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    }
    response
}
async fn ready(State(app): State<Arc<App>>) -> Response {
    let endpoint = app
        .manager
        .as_ref()
        .expect("protocol client")
        .endpoint
        .read()
        .await
        .clone();
    let result = match endpoint {
        Some(endpoint) => endpoint
            .capabilities(&Uuid::new_v4().to_string())
            .await
            .map(|_| ()),
        None => Err(Error {
            code: "SIGN_NOT_CONFIGURED",
        }),
    };
    match result {
        Ok(()) => (
            StatusCode::OK,
            ApiJson(json!({"ready":true,"code":"EXTERNAL_SIGN_API_READY","qqOnline":false})),
        )
            .into_response(),
        Err(e) => (
            StatusCode::SERVICE_UNAVAILABLE,
            ApiJson(json!({"ready":false,"code":e.code})),
        )
            .into_response(),
    }
}
async fn capabilities() -> ApiJson<Value> {
    ApiJson(
        json!({"backend":"native-rust","role":"protocol-client","profile":core::PROFILE,"profiles":[{"profile":core::profile::Profile::Linux,"version":"3.2.35-54395","implemented":true},{"profile":core::profile::Profile::Mac,"version":"7.0.3-54395","implemented":true,"realQqVerified":false}],
        "hostPlatform":std::env::consts::OS,"hostArchitecture":std::env::consts::ARCH,
        "signing":"external-api-only","coldSigning":false,"postLoginSigning":false,
        "qrLogin":true,"passwordLogin":true,"smsVerification":true,"captchaVerification":true,
        "restore":true,"messageReception":true,"messageSending":true,
        "qqConnectionRole":"client","ticketOwner":"client","multiAccount":true,"accountTransfer":true}),
    )
}
async fn admin_not_found() -> ApiError {
    ApiError("ROUTE_NOT_FOUND", 404)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use tower::ServiceExt;

    #[tokio::test]
    async fn old_browser_api_routes_are_gone_for_every_method_and_prefix_form() {
        let root = tempfile::tempdir().unwrap();
        let app = open_client(Config {
            private_dir: root.path().join(".private/client"),
            ui_dir: root.path().join("web"),
            log_messages: false,
            max_requests: 4,
        })
        .unwrap();
        let service = router(app);
        for path in [
            "/api",
            "/api/",
            "/api/accounts",
            "/api/admin/session",
            "/v1",
            "/v1/",
            "/v1/contexts",
            "/v1/contexts/id/sign",
            "/v1/contexts/id/security",
            "/api/sign/sec-sign",
            "/api/sign/request",
        ] {
            for method in ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"] {
                let request = Request::builder()
                    .method(method)
                    .uri(path)
                    .body(Body::empty())
                    .unwrap();
                let response = service.clone().oneshot(request).await.unwrap();
                assert_eq!(response.status(), StatusCode::NOT_FOUND, "{method} {path}");
            }
        }
        let response = service
            .oneshot(
                Request::builder()
                    .uri("/api/admin/session")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = to_bytes(response.into_body(), 1024).await.unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["error"]["code"], "ROUTE_NOT_FOUND");
    }

    #[tokio::test]
    async fn admin_static_mount_strips_the_admin_prefix_for_index_and_assets() {
        let root = tempfile::tempdir().unwrap();
        let web = root.path().join("web");
        std::fs::create_dir_all(web.join("assets")).unwrap();
        std::fs::write(web.join("index.html"), b"<html>tong-index</html>").unwrap();
        std::fs::write(web.join("assets/app.js"), b"console.log('tong-app')").unwrap();
        let app = open_client(Config {
            private_dir: root.path().join(".private/client"),
            ui_dir: web,
            log_messages: false,
            max_requests: 4,
        })
        .unwrap();
        let service = router(app);
        for (path, expected, media_type) in [
            (
                "/admin/",
                b"<html>tong-index</html>".as_slice(),
                "text/html",
            ),
            (
                "/admin/assets/app.js",
                b"console.log('tong-app')".as_slice(),
                "javascript",
            ),
        ] {
            let request = Request::builder().uri(path).body(Body::empty()).unwrap();
            let response = service.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert!(
                response.headers()[header::CONTENT_TYPE]
                    .to_str()
                    .unwrap()
                    .contains(media_type)
            );
            let body = to_bytes(response.into_body(), 1024).await.unwrap();
            assert_eq!(body.as_ref(), expected, "{path}");
        }
    }
}
