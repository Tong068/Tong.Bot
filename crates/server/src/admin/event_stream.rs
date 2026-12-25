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

// 快照和实时事件只借用同一份公开日志，不复制正文或构造中间 JSON 树。
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
struct StreamLog<'a> {
    stream_id: &'a str,
    #[serde(flatten)]
    record: &'a tong_runtime::logging::LogRecord,
}

pub(super) async fn logs(State(app): State<Arc<App>>) -> Response {
    let stream_id = app.events.stream_id();
    let snapshot = app.events.log_snapshot();
    let rows: Vec<_> = snapshot
        .iter()
        .map(|record| StreamLog { stream_id, record })
        .collect();
    Json(rows).into_response()
}

#[derive(Serialize)]
#[serde(untagged)]
enum FrameData<'a> {
    Log(StreamLog<'a>),
    Event(&'a Value),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Frame<'a> {
    stream_id: &'a str,
    sequence: u64,
    time: String,
    kind: &'a str,
    instance_id: Option<&'a str>,
    data: FrameData<'a>,
    log: Option<StreamLog<'a>>,
}

fn business_event(stream_id: &str, sequence: u64, event: &RuntimeEvent) -> Event {
    let log = event
        .log
        .as_deref()
        .map(|record| StreamLog { stream_id, record });
    let (kind, data) = match (event.kind.as_str(), log) {
        ("message", Some(log)) => ("qq_log", FrameData::Log(log)),
        (kind, _) => (kind, FrameData::Event(&event.data)),
    };
    Event::default()
        .id(format!("{stream_id}:{sequence}"))
        .json_data(Frame {
            stream_id,
            sequence,
            time: timestamp(event.at),
            kind,
            instance_id: event.data["accountId"].as_str(),
            data,
            log,
        })
        .expect("公开事件只包含可序列化的 JSON 字段")
}

pub(super) async fn stream_status() -> Json<Value> {
    Json(
        json!({"persistence": false, "replay": "none", "bufferCapacity": CAPACITY,
        "logCapacity": tong_runtime::logging::LOG_CAPACITY,
        "retention": "latest 2000 activity logs; memory only"}),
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
                    yield Ok(business_event(&stream_id, item.sequence, &item.event));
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
