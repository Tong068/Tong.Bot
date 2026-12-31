use super::{Client, Endpoint, Report};
use crate::remote::tong;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use std::sync::atomic::Ordering;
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
mod control;

const MAX_BYTES: usize = 4096;
const MAX_PENDING: usize = 64;
pub(super) const MAX_QUEUED: usize = crate::manager::MAX_ACCOUNTS * 2;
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
    let id = endpoint.presence.instance();
    request.headers_mut().insert("authorization", auth);
    request.headers_mut().insert(
        "x-tong-client-id",
        HeaderValue::from_str(&id.to_string()).expect("UUID header"),
    );
    Ok(request)
}

async fn connect(endpoint: &Endpoint, legacy: bool) -> Result<(Socket, bool), &'static str> {
    let path = || endpoint.presence.path.lock().unwrap().clone();
    if path().is_none() {
        tong::capabilities(endpoint).await.map_err(|error| {
            if error.code == "SIGNING_UNAUTHORIZED" {
                "PRESENCE_UNAUTHORIZED"
            } else {
                "PRESENCE_CAPABILITIES_FAILED"
            }
        })?;
    }
    let path = path().ok_or("PRESENCE_PATH_UNAVAILABLE")?;
    let mut request = request(endpoint, &path)?;
    let control = !legacy && endpoint.presence.control.load(Ordering::Acquire);
    if control {
        request
            .headers_mut()
            .insert("x-tong-control", HeaderValue::from_static("2"));
    }
    let config = WebSocketConfig::default()
        .read_buffer_size(MAX_BYTES)
        .write_buffer_size(0)
        .max_write_buffer_size(2 * MAX_BYTES)
        .max_frame_size(Some(MAX_BYTES))
        .max_message_size(Some(MAX_BYTES));
    match connect_async_with_config(request, Some(config), true).await {
        Ok((socket, _)) => Ok((socket, control)),
        Err(error) => Err(match error {
            tokio_tungstenite::tungstenite::Error::Http(response)
                if matches!(response.status().as_u16(), 401 | 403) =>
            {
                "PRESENCE_UNAUTHORIZED"
            }
            _ => "PRESENCE_CONNECT_FAILED",
        }),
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
    socket: &mut Socket,
    client: Weak<Client>,
    receiver: &mut mpsc::Receiver<Report>,
    pending: &mut VecDeque<Report>,
    delay: &mut Duration,
    changed: &tokio::sync::Notify,
    fallback: bool,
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
            if let Some(client) = client.upgrade() {
                client.traffic.presence.send(report.body.len());
            }
            in_flight += 1;
        }
        tokio::select! {
            _ = changed.notified() => {
                let Some(shared) = client.upgrade() else {return Ok(())};
                if !fallback && shared.control.load(Ordering::Acquire) {
                    return Err("PRESENCE_RENEGOTIATE");
                }
                if shared.links.lock().unwrap().is_empty() && pending.is_empty() {
                    return Ok(());
                }
            }
            _ = sleep_until(deadline), if in_flight > 0 => return Err("PRESENCE_RECEIPT_TIMEOUT"),
            frame = socket.next() => match frame {
                Some(Ok(Message::Text(text))) => {
                    if handle_control(&client, &text)? {
                        if let Some(client) = client.upgrade() {client.traffic.control.receive(text.len());}
                        continue;
                    }
                    if let Some(client) = client.upgrade() {client.traffic.presence.receive(text.len());}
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
                let Some(report) = next else { return Ok(()) };
                pending.push_back(report);
            }
        }
    }
}

fn drain(receiver: &mut mpsc::Receiver<Report>, pending: &mut VecDeque<Report>) {
    while pending.len() < MAX_QUEUED {
        let Ok(report) = receiver.try_recv() else {
            break;
        };
        pending.push_back(report);
    }
}

pub(super) async fn run(
    mut receiver: mpsc::Receiver<Report>,
    client: Weak<Client>,
    changed: Arc<tokio::sync::Notify>,
) {
    let mut pending = VecDeque::<Report>::new();
    let mut delay = RETRY;
    let mut attempted = false;
    let mut legacy_until = None;
    loop {
        let Some(shared) = client.upgrade() else {
            return;
        };
        if legacy_until.is_some_and(|at| at <= Instant::now()) {
            legacy_until = None;
            *shared.path.lock().unwrap() = None;
        }
        pending.retain(|r| r.binding.strong_count() > 0);
        let endpoint = pending
            .front()
            .and_then(|r| r.binding.upgrade())
            .or_else(|| {
                // v1 opens on the next actual event, v2 reconnects even when idle.
                if !shared.control.load(Ordering::Acquire) && shared.path.lock().unwrap().is_some()
                {
                    return None;
                }
                shared
                    .links
                    .lock()
                    .unwrap()
                    .values()
                    .find_map(|link| link.endpoint.upgrade())
            });
        drop(shared);
        let Some(endpoint) = endpoint else {
            tokio::select! {
                next = receiver.recv() => match next {Some(r)=>pending.push_back(r),None=>return},
                _ = changed.notified() => {},
            }
            continue;
        };
        if attempted {
            endpoint
                .presence
                .traffic
                .reconnects
                .fetch_add(1, Ordering::Relaxed);
        }
        attempted = true;
        let mut connected = timeout(TIMEOUT, connect(&endpoint, legacy_until.is_some()))
            .await
            .unwrap_or(Err("PRESENCE_CONNECT_TIMEOUT"));
        let resources = Arc::downgrade(&endpoint.shared);
        let negotiated = matches!(connected, Ok((_, true)));
        drop(endpoint);
        let result = match &mut connected {
            Ok((socket, true)) => {
                control::exchange(
                    socket,
                    &client,
                    &mut receiver,
                    &mut pending,
                    &mut delay,
                    &changed,
                )
                .await
            }
            Ok((socket, false)) => {
                let session = exchange(
                    socket,
                    client.clone(),
                    &mut receiver,
                    &mut pending,
                    &mut delay,
                    &changed,
                    legacy_until.is_some(),
                );
                if let Some(at) = legacy_until {
                    timeout_at(at, session)
                        .await
                        .unwrap_or(Err("PRESENCE_RENEGOTIATE"))
                } else {
                    session.await
                }
            }
            Err(code) => Err(*code),
        };
        // Unbinding the last account can race the sender closing or a v2 sync
        // losing its client. Both protocols owe the peer a Close on shutdown.
        if let Ok((mut socket, _)) = connected
            && (result.is_ok() || client.strong_count() == 0)
        {
            let _ = timeout(TIMEOUT, socket.close(None)).await;
        }
        let Some(shared) = client.upgrade() else {
            return;
        };
        *shared.boot.lock().unwrap() = None;
        if negotiated && result.is_err() {
            for link in shared.links.lock().unwrap().values() {
                let mut mode = link.tasks.mode.lock().unwrap();
                if matches!(*mode, super::Mode::Waiting | super::Mode::Due(_)) {
                    *mode = super::Mode::Probing;
                }
            }
        }
        let Err(code) = result else { continue };
        if code == "PRESENCE_HELLO_INVALID" {
            // A proxy may have stripped the opt-in header. Serve JSON during
            // one capabilities interval and negotiate again even if idle.
            legacy_until = Some(Instant::now() + Duration::from_secs(60));
        }
        if code == "PRESENCE_UNAUTHORIZED" {
            shared.revoke(None);
        }
        if code != "PRESENCE_HELLO_INVALID"
            && (negotiated || shared.control.load(Ordering::Acquire))
        {
            *shared.path.lock().unwrap() = None;
        }
        if code != "PRESENCE_CAPABILITIES_FAILED"
            && let Some(shared) = resources.upgrade()
        {
            *shared.caps.lock().await = None;
        }
        let keep_ordered = negotiated || shared.control.load(Ordering::Acquire);
        let recovered = shared.http_recovered.clone();
        drop(shared);
        tracing::warn!(operation = "presence", code);
        let wait = delay + crate::remote::jitter(delay.as_millis() as u64 / 2);
        tokio::select! {
            _ = recovered.notified() => delay = RETRY,
            _ = tokio::time::sleep(wait) => delay = (delay * 2).min(Duration::from_secs(15)),
        }
        drain(&mut receiver, &mut pending);
        // Legacy servers retain only the last sequence. v2 must replay every
        // unconfirmed row in send order, even after a partial batch delivery.
        if !keep_ordered {
            pending.retain(|report| !report.done.is_closed());
        }
    }
}

#[cfg(test)]
mod tests;
