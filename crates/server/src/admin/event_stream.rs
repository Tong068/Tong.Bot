use super::*;
use axum::extract::Query;
use tong_runtime::{Event as RuntimeEvent, event_stream::CAPACITY};

fn timestamp(at: u64) -> String {
    time::OffsetDateTime::from_unix_timestamp_nanos((at as i128) * 1_000_000)
        .ok()
        .and_then(|v| {
            v.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_default()
}

// Used by BOTH the snapshot and live stream: same identity and privacy policy.
fn qq_log(event: &RuntimeEvent, stream_id: &str) -> Value {
    let data = &event.data;
    let time = data["timeSeconds"]
        .as_str()
        .and_then(|v| v.parse::<u64>().ok())
        .and_then(|v| v.checked_mul(1000))
        .unwrap_or(event.at);
    json!({
        "eventId": event.id, "streamId": stream_id,
        "time": timestamp(time), "instanceId": data["accountId"].as_str().unwrap_or(""),
        "account": 0, "direction": "in", "kind": "message",
        "chatType": data["kind"].as_str().unwrap_or("message"),
        "chatId": data["groupUin"].as_str().or_else(|| data["recipientUin"].as_str()).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0),
        "chatName": data["groupName"].as_str().unwrap_or(""),
        "senderId": data["senderUin"].as_str().and_then(|v| v.parse::<i64>().ok()).unwrap_or(0),
        "senderName": data["senderName"].as_str().unwrap_or(""),
        "summary": data["logLine"].as_str().or_else(|| data["text"].as_str()).unwrap_or("消息事件")
    })
}

pub(super) async fn logs(State(app): State<Arc<App>>) -> Json<Value> {
    Json(json!(
        app.events
            .recent()
            .iter()
            .filter(|e| e.kind == "message")
            .map(|e| qq_log(e, app.events.stream_id()))
            .collect::<Vec<_>>()
    ))
}

pub(super) async fn stream_status() -> Json<Value> {
    Json(
        json!({"persistence": false, "replay": "none", "bufferCapacity": CAPACITY,
        "retention": "latest messages within 128 retained protocol events; memory only"}),
    )
}

struct Cursor {
    stream_id: Option<String>,
    sequence: u64,
}
fn cursor(headers: &HeaderMap, query: &HashMap<String, String>) -> ApiResult<Cursor> {
    // Native EventSource updates this header on retry but leaves its URL intact.
    let (stream_id, sequence) = if let Some(header) = headers.get("last-event-id") {
        let id = header
            .to_str()
            .map_err(|_| ApiError("EVENT_CURSOR_INVALID", 400))?;
        match id.split_once(':') {
            Some((stream, seq)) => (Some(stream), seq),
            None => (None, id),
        }
    } else {
        (
            query.get("streamId").map(String::as_str),
            query.get("after").map_or("0", String::as_str),
        )
    };
    let sequence = sequence
        .parse::<u64>()
        .ok()
        .filter(|v| *v <= 9_007_199_254_740_991)
        .ok_or(ApiError("EVENT_CURSOR_INVALID", 400))?;
    let stream_id = stream_id
        .map(|id| {
            Uuid::parse_str(id)
                .map(|id| id.to_string())
                .map_err(|_| ApiError("EVENT_CURSOR_INVALID", 400))
        })
        .transpose()?;
    Ok(Cursor {
        stream_id,
        sequence,
    })
}

fn control(stream_id: &str, kind: &str, data: Value) -> Event {
    // No sequence and no SSE id: a notification is never a business event.
    Event::default().data(
        json!({"streamId":stream_id,"time":timestamp(core::clock_micros().unwrap_or(0)/1000),
        "kind":kind,"instanceId":null,"data":data})
        .to_string(),
    )
}

pub(super) async fn events(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> ApiResult<Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>>> {
    let auth = app.admin.as_ref().unwrap().clone();
    let Some((session_id, _)) = auth.current(&headers).await else {
        return Err(ApiError("ADMIN_SESSION_REQUIRED", 401));
    };
    let cursor = cursor(&headers, &query)?;
    let subscription = app.events.subscribe_diagnostics();
    let stream_id = subscription.stream_id;
    let baseline = subscription.baseline;
    let mut receiver = subscription.receiver;
    let (kind, code) = if cursor
        .stream_id
        .as_deref()
        .is_some_and(|id| id != stream_id)
    {
        ("stream_reset", "EVENT_STREAM_RESTARTED")
    } else if cursor.stream_id.is_none() && cursor.sequence > 0 {
        ("stream_gap", "EVENT_REPLAY_UNAVAILABLE")
    } else if cursor.sequence > baseline {
        ("stream_reset", "EVENT_CURSOR_AHEAD")
    } else if cursor.stream_id.is_some() && cursor.sequence < baseline {
        ("stream_gap", "EVENT_REPLAY_UNAVAILABLE")
    } else {
        (
            "stream_ready",
            if cursor.stream_id.is_some() {
                "STREAM_RESUMED"
            } else {
                "STREAM_STARTED"
            },
        )
    };
    let mut hello = json!({"code":code,"baseline":baseline,"replay":"none"});
    if kind == "stream_gap" && cursor.stream_id.as_deref() == Some(&stream_id) {
        hello["from"] = json!(cursor.sequence + 1);
        hello["to"] = json!(baseline);
        hello["missed"] = json!(baseline - cursor.sequence);
    }
    let stop = app.stop.clone();
    let mut authorization_check = tokio::time::interval(Duration::from_secs(2));
    let stream = async_stream::stream! {
        yield Ok(control(&stream_id, kind, hello));
        let mut delivered = baseline;
        loop {
            let event = tokio::select! {
                _ = stop.cancelled() => break,
                _ = authorization_check.tick() => {
                    if auth.current(&headers).await.is_none_or(|(id, _)| id != session_id) { break; }
                    continue;
                },
                value = receiver.recv() => value
            };
            if auth.current(&headers).await.is_none_or(|(id, _)| id != session_id) { break; }
            match event {
                Ok(item) => {
                    delivered = item.sequence;
                    let event = item.event;
                    let is_log = event.kind == "message";
                    let data = if is_log { qq_log(&event, &stream_id) } else { event.data.clone() };
                    let frame = json!({"streamId":stream_id,"sequence":item.sequence,"time":timestamp(event.at),
                        "kind":if is_log {"qq_log"} else {&event.kind},"instanceId":event.data["accountId"].as_str(),"data":data});
                    yield Ok(Event::default().id(format!("{stream_id}:{}", item.sequence)).data(frame.to_string()));
                },
                Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                    let from = delivered + 1;
                    delivered += missed;
                    yield Ok(control(&stream_id, "stream_gap", json!({"code":"EVENT_BUFFER_OVERFLOW",
                        "from":from,"to":delivered,"missed":missed})));
                },
                Err(_) => break,
            }
        }
    };
    Ok(Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keepalive"),
    ))
}

#[cfg(test)]
mod tests;
