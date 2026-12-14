use super::{Client, Endpoint, Report};
use crate::remote::tong;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use std::{
    collections::VecDeque,
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::{
    net::TcpStream,
    sync::mpsc,
    time::{Instant, sleep_until, timeout, timeout_at},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config,
    tungstenite::{
        Message, client::IntoClientRequest, handshake::client::Request, http::HeaderValue,
        protocol::WebSocketConfig,
    },
};
use uuid::Uuid;

const MAX_BYTES: usize = 4096;
const MAX_PENDING: usize = 64;
const TIMEOUT: Duration = Duration::from_secs(3);
const RETRY: Duration = Duration::from_millis(100);
type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

fn request(endpoint: &Endpoint, path: &str) -> Result<Request, &'static str> {
    let url = endpoint.url.replacen("http", "ws", 1);
    let mut request = format!("{url}{path}")
        .into_client_request()
        .map_err(|_| "PRESENCE_PATH_INVALID")?;
    let mut auth = HeaderValue::from_str(&format!("Bearer {}", endpoint.token.as_str()))
        .map_err(|_| "PRESENCE_AUTH_INVALID")?;
    auth.set_sensitive(true);
    let id = endpoint.presence.id.get_or_init(Uuid::new_v4);
    request.headers_mut().insert("authorization", auth);
    request.headers_mut().insert(
        "x-tong-client-id",
        HeaderValue::from_str(&id.to_string()).expect("UUID header"),
    );
    Ok(request)
}

async fn connect(endpoint: &Endpoint) -> Result<Socket, &'static str> {
    let path = || endpoint.presence.path.lock().unwrap().clone();
    if path().is_none() {
        tong::capabilities(endpoint)
            .await
            .map_err(|_| "PRESENCE_CAPABILITIES_FAILED")?;
    }
    let path = path().ok_or("PRESENCE_PATH_UNAVAILABLE")?;
    let request = request(endpoint, &path)?;
    let config = WebSocketConfig::default()
        .read_buffer_size(MAX_BYTES)
        .write_buffer_size(0)
        .max_write_buffer_size(2 * MAX_BYTES)
        .max_frame_size(Some(MAX_BYTES))
        .max_message_size(Some(MAX_BYTES));
    match connect_async_with_config(request, Some(config), true).await {
        Ok((socket, _)) => Ok(socket),
        Err(error) => {
            *endpoint.presence.path.lock().unwrap() = None;
            Err(match error {
                tokio_tungstenite::tungstenite::Error::Http(response)
                    if matches!(response.status().as_u16(), 401 | 403) =>
                {
                    "PRESENCE_UNAUTHORIZED"
                }
                _ => "PRESENCE_CONNECT_FAILED",
            })
        }
    }
}

#[derive(Deserialize)]
struct Receipt {
    ok: bool,
    seq: Option<u64>,
    context_id: Option<Uuid>,
    error: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Control {
    Revoke { uin: serde_json::Value },
}

fn handle_control(client: &Weak<Client>, text: &str) -> Result<bool, &'static str> {
    let Ok(Control::Revoke { uin }) = serde_json::from_str(text) else {
        return Ok(false);
    };
    let account = match uin {
        serde_json::Value::Null => None,
        serde_json::Value::String(value) => Some(
            value
                .parse::<u32>()
                .ok()
                .filter(|uin| *uin > 0 && uin.to_string() == value)
                .ok_or("PRESENCE_CONTROL_INVALID")?,
        ),
        _ => return Err("PRESENCE_CONTROL_INVALID"),
    };
    if let Some(client) = client.upgrade() {
        client.revoke(account);
    }
    Ok(true)
}

fn acknowledge(report: &Report, text: &str) -> Result<(), &'static str> {
    let reply: Receipt = serde_json::from_str(text).map_err(|_| "PRESENCE_RECEIPT_INVALID")?;
    if reply.seq.is_some_and(|seq| seq != report.seq)
        || reply.context_id.is_some_and(|id| id != report.context_id)
    {
        return Err("PRESENCE_RECEIPT_MISMATCH");
    }
    if reply.ok {
        if reply.context_id.is_none() || reply.seq.is_none() || reply.error.is_some() {
            return Err("PRESENCE_RECEIPT_INVALID");
        }
    } else {
        if reply.context_id == Some(report.context_id)
            && reply.seq == Some(report.seq)
            && matches!(
                reply.error.as_deref(),
                Some("ACCOUNT_REVOKED" | "ACCESS_TOKEN_INVALID" | "ACCOUNT_QUOTA_REQUIRED")
            )
            && let Some(endpoint) = report.binding.upgrade()
            && let Some(target) = endpoint
                .presence
                .targets
                .lock()
                .unwrap()
                .get(&report.context_id)
        {
            target.revoked.cancel();
        }
        let code = match reply.error.as_deref() {
            Some(
                known @ ("IDEMPOTENCY_CONFLICT"
                | "PRESENCE_SEQUENCE_STALE"
                | "GENERATION_OR_CONNECTION_MISMATCH"
                | "CONTEXT_OR_HANDLE_NOT_FOUND"
                | "PRESENCE_IDENTITY_REQUIRED"
                | "PRESENCE_COMMAND_INVALID"
                | "CONTEXT_PROFILE_MISMATCH"
                | "JSON_INVALID"
                | "TEXT_REQUIRED"),
            ) => known,
            Some(_) => "PRESENCE_REJECTED",
            None => return Err("PRESENCE_RECEIPT_INVALID"),
        };
        tracing::warn!(operation = "presence", code);
    }
    Ok(())
}

async fn exchange(
    mut socket: Socket,
    client: Weak<Client>,
    receiver: &mut mpsc::Receiver<Report>,
    pending: &mut VecDeque<Report>,
    delay: &mut Duration,
) -> Result<(), &'static str> {
    let mut in_flight = 0;
    let mut deadline = Instant::now() + TIMEOUT;
    loop {
        while in_flight < MAX_PENDING && in_flight < pending.len() {
            let report = &pending[in_flight];
            if report.binding.strong_count() == 0 {
                pending.remove(in_flight);
                continue;
            }
            if in_flight == 0 {
                deadline = Instant::now() + TIMEOUT;
            }
            timeout_at(deadline, socket.send(Message::Text(report.body.clone())))
                .await
                .map_err(|_| "PRESENCE_WRITE_TIMEOUT")?
                .map_err(|_| "PRESENCE_WRITE_FAILED")?;
            in_flight += 1;
        }
        tokio::select! {
            _ = sleep_until(deadline), if in_flight > 0 => return Err("PRESENCE_RECEIPT_TIMEOUT"),
            frame = socket.next() => match frame {
                Some(Ok(Message::Text(text))) => {
                    if handle_control(&client, &text)? { continue; }
                    acknowledge(pending.front().ok_or("PRESENCE_UNEXPECTED_RECEIPT")?, &text)?;
                    let _ = pending.pop_front().unwrap().done.send(());
                    in_flight -= 1;
                    *delay = RETRY;
                    deadline = Instant::now() + TIMEOUT;
                }
                Some(Ok(Message::Ping(_))) => {
                    timeout(TIMEOUT, socket.flush()).await
                        .map_err(|_| "PRESENCE_WRITE_TIMEOUT")?
                        .map_err(|_| "PRESENCE_WRITE_FAILED")?;
                }
                Some(Ok(Message::Pong(_))) => {}
                Some(Ok(Message::Close(_))) => {
                    let _ = timeout(TIMEOUT, socket.flush()).await;
                    return Err("PRESENCE_DISCONNECTED");
                }
                _ => return Err("PRESENCE_DISCONNECTED"),
            },
            next = receiver.recv(), if pending.len() < MAX_PENDING => {
                let Some(report) = next else {
                    let _ = timeout(TIMEOUT, socket.close(None)).await;
                    return Ok(());
                };
                pending.push_back(report);
            }
        }
    }
}

pub(super) async fn run(mut receiver: mpsc::Receiver<Report>) {
    let mut pending = VecDeque::new();
    let mut delay = RETRY;
    loop {
        if pending.is_empty() {
            let Some(report) = receiver.recv().await else {
                return;
            };
            pending.push_back(report);
        }
        let Some(endpoint) = pending.front().unwrap().binding.upgrade() else {
            pending.pop_front();
            continue;
        };
        let connected = timeout(TIMEOUT, connect(&endpoint))
            .await
            .unwrap_or(Err("PRESENCE_CONNECT_TIMEOUT"));
        let client = Arc::downgrade(&endpoint.presence);
        drop(endpoint);
        let result = match connected {
            Ok(socket) => exchange(socket, client, &mut receiver, &mut pending, &mut delay).await,
            Err(code) => Err(code),
        };
        let Err(code) = result else { return };
        if !pending.is_empty() {
            tracing::warn!(operation = "presence", code);
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(Duration::from_secs(15));
            for _ in 0..receiver.len() {
                if let Ok(report) = receiver.try_recv() {
                    pending.push_back(report);
                }
            }
            pending.retain(|report| !report.done.is_closed());
        }
    }
}

#[cfg(test)]
mod tests;
