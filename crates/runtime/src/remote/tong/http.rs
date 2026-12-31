//! A logical mutation owns its immutable wire body and key, including when its waiter is dropped.
use super::*;
use crate::remote::rejection::{self, SigningRejection};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::sync::{Mutex, Notify};
use tracing::Instrument;

/// After a transient outage a single queued request tests the route. The probe
/// owns its normal idempotency key, so retry never sends a second QQ packet.
#[derive(Default)]
pub(in crate::remote) struct Admission {
    backoff: std::sync::Mutex<Option<(tokio::time::Instant, u32)>>,
    probe: Mutex<()>,
}

impl Admission {
    async fn enter(&self) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        if self.backoff.lock().unwrap().is_none() {
            return None;
        }
        let guard = self.probe.lock().await;
        let (until, _) = (*self.backoff.lock().unwrap())?;
        tokio::time::sleep_until(until).await;
        Some(guard)
    }

    fn unavailable(&self) {
        let mut pause = self.backoff.lock().unwrap();
        let now = tokio::time::Instant::now();
        if pause.is_some_and(|(until, _)| until > now) {
            return;
        }
        let exponent = pause.map_or(0, |(_, n)| (n + 1).min(4));
        *pause = Some((
            now + Duration::from_millis(150 << exponent) + jitter(100),
            exponent,
        ));
    }
}

#[derive(Default)]
pub(in crate::remote) struct Transport {
    compact: bool,
    instance: Option<uuid::Uuid>,
    commands: Option<String>,
    operation: &'static str,
    action: Option<&'static str>,
    platform: Option<&'static str>,
}

pub(in crate::remote) struct LogicalRequest {
    pub(in crate::remote) path: String,
    key: String,
    transport: Transport,
    body: Zeroizing<Vec<u8>>,
    result: Mutex<Option<Result<Value>>>,
    ready: Notify,
}
impl LogicalRequest {
    pub fn start(endpoint: Endpoint, path: String, body: Value) -> Arc<Self> {
        Self::with_commands(endpoint, path, body, None)
    }

    pub fn with_commands(
        endpoint: Endpoint,
        path: String,
        mut body: Value,
        revision: Option<&str>,
    ) -> Arc<Self> {
        let create = path.ends_with("/contexts");
        let instance = (create && endpoint.presence.control.load(Ordering::Acquire))
            .then(|| endpoint.presence.instance());
        let compact = endpoint.shared.compact.load(Ordering::Acquire) && !create;
        let operation = match body["op"]
            .as_str()
            .or_else(|| body["action"]["op"].as_str())
        {
            Some("next") => "next",
            Some("report_next") => "report_next",
            _ => route(&path),
        };
        // 诊断只读取编码前的白名单字段，不保存原始参数，也不参与传输协商。
        let action = rejection::action(&body);
        let platform = rejection::platform(&path, &body);
        let login_attempt = endpoint.rejections.lock().unwrap().login_attempt;
        if compact {
            wire::encode(&mut body);
        }
        let commands = revision
            .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_owned);
        let request = Arc::new(Self {
            path,
            transport: Transport {
                compact,
                instance,
                commands,
                operation,
                action,
                platform,
            },
            key: uuid::Uuid::new_v4().to_string(),
            body: Zeroizing::new(serde_json::to_vec(&body).expect("JSON value")),
            result: Mutex::new(None),
            ready: Notify::new(),
        });
        let pending = request.clone();
        let correlation = crate::logging::REQUEST_ID
            .try_with(Clone::clone)
            .unwrap_or_default();
        let parent = crate::logging::PARENT_REQUEST_ID
            .try_with(Clone::clone)
            .unwrap_or_default();
        tokio::spawn(
            crate::logging::REQUEST_ID
                .scope(
                    correlation,
                    crate::logging::PARENT_REQUEST_ID.scope(parent, async move {
                        // All attempts share a single immutable key and encoded body.
                        let result = tokio::time::timeout(Duration::from_secs(45), async {
                            let mut uncertain = None;
                            for attempt in 0..3 {
                                if attempt > 0 {
                                    tokio::time::sleep(
                                        Duration::from_millis(250 << attempt) + jitter(250),
                                    )
                                    .await;
                                }
                                let result = send(
                                    &endpoint,
                                    reqwest::Method::POST,
                                    &pending.path,
                                    Some((&pending.key, &pending.body, &pending.transport)),
                                    attempt + 1,
                                )
                                .await;
                                if attempt < 2
                                    && result
                                        .as_ref()
                                        .is_err_and(|e| e.code == "SIGNING_RESOURCE_EXHAUSTED")
                                {
                                    continue;
                                }
                                if result
                                    .as_ref()
                                    .is_err_and(|e| e.code == "SIGNING_HTTP_OUTCOME_UNKNOWN")
                                {
                                    uncertain = result.err();
                                    continue;
                                }
                                // Admission/rate errors on a reconciliation attempt do not settle the
                                // earlier execution. Only an immutable successful receipt can advance it.
                                if uncertain.is_some() && result.is_err() {
                                    continue;
                                }
                                return result;
                            }
                            Err(uncertain.unwrap_or_else(Failure::unknown))
                        })
                        .await
                        .unwrap_or_else(|_| Err(Failure::unknown()))
                        .map_err(|failure| {
                            // 每次失败都写日志，只有最终未恢复的逻辑请求才进入账号诊断。
                            if let Some(diagnostic) = failure.diagnostic {
                                endpoint
                                    .rejections
                                    .lock()
                                    .unwrap()
                                    .record(login_attempt, *diagnostic);
                            }
                            Error { code: failure.code }
                        });
                        *pending.result.lock().await = Some(result);
                        pending.ready.notify_waiters();
                    }),
                )
                .in_current_span(),
        );
        request
    }
    pub async fn receipt(&self) -> Result<Value> {
        loop {
            let notified = self.ready.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(result) = self.result.lock().await.as_ref() {
                return result.clone();
            }
            notified.await;
        }
    }
    /// Recovery may retrieve an ambiguous receipt using the exact original key
    /// and bytes. It never grants permission to replay the corresponding QQ packet.
    pub async fn retry_receipt(&self, endpoint: &Endpoint) {
        if self.receipt().await.as_ref().is_err_and(|e| {
            e.code == "SIGNING_HTTP_OUTCOME_UNKNOWN"
                || (self.is_close() && e.code == "SIGNING_SERVER_DISCONNECTED")
        }) {
            let result = send(
                endpoint,
                reqwest::Method::POST,
                &self.path,
                Some((&self.key, &self.body, &self.transport)),
                2,
            )
            .await
            .map_err(Failure::into_error);
            if result.is_ok()
                || (self.is_close()
                    && result
                        .as_ref()
                        .is_err_and(|e| e.code == "SIGNING_CONTEXT_EXPIRED"))
            {
                *self.result.lock().await = Some(result);
            }
        }
    }
    pub fn is_close(&self) -> bool {
        // 收尾判定独立于日志操作名白名单。
        let body: Value = serde_json::from_slice(&self.body).expect("logical request JSON");
        body["op"] == "close" || body["action"]["op"] == "close"
    }
}

// 诊断只随当前请求返回。共享查询、旧请求对账均不写入当前登录。
struct Failure {
    code: &'static str,
    diagnostic: Option<Box<SigningRejection>>,
}

impl Failure {
    fn unknown() -> Self {
        Self {
            code: "SIGNING_HTTP_OUTCOME_UNKNOWN",
            diagnostic: None,
        }
    }

    fn into_error(self) -> Error {
        Error { code: self.code }
    }
}

pub(in crate::remote) async fn get(endpoint: &Endpoint, path: &str, attempt: u8) -> Result<Value> {
    send(endpoint, reqwest::Method::GET, path, None, attempt)
        .await
        .map_err(Failure::into_error)
}

async fn send(
    endpoint: &Endpoint,
    method: reqwest::Method,
    path: &str,
    mutation: Option<(&str, &[u8], &Transport)>,
    attempt: u8,
) -> std::result::Result<Value, Failure> {
    let _permit = if mutation.is_some() {
        Some(
            endpoint
                .shared
                .requests
                .acquire()
                .await
                .expect("endpoint semaphore"),
        )
    } else {
        None
    };
    let admission = &endpoint.shared.admission;
    let probe = if mutation.is_some() {
        admission.enter().await
    } else {
        None
    };
    let stats = &endpoint.presence.traffic;
    if attempt > 1 {
        stats.retries.fetch_add(1, Ordering::Relaxed);
    }
    let operation = mutation.map_or_else(|| route(path), |(_, _, t)| t.operation);
    let counter = match operation {
        "healthz" => &stats.health,
        "capabilities" => &stats.capabilities,
        "next" => &stats.next,
        "report_next" => &stats.report_next,
        "sign" => &stats.sign,
        _ => &stats.actions,
    };
    let mut request = endpoint
        .http
        .request(method, format!("{}{path}", endpoint.url))
        .bearer_auth(endpoint.token.as_str());
    let action = mutation.and_then(|(_, _, t)| t.action);
    let platform = mutation.and_then(|(_, _, t)| t.platform);
    // 能力查询和探活由整个端点共用，不能使用首个请求者的账号身份。
    let shared_events = if mutation.is_none() {
        endpoint.events.as_ref().map(crate::Events::unscoped)
    } else {
        None
    };
    let events = shared_events.as_ref().or(endpoint.events.as_ref());
    if let Some((key, body, transport)) = mutation {
        if let Some(instance) = transport.instance {
            request = request.header("x-tong-client-id", instance.to_string());
        }
        if transport.compact {
            request = request.header("x-tong-wire", "1");
            if let Some(revision) = &transport.commands {
                request = request.header("x-tong-commands", revision);
            }
        }
        request = request
            .header("Content-Type", "application/json")
            .header("Idempotency-Key", key)
            .body(body.to_vec());
    }
    let unknown = || Error {
        code: if mutation.is_some() {
            "SIGNING_HTTP_OUTCOME_UNKNOWN"
        } else {
            "SIGNING_SERVER_DISCONNECTED"
        },
    };
    let failed = |stage, status, code, timeout| {
        // Only fixed categories: reqwest errors can contain URLs, and response
        // bodies can contain credentials, signatures or untrusted remote text.
        if let Some(events) = events {
            events.publish(
                "sign-http",
                json!({"route":route(path), "action":action, "platform":platform, "attempt":attempt, "stage":stage,
                "httpStatus":status,"timeout":timeout,"code":code}),
            );
        } else {
            tracing::warn!(
                operation = "sign-http",
                route = route(path),
                action,
                platform,
                attempt,
                stage,
                http_status = status,
                timeout,
                code,
            );
        }
        Failure {
            code,
            diagnostic: None,
        }
    };
    counter.send(mutation.map_or(0, |(_, body, _)| body.len()));
    let response = request.send().await.map_err(|error| {
        if mutation.is_some() {
            admission.unavailable();
        }
        // Connector failures (DNS/TCP/TLS) happen before the HTTP request can
        // reach the service. A timeout alone is NOT proof of non-delivery.
        // LogicalRequest still preserves ambiguity from any earlier attempt.
        let (stage, code) = if error.is_connect() {
            ("connect", "SIGNING_SERVER_DISCONNECTED")
        } else {
            ("request", unknown().code)
        };
        failed(stage, None, code, error.is_timeout())
    })?;
    let status = response.status();
    if mutation.is_some() && matches!(status.as_u16(), 429 | 502..=504) {
        admission.unavailable();
    } else if probe.is_some() {
        *admission.backoff.lock().unwrap() = None;
    }
    drop(probe);
    let remote_request_id = rejection::request_id(response.headers());
    let response_failed =
        |stage, timeout| failed(stage, Some(status.as_u16()), unknown().code, timeout);
    let mut stream = response.bytes_stream();
    let mut bytes = Zeroizing::new(Vec::new());
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| response_failed("response-body", error.is_timeout()))?;
        if bytes.len() + chunk.len() > 4 * 1024 * 1024 {
            return Err(response_failed("response-limit", false));
        }
        bytes.extend_from_slice(&chunk);
    }
    counter.receive(bytes.len());
    if matches!(status.as_u16(), 401 | 403) {
        endpoint.invalidate_capabilities();
    }
    let mut value: Value = serde_json::from_slice(&bytes).map_err(|_| {
        if status.as_u16() == 429 && mutation.is_some() {
            failed(
                "rate-limited",
                Some(429),
                "SIGNING_RESOURCE_EXHAUSTED",
                false,
            )
        } else {
            response_failed("response-json", false)
        }
    })?;
    if status.is_success() && value["code"].as_i64() == Some(0) {
        let inner = value
            .get_mut("value")
            .ok_or_else(|| response_failed("response-envelope", false))?;
        if mutation.is_some_and(|(_, _, t)| t.compact) {
            wire::decode(inner).ok_or_else(|| response_failed("response-encoding", false))?;
        }
        if matches!(operation, "next" | "report_next") {
            let result = if inner["request"].is_null() {
                &stats.empty
            } else {
                &stats.claimed
            };
            result.fetch_add(1, Ordering::Relaxed);
        }
        return Ok(inner.take());
    }
    let message = value["message"].as_str().unwrap_or("");
    let code = match message {
        "HTTP_OUTCOME_UNKNOWN_RECONCILE_SAME_KEY" | "OWNER_TASK_FAILED" => {
            "SIGNING_HTTP_OUTCOME_UNKNOWN"
        }
        "IDEMPOTENCY_CONFLICT" => "SIGNING_IDEMPOTENCY_CONFLICT",
        "GENERATION_MISMATCH" | "GENERATION_OR_CONNECTION_MISMATCH" => {
            "SIGNING_GENERATION_MISMATCH"
        }
        "CONNECTION_MISMATCH" | "CALLBACK_BINDING_MISMATCH" | "TRANSPORT_UIN_MISMATCH" => {
            "SIGNING_CALLBACK_BINDING"
        }
        "TRANSPORT_SEQUENCE_REUSED"
        | "CONNECTION_OR_SEQUENCE_INVALID"
        | "SEQUENCE_ALREADY_USED" => "SIGNING_SEQUENCE_REUSED",
        "CONTEXT_CLOSED" | "CONTEXT_OR_HANDLE_NOT_FOUND" => "SIGNING_CONTEXT_EXPIRED",
        "LOGIN_CHALLENGE_EXPIRED" => "LOGIN_CHALLENGE_EXPIRED",
        "RESOURCE_LIMIT" => "SIGNING_RESOURCE_EXHAUSTED",
        "UNAUTHORIZED" | "ACCESS_TOKEN_INVALID" => "SIGNING_UNAUTHORIZED",
        "ACCOUNT_QUOTA_REQUIRED" => "SIGNING_QUOTA_REQUIRED",
        "ACCOUNT_QUOTA_EXCEEDED" => "SIGNING_QUOTA_EXCEEDED",
        "ACCOUNT_REVOKED" => "SIGNING_ACCOUNT_REVOKED",
        "ACCOUNT_IDENTITY_REQUIRED" => "SIGNING_IDENTITY_REQUIRED",
        "SECURITY_REQUEST_NOT_DUE" => "SECURITY_REQUEST_NOT_DUE",
        "ACCOUNT_STAGE_REQUIRED" => "TONG_SIGN_FRESH_QR_REQUIRED",
        "DEVICE_OWNER_BUSY" | "DEVICE_SIGNING_BUSY" => "SIGNING_DEVICE_BUSY",
        "SESSION_STORE_BUSY" => "SIGNING_DEVICE_STORE_BUSY",
        "SIGN_STORE_BINDING" => "SIGNING_DEVICE_BINDING_MISMATCH",
        "RECOVERY_BINDING_MISMATCH" => "SIGNING_RECOVERY_BINDING_MISMATCH",
        "RECOVERY_EXPIRED" => "SIGNING_RECOVERY_EXPIRED",
        "RECOVERY_STATE" | "SESSION_VERIFICATION_REQUIRED" | "RECOVERY_INITIALIZATION_REQUIRED" => {
            "SIGNING_RECOVERY_STATE"
        }
        "SIGNING_PLATFORM_UNSUPPORTED"
        | "TOKEN_SOURCE_PLATFORM"
        | "MACOS_PROFILE_REQUIRES_LINUX_X64" => "SIGN_PROFILE_UNAVAILABLE",
        "SECURITY_ECDSA_REJECTED" => "SECURITY_ECDSA_REJECTED",
        "SECURITY_GCM_AUTHENTICATION" => "SECURITY_GCM_AUTHENTICATION",
        "MACOS_AUTHENTICATED_TOKEN_UNAVAILABLE" | "SECURITY_AUTHENTICATED_TOKEN_UNAVAILABLE" => {
            "SECURITY_AUTHENTICATED_TOKEN_UNAVAILABLE"
        }
        "JSON_INVALID" => "SIGNING_PROTOCOL_UNSUPPORTED",
        _ if status == reqwest::StatusCode::UNAUTHORIZED => "SIGNING_UNAUTHORIZED",
        _ if status == reqwest::StatusCode::NOT_FOUND => "SIGNING_CONTEXT_EXPIRED",
        _ if status == reqwest::StatusCode::TOO_MANY_REQUESTS => "SIGNING_RESOURCE_EXHAUSTED",
        _ if matches!(status.as_u16(), 502..=504)
            || (status.is_server_error() && value["code"].as_i64().is_none()) =>
        {
            "SIGNING_HTTP_OUTCOME_UNKNOWN"
        }
        _ => "SIGNING_REMOTE_REJECTED",
    };
    // A busy or unavailable health endpoint says nothing about an account's
    // owner. Preserve explicit denials and the normal mutation error mapping.
    let code = if path == "/healthz"
        && (status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS)
        && !authorization_denied(code)
    {
        "SIGNING_SERVER_DISCONNECTED"
    } else {
        code
    };
    // 以上错误码完全由上游协议决定。扩展诊断不得改变重试、对账或设备占用。
    let remote_api_code = value["code"].as_i64();
    let (category, reason, remote_code) =
        rejection::classify(status, remote_api_code, route(path), &value);
    let diagnostic_code =
        (category != code && remote_code != "UNRECOGNIZED_REMOTE_ERROR").then_some(category);
    let diagnostic = if let Some(events) = events {
        let rejection = Box::new(SigningRejection {
            diagnostic_code,
            code,
            reason,
            remote_code,
            remote_api_code,
            remote_request_id,
            http_status: status.as_u16(),
            route: route(path),
            action,
            platform,
            attempt,
        });
        let mut data = json!(rejection);
        data["stage"] = json!("remote-rejection");
        events.publish("sign-http", data);
        Some(rejection)
    } else {
        tracing::warn!(
            operation = "sign-http",
            route = route(path),
            action,
            platform,
            attempt,
            stage = "remote-rejection",
            http_status = status.as_u16(),
            remote_api_code,
            diagnostic_code,
            remote_code,
            remote_request_id = remote_request_id.map(tracing::field::display),
            code,
            message = reason.as_ref(),
        );
        None
    };
    Err(Failure { code, diagnostic })
}

fn route(path: &str) -> &'static str {
    match path {
        "/healthz" => "healthz",
        "/api/tong/v1/contexts" => "create-context",
        "/api/tong/macos/v1/contexts" => "create-mac-context",
        "/api/tong/v1/capabilities" => "capabilities",
        "/api/sign/request" => "sign",
        _ => "context-action",
    }
}

#[cfg(test)]
mod tests;
