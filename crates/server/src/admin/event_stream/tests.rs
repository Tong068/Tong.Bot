use super::*;
use axum::body::{Body, BodyDataStream};
use futures_util::StreamExt;
use tower::ServiceExt;

struct Fixture {
    app: Arc<App>,
    _root: tempfile::TempDir,
}
impl Fixture {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let app = open_client(Config {
            private_dir: root.path().join(".private/client"),
            ui_dir: root.path().join("web"),
            log_messages: false,
            max_requests: 8,
        })
        .unwrap();
        app.admin.as_ref().unwrap().sessions.lock().await.insert(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into(),
            Session {
                username: "synthetic".into(),
                csrf: "synthetic-csrf".into(),
                expires: Instant::now() + Duration::from_secs(60),
            },
        );
        Self { app, _root: root }
    }
    fn headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            COOKIE,
            HeaderValue::from_static(
                "tong_admin=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            ),
        );
        headers
    }
    async fn snapshot(&self) -> Value {
        let response = crate::api_json::CONTEXT
            .scope(("fixture".into(), 4 << 20), logs(State(self.app.clone())))
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), 4 << 20).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }
    async fn stream(&self, after: u64, id: Option<&str>) -> BodyDataStream {
        let mut query = HashMap::from([("after".into(), after.to_string())]);
        if let Some(id) = id {
            query.insert("streamId".into(), id.into());
        }
        events(State(self.app.clone()), self.headers(), Query(query))
            .await
            .unwrap_or_else(|e| panic!("{}", e.0))
            .into_response()
            .into_body()
            .into_data_stream()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.app.stop.cancel();
    }
}
async fn next(stream: &mut BodyDataStream) -> (String, Value) {
    let bytes = tokio::time::timeout(Duration::from_secs(2), stream.next())
        .await
        .expect("SSE frame timed out")
        .unwrap()
        .unwrap();
    let raw = String::from_utf8(bytes.to_vec()).unwrap();
    let value = serde_json::from_str(
        raw.lines()
            .find_map(|line| line.strip_prefix("data: "))
            .unwrap(),
    )
    .unwrap();
    (raw, value)
}
fn control_only(raw: &str, value: &Value) {
    assert!(
        !raw.lines().any(|line| line.starts_with("id:")),
        "control frame must not set Last-Event-ID"
    );
    assert!(value.get("sequence").is_none());
}

#[tokio::test]
async fn event_published_before_hello_is_read_is_still_delivered_as_sequence_one() {
    let fixture = Fixture::new().await;
    let mut stream = fixture.stream(0, None).await;
    fixture.app.events.publish("account", json!({}));
    assert_eq!(next(&mut stream).await.1["data"]["baseline"], 0);
    assert_eq!(next(&mut stream).await.1["sequence"], 1);
}

#[tokio::test]
async fn first_connection_is_live_only_and_first_real_event_is_not_consumed() {
    let fixture = Fixture::new().await;
    fixture.app.events.publish("account", json!({}));
    let mut stream = fixture.stream(0, None).await;
    let (raw, hello) = next(&mut stream).await;
    control_only(&raw, &hello);
    assert_eq!(hello["kind"], "stream_ready");
    assert_eq!(hello["data"]["code"], "STREAM_STARTED");
    assert_eq!(hello["data"]["baseline"], 1);
    assert_eq!(hello["data"]["replay"], "none");
    fixture.app.events.publish(
        "message",
        json!({"accountId":"one","text":null,"logLine":null}),
    );
    let (raw, event) = next(&mut stream).await;
    assert_eq!(event["sequence"], 2);
    assert_eq!(event["kind"], "qq_log");
    assert!(raw.contains(&format!("id: {}:2", fixture.app.events.stream_id())));
    let snapshot = fixture.snapshot().await;
    assert_eq!(event["data"], event["log"]);
    assert_eq!(snapshot[0], event["data"]);
    assert_eq!(snapshot[0]["summary"], "收到消息（正文未记录）");
    assert!(snapshot[0]["eventId"].is_string());
}

#[tokio::test]
async fn reconnect_distinguishes_no_loss_unavailable_history_and_legacy_cursor() {
    let fixture = Fixture::new().await;
    fixture.app.events.publish("account", json!({}));
    let id = fixture.app.events.stream_id();
    let mut resumed = fixture.stream(1, Some(id)).await;
    let (_, hello) = next(&mut resumed).await;
    assert_eq!(hello["data"]["code"], "STREAM_RESUMED");
    fixture.app.events.publish("request", json!({}));
    fixture.app.events.publish("account-metrics", json!({}));
    let mut missed = fixture.stream(1, Some(id)).await;
    let (raw, gap) = next(&mut missed).await;
    control_only(&raw, &gap);
    assert_eq!(
        gap["data"],
        json!({"code":"EVENT_REPLAY_UNAVAILABLE","baseline":3,"replay":"none","from":2,"to":3,"missed":2})
    );
    fixture.app.events.publish("account", json!({}));
    assert_eq!(next(&mut missed).await.1["sequence"], 4);
    let mut legacy = fixture.stream(999, None).await;
    let (_, gap) = next(&mut legacy).await;
    assert_eq!(gap["data"]["code"], "EVENT_REPLAY_UNAVAILABLE");
    assert!(gap["data"].get("missed").is_none());
}

#[tokio::test]
async fn overflow_reports_exact_range_without_consuming_the_next_event() {
    let fixture = Fixture::new().await;
    let mut stream = fixture.stream(0, None).await;
    next(&mut stream).await;
    for n in 1..=CAPACITY + 9 {
        fixture.app.events.publish("request", json!({"n":n}));
    }
    let (raw, gap) = next(&mut stream).await;
    control_only(&raw, &gap);
    assert_eq!(
        gap["data"],
        json!({"code":"EVENT_BUFFER_OVERFLOW","from":1,"to":9,"missed":9})
    );
    let (_, event) = next(&mut stream).await;
    assert_eq!(event["sequence"], 10);
    assert_eq!(event["data"]["n"], 10);
}

#[tokio::test]
async fn restart_is_detected_even_if_new_sequence_has_already_overtaken_old_cursor() {
    let old = Fixture::new().await;
    let fixture = Fixture::new().await;
    for _ in 0..5 {
        fixture.app.events.publish("account", json!({}));
    }
    let mut stream = fixture.stream(2, Some(old.app.events.stream_id())).await;
    let (raw, reset) = next(&mut stream).await;
    control_only(&raw, &reset);
    assert_eq!(reset["data"]["code"], "EVENT_STREAM_RESTARTED");
    assert_eq!(reset["data"]["baseline"], 5);
    fixture.app.events.publish("account", json!({}));
    assert_eq!(next(&mut stream).await.1["sequence"], 6);
    let mut ahead = fixture
        .stream(999, Some(fixture.app.events.stream_id()))
        .await;
    assert_eq!(
        next(&mut ahead).await.1["data"]["code"],
        "EVENT_CURSOR_AHEAD"
    );
}

#[tokio::test]
async fn http_sse_honors_last_event_id_over_stale_query_and_requires_authentication() {
    let fixture = Fixture::new().await;
    fixture.app.events.publish("account", json!({}));
    let service = router(fixture.app.clone());
    let request = Request::builder()
        .uri("/admin/api/events?after=999")
        .header(
            COOKIE,
            "tong_admin=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        )
        .header(
            "last-event-id",
            format!("{}:1", fixture.app.events.stream_id()),
        )
        .body(Body::empty())
        .unwrap();
    let response = service.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream"
    );
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let mut stream = response.into_body().into_data_stream();
    let (_, hello) = next(&mut stream).await;
    assert_eq!(hello["data"]["code"], "STREAM_RESUMED");
    fixture.app.events.publish("account", json!({}));
    assert_eq!(next(&mut stream).await.1["sequence"], 2);
    for (cookie, id, expected) in [
        (false, "invalid", 401),
        (true, "invalid", 400),
        (true, "9007199254740992", 400),
    ] {
        let mut request = Request::builder()
            .uri("/admin/api/events?after=0")
            .header("last-event-id", id);
        if cookie {
            request = request.header(
                COOKIE,
                "tong_admin=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            );
        }
        let response = service
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), expected);
    }
    fixture
        .app
        .admin
        .as_ref()
        .unwrap()
        .sessions
        .lock()
        .await
        .clear();
    fixture.app.events.publish("account", json!({}));
    assert!(
        tokio::time::timeout(Duration::from_secs(3), stream.next())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn real_http_snapshot_and_live_log_share_identity_without_replaying_history() {
    let fixture = Fixture::new().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = fixture.app.clone();
    let task = tokio::spawn(async move {
        axum::serve(listener, router(app)).await.unwrap();
    });
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    let mut response = client
        .get(format!("{base}/admin/api/events?after=0"))
        .header(
            COOKIE,
            "tong_admin=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        )
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    fixture
        .app
        .events
        .publish("message", json!({"text":"synthetic","accountId":"one"}));
    let mut received = String::new();
    let log = loop {
        received.push_str(
            &String::from_utf8(response.chunk().await.unwrap().unwrap().to_vec()).unwrap(),
        );
        let found = received
            .split("\n\n")
            .filter_map(|frame| frame.lines().find_map(|line| line.strip_prefix("data: ")))
            .filter_map(|data| serde_json::from_str::<Value>(data).ok())
            .find(|frame| frame["kind"] == "qq_log");
        if let Some(log) = found {
            break log;
        }
    };
    let snapshot: Value = client
        .get(format!("{base}/admin/api/logs"))
        .header(
            COOKIE,
            "tong_admin=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(snapshot[0], log["data"]);
    drop(response);
    task.abort();
}

#[tokio::test]
async fn browser_reauthentication_and_snapshot_reads_do_not_manufacture_reconnect_gaps() {
    let fixture = Fixture::new().await;
    let service = router(fixture.app.clone());
    fixture.app.events.publish("account", json!({}));
    for path in [
        "/admin/api/session",
        "/admin/api/logs",
        "/admin/api/streams/status",
    ] {
        let response = service.clone().oneshot(Request::builder().uri(path)
            .header(COOKIE, "tong_admin=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
            .body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }
    assert_eq!(fixture.app.events.subscribe_diagnostics().baseline, 1);
    let mut stream = fixture
        .stream(1, Some(fixture.app.events.stream_id()))
        .await;
    assert_eq!(next(&mut stream).await.1["data"]["code"], "STREAM_RESUMED");
    fixture
        .app
        .record_web_request("synthetic", "POST", "/admin/api/debug/call", 200, 1, "OK");
    assert_eq!(next(&mut stream).await.1["kind"], "request");
}

#[tokio::test]
async fn log_snapshot_is_bounded_and_does_not_claim_to_recover_all_events() {
    let fixture = Fixture::new().await;
    for _ in 0..2010 {
        fixture.app.events.publish("message", json!({"text":null}));
    }
    fixture.app.events.publish("account", json!({}));
    let snapshot = fixture.snapshot().await;
    assert_eq!(
        snapshot.as_array().unwrap().len(),
        tong_runtime::logging::LOG_CAPACITY
    );
    assert_eq!(stream_status().await.0["replay"], "none");
    assert_eq!(stream_status().await.0["persistence"], false);
}

#[tokio::test]
async fn account_and_outgoing_logs_share_snapshot_identity_without_changing_event_kind() {
    let fixture = Fixture::new().await;
    let account = fixture.app.events.scoped("one");
    account.set_log_identity("123456", "测试账号");
    let mut stream = fixture.stream(0, None).await;
    next(&mut stream).await;
    account.publish(
        "account",
        json!({"state":"reconnecting","code":"CONNECTION_CLOSED"}),
    );
    let event = next(&mut stream).await.1;
    assert_eq!(event["kind"], "account");
    assert_eq!(event["log"]["level"], "WARN");
    assert_eq!(event["log"]["account"], 123456);
    assert_eq!(fixture.snapshot().await[0], event["log"]);
    account.publish(
        "message-send",
        json!({"delivery":"unknown","requestId":"request","code":"REQUEST_TIMEOUT","text":null}),
    );
    let event = next(&mut stream).await.1;
    assert_eq!(event["kind"], "message-send");
    assert_eq!(event["log"]["direction"], "out");
    assert_eq!(fixture.snapshot().await[1], event["log"]);
}

#[tokio::test]
#[ignore = "合成日志快照基准，使用 release 构建单独运行"]
async fn log_snapshot_profile() {
    let fixture = Fixture::new().await;
    let app = &fixture.app;
    for n in 0..tong_runtime::logging::LOG_CAPACITY {
        app.events.publish(
            "message",
            json!({"accountId":"one","text":format!("{n}:{}", "x".repeat(1024))}),
        );
    }
    let mut samples = Vec::new();
    for round in 0..6 {
        let start = Instant::now();
        let response = crate::api_json::CONTEXT
            .scope(("fixture".into(), 16 << 20), async {
                logs(State(app.clone())).await.into_response()
            })
            .await;
        let body = to_bytes(response.into_body(), 16 << 20).await.unwrap();
        let elapsed = start.elapsed().as_micros();
        let rows: Vec<Value> = serde_json::from_slice(&body).unwrap();
        assert_eq!(rows.len(), tong_runtime::logging::LOG_CAPACITY);
        assert_eq!(rows[0]["streamId"], app.events.stream_id());
        if round > 0 {
            samples.push(elapsed);
        }
    }
    samples.sort_unstable();
    println!("日志快照耗时（微秒）：{samples:?}");
}

#[tokio::test]
async fn snapshot_limit_discards_partial_array_and_retains_request_identity() {
    let fixture = Fixture::new().await;
    fixture
        .app
        .events
        .publish("message", json!({"text":"不可泄漏的半截响应"}));
    let response = crate::api_json::CONTEXT
        .scope(("snapshot-id".into(), 64), logs(State(fixture.app.clone())))
        .await;
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let body = to_bytes(response.into_body(), 4096).await.unwrap();
    let value: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(value["requestId"], "snapshot-id");
    assert_eq!(value["error"]["code"], "HTTP_RESPONSE_LIMIT");
}
