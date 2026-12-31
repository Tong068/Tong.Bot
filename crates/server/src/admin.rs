use super::*;
use crate::api_json::ApiJson as Json;
use axum::{
    extract::{Multipart, Query},
    http::header::{COOKIE, SET_COOKIE},
    middleware::Next,
    routing::patch,
};
use base64::Engine;
use ring::pbkdf2;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::num::NonZeroU32;
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

const ITERATIONS: u32 = 600_000;
const SESSION_SECONDS: u64 = 8 * 60 * 60;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct Credential {
    version: u32,
    username: String,
    iterations: u32,
    salt: String,
    hash: String,
}
#[derive(Clone)]
struct Session {
    username: String,
    csrf: String,
    expires: std::time::Instant,
}
pub(super) struct AdminAuth {
    credential: AsyncMutex<Option<Credential>>,
    root: PathBuf,
    origin: Option<String>,
    secure: bool,
    sessions: AsyncMutex<HashMap<String, Session>>,
    attempts: AsyncMutex<VecDeque<std::time::Instant>>,
    previews: AsyncMutex<HashMap<String, MigrationPreviewState>>,
}
struct MigrationPreviewState {
    session_id: String,
    envelope: tong_runtime::transfer::Envelope,
    password: Zeroizing<String>,
    created: std::time::Instant,
}
impl AdminAuth {
    pub(super) fn open(root: &std::path::Path) -> core::Result<Self> {
        let origin = std::env::var("TONG_BOT_ADMIN_ORIGIN")
            .ok()
            .filter(|v| !v.is_empty());
        let parsed =
            reqwest::Url::parse(origin.as_deref().unwrap_or("http://127.0.0.1")).map_err(|_| {
                Error {
                    code: "ADMIN_ORIGIN_INVALID",
                }
            })?;
        core::check(
            matches!(parsed.scheme(), "http" | "https")
                && parsed.host_str().is_some()
                && parsed.path() == "/"
                && parsed.query().is_none()
                && parsed.fragment().is_none()
                && parsed.username().is_empty()
                && parsed.password().is_none()
                && (parsed.scheme() == "https"
                    || parsed.host_str().is_some_and(|host| {
                        host == "localhost"
                            || host
                                .parse::<std::net::IpAddr>()
                                .is_ok_and(|ip| ip.is_loopback())
                    })),
            "ADMIN_ORIGIN_INVALID",
        )?;
        let mut credential = store::read_private(root, "admin.json")?
            .map(|bytes| {
                serde_json::from_slice::<Credential>(&bytes).map_err(|_| Error {
                    code: "ADMIN_STORE_INVALID",
                })
            })
            .transpose()?;
        if credential.is_none() {
            match (
                std::env::var("TONG_BOT_ADMIN_USERNAME")
                    .ok()
                    .filter(|v| !v.is_empty()),
                std::env::var("TONG_BOT_ADMIN_PASSWORD")
                    .ok()
                    .filter(|v| !v.is_empty()),
            ) {
                (None, None) => {}
                (Some(username), Some(password)) => {
                    core::check(
                        !username.is_empty()
                            && username.len() <= 64
                            && username
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
                            && (12..=256).contains(&password.chars().count())
                            && password.len() <= 256,
                        "ADMIN_INITIALIZATION_INVALID",
                    )?;
                    let mut salt = [0u8; 32];
                    fill_random(&mut salt)?;
                    let mut password = Zeroizing::new(password.into_bytes());
                    let hash = derive_password(&password, &salt, ITERATIONS);
                    password.zeroize();
                    credential = Some(Credential {
                        version: 1,
                        username,
                        iterations: ITERATIONS,
                        salt: base64::engine::general_purpose::STANDARD.encode(salt),
                        hash: base64::engine::general_purpose::STANDARD.encode(hash),
                    });
                    store::write_private(
                        root,
                        "admin.json",
                        &serde_json::to_vec(credential.as_ref().unwrap()).unwrap(),
                    )?;
                }
                _ => {
                    return Err(Error {
                        code: "ADMIN_INITIALIZATION_INVALID",
                    });
                }
            }
        }
        if let Some(saved) = &credential {
            core::check(
                saved.version == 1 && saved.iterations == ITERATIONS,
                "ADMIN_STORE_VERSION",
            )?;
            let salt = base64::engine::general_purpose::STANDARD
                .decode(&saved.salt)
                .map_err(|_| Error {
                    code: "ADMIN_STORE_INVALID",
                })?;
            let hash = base64::engine::general_purpose::STANDARD
                .decode(&saved.hash)
                .map_err(|_| Error {
                    code: "ADMIN_STORE_INVALID",
                })?;
            core::check(salt.len() == 32 && hash.len() == 32, "ADMIN_STORE_INVALID")?;
        }
        Ok(Self {
            credential: AsyncMutex::new(credential),
            root: root.to_owned(),
            secure: parsed.scheme() == "https",
            origin,
            sessions: AsyncMutex::new(HashMap::new()),
            attempts: AsyncMutex::new(VecDeque::new()),
            previews: AsyncMutex::new(HashMap::new()),
        })
    }
    async fn current(&self, headers: &HeaderMap) -> Option<(String, Session)> {
        let id = cookie(headers, "tong_admin")?;
        let now = std::time::Instant::now();
        let (current, expired) = {
            let mut sessions = self.sessions.lock().await;
            let expired = sessions
                .iter()
                .filter_map(|(id, session)| (session.expires <= now).then_some(id.clone()))
                .collect::<std::collections::HashSet<_>>();
            sessions.retain(|_, session| session.expires > now);
            (
                sessions.get(&id).cloned().map(|session| (id, session)),
                expired,
            )
        };
        if !expired.is_empty() {
            self.previews
                .lock()
                .await
                .retain(|_, preview| !expired.contains(&preview.session_id));
        }
        current
    }
    async fn login(&self, username: String, password: String) -> ApiResult<(String, Session)> {
        let credential = self
            .credential
            .lock()
            .await
            .clone()
            .ok_or(ApiError("ADMIN_NOT_INITIALIZED", 503))?;
        {
            let mut attempts = self.attempts.lock().await;
            let now = std::time::Instant::now();
            while attempts
                .front()
                .is_some_and(|at| now.duration_since(*at) >= Duration::from_secs(60))
            {
                attempts.pop_front();
            }
            if attempts.len() >= 5 {
                return Err(ApiError("ADMIN_LOGIN_RATE_LIMIT", 429));
            }
            attempts.push_back(now);
        }
        if username.len() > 64 || password.len() > 256 {
            return Err(ApiError("ADMIN_LOGIN_FAILED", 401));
        }
        let salt = base64::engine::general_purpose::STANDARD
            .decode(&credential.salt)
            .map_err(|_| ApiError("ADMIN_STORE_INVALID", 500))?;
        let expected = base64::engine::general_purpose::STANDARD
            .decode(&credential.hash)
            .map_err(|_| ApiError("ADMIN_STORE_INVALID", 500))?;
        let password = Zeroizing::new(password.into_bytes());
        let rounds = credential.iterations;
        let valid = tokio::task::spawn_blocking(move || {
            pbkdf2::verify(
                pbkdf2::PBKDF2_HMAC_SHA256,
                NonZeroU32::new(rounds).unwrap(),
                &salt,
                &password,
                &expected,
            )
            .is_ok()
        })
        .await
        .map_err(|_| ApiError("ADMIN_LOGIN_FAILED", 500))?;
        if username
            .as_bytes()
            .ct_eq(credential.username.as_bytes())
            .unwrap_u8()
            != 1
            || !valid
        {
            return Err(ApiError("ADMIN_LOGIN_FAILED", 401));
        }
        // Hold this guard through session insertion so a password change cannot
        // revoke sessions and then have an old verification create a new one.
        let current = self.credential.lock().await;
        if current.as_ref() != Some(&credential) {
            return Err(ApiError("ADMIN_LOGIN_FAILED", 401));
        }
        self.issue_session(username).await
    }
    async fn issue_session(&self, username: String) -> ApiResult<(String, Session)> {
        let mut id_bytes = [0u8; 32];
        let mut csrf_bytes = [0u8; 32];
        fill_random(&mut id_bytes).map_err(|_| ApiError("RANDOM_SOURCE_UNAVAILABLE", 500))?;
        fill_random(&mut csrf_bytes).map_err(|_| ApiError("RANDOM_SOURCE_UNAVAILABLE", 500))?;
        let id = hex::encode(id_bytes);
        let session = Session {
            username,
            csrf: hex::encode(csrf_bytes),
            expires: std::time::Instant::now() + Duration::from_secs(SESSION_SECONDS),
        };
        let mut sessions = self.sessions.lock().await;
        sessions.retain(|_, value| value.expires > std::time::Instant::now());
        if sessions.len() >= 64 {
            return Err(ApiError("ADMIN_SESSION_LIMIT", 429));
        }
        sessions.insert(id.clone(), session.clone());
        Ok((id, session))
    }
    fn cookie_value(&self, id: &str, headers: &HeaderMap) -> HeaderValue {
        HeaderValue::from_str(&format!(
            "tong_admin={id}; Path=/admin; HttpOnly; SameSite=Strict; Max-Age={SESSION_SECONDS}{}",
            if self.secure
                || headers
                    .get(header::ORIGIN)
                    .is_some_and(|v| v.as_bytes().starts_with(b"https://"))
            {
                "; Secure"
            } else {
                ""
            }
        ))
        .unwrap()
    }
    fn clear_cookie(&self) -> HeaderValue {
        HeaderValue::from_str(&format!(
            "tong_admin=; Path=/admin; HttpOnly; SameSite=Strict; Max-Age=0{}",
            if self.secure { "; Secure" } else { "" }
        ))
        .unwrap()
    }
}
fn derive_password(password: &[u8], salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut output = [0u8; 32];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(rounds).expect("positive credential work factor"),
        salt,
        password,
        &mut output,
    );
    output
}
fn fill_random(output: &mut [u8]) -> core::Result<()> {
    for chunk in output.chunks_mut(16) {
        let value = Uuid::new_v4();
        chunk.copy_from_slice(&value.as_bytes()[..chunk.len()]);
    }
    Ok(())
}
fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .find_map(|part| {
            let (key, value) = part.trim().split_once('=')?;
            (key == name && value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| value.to_owned())
        })
}
fn origin_ok(headers: &HeaderMap, configured: &Option<String>) -> bool {
    if !headers.get("x-tong-admin").is_some_and(|v| v == "1") {
        return false;
    }
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    if let Some(expected) = configured {
        return origin == expected;
    }
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let Ok(url) = reqwest::Url::parse(origin) else {
        return false;
    };
    // Without an explicit public origin, HTTP is available by IP/localhost only.
    // This also prevents DNS rebinding from claiming an uninitialized installation.
    (origin == format!("http://{host}") || origin == format!("https://{host}"))
        && (url.scheme() == "https"
            || url.host_str().is_some_and(|h| {
                h == "localhost"
                    || h.trim_matches(['[', ']'])
                        .parse::<std::net::IpAddr>()
                        .is_ok()
            }))
}
pub(super) async fn guard(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    if !request.uri().path().starts_with("/admin/api/") {
        return next.run(request).await;
    }
    let Some(auth) = app.admin.as_ref() else {
        return ApiError("CLIENT_ROLE_REQUIRED", 409).into_response();
    };
    let path = request.uri().path();
    let login = path == "/admin/api/auth/login" && request.method() == axum::http::Method::POST;
    let setup = path == "/admin/api/setup" && request.method() == axum::http::Method::POST;
    let session_check = path == "/admin/api/session" && request.method() == axum::http::Method::GET;
    let current = auth.current(request.headers()).await;
    if !login && !setup && !session_check && current.is_none() {
        return auth_error("ADMIN_SESSION_REQUIRED", 401);
    }
    if request.method() != axum::http::Method::GET && request.method() != axum::http::Method::HEAD {
        if !origin_ok(request.headers(), &auth.origin) {
            return auth_error("ADMIN_ORIGIN_REJECTED", 403);
        }
        if !login && !setup {
            let Some((_, session)) = &current else {
                return auth_error("ADMIN_SESSION_REQUIRED", 401);
            };
            let supplied = request
                .headers()
                .get("x-csrf-token")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if supplied
                .as_bytes()
                .ct_eq(session.csrf.as_bytes())
                .unwrap_u8()
                != 1
            {
                return auth_error("ADMIN_CSRF_REJECTED", 403);
            }
        }
    }
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
fn auth_error(code: &'static str, status: u16) -> Response {
    (
        StatusCode::from_u16(status).unwrap(),
        Json(json!({"error":code})),
    )
        .into_response()
}

pub(super) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/admin/api/session", get(session))
        .route("/admin/api/setup", post(setup))
        .route("/admin/api/auth/password", post(change_password))
        .merge(crate::settings::routes())
        .route("/admin/api/auth/login", post(login))
        .route("/admin/api/auth/logout", post(logout))
        .route("/admin/api/sign/status", get(sign_status))
        .route("/admin/api/instances", get(instances).post(create_instance))
        .route(
            "/admin/api/instances/{id}",
            patch(update_instance).delete(delete_instance),
        )
        .route("/admin/api/instances/{id}/start", post(start_instance))
        .route(
            "/admin/api/instances/{id}/password-login",
            post(password_login),
        )
        .route(
            "/admin/api/instances/{id}/verification",
            get(verification).post(verify),
        )
        .route(
            "/admin/api/instances/{id}/renew-qr",
            post(renew_instance_qr),
        )
        .route("/admin/api/instances/{id}/stop", post(stop_instance))
        .route("/admin/api/instances/{id}/logout", post(logout_instance))
        .route("/admin/api/instances/{id}/qr", get(instance_qr))
        .route("/admin/api/instances/{id}/export", post(export_instance))
        .route("/admin/api/instances/{id}/resume", post(resume_instance))
        .route("/admin/api/migration/preview", post(preview_migration))
        .route("/admin/api/migration/import", post(import_migration))
        .route(
            "/admin/api/onebot/connections",
            get(connections).post(create_connection),
        )
        .route(
            "/admin/api/onebot/defaults",
            get(default_connections::get).put(default_connections::save),
        )
        .route(
            "/admin/api/onebot/connections/{id}",
            axum::routing::put(update_connection).delete(delete_connection),
        )
        .route("/admin/api/nodes", get(nodes))
        .route("/admin/api/catalog", get(catalog))
        .route("/admin/api/debug/call", post(debug_call))
        .route(
            "/admin/api/debug/call-stream",
            post(debug_console::invoke_stream),
        )
        .route("/admin/api/debug/activity", get(debug_console::activity))
        .route("/admin/api/debug/upload", post(debug_upload))
        .route("/admin/api/logs", get(logs))
        .route("/admin/api/audit", get(|| async { Json(json!([])) }))
        .route("/admin/api/streams/status", get(stream_status))
        .route("/admin/api/events", get(events))
}
async fn session(State(app): State<Arc<App>>, headers: HeaderMap) -> Json<Value> {
    let auth = app.admin.as_ref().unwrap().clone();
    let initialized = auth.credential.lock().await.is_some();
    match auth.current(&headers).await {
        Some((_, session)) => Json(
            json!({"authenticated":true,"initialized":initialized,"csrf":session.csrf,"username":session.username}),
        ),
        None => Json(json!({"authenticated":false,"initialized":initialized})),
    }
}
async fn sign_status(State(app): State<Arc<App>>) -> Json<Value> {
    Json(super::sign_health::status(app).await)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoginInput {
    username: String,
    password: String,
}
async fn make_credential(username: String, password: String) -> ApiResult<Credential> {
    if username.is_empty()
        || username.len() > 64
        || !username
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        || !(12..=256).contains(&password.chars().count())
        || password.len() > 256
    {
        return Err(ApiError("ADMIN_INITIALIZATION_INVALID", 422));
    }
    let password = Zeroizing::new(password.into_bytes());
    tokio::task::spawn_blocking(move || {
        let mut salt = [0u8; 32];
        fill_random(&mut salt)?;
        let hash = derive_password(&password, &salt, ITERATIONS);
        Ok(Credential {
            version: 1,
            username,
            iterations: ITERATIONS,
            salt: base64::engine::general_purpose::STANDARD.encode(salt),
            hash: base64::engine::general_purpose::STANDARD.encode(hash),
        })
    })
    .await
    .map_err(|_| ApiError("ADMIN_STORE_INVALID", 500))?
}
async fn setup(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let auth = app.admin.as_ref().unwrap();
    // Serialize the entire initialization, including persistence. A concurrent
    // first-run request can never replace the winner's administrator.
    let mut current = auth.credential.lock().await;
    if current.is_some() {
        return Err(ApiError("ADMIN_ALREADY_INITIALIZED", 409));
    }
    let input: LoginInput =
        serde_json::from_slice(&body).map_err(|_| ApiError("INVALID_REQUEST", 400))?;
    let credential = make_credential(input.username, input.password).await?;
    store::write_private(
        &auth.root,
        "admin.json",
        &serde_json::to_vec(&credential).unwrap(),
    )?;
    let username = credential.username.clone();
    *current = Some(credential);
    let (id, session) = auth.issue_session(username).await?;
    let mut response =
        Json(json!({"initialized":true,"username":session.username,"csrf":session.csrf}))
            .into_response();
    response
        .headers_mut()
        .append(SET_COOKIE, auth.cookie_value(&id, &headers));
    Ok(response)
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PasswordInput {
    current_password: String,
    new_password: String,
}
async fn change_password(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let auth = app.admin.as_ref().unwrap();
    let (_, session) = auth
        .current(&headers)
        .await
        .ok_or(ApiError("ADMIN_SESSION_REQUIRED", 401))?;
    let input: PasswordInput =
        serde_json::from_slice(&body).map_err(|_| ApiError("INVALID_REQUEST", 400))?;
    // Reauthentication uses the existing rate limiter and constant-time hash check.
    let (temporary, _) = auth
        .login(session.username.clone(), input.current_password)
        .await?;
    auth.sessions.lock().await.remove(&temporary);
    let credential = make_credential(session.username, input.new_password).await?;
    let mut saved = auth.credential.lock().await;
    auth.current(&headers)
        .await
        .ok_or(ApiError("ADMIN_SESSION_REQUIRED", 401))?;
    store::write_private(
        &auth.root,
        "admin.json",
        &serde_json::to_vec(&credential).unwrap(),
    )?;
    *saved = Some(credential);
    auth.sessions.lock().await.clear();
    auth.previews.lock().await.clear();
    let mut response = Json(json!({"changed":true})).into_response();
    response
        .headers_mut()
        .append(SET_COOKIE, auth.clear_cookie());
    Ok(response)
}
async fn login(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let auth = app.admin.as_ref().unwrap();
    if !origin_ok(&headers, &auth.origin) {
        return Err(ApiError("ADMIN_ORIGIN_REJECTED", 403));
    }
    let input: LoginInput =
        serde_json::from_slice(&body).map_err(|_| ApiError("INVALID_REQUEST", 400))?;
    let (id, session) = auth.login(input.username, input.password).await?;
    let mut response =
        Json(json!({"csrf":session.csrf,"username":session.username})).into_response();
    response
        .headers_mut()
        .append(SET_COOKIE, auth.cookie_value(&id, &headers));
    Ok(response)
}
async fn logout(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let auth = app.admin.as_ref().unwrap();
    if let Some(id) = cookie(&headers, "tong_admin") {
        auth.sessions.lock().await.remove(&id);
        auth.previews
            .lock()
            .await
            .retain(|_, preview| preview.session_id != id);
    }
    let mut response = Json(json!({"ok":true})).into_response();
    response
        .headers_mut()
        .append(SET_COOKIE, auth.clear_cookie());
    response
}
fn instance_rows(value: &Value) -> Vec<Value> {
    value["accounts"].as_array().into_iter().flatten().map(|row| {
        let status = &row["status"];
        let device = &row["device"];
        let code = status["code"].as_str().unwrap_or("");
        let error = row["storageCode"].as_str().or_else(|| {
            (status["running"] != true && !matches!(code, "" | "ACCOUNT_STOPPED" | "ABORTED"))
                .then_some(code)
        });
        json!({
            "id":row["id"],"displayName":row["label"],"profile":row["profile"],
            "pendingLogin":row["pendingLogin"] == true,
            "loginAttemptId":status["loginAttemptId"],"lastLoginAt":row["lastLoginAt"],
            "device":{"name":device["name"].as_str().unwrap_or("Unknown"),"model":device["name"].as_str().unwrap_or("Unknown"),"guidHex":device["guidHex"].as_str().unwrap_or(""),"androidId":"","qimei":"","signDeviceId":device["fingerprint"],"bound":row["hasSession"]},
        "uin":row["uin"].as_str().and_then(|value|value.parse::<i64>().ok()).unwrap_or(0),"nickname":row["nickname"].as_str().unwrap_or(""),
            "state":status["state"].as_str().unwrap_or("stopped"),"connected":status["running"] == true,
            "online":status["online"] == true,"tokenReady":status["tokenReady"] == true,
            "signHealthy":true,"error":error,"hasTickets":row["hasSession"] == true,
            "signingRejection":status.get("signingRejection").filter(|r| error.is_some() && r["code"].as_str() == error),
            "transferSuspended":row["transferSuspended"] == true,
            "packetDebug":row["packetDebug"] == true,"packetDebugStatus":row["packetDebugStatus"]
        })
    }).collect()
}
async fn instances(State(app): State<Arc<App>>) -> ApiResult<Json<Value>> {
    Ok(Json(Value::Array(instance_rows(&app.status().await))))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateInstance {
    display_name: String,
    profile: String,
    #[serde(default)]
    device_name: String,
}
async fn create_instance(State(app): State<Arc<App>>, body: Bytes) -> ApiResult<Json<Value>> {
    let input: CreateInstance =
        serde_json::from_slice(&body).map_err(|_| ApiError("INVALID_REQUEST", 400))?;
    let profile = core::profile::Profile::parse(&input.profile)?;
    core::check(
        !input.display_name.trim().is_empty() && input.display_name.len() <= 128,
        "INSTANCE_NAME_INVALID",
    )?;
    let manager = app.manager()?;
    let endpoint = manager
        .endpoint
        .read()
        .await
        .clone()
        .ok_or(ApiError("SIGN_NOT_CONFIGURED", 503))?;
    let caps = endpoint.capabilities_for(profile).await?;
    core::check(
        caps["role"] == "signing-service" && caps["profile"] == profile.id(),
        "SIGN_PROFILE_UNAVAILABLE",
    )?;
    let os = caps["deviceTemplate"]["osVersion"]
        .as_str()
        .ok_or(ApiError("SIGN_PROFILE_UNAVAILABLE", 503))?;
    let gate = app.connection_gate.clone().lock_owned().await;
    let (id, receipt) = manager
        .add_pending_with_receipt(
            input.display_name.trim().into(),
            os,
            (!input.device_name.trim().is_empty()).then(|| input.device_name.trim().to_owned()),
            profile,
        )
        .await?;
    commit_instance_inheritance(&app, gate, id).await?;
    let status = manager.snapshot().await;
    let mut row = instance_rows(&status)
        .into_iter()
        .find(|row| row["id"] == id.to_string())
        .ok_or(ApiError("ACCOUNT_NOT_FOUND", 404))?;
    // 只在创建响应中返回；不是登录任务编号，不能用来读取或提交验证。
    row["cleanupId"] = json!(receipt);
    Ok(Json(row))
}

async fn inherit_instance_connections(app: &Arc<App>, id: Uuid) -> ApiResult<()> {
    let manager = app.manager()?;
    let record = manager.record_by_id(id).await?;
    if let Err(error) = onebot_net::inherit_connections(app, record).await {
        // Do not leave a half-created/imported account behind on configuration failure.
        app.adapters.remove(id).await;
        manager.delete(id).await?;
        return Err(error);
    }
    Ok(())
}
async fn commit_instance_inheritance(
    app: &Arc<App>,
    gate: tokio::sync::OwnedMutexGuard<()>,
    id: Uuid,
) -> ApiResult<()> {
    let app = app.clone();
    // Keep the account and its copied defaults transaction alive when an HTTP
    // request disconnects or times out, including cleanup on failure.
    tokio::spawn(async move {
        let _gate = gate;
        inherit_instance_connections(&app, id).await
    })
    .await
    .map_err(|_| ApiError("ONEBOT_CONFIG_TASK_FAILED", 500))?
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdateInstance {
    display_name: Option<String>,
    device_name: Option<String>,
    packet_debug: Option<bool>,
    roster_cache: Option<bool>,
}
async fn update_instance(
    State(app): State<Arc<App>>,
    Path(id): Path<Uuid>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let input: UpdateInstance =
        serde_json::from_slice(&body).map_err(|_| ApiError("INVALID_REQUEST", 400))?;
    let manager = app.manager()?;
    if let Some(name) = input.display_name {
        core::check(
            !name.trim().is_empty() && name.len() <= 128,
            "INSTANCE_NAME_INVALID",
        )?;
        manager.rename(id, name.trim().into()).await?;
    }
    if let Some(name) = input.device_name {
        manager.set_device_name(id, name).await?;
    }
    if let Some(enabled) = input.packet_debug {
        manager.set_packet_debug(id, enabled).await?;
    }
    if let Some(enabled) = input.roster_cache {
        manager.set_roster_cache(id, enabled).await?;
    }
    let value = manager.snapshot().await;
    instance_rows(&value)
        .into_iter()
        .find(|row| row["id"] == id.to_string())
        .map(Json)
        .ok_or(ApiError("ACCOUNT_NOT_FOUND", 404))
}
// 公共边界只放行各处理函数真正接受的参数；空查询不能退化为无编号管理操作。
pub(super) fn query_supported(method: &str, route: &str, uri: &axum::http::Uri) -> bool {
    match (method, route) {
        (_, "/admin/api/events") => true,
        ("POST", "/admin/api/instances/{id}/start" | "/admin/api/instances/{id}/renew-qr") => {
            Query::<StartQuery>::try_from_uri(uri)
                .is_ok_and(|Query(query)| query.expected_uin.is_some())
        }
        (
            "GET" | "HEAD",
            "/admin/api/instances/{id}/qr" | "/admin/api/instances/{id}/verification",
        )
        | ("POST", "/admin/api/instances/{id}/verification" | "/admin/api/instances/{id}/stop")
        | ("DELETE", "/admin/api/instances/{id}") => Query::<AttemptQuery>::try_from_uri(uri)
            .is_ok_and(|Query(query)| query.login_attempt_id.is_some()),
        _ => false,
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StartQuery {
    expected_uin: Option<String>,
}
async fn start_instance(
    State(app): State<Arc<App>>,
    Path(id): Path<Uuid>,
    Query(query): Query<StartQuery>,
) -> ApiResult<Json<Value>> {
    let manager = app.manager()?;
    let row = manager.snapshot().await["accounts"]
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["id"] == id.to_string()).cloned())
        .ok_or(ApiError("ACCOUNT_NOT_FOUND", 404))?;
    let scan = row["pendingLogin"] == true || row["hasSession"] != true;
    let attempt = match query.expected_uin {
        Some(uin) if scan => manager.start_qr_for(id, uin).await?,
        Some(uin) => {
            core::check(row["uin"] == uin, "LOGIN_ACCOUNT_MISMATCH")?;
            manager.start_tracked(id, false).await?
        }
        None => manager.start_tracked(id, scan).await?,
    };
    started_instance(&manager.snapshot().await, id, attempt)
}
async fn renew_instance_qr(
    State(app): State<Arc<App>>,
    Path(id): Path<Uuid>,
    Query(query): Query<StartQuery>,
) -> ApiResult<Json<Value>> {
    let manager = app.manager()?;
    let attempt = match query.expected_uin {
        Some(uin) => manager.start_qr_for(id, uin).await?,
        None => manager.start_tracked(id, true).await?,
    };
    started_instance(&manager.snapshot().await, id, attempt)
}
fn started_instance(snapshot: &Value, id: Uuid, attempt: Uuid) -> ApiResult<Json<Value>> {
    let row = instance_rows(snapshot)
        .into_iter()
        .find(|row| row["id"] == id.to_string())
        .ok_or(ApiError("ACCOUNT_NOT_FOUND", 404))?;
    // 返回的快照不能把另一个调用刚创建的任务当成本次任务。
    core::check(
        row["loginAttemptId"] == attempt.to_string(),
        "LOGIN_ATTEMPT_CHANGED",
    )?;
    Ok(Json(row))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AttemptQuery {
    login_attempt_id: Option<Uuid>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordLogin {
    uin: String,
    password: String,
}

async fn password_login(
    State(app): State<Arc<App>>,
    Path(id): Path<Uuid>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    core::check(body.len() <= 4096, "INVALID_REQUEST")?;
    let input: PasswordLogin =
        serde_json::from_slice(&body).map_err(|_| ApiError("INVALID_REQUEST", 400))?;
    let password = Zeroizing::new(input.password);
    drop(body);
    let attempt = app
        .manager()?
        .login_password_tracked(id, &input.uin, password)
        .await?;
    Ok(Json(json!({"ok":true,"loginAttemptId":attempt})))
}

async fn verification(
    State(app): State<Arc<App>>,
    Path(id): Path<Uuid>,
    Query(query): Query<AttemptQuery>,
) -> ApiResult<Json<Value>> {
    let account = app.manager()?.account(Some(id)).await?;
    let challenge = account.verification_for(query.login_attempt_id).await?;
    Ok(Json(json!({"challenge":challenge})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Verify {
    id: Uuid,
    answer: tong_runtime::login::Answer,
}

async fn verify(
    State(app): State<Arc<App>>,
    Path(id): Path<Uuid>,
    Query(query): Query<AttemptQuery>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    core::check(body.len() <= 16384, "INVALID_REQUEST")?;
    let input: Verify =
        serde_json::from_slice(&body).map_err(|_| ApiError("INVALID_REQUEST", 400))?;
    let account = app.manager()?.account(Some(id)).await?;
    account
        .verify_for(query.login_attempt_id, input.id, input.answer)
        .await?;
    Ok(Json(json!({"ok":true})))
}
async fn stop_instance(
    State(app): State<Arc<App>>,
    Path(id): Path<Uuid>,
    Query(query): Query<AttemptQuery>,
) -> ApiResult<Json<Value>> {
    let manager = app.manager()?;
    if let Some(attempt) = query.login_attempt_id {
        manager.cancel_attempt(id, attempt).await?;
    } else {
        manager.stop(Some(id)).await?;
    }
    Ok(Json(
        instance_rows(&manager.snapshot().await)
            .into_iter()
            .find(|r| r["id"] == id.to_string())
            .ok_or(ApiError("ACCOUNT_NOT_FOUND", 404))?,
    ))
}
async fn logout_instance(
    State(app): State<Arc<App>>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let manager = app.manager()?;
    manager.logout(id).await?;
    Ok(Json(
        instance_rows(&manager.snapshot().await)
            .into_iter()
            .find(|r| r["id"] == id.to_string())
            .ok_or(ApiError("ACCOUNT_NOT_FOUND", 404))?,
    ))
}
async fn delete_instance(
    State(app): State<Arc<App>>,
    Path(id): Path<Uuid>,
    Query(query): Query<AttemptQuery>,
) -> ApiResult<Json<Value>> {
    let _gate = app.connection_gate.lock().await;
    let manager = app.manager()?;
    let record = manager.record_by_id(id).await?;
    let old = load_connections(&app)?;
    if let Some(attempt) = query.login_attempt_id {
        // 回收不进入人工删除的配置事务。持有连接锁检查配置，操作锁内最终裁定归属；
        // 只有实例成功回收后才移除运行适配器，拒绝路径没有需要回滚的写入。
        core::check(
            !old.iter().any(|row| row.instance_id == id.to_string())
                && !onebot_net::has_local_connections(&app, &record)?,
            "LOGIN_ATTEMPT_CHANGED",
        )?;
        manager.delete_guarded(id, Some(attempt)).await?;
        app.adapters.remove(id).await;
        return Ok(Json(json!({"ok":true})));
    }
    let next = old
        .iter()
        .filter(|row| row.instance_id != id.to_string())
        .cloned()
        .collect::<Vec<_>>();
    save_connections(&app, &next)?;
    app.adapters.remove(id).await;
    if let Err(error) = manager.delete(id).await {
        save_connections(&app, &old)?;
        let rows = old.iter().map(adapter_value).collect::<Vec<_>>();
        let _ = onebot_net::apply_account_connections(&app, record, &rows, &[]).await;
        return Err(error.into());
    }
    Ok(Json(json!({"ok":true})))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExportInput {
    password: String,
    stop_source: bool,
}
async fn export_instance(
    State(app): State<Arc<App>>,
    Path(id): Path<Uuid>,
    body: Bytes,
) -> ApiResult<Response> {
    let input: ExportInput =
        serde_json::from_slice(&body).map_err(|_| ApiError("INVALID_REQUEST", 400))?;
    let bundle = app
        .manager()?
        .export(id, Zeroizing::new(input.password), input.stop_source)
        .await?;
    let name = format!("tong-{}.tongaccount", &id.to_string()[..8]);
    let mut response = (
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        serde_json::to_vec(&bundle).unwrap(),
    )
        .into_response();
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")).unwrap(),
    );
    Ok(response)
}
async fn resume_instance(
    State(app): State<Arc<App>>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    app.manager()?.resume_local(id, true).await?;
    Ok(Json(json!({"resumed":true,"started":false})))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ImportInput {
    preview_id: String,
}
async fn preview_migration(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> ApiResult<Json<Value>> {
    let auth = app.admin.as_ref().unwrap();
    let (session_id, _) = auth
        .current(&headers)
        .await
        .ok_or(ApiError("ADMIN_SESSION_REQUIRED", 401))?;
    let mut file = None;
    let mut password = None;
    let mut fields = 0;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|_| ApiError("MIGRATION_FORM_INVALID", 400))?
    {
        fields += 1;
        match field.name() {
            Some("file") if file.is_none() => {
                let bytes = field
                    .bytes()
                    .await
                    .map_err(|_| ApiError("MIGRATION_FORM_INVALID", 400))?;
                if bytes.is_empty() || bytes.len() > tong_runtime::transfer::MAX_FILE_BYTES {
                    return Err(ApiError("MIGRATION_SIZE_INVALID", 413));
                }
                file = Some(bytes);
            }
            Some("password") if password.is_none() => {
                let value = field
                    .text()
                    .await
                    .map_err(|_| ApiError("MIGRATION_FORM_INVALID", 400))?;
                if value.len() > 256 {
                    return Err(ApiError("TRANSFER_PASSWORD_INVALID", 400));
                }
                password = Some(value);
            }
            _ => return Err(ApiError("MIGRATION_FORM_INVALID", 400)),
        }
    }
    if fields != 2 {
        return Err(ApiError("MIGRATION_FORM_INVALID", 400));
    }
    let bytes = file.ok_or(ApiError("MIGRATION_FORM_INVALID", 400))?;
    let envelope: tong_runtime::transfer::Envelope =
        serde_json::from_slice(&bytes).map_err(|_| ApiError("TRANSFER_FORMAT_INVALID", 422))?;
    let password = Zeroizing::new(password.ok_or(ApiError("TRANSFER_PASSWORD_INVALID", 400))?);
    let preview = app
        .manager()?
        .preview_import(envelope.clone(), Zeroizing::new(password.to_string()))
        .await?;
    let device_name = preview["device"]["name"].as_str().unwrap_or("Linux device");
    let preview_id = Uuid::new_v4().simple().to_string();
    let mut previews = auth.previews.lock().await;
    let now = std::time::Instant::now();
    previews.retain(|_, value| now.duration_since(value.created) < Duration::from_secs(600));
    if previews.len() >= 64 {
        return Err(ApiError("MIGRATION_PREVIEW_LIMIT", 429));
    }
    previews.insert(
        preview_id.clone(),
        MigrationPreviewState {
            session_id,
            envelope,
            password,
            created: now,
        },
    );
    Ok(Json(
        json!({"previewId":preview_id,"account":preview["uinMasked"],"profile":preview["device"]["profile"],"deviceName":device_name,"conditions":["Tong 账号迁移文件会在目标服务中离线导入，不会自动启动 QQ。","登录票据为敏感信息；启动目标前请先停止源账号。","重复的 QQ 账号或设备身份将被拒绝，避免覆盖正在运行的账号。"]}),
    ))
}
async fn import_migration(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let auth = app.admin.as_ref().unwrap();
    let (session_id, _) = auth
        .current(&headers)
        .await
        .ok_or(ApiError("ADMIN_SESSION_REQUIRED", 401))?;
    let input: ImportInput =
        serde_json::from_slice(&body).map_err(|_| ApiError("INVALID_REQUEST", 400))?;
    let (envelope, password) = {
        let mut previews = auth.previews.lock().await;
        let preview = previews
            .get(&input.preview_id)
            .ok_or(ApiError("MIGRATION_PREVIEW_EXPIRED", 404))?;
        if preview.session_id != session_id {
            return Err(ApiError("ADMIN_SESSION_REQUIRED", 401));
        }
        if preview.created.elapsed() > Duration::from_secs(600) {
            previews.remove(&input.preview_id);
            return Err(ApiError("MIGRATION_PREVIEW_EXPIRED", 404));
        }
        (
            preview.envelope.clone(),
            Zeroizing::new(preview.password.to_string()),
        )
    };
    let gate = app.connection_gate.clone().lock_owned().await;
    let id = app.manager()?.import(envelope, password, true).await?;
    commit_instance_inheritance(&app, gate, id).await?;
    auth.previews.lock().await.remove(&input.preview_id);
    let row = instance_rows(&app.manager()?.snapshot().await)
        .into_iter()
        .find(|row| row["id"] == id.to_string())
        .ok_or(ApiError("ACCOUNT_NOT_FOUND", 500))?;
    Ok(Json(row))
}
async fn instance_qr(
    State(app): State<Arc<App>>,
    Path(id): Path<Uuid>,
    Query(query): Query<AttemptQuery>,
) -> ApiResult<Response> {
    let account = app.manager()?.account(Some(id)).await?;
    let (status, qr) = account.qr_for(query.login_attempt_id).await?;
    Ok(qr_response(qr.map(|qr| qr.image), status))
}
fn qr_error(code: &str, rejection: Value) -> Value {
    let mut error = json!({"code":code,"message":code});
    // 二维码轮询可能先于账号状态刷新收到失败，只附带本次匹配的本地诊断。
    if code == "SIGNING_HTTP_OUTCOME_UNKNOWN"
        && rejection["diagnosticCode"] == "SIGNING_STORE_ERROR"
        && rejection["route"] == "create-context"
        && rejection["httpStatus"] == 503
        && rejection["remoteApiCode"] == 1503
        && rejection["code"] == code
        && rejection["remoteCode"] == "STATE_IO"
    {
        error["signingRejection"] = rejection;
    }
    json!({"error":error})
}
fn qr_response(image: Option<Vec<u8>>, status: tong_runtime::account::Status) -> Response {
    if status.online {
        return StatusCode::NO_CONTENT.into_response();
    }
    if let Some(code) = status.failure_code() {
        let body = qr_error(code, json!(status.signing_rejection));
        return (StatusCode::CONFLICT, axum::Json(body)).into_response();
    }
    if !status.running {
        return ApiError("RUNTIME_NOT_STARTED", 409).into_response();
    }
    if !matches!(
        status.state.as_str(),
        "fetching-qr" | "waiting-for-scan" | "waiting-for-confirmation"
    ) {
        return StatusCode::NO_CONTENT.into_response();
    }
    let Some(image) = image else {
        return (
            StatusCode::ACCEPTED,
            axum::Json(json!({"state":status.state,"code":"QR_NOT_READY"})),
        )
            .into_response();
    };
    (
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        image,
    )
        .into_response()
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredConnection {
    id: String,
    name: String,
    instance_id: String,
    kind: String,
    enabled: bool,
    host: String,
    port: u16,
    url: String,
    access_token: String,
    http_secret: String,
    heartbeat_seconds: u64,
    reconnect_seconds: u64,
    request_timeout_seconds: u64,
    report_self_message: bool,
    revision: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConnectionInput {
    name: String,
    instance_id: String,
    kind: String,
    enabled: bool,
    host: Option<String>,
    port: Option<u16>,
    url: Option<String>,
    access_token: Option<String>,
    http_secret: Option<String>,
    heartbeat_seconds: Option<u64>,
    reconnect_seconds: Option<u64>,
    request_timeout_seconds: Option<u64>,
    report_self_message: Option<bool>,
    revision: Option<u64>,
}
fn load_connections(app: &App) -> ApiResult<Vec<StoredConnection>> {
    store::read_private(&app.config.private_dir, "onebot-connections.json")?
        .map(|bytes| {
            serde_json::from_slice(&bytes).map_err(|_| ApiError("ONEBOT_CONFIG_INVALID", 500))
        })
        .transpose()
        .map(Option::unwrap_or_default)
}
fn save_connections(app: &App, rows: &[StoredConnection]) -> ApiResult<()> {
    store::write_private(
        &app.config.private_dir,
        "onebot-connections.json",
        &serde_json::to_vec(rows).unwrap(),
    )?;
    Ok(())
}
fn connection_value(row: &StoredConnection) -> Value {
    json!({"id":row.id,"name":row.name,"instanceId":row.instance_id,"kind":row.kind,"enabled":row.enabled,"host":row.host,"port":row.port,"url":row.url,"hasAccessToken":!row.access_token.is_empty(),"hasHttpSecret":!row.http_secret.is_empty(),"heartbeatSeconds":row.heartbeat_seconds,"reconnectSeconds":row.reconnect_seconds,"requestTimeoutSeconds":row.request_timeout_seconds,"reportSelfMessage":row.report_self_message,"revision":row.revision})
}
fn adapter_value(row: &StoredConnection) -> Value {
    let mut value = connection_value(row);
    value["accessToken"] = json!(row.access_token);
    value["httpSecret"] = json!(row.http_secret);
    value
}
async fn connection_view(app: &Arc<App>, row: &StoredConnection) -> Value {
    let mut result = connection_value(row);
    let status = if row.instance_id == onebot_net::GLOBAL_INSTANCE_ID {
        onebot_net::global_connection_status(app, &result).await
    } else {
        match Uuid::parse_str(&row.instance_id) {
            Ok(id) => match app.manager() {
                Ok(manager) => match manager.record_by_id(id).await {
                    Ok(record) => onebot_net::connection_status(app, &record, &result).await,
                    Err(_) => {
                        json!({"id":row.id,"instanceId":row.instance_id,"state":"error","error":"ACCOUNT_NOT_FOUND"})
                    }
                },
                Err(_) => Value::Null,
            },
            Err(_) => Value::Null,
        }
    };
    result["status"] = status;
    result
}
async fn connections(State(app): State<Arc<App>>) -> ApiResult<Json<Value>> {
    let rows = load_connections(&app)?;
    let mut result = Vec::with_capacity(rows.len());
    for row in rows {
        result.push(connection_view(&app, &row).await);
    }
    Ok(Json(Value::Array(result)))
}
async fn nodes(State(app): State<Arc<App>>) -> ApiResult<Json<Value>> {
    let rows = load_connections(&app)?;
    let mut result = Vec::with_capacity(rows.len());
    for row in rows {
        let view = connection_view(&app, &row).await;
        if row.instance_id == onebot_net::GLOBAL_INSTANCE_ID {
            // Account pages consume individual nodes, not the all-account summary.
            result.extend(
                view["status"]["accounts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .cloned(),
            );
        } else {
            result.push(view["status"].clone());
        }
    }
    Ok(Json(Value::Array(result)))
}
fn validate_connection_set(rows: &[StoredConnection]) -> ApiResult<()> {
    let mut names = std::collections::HashSet::new();
    let mut ports = std::collections::HashSet::new();
    for row in rows {
        core::check(
            !row.name.trim().is_empty()
                && row.name.len() <= 64
                && !row.name.chars().any(char::is_control),
            "ONEBOT_NAME_INVALID",
        )?;
        core::check(
            matches!(
                row.kind.as_str(),
                "http_api" | "forward_ws" | "reverse_ws" | "http_post"
            ),
            "ONEBOT_KIND_INVALID",
        )?;
        if row.instance_id == onebot_net::GLOBAL_INSTANCE_ID && row.kind != "reverse_ws" {
            return Err(ApiError("ONEBOT_GLOBAL_REVERSE_WS_ONLY", 422));
        }
        core::check(
            (5..=3600).contains(&row.heartbeat_seconds)
                && (1..=300).contains(&row.reconnect_seconds)
                && (1..=120).contains(&row.request_timeout_seconds),
            "ONEBOT_INTERVAL_INVALID",
        )?;
        core::check(
            row.access_token.bytes().all(|b| b.is_ascii_graphic()),
            "ONEBOT_TOKEN_INVALID",
        )?;
        core::check(
            row.http_secret.len() <= 4096 && !row.http_secret.chars().any(char::is_control),
            "ONEBOT_SECRET_INVALID",
        )?;
        let listener = matches!(row.kind.as_str(), "http_api" | "forward_ws");
        if row.enabled && listener {
            core::check(
                row.host.parse::<std::net::IpAddr>().is_ok() && (1024..=65535).contains(&row.port),
                "ONEBOT_LISTENER_INVALID",
            )?;
        } else if !listener && row.enabled {
            let url =
                reqwest::Url::parse(&row.url).map_err(|_| ApiError("ONEBOT_URL_INVALID", 422))?;
            let scheme = if row.kind == "reverse_ws" {
                ["ws", "wss"]
            } else {
                ["http", "https"]
            };
            core::check(
                scheme.contains(&url.scheme())
                    && url.host_str().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none(),
                "ONEBOT_URL_INVALID",
            )?;
        }
        if !names.insert((row.instance_id.as_str(), row.name.to_ascii_lowercase())) {
            return Err(ApiError("ONEBOT_NAME_CONFLICT", 409));
        }
        if row.enabled && listener && !ports.insert((row.host.as_str(), row.port)) {
            return Err(ApiError("ONEBOT_PORT_CONFLICT", 409));
        }
    }
    Ok(())
}
async fn build_connection(
    app: &Arc<App>,
    input: ConnectionInput,
    previous: Option<&StoredConnection>,
    id: String,
) -> ApiResult<StoredConnection> {
    let instance_id = if input.instance_id == onebot_net::GLOBAL_INSTANCE_ID {
        app.manager()?;
        if input.kind != "reverse_ws" {
            return Err(ApiError("ONEBOT_GLOBAL_REVERSE_WS_ONLY", 422));
        }
        onebot_net::GLOBAL_INSTANCE_ID.to_owned()
    } else {
        let id =
            Uuid::parse_str(&input.instance_id).map_err(|_| ApiError("INSTANCE_NOT_FOUND", 404))?;
        let record = app.manager()?.record_by_id(id).await?;
        if input.enabled && record.pending_login {
            return Err(ApiError("ONEBOT_ACCOUNT_NOT_BOUND", 409));
        }
        id.to_string()
    };
    connection_from_input(input, previous, id, instance_id)
}
fn connection_from_input(
    input: ConnectionInput,
    previous: Option<&StoredConnection>,
    id: String,
    instance_id: String,
) -> ApiResult<StoredConnection> {
    let kind = input.kind;
    if let Some(previous) = previous {
        core::check(previous.kind == kind, "ONEBOT_KIND_IMMUTABLE")?;
    }
    let name = input.name.trim().to_owned();
    core::check(!name.is_empty() && name.len() <= 64, "ONEBOT_NAME_INVALID")?;
    Ok(StoredConnection {
        id,
        name,
        instance_id,
        kind,
        enabled: input.enabled,
        host: input.host.unwrap_or_else(|| {
            previous
                .map(|v| v.host.clone())
                .unwrap_or_else(|| "127.0.0.1".into())
        }),
        port: input
            .port
            .unwrap_or_else(|| previous.map(|v| v.port).unwrap_or(3001)),
        url: input
            .url
            .unwrap_or_else(|| previous.map(|v| v.url.clone()).unwrap_or_default()),
        access_token: input
            .access_token
            .unwrap_or_else(|| previous.map(|v| v.access_token.clone()).unwrap_or_default()),
        http_secret: input
            .http_secret
            .unwrap_or_else(|| previous.map(|v| v.http_secret.clone()).unwrap_or_default()),
        heartbeat_seconds: input
            .heartbeat_seconds
            .unwrap_or_else(|| previous.map(|v| v.heartbeat_seconds).unwrap_or(15)),
        reconnect_seconds: input
            .reconnect_seconds
            .unwrap_or_else(|| previous.map(|v| v.reconnect_seconds).unwrap_or(3)),
        request_timeout_seconds: input
            .request_timeout_seconds
            .unwrap_or_else(|| previous.map(|v| v.request_timeout_seconds).unwrap_or(15)),
        report_self_message: input
            .report_self_message
            .unwrap_or_else(|| previous.map(|v| v.report_self_message).unwrap_or(true)),
        revision: previous.map_or(1, |v| v.revision.saturating_add(1)),
    })
}
async fn apply_connection_changes(
    app: &Arc<App>,
    old: &[StoredConnection],
    next: &[StoredConnection],
) -> ApiResult<()> {
    validate_connection_set(next)?;
    let manager = app.manager()?.clone();
    let changed = old
        .iter()
        .chain(next)
        .map(|row| row.instance_id.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter(|id| {
            !old.iter()
                .filter(|row| &row.instance_id == id)
                .eq(next.iter().filter(|row| &row.instance_id == id))
        })
        .collect::<std::collections::BTreeSet<_>>();
    let mut affected = std::collections::BTreeMap::new();
    if changed.contains(onebot_net::GLOBAL_INSTANCE_ID) {
        for record in manager.records().await {
            affected.insert(record.id, record);
        }
    }
    for id in changed
        .iter()
        .filter(|id| id.as_str() != onebot_net::GLOBAL_INSTANCE_ID)
    {
        let uuid = Uuid::parse_str(id).map_err(|_| ApiError("INSTANCE_NOT_FOUND", 404))?;
        affected.insert(uuid, manager.record_by_id(uuid).await?);
    }
    let configured = next.iter().map(adapter_value).collect::<Vec<_>>();
    save_connections(app, next)?;
    let mut attempted = Vec::new();
    let apply = async {
        for record in affected.into_values() {
            let instance_id = record.id.to_string();
            let managed_local_ids = old
                .iter()
                .chain(next)
                .filter(|row| row.instance_id == instance_id)
                .map(|row| row.id.clone())
                .collect::<Vec<_>>();
            // Keep the union for rollback too: newly created IDs must not
            // survive in the account-local cache after a failed transaction.
            attempted.push((record.id, managed_local_ids.clone()));
            onebot_net::apply_account_connections(app, record, &configured, &managed_local_ids)
                .await?;
        }
        Ok::<(), ApiError>(())
    }
    .await;
    if let Err(error) = apply {
        save_connections(app, old)?;
        let configured = old.iter().map(adapter_value).collect::<Vec<_>>();
        // Include the failed account, but do not touch unattempted accounts.
        for (id, managed_local_ids) in attempted {
            if let Ok(record) = manager.record_by_id(id).await {
                let _ = onebot_net::apply_account_connections(
                    app,
                    record,
                    &configured,
                    &managed_local_ids,
                )
                .await;
            }
        }
        return Err(error);
    }
    Ok(())
}
async fn commit_connection_changes(
    app: &Arc<App>,
    gate: tokio::sync::OwnedMutexGuard<()>,
    old: Vec<StoredConnection>,
    next: Vec<StoredConnection>,
) -> ApiResult<()> {
    let app = app.clone();
    let request_id = tong_runtime::logging::REQUEST_ID
        .try_with(Clone::clone)
        .ok();
    // The transaction owns the gate until application or rollback completes,
    // even if the HTTP boundary times out and drops this JoinHandle.
    tokio::spawn(async move {
        let _gate = gate;
        let apply = apply_connection_changes(&app, &old, &next);
        match request_id {
            Some(id) => tong_runtime::logging::REQUEST_ID.scope(id, apply).await,
            None => apply.await,
        }
    })
    .await
    .map_err(|_| ApiError("ONEBOT_CONFIG_TASK_FAILED", 500))?
}
async fn create_connection(State(app): State<Arc<App>>, body: Bytes) -> ApiResult<Json<Value>> {
    let gate = app.connection_gate.clone().lock_owned().await;
    let old = load_connections(&app)?;
    let input: ConnectionInput =
        serde_json::from_slice(&body).map_err(|_| ApiError("INVALID_REQUEST", 400))?;
    core::check(input.revision.is_none(), "ONEBOT_REVISION_INVALID")?;
    let row = build_connection(&app, input, None, Uuid::new_v4().to_string()).await?;
    let mut next = old.clone();
    next.push(row.clone());
    commit_connection_changes(&app, gate, old, next).await?;
    Ok(Json(connection_view(&app, &row).await))
}
async fn update_connection(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let gate = app.connection_gate.clone().lock_owned().await;
    let old = load_connections(&app)?;
    let index = old
        .iter()
        .position(|row| row.id == id)
        .ok_or(ApiError("ONEBOT_CONNECTION_NOT_FOUND", 404))?;
    let input: ConnectionInput =
        serde_json::from_slice(&body).map_err(|_| ApiError("INVALID_REQUEST", 400))?;
    if input.revision != Some(old[index].revision) {
        return Err(ApiError("ONEBOT_REVISION_CONFLICT", 409));
    }
    let row = build_connection(&app, input, Some(&old[index]), id).await?;
    let mut next = old.clone();
    next[index] = row.clone();
    commit_connection_changes(&app, gate, old, next).await?;
    Ok(Json(connection_view(&app, &row).await))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteConnectionInput {
    revision: u64,
}
async fn delete_connection(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let gate = app.connection_gate.clone().lock_owned().await;
    let old = load_connections(&app)?;
    let index = old
        .iter()
        .position(|row| row.id == id)
        .ok_or(ApiError("ONEBOT_CONNECTION_NOT_FOUND", 404))?;
    let input: DeleteConnectionInput =
        serde_json::from_slice(&body).map_err(|_| ApiError("INVALID_REQUEST", 400))?;
    if input.revision != old[index].revision {
        return Err(ApiError("ONEBOT_REVISION_CONFLICT", 409));
    }
    let mut next = old.clone();
    next.remove(index);
    commit_connection_changes(&app, gate, old, next).await?;
    Ok(Json(json!({"ok":true})))
}
async fn catalog() -> Json<Value> {
    Json(onebot::catalog()["actions"].clone())
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DebugCall {
    instance_id: Uuid,
    action: String,
    #[serde(default)]
    params: Value,
    echo: Option<Value>,
}
async fn debug_call(State(app): State<Arc<App>>, body: Bytes) -> ApiResult<Json<Value>> {
    let input: DebugCall =
        serde_json::from_slice(&body).map_err(|_| ApiError("INVALID_REQUEST", 400))?;
    core::check(input.params.is_object(), "PARAMS_OBJECT_REQUIRED")?;
    let record = app.manager()?.record_by_id(input.instance_id).await?;
    let result = onebot::last(
        app.clone(),
        record,
        json!({"action":input.action,"params":input.params,"echo":input.echo}),
    )
    .await;
    Ok(Json(result))
}
async fn debug_upload(mut multipart: Multipart) -> ApiResult<Json<Value>> {
    let mut image = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|_| ApiError("UPLOAD_INVALID", 400))?
    {
        if field.name() != Some("file") || image.is_some() {
            return Err(ApiError("UPLOAD_INVALID", 400));
        }
        let data = field
            .bytes()
            .await
            .map_err(|_| ApiError("UPLOAD_INVALID", 400))?;
        if data.len() < 12 || data.len() > 512 * 1024 {
            return Err(ApiError("UPLOAD_SIZE_INVALID", 413));
        }
        let kind = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some("image/png")
        } else if data.starts_with(&[0xff, 0xd8, 0xff]) {
            Some("image/jpeg")
        } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
            Some("image/gif")
        } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
            Some("image/webp")
        } else {
            None
        }
        .ok_or(ApiError("IMAGE_TYPE_UNSUPPORTED", 415))?;
        image = Some((data, kind));
    }
    let (data, kind) = image.ok_or(ApiError("UPLOAD_INVALID", 400))?;
    Ok(Json(
        json!({"file":format!("base64://{}",base64::engine::general_purpose::STANDARD.encode(&data)),"size":data.len(),"mediaType":kind}),
    ))
}
#[cfg(test)]
mod connection_tests;
mod debug_console;
pub(super) mod default_connections;
mod event_stream;
#[cfg(test)]
mod global_connection_tests;
#[cfg(test)]
mod packet_debug_tests;
#[cfg(test)]
mod renew_qr_tests;
use event_stream::{events, logs, stream_status};

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn connection_names_and_ports_are_unique_but_transport_kinds_are_not() {
        let make = |name: &str, kind: &str, port: u16, enabled: bool| -> StoredConnection {
            serde_json::from_value(json!({
                "id":Uuid::new_v4().to_string(),"instanceId":"same-account",
                "name":name,"kind":kind,"enabled":enabled,"host":"127.0.0.1",
                "port":port,"url":if kind=="reverse_ws" {"ws://localhost/ws"} else {"http://localhost/events"},
                "accessToken":"","httpSecret":"","heartbeatSeconds":15,
                "reconnectSeconds":3,"requestTimeoutSeconds":15,"reportSelfMessage":true,"revision":1
            })).unwrap()
        };
        for kind in ["http_api", "forward_ws", "reverse_ws", "http_post"] {
            for enabled in [false, true] {
                assert!(
                    validate_connection_set(&[
                        make("Yunzai", kind, 3001, true),
                        make("AstrBot", kind, 3002, enabled)
                    ])
                    .is_ok()
                );
            }
        }
        assert_eq!(
            validate_connection_set(&[
                make("Yunzai", "reverse_ws", 3001, true),
                make("yunzai", "http_post", 3002, false)
            ])
            .unwrap_err()
            .0,
            "ONEBOT_NAME_CONFLICT"
        );
        assert_eq!(
            validate_connection_set(&[
                make("Yunzai", "http_api", 3001, true),
                make("AstrBot", "forward_ws", 3001, true)
            ])
            .unwrap_err()
            .0,
            "ONEBOT_PORT_CONFLICT"
        );
    }
    #[tokio::test]
    async fn qr_waiting_images_online_and_failures_have_distinct_responses() {
        let mut status = tong_runtime::account::Status::default();
        assert_eq!(
            qr_response(None, status.clone()).status(),
            StatusCode::CONFLICT
        );
        status.running = true;
        status.state = "fetching-qr".into();
        status.state = "fetching-qr".into();
        status.code = "QR_FETCH_STARTED".into();
        let waiting = qr_response(None, status.clone());
        assert_eq!(waiting.status(), StatusCode::ACCEPTED);
        assert_eq!(waiting.headers()[header::CONTENT_TYPE], "application/json");
        let png = b"synthetic png".to_vec();
        let ready = qr_response(Some(png.clone()), status.clone());
        assert_eq!(ready.headers()[header::CONTENT_TYPE], "image/png");
        assert_eq!(
            to_bytes(ready.into_body(), 1024).await.unwrap().as_ref(),
            png
        );
        for state in [
            "restoring",
            "authenticating",
            "connecting",
            "registering",
            "registered-awaiting-heartbeat",
        ] {
            status.state = state.into();
            assert_eq!(
                qr_response(Some(png.clone()), status.clone()).status(),
                StatusCode::NO_CONTENT,
                "{state} must not serve a stale QR image"
            );
        }
        status.online = true;
        assert_eq!(
            qr_response(None, status.clone()).status(),
            StatusCode::NO_CONTENT
        );
        status.online = false;
        status.running = false;
        status.state = "stopped".into();
        for code in [
            "QR_EXPIRED",
            "SIGNING_UNAUTHORIZED",
            "SIGNING_SERVER_DISCONNECTED",
            "SIGNING_HTTP_OUTCOME_UNKNOWN",
        ] {
            status.code = code.into();
            let response = qr_response(None, status.clone());
            assert_eq!(response.status(), StatusCode::CONFLICT);
            let body: Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap())
                    .unwrap();
            assert_eq!(body["error"]["code"], code);
            let rows = instance_rows(&json!({"accounts":[{"status":status}]}));
            assert_eq!(rows[0]["error"], code);
        }
    }
    #[test]
    fn storage_diagnostic_matches_in_qr_error_and_instance_status() {
        let code = "SIGNING_HTTP_OUTCOME_UNKNOWN";
        let diagnostic = json!({"code":code,"diagnosticCode":"SIGNING_STORE_ERROR","httpStatus":503,"remoteApiCode":1503,
            "remoteCode":"STATE_IO","platform":"linux","route":"create-context","attempt":1,
            "reason":"创建设备目录失败：文件系统只读，请检查签名服务状态卷的挂载模式。"});
        let status = json!({"code":code,"running":false,"signingRejection":diagnostic});
        let rows = instance_rows(&json!({"accounts":[{"status":status},
            {"status":status,"storageCode":"STATE_IO"}]}));
        assert_eq!(rows[0]["signingRejection"], diagnostic);
        assert!(rows[1]["signingRejection"].is_null());
        let body = qr_error(code, diagnostic.clone());
        assert_eq!(body["error"]["signingRejection"], diagnostic);
        assert!(qr_error("STATE_IO", diagnostic)["error"]["signingRejection"].is_null());
        assert!(qr_error(code, Value::Null)["error"]["signingRejection"].is_null());
    }
    #[test]
    fn signing_rejection_is_only_exposed_for_the_matching_instance_error() {
        let diagnostic =
            json!({"code":"SIGNING_REMOTE_REJECTED","httpStatus":409,"remoteApiCode":2409});
        let status =
            json!({"code":"SIGNING_REMOTE_REJECTED","running":false,"signingRejection":diagnostic});
        let rows = instance_rows(&json!({"accounts":[{"status":status},
            {"status":status,"storageCode":"STORAGE_BUSY"},
            {"status":{"running":true,"signingRejection":diagnostic}}]}));
        assert_eq!(rows[0]["signingRejection"], diagnostic);
        assert!(rows[1]["signingRejection"].is_null());
        assert!(rows[2]["signingRejection"].is_null());
    }
    #[test]
    fn password_derivation_matches_pbkdf2_hmac_sha256() {
        let actual = derive_password(b"password", b"salt", 2);
        assert_eq!(
            hex::encode(actual),
            "ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43"
        );
    }
}
