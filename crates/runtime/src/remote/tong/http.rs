//! A logical mutation owns its immutable wire body and key, including when its waiter is dropped.
use super::*;
use std::sync::Arc;
use tokio::sync::{Mutex, Notify};

pub(in crate::remote) struct LogicalRequest {
    path: String,
    key: String,
    body: Zeroizing<Vec<u8>>,
    result: Mutex<Option<Result<Value>>>,
    ready: Notify,
}
impl LogicalRequest {
    pub fn start(endpoint: Endpoint, path: String, body: Value) -> Arc<Self> {
        let request = Arc::new(Self {
            path,
            key: uuid::Uuid::new_v4().to_string(),
            body: Zeroizing::new(serde_json::to_vec(&body).expect("JSON value")),
            result: Mutex::new(None),
            ready: Notify::new(),
        });
        let pending = request.clone();
        tokio::spawn(async move {
            // Three transmissions, one logical request. Never retry a definite rejection.
            let result = tokio::time::timeout(Duration::from_secs(45), async {
                let mut uncertain = false;
                for attempt in 0..3 {
                    if attempt > 0 {
                        tokio::time::sleep(Duration::from_millis(250 << attempt)).await;
                    }
                    let result = send(
                        &endpoint,
                        reqwest::Method::POST,
                        &pending.path,
                        Some((&pending.key, &pending.body)),
                    )
                    .await;
                    if result
                        .as_ref()
                        .is_err_and(|e| e.code == "SIGNING_HTTP_OUTCOME_UNKNOWN")
                    {
                        uncertain = true;
                        continue;
                    }
                    // Admission/rate errors on a reconciliation attempt do not settle the
                    // earlier execution. Only an immutable successful receipt can advance it.
                    if uncertain && result.is_err() {
                        continue;
                    }
                    return result;
                }
                Err(Error {
                    code: "SIGNING_HTTP_OUTCOME_UNKNOWN",
                })
            })
            .await
            .unwrap_or(Err(Error {
                code: "SIGNING_HTTP_OUTCOME_UNKNOWN",
            }));
            *pending.result.lock().await = Some(result);
            pending.ready.notify_waiters();
        });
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
}

pub(super) async fn send(
    endpoint: &Endpoint,
    method: reqwest::Method,
    path: &str,
    mutation: Option<(&str, &[u8])>,
) -> Result<Value> {
    let mut request = endpoint
        .http
        .request(method, format!("{}{path}", endpoint.url))
        .bearer_auth(endpoint.token.as_str());
    if let Some((key, body)) = mutation {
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
    let response = request.send().await.map_err(|_| unknown())?;
    let status = response.status();
    let mut stream = response.bytes_stream();
    let mut bytes = Zeroizing::new(Vec::new());
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| unknown())?;
        if bytes.len() + chunk.len() > 4 * 1024 * 1024 {
            return Err(unknown());
        }
        bytes.extend_from_slice(&chunk);
    }
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| unknown())?;
    if status.is_success() && value["code"].as_i64() == Some(0) {
        return value.get("value").cloned().ok_or_else(unknown);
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
        "RESOURCE_LIMIT" => "SIGNING_RESOURCE_EXHAUSTED",
        "UNAUTHORIZED" => "SIGNING_UNAUTHORIZED",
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
        _ if status.is_server_error() && value["code"].as_i64().is_none() => {
            "SIGNING_HTTP_OUTCOME_UNKNOWN"
        }
        _ => "SIGNING_REMOTE_REJECTED",
    };
    // Log only known protocol codes, never arbitrary remote text or context IDs.
    let remote_code = match message {
        known @ ("HTTP_OUTCOME_UNKNOWN_RECONCILE_SAME_KEY"
        | "OWNER_TASK_FAILED"
        | "IDEMPOTENCY_CONFLICT"
        | "GENERATION_MISMATCH"
        | "GENERATION_OR_CONNECTION_MISMATCH"
        | "CONNECTION_MISMATCH"
        | "CALLBACK_BINDING_MISMATCH"
        | "TRANSPORT_UIN_MISMATCH"
        | "TRANSPORT_SEQUENCE_REUSED"
        | "SEQUENCE_ALREADY_USED"
        | "CONNECTION_OR_SEQUENCE_INVALID"
        | "CONTEXT_CLOSED"
        | "CONTEXT_OR_HANDLE_NOT_FOUND"
        | "RESOURCE_LIMIT"
        | "UNAUTHORIZED"
        | "ACCESS_TOKEN_INVALID"
        | "SECURITY_REQUEST_NOT_DUE"
        | "ACCOUNT_STAGE_REQUIRED"
        | "DEVICE_OWNER_BUSY"
        | "DEVICE_SIGNING_BUSY"
        | "SESSION_STORE_BUSY"
        | "SIGN_STORE_BINDING"
        | "RECOVERY_BINDING_MISMATCH"
        | "RECOVERY_EXPIRED"
        | "RECOVERY_STATE"
        | "SESSION_VERIFICATION_REQUIRED"
        | "RECOVERY_INITIALIZATION_REQUIRED"
        | "SIGNING_PLATFORM_UNSUPPORTED"
        | "TOKEN_SOURCE_PLATFORM"
        | "MACOS_PROFILE_REQUIRES_LINUX_X64"
        | "MACOS_AUTHENTICATED_TOKEN_UNAVAILABLE"
        | "SECURITY_ECDSA_REJECTED"
        | "SECURITY_GCM_AUTHENTICATION"
        | "SECURITY_AUTHENTICATED_TOKEN_UNAVAILABLE"
        | "JSON_INVALID") => known,
        _ => "UNRECOGNIZED_REMOTE_ERROR",
    };
    let route = match path {
        "/api/tong/v1/contexts" => "create-context",
        "/api/tong/macos/v1/contexts" => "create-mac-context",
        "/api/tong/v1/capabilities" => "capabilities",
        "/api/sign/request" => "sign",
        _ => "context-action",
    };
    tracing::warn!(
        operation = "sign-http",
        route,
        http_status = status.as_u16(),
        remote_api_code = value["code"].as_i64(),
        remote_code,
        code,
    );
    Err(Error { code })
}
