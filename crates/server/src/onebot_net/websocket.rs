use super::*;
use futures_util::stream::FuturesUnordered;
use tokio::sync::mpsc;

const MAX_ACTIONS: usize = 16;
const DISCONNECTED: &str = "ONEBOT_WS_DISCONNECTED";

pub(super) async fn session<S, M, E>(ep: Endpoint, socket: S, role: WsRole)
where
    S: Stream<Item = Result<M, E>> + Sink<M, Error = E> + Unpin,
    M: Frame,
{
    let (sink, source) = socket.split();
    let (tx, rx) = mpsc::channel(1);
    // Subscribe before accepting any action that might itself publish an event.
    let events =
        (role.events() && ep.settings.event_types.iter().any(|t| t != "meta_event")).then(|| {
            ep.app
                .events
                .scoped(&ep.record.id.to_string())
                .onebot_events(&ep.record.uin)
        });
    ep.stats.clients.fetch_add(1, Ordering::Relaxed);
    adapter_log(&ep, "websocket", "connected", "ONEBOT_WS_CONNECTED");
    // Never await a heartbeat lookup or socket write inside the action loop:
    // a suspended action can own the next permit on the fair accounts mutex.
    // Dropping this select cancels all work, including partial stream actions.
    let reason = tokio::select! {
        _ = ep.stop.cancelled() => DISCONNECTED,
        reason = write_frames(&ep, sink, rx, events, role) => reason,
        _ = read_actions(&ep, source, tx, role) => DISCONNECTED,
    };
    ep.stats.clients.fetch_sub(1, Ordering::Relaxed);
    adapter_log(&ep, "websocket", "disconnected", reason);
}

async fn read_actions<M: Frame, E>(
    ep: &Endpoint,
    mut source: impl Stream<Item = Result<M, E>> + Unpin,
    replies: mpsc::Sender<Value>,
    role: WsRole,
) {
    let mut actions = FuturesUnordered::new();
    let mut rejection = None;
    loop {
        tokio::select! {
            Some(()) = actions.next(), if !actions.is_empty() => {},
            // Backpressure even invalid requests, but keep polling accepted actions.
            permit = replies.reserve(), if rejection.is_some() => {
                let Ok(permit) = permit else { return };
                permit.send(rejection.take().unwrap());
            }
            item = source.next(), if rejection.is_none() => {
                let Some(Ok(frame)) = item else { return };
                if frame.closed() {
                    return;
                }
                if !role.api() {
                    continue;
                }
                let Some(text) = frame.text() else { continue };
                let Ok(mut request) = serde_json::from_str::<Value>(text) else {
                    rejection = Some(onebot::failed(1400, "INVALID_JSON"));
                    continue;
                };
                if actions.len() >= MAX_ACTIONS {
                    let mut error = onebot::failed(100, "ACTION_QUEUE_FULL");
                    if let Some(echo) = request.get_mut("echo") {
                        error["echo"] = echo.take();
                    }
                    error["delivery"] = "not-sent".into();
                    rejection = Some(error);
                    continue;
                }
                let mut frames = onebot::frames(ep.app.clone(), ep.record.clone(), request);
                let tx = replies.clone();
                actions.push(async move {
                    while let Some(reply) = frames.next().await {
                        if tx.send(reply).await.is_err() {
                            break;
                        }
                    }
                });
            }
        }
    }
}

async fn write_frames<M: Frame>(
    ep: &Endpoint,
    mut sink: impl Sink<M> + Unpin,
    mut replies: mpsc::Receiver<Value>,
    mut events: Option<tokio::sync::broadcast::Receiver<Arc<Value>>>,
    role: WsRole,
) -> &'static str {
    let deadline = Duration::from_secs(ep.settings.request_timeout_seconds);
    let meta = role.events() && ep.settings.event_types.contains("meta_event");
    let mut status = meta.then(|| StatusFeed::new(ep));
    let mut connect = meta.then(|| lifecycle(ep, "connect"));
    loop {
        let frame = if let Some(first) = connect.take() {
            M::json(&first)
        } else {
            tokio::select! {
                reply = replies.recv() => {
                    let Some(reply) = reply else { return DISCONNECTED };
                    M::json(&reply)
                }
                event = async { events.as_mut().unwrap().recv().await }, if events.is_some() => {
                    let event = match event {
                        Ok(event) => event,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            return "ONEBOT_WS_EVENT_GAP";
                        }
                        Err(_) => return DISCONNECTED,
                    };
                    if !ep.settings.accepts(&event) {
                        continue;
                    }
                    M::json(&event)
                }
                state = async { status.as_mut().unwrap().next(ep).await }, if meta => {
                    let Some(state) = state else { return DISCONNECTED };
                    M::json(&heartbeat(ep, state))
                }
            }
        };
        // A timed-out flush may have sent part of the frame. Discard the whole
        // connection rather than retrying or attempting to reuse its sink.
        match tokio::time::timeout(deadline, sink.send(frame)).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => return DISCONNECTED,
            Err(_) => return "ONEBOT_WS_WRITE_TIMEOUT",
        }
    }
}
