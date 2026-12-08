use axum::{
    Json, Router,
    body::{Body, Bytes, to_bytes},
    extract::{MatchedPath, Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use clap::Parser;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{path::PathBuf, sync::Arc, time::Instant};
use tokio::sync::RwLock;
use tong_runtime::{
    core::{self, Error},
    store,
};
use uuid::Uuid;

#[derive(Parser)]
#[command(
    version,
    about = "Tong QQ protocol client: independent accounts, remote signing and local WebUI"
)]
struct Args {
    #[cfg(feature = "synthetic-peer")]
    #[arg(long, required=true, action=clap::ArgAction::SetTrue)]
    synthetic_peer: bool,
    #[arg(long, default_value_t = 8099)]
    port: u16,
    #[arg(long, default_value = ".private/rust-client")]
    private_dir: PathBuf,
    #[arg(long, default_value = "webui/dist")]
    ui_dir: PathBuf,
    #[arg(long, default_value_t = true, action=clap::ArgAction::Set)]
    log_messages: bool,
}
// Old connection.json belongs to the removed signer; configure Tong.sign afresh.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Saved {
    server_url: String,
    credential: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Input {
    server_url: String,
    token: Option<String>,
}
struct App {
    root: PathBuf,
    connection: RwLock<Saved>,
    control: Arc<tong_server::App>,
    port: u16,
    stop: tokio_util::sync::CancellationToken,
}
fn failure(code: &'static str, status: u16, id: &str) -> Response {
    (
        StatusCode::from_u16(status).unwrap(),
        Json(json!({"requestId":id,"error":{"code":code,"message":code}})),
    )
        .into_response()
}
fn validate(url: &str) -> core::Result<String> {
    let u = reqwest::Url::parse(url).map_err(|_| Error {
        code: "CONNECTION_URL_INVALID",
    })?;
    core::check(
        matches!(u.scheme(), "http" | "https")
            && u.host_str().is_some()
            && u.username().is_empty()
            && u.password().is_none()
            && u.query().is_none()
            && u.fragment().is_none()
            && u.path() == "/",
        "CONNECTION_URL_INVALID",
    )?;
    Ok(u.as_str().trim_end_matches('/').into())
}
#[cfg(windows)]
fn protect(bytes: &[u8], encrypt: bool) -> core::Result<Vec<u8>> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr() as *mut u8,
    };
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    // DPAPI current-user protection; no UI and no credentials in argv or public responses.
    let ok = unsafe {
        if encrypt {
            CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        }
    };
    core::check(ok != 0, "CREDENTIAL_PROTECTION_FAILED")?;
    let value = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
    unsafe {
        LocalFree(out.pbData as *mut _);
    }
    Ok(value)
}
#[cfg(not(windows))]
fn protect(bytes: &[u8], _encrypt: bool) -> core::Result<Vec<u8>> {
    Ok(bytes.to_vec())
}
fn token(saved: &Saved) -> core::Result<String> {
    let bytes = hex::decode(&saved.credential).map_err(|_| Error {
        code: "CREDENTIAL_INVALID",
    })?;
    String::from_utf8(protect(&bytes, false)?).map_err(|_| Error {
        code: "CREDENTIAL_INVALID",
    })
}
async fn boundary(State(app): State<Arc<App>>, mut req: Request, next: Next) -> Response {
    let start = Instant::now();
    let id = Uuid::new_v4().to_string();
    req.headers_mut()
        .insert("x-request-id", HeaderValue::from_str(&id).unwrap());
    req.extensions_mut().insert(id.clone());
    let method = req.method().to_string();
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map_or("static", |p| p.as_str())
        .to_owned();
    let expected = format!("127.0.0.1:{}", app.port);
    let localhost = format!("localhost:{}", app.port);
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let origin = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok());
    let static_navigation = req.method() == "GET"
        && req
            .headers()
            .get("sec-fetch-mode")
            .is_some_and(|v| v == "navigate")
        && req
            .headers()
            .get("sec-fetch-dest")
            .is_some_and(|v| v == "document")
        && !["/client/", "/v1/", "/api/", "/healthz", "/readyz"]
            .iter()
            .any(|p| req.uri().path().starts_with(p));
    let rejection = if (host != expected && host != localhost)
        || origin.is_some_and(|o| o != format!("http://{host}"))
        || req
            .headers()
            .get("sec-fetch-site")
            .is_some_and(|v| v == "cross-site")
            && !static_navigation
    {
        Some(("LOCAL_ORIGIN_REJECTED", 403))
    } else if req.method() == "POST"
        && req.uri().path() != "/api/debug/upload"
        && req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_none_or(|v| !v.starts_with("application/json"))
    {
        Some(("CONTENT_TYPE_UNSUPPORTED", 415))
    } else {
        None
    };
    let mut r = match rejection {
        Some((code, status)) => failure(code, status, &id),
        None => next.run(req).await,
    };
    let status = r.status();
    let mut code = if status.is_success() {
        "HTTP_OK".to_owned()
    } else {
        "HTTP_ERROR".to_owned()
    };
    if !status.is_success() {
        let (parts, body) = r.into_parts();
        let bytes = to_bytes(body, 4 * 1024 * 1024).await.unwrap_or_default();
        let value = serde_json::from_slice::<serde_json::Value>(&bytes).ok();
        if let Some(c) = value.as_ref().and_then(|v| v["error"]["code"].as_str()) {
            // Codes are validated before logging; remote prose is never logged.
            if c.len() <= 100
                && c.bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            {
                code = c.into();
            }
        }
        if code == "HTTP_ERROR" {
            code = if status.as_u16() == 413 {
                "BODY_TOO_LARGE"
            } else {
                "INVALID_REQUEST"
            }
            .into();
        }
        let mut data = json!({"requestId":id,"error":{"code":code,"message":code}});
        if let Some(delivery) = value.as_ref().and_then(|v| v["delivery"].as_str())
            && ["not-sent", "unknown", "server-accepted", "server-rejected"].contains(&delivery)
        {
            data["delivery"] = delivery.into();
        }
        r = Response::from_parts(parts, Body::from(serde_json::to_vec(&data).unwrap()));
        r.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
    }
    let ms = start.elapsed().as_millis() as u64;
    // Other API routes have already recorded the request at the shared server boundary.
    if rejection.is_some() || route.starts_with("/client/") || route == "static" {
        app.control
            .record_web_request(&id, &method, &route, status.as_u16(), ms, &code);
    }
    if status.is_success() && (method == "GET" || route == "static") {
        tracing::debug!(operation="client-http",request_id=%id,method,route,status=status.as_u16(),duration_ms=ms,code);
    } else {
        tracing::info!(operation="client-http",request_id=%id,method,route,status=status.as_u16(),duration_ms=ms,code);
    }
    r.headers_mut()
        .insert("x-request-id", HeaderValue::from_str(&id).unwrap());
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r.headers_mut().insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    r.headers_mut()
        .insert("x-frame-options", HeaderValue::from_static("DENY"));
    r.headers_mut()
        .insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    r
}
async fn connection(State(app): State<Arc<App>>) -> Json<serde_json::Value> {
    let c = app.connection.read().await;
    Json(
        json!({"serverUrl":c.server_url,"tokenSet":!c.credential.is_empty(),"role":"client","implementation":"rust"}),
    )
}
async fn save(
    State(app): State<Arc<App>>,
    axum::Extension(id): axum::Extension<String>,
    body: Bytes,
) -> Response {
    let work = async {
        let input: Input = serde_json::from_slice(&body).map_err(|_| Error {
            code: "CONNECTION_CONFIG_INVALID",
        })?;
        let url = validate(&input.server_url)?;
        let mut c = app.connection.write().await;
        let credential = match input.token {
            Some(token) => {
                core::check(
                    (4..=256).contains(&token.len())
                        && token.bytes().all(|b| (33..=126).contains(&b)),
                    "CREDENTIAL_INVALID",
                )?;
                hex::encode(protect(token.as_bytes(), true)?)
            }
            None => {
                core::check(
                    url == c.server_url && !c.credential.is_empty(),
                    "CREDENTIAL_REQUIRED",
                )?;
                c.credential.clone()
            }
        };
        let next = Saved {
            server_url: url,
            credential,
        };
        let endpoint = tong_runtime::remote::Endpoint::new_tong(&next.server_url, &token(&next)?)?;
        app.control
            .manager
            .as_ref()
            .unwrap()
            .configure(endpoint, || {
                store::write_private(
                    &app.root,
                    "tong-connection.json",
                    &serde_json::to_vec(&next).unwrap(),
                )
            })
            .await?;
        *c = next;
        Ok::<_, Error>(())
    }
    .await;
    match work {
        Ok(()) => {
            tracing::info!(operation="connection-save",request_id=%id,code="CONNECTION_SAVED");
            Json(json!({"saved":true,"requestId":id})).into_response()
        }
        Err(e) => failure(e.code, 400, &id),
    }
}
async fn test(
    State(app): State<Arc<App>>,
    axum::Extension(id): axum::Extension<String>,
) -> Response {
    let result = async {
        let endpoint = app
            .control
            .manager
            .as_ref()
            .unwrap()
            .endpoint
            .read()
            .await
            .clone()
            .ok_or(Error {
                code: "CONNECTION_NOT_CONFIGURED",
            })?;
        let caps = endpoint.capabilities(&id).await?;
        core::check(
            caps["role"] == "signing-service" && caps["profile"] == core::PROFILE,
            "SIGNING_SERVER_ROLE_MISMATCH",
        )?;
        Ok::<_, Error>(caps)
    }
    .await;
    match result {
        Ok(caps) => Json(json!({"connected":true,"requestId":id,"server":caps})).into_response(),
        Err(e) => failure(e.code, 502, &id),
    }
}

async fn shutdown_request(State(app): State<Arc<App>>) -> Json<serde_json::Value> {
    app.stop.cancel();
    Json(json!({"accepted":true}))
}
fn main() -> std::process::ExitCode {
    tong_runtime::executor::build()
        .expect("runtime initialization")
        .block_on(run())
}

async fn run() -> std::process::ExitCode {
    let _logs = tong_runtime::logging::init().expect("logging");
    let a = Args::parse();
    #[cfg(feature = "synthetic-peer")]
    if !a.synthetic_peer {
        return std::process::ExitCode::FAILURE;
    }
    let result=async{let root=store::private_directory(&a.private_dir)?;let saved=store::read_private(&root,"tong-connection.json")?.map(|b|serde_json::from_slice::<Saved>(&b).map_err(|_|Error{code:"CONNECTION_CONFIG_INVALID"})).transpose()?.unwrap_or_default();
        if !saved.server_url.is_empty(){validate(&saved.server_url)?;token(&saved)?;}
        let control=tong_server::open_client(tong_server::Config{private_dir:root.clone(),ui_dir:a.ui_dir.clone(),log_messages:a.log_messages,max_requests:32})?;
        if !saved.server_url.is_empty(){control.manager.as_ref().unwrap().set_endpoint(tong_runtime::remote::Endpoint::new_tong(&saved.server_url,&token(&saved)?)?).await?;}
        tong_server::onebot_net::restore(&control).await.map_err(|e|Error{code:e.0})?;
        if let Ok(ids)=std::env::var("TONG_RESTART_ACCOUNTS") {for id in ids.split(',').filter(|s|!s.is_empty()){let id=Uuid::parse_str(id).map_err(|_|Error{code:"RESTART_STATE_INVALID"})?;control.manager.as_ref().unwrap().start(Some(id),false).await?;}}
        let restart_accounts=control.restart_accounts.clone();
        let stop=control.stop.clone();let app=Arc::new(App{stop:stop.clone(),root,connection:RwLock::new(saved),control:control.clone(),port:a.port});
        let settings=Router::new().route("/client/connection",get(connection).post(save)).route("/client/test",post(test)).route("/client/signing/status",get(test)).route("/client/shutdown",post(shutdown_request)).with_state(app.clone());
        let router=tong_server::router(control.clone()).merge(settings)
            .layer(axum::extract::DefaultBodyLimit::max(2*1024*1024+1024)).layer(middleware::from_fn_with_state(app.clone(),boundary));
        let listener=tokio::net::TcpListener::bind(("127.0.0.1",a.port)).await.map_err(|_|Error{code:"LISTEN_FAILED"})?;
        tracing::info!(operation="startup",code="CLIENT_READY",role="protocol-client",qq_connection_role="client",ticket_owner="client",message_content=a.log_messages,version=env!("CARGO_PKG_VERSION"),build=option_env!("TONG_BUILD_ID").unwrap_or("unidentified-local-build"),log_filter=%tong_runtime::logging::level(),address=%listener.local_addr().unwrap());
        control.manager.as_ref().unwrap().restore_running().await;
        axum::serve(listener,router).with_graceful_shutdown(async move{#[cfg(unix)]{let mut term=tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).unwrap();tokio::select!{_=term.recv()=>{},_=tokio::signal::ctrl_c()=>{},_=stop.cancelled()=>{}}}#[cfg(not(unix))]{tokio::select!{_=tokio::signal::ctrl_c()=>{},_=stop.cancelled()=>{}}}stop.cancel();if let Err(e)=control.close().await{tracing::error!(operation="shutdown",code=e.code);}
        tracing::info!(operation="shutdown",code="CLIENT_CLOSED",dropped_log_lines=tong_runtime::logging::dropped());}).await.map_err(|_|Error{code:"HTTP_SERVE_FAILED"})?;
        let restart=restart_accounts.lock().await.take();
        Ok::<_,Error>(restart)}.await;
    match result {
        Err(e) => {
            tracing::error!(operation = "failure", code = e.code);
            return std::process::ExitCode::FAILURE;
        }
        Ok(Some(accounts)) => {
            let launched = (|| -> std::io::Result<()> {
                let mut child = std::process::Command::new(std::env::current_exe()?);
                child
                    .args(std::env::args_os().skip(1))
                    .env(
                        "TONG_RESTART_ACCOUNTS",
                        accounts
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(","),
                    )
                    .stdin(std::process::Stdio::null());
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    child.creation_flags(0x08000000);
                }
                child.spawn()?;
                Ok(())
            })();
            if launched.is_err() {
                tracing::error!(operation = "restart", code = "RESTART_SPAWN_FAILED");
                return std::process::ExitCode::FAILURE;
            }
        }
        Ok(None) => {}
    }
    std::process::ExitCode::SUCCESS
}
