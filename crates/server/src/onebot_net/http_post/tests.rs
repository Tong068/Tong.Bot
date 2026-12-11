use super::*;
use axum::body::Bytes;
use tokio::sync::mpsc;

async fn fixture() -> (tempfile::TempDir, Endpoint) {
    let temp = tempfile::tempdir().unwrap();
    let app = open_client(Config {
        private_dir: temp.path().join(".private/onebot"),
        ui_dir: temp.path().join("web"),
        log_messages: false,
        max_requests: 32,
    })
    .unwrap();
    let id = app
        .manager()
        .unwrap()
        .add("12345678".into(), "fixture".into(), "test-kernel")
        .await
        .unwrap();
    let record = app.manager().unwrap().record_by_id(id).await.unwrap();
    let ep = Endpoint {
        app,
        record,
        settings: Arc::new(Settings {
            heartbeat_seconds: 5,
            request_timeout_seconds: 1,
            post_token: "test-token".into(),
            http_secret: "test-secret".into(),
            ..Settings::default()
        }),
        stats: Arc::new(Stats::default()),
        stop: CancellationToken::new(),
        slots: Arc::new(Semaphore::new(24)),
    };
    (temp, ep)
}

async fn receiver(ep: &mut Endpoint) -> (mpsc::Receiver<Value>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    Arc::make_mut(&mut ep.settings).post_url =
        format!("http://{}/", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel::<Value>(32);
    let router = Router::new().route(
        "/",
        post(move |headers: HeaderMap, body: Bytes| {
            let tx = tx.clone();
            async move {
                assert_eq!(headers["x-self-id"], "12345678");
                assert_eq!(headers[header::AUTHORIZATION], "Bearer test-token");
                let mut signer = hmac::Hmac::<sha1::Sha1>::new_from_slice(b"test-secret").unwrap();
                signer.update(&body);
                assert_eq!(
                    headers["x-signature"],
                    format!("sha1={}", hex::encode(signer.finalize().into_bytes()))
                );
                let event: Value = serde_json::from_slice(&body).unwrap();
                let status =
                    StatusCode::from_u16(event["test_status"].as_u64().unwrap_or(200) as u16)
                        .unwrap();
                let response = event["test_response"].as_str().unwrap_or("").to_owned();
                tx.send(event).await.unwrap();
                // Content-Type is deliberately not application/json (standard allows it).
                (status, response)
            }
        }),
    );
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (rx, task)
}

async fn receive(rx: &mut mpsc::Receiver<Value>) -> Value {
    tokio::time::timeout(Duration::from_secs(7), rx.recv())
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn signed_http_meta_events_include_offline_heartbeat_and_bounded_disable() {
    let (_temp, mut ep) = fixture().await;
    let (mut rx, server) = receiver(&mut ep).await;
    let worker = tokio::spawn(report(ep.clone()));
    let enable = receive(&mut rx).await;
    assert_eq!(enable["sub_type"], "enable");
    assert_eq!(enable["self_id"], 12345678);
    assert!(enable["time"].as_u64().unwrap() > 0);
    for _ in 0..2 {
        let event = receive(&mut rx).await;
        assert_eq!(event["meta_event_type"], "heartbeat");
        assert_eq!(event["interval"], 5000);
        assert_eq!(
            event["status"],
            ep.app.manager().unwrap().onebot_status(&ep.record).await
        );
        assert_eq!(event["status"]["online"], false);
    }
    // Stale management data cannot forge the authoritative status or enable again.
    ep.app
        .events
        .scoped(&ep.record.id.to_string())
        .publish("account", json!({"online":true}));
    assert!(
        tokio::time::timeout(Duration::from_millis(80), rx.recv())
            .await
            .is_err()
    );
    ep.stop.cancel();
    assert_eq!(receive(&mut rx).await["sub_type"], "disable");
    tokio::time::timeout(Duration::from_secs(3), worker)
        .await
        .unwrap()
        .unwrap();
    ep.app.close().await.unwrap();
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn post_responses_execute_only_explicit_successful_quick_operations() {
    let (_temp, mut ep) = fixture().await;
    let (mut rx, server) = receiver(&mut ep).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mut activity = ep.app.events.subscribe_activity();
    let event = json!({"self_id":12345678,"post_type":"request","request_type":"friend","user_id":42,"flag":"fixture"});
    for (response, status, expected) in [
        ("", 200, None),
        ("   ", 200, None),
        ("{}", 200, None),
        ("{\"approve\":true}", 204, None),
        ("{\"approve\":true}", 500, None),
        ("[]", 200, None),
        ("invalid", 200, None),
        ("{\"remark\":\"\"}", 200, Some("ok")),
        ("{\"approve\":true}", 200, Some("failed")),
    ] {
        while activity.try_recv().is_ok() {}
        let mut event = event.clone();
        event["test_response"] = response.into();
        event["test_status"] = status.into();
        post_event(&ep, &client, &event).await;
        assert_eq!(receive(&mut rx).await["test_response"], response);
        let actions: Vec<_> = std::iter::from_fn(|| activity.try_recv().ok())
            .filter(|row| row["kind"] == "action")
            .collect();
        match expected {
            Some(status) => {
                assert_eq!(actions.len(), 1);
                assert_eq!(actions[0]["action"], ".handle_quick_operation");
                assert_eq!(actions[0]["response"]["status"], status);
            }
            None => assert!(
                actions.is_empty(),
                "response must not cause a quick action: {response}"
            ),
        }
        assert_eq!(ep.stats.post.load(Ordering::Relaxed), status < 300);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), rx.recv())
                .await
                .is_err(),
            "never retry a completed event"
        );
    }
    // Even a receiver requesting a reply to a heartbeat must not execute it.
    post_event(
        &ep,
        &client,
        &json!({"self_id":12345678,"post_type":"meta_event","test_response":"{\"reply\":\"no\"}"}),
    )
    .await;
    receive(&mut rx).await;
    assert!(activity.try_recv().is_err());
    ep.app.close().await.unwrap();
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn http_meta_filter_and_slow_receiver_do_not_block_shutdown() {
    let (_temp, mut ep) = fixture().await;
    let (mut rx, server) = receiver(&mut ep).await;
    Arc::make_mut(&mut ep.settings).event_types = ["notice".into()].into();
    let worker = tokio::spawn(report(ep.clone()));
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(rx.try_recv().is_err());
    ep.app
        .events
        .scoped(&ep.record.id.to_string())
        .publish_onebot(
            &ep.record.uin,
            json!({"post_type":"notice","self_id":12345678}),
        );
    assert_eq!(receive(&mut rx).await["post_type"], "notice");
    ep.stop.cancel();
    worker.await.unwrap();
    assert!(rx.try_recv().is_err(), "filtered meta includes disable");
    server.abort();
    let _ = server.await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    Arc::make_mut(&mut ep.settings).post_url =
        format!("http://{}/", listener.local_addr().unwrap());
    Arc::make_mut(&mut ep.settings)
        .event_types
        .insert("meta_event".into());
    ep.stop = CancellationToken::new();
    let worker = tokio::spawn(report(ep.clone()));
    let (_stalled, _) = listener.accept().await.unwrap();
    ep.stop.cancel();
    tokio::time::timeout(Duration::from_secs(3), worker)
        .await
        .unwrap()
        .unwrap();
    ep.app.close().await.unwrap();
}
