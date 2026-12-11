use super::*;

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
            ..Settings::default()
        }),
        stats: Arc::new(Stats::default()),
        stop: CancellationToken::new(),
        slots: Arc::new(Semaphore::new(24)),
    };
    (temp, ep)
}

#[tokio::test]
async fn status_change_reports_authoritative_offline_state_not_management_payload() {
    let (_temp, ep) = fixture().await;
    let mut feed = StatusFeed::new(&ep);
    // Synthetic preceding state; the next read must use the real offline manager.
    feed.observe(&json!({"online":true,"good":true,"time":1}));
    ep.app
        .events
        .scoped(&ep.record.id.to_string())
        .publish("account", json!({"online":true,"good":true}));
    let status = tokio::time::timeout(Duration::from_secs(2), feed.next(&ep))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        status,
        ep.app.manager().unwrap().onebot_status(&ep.record).await
    );
    assert_eq!(heartbeat(&ep, status)["status"]["online"], false);
    // Changing uptime is not a status transition.
    feed.observe(&json!({"online":false,"good":false,"time":999}));
    assert!(
        tokio::time::timeout(Duration::from_millis(80), feed.next(&ep))
            .await
            .is_err()
    );
    ep.app.close().await.unwrap();
}

#[tokio::test]
async fn forward_ws_reports_connect_and_repeated_offline_heartbeats_without_qq_login() {
    let (_temp, ep) = fixture().await;
    let mut adapter = Adapter {
        settings: Settings {
            ws: true,
            ws_listen: Some("127.0.0.1:0".parse().unwrap()),
            heartbeat_seconds: 5,
            ..Settings::default()
        },
        running: None,
    };
    adapter.reconcile(&ep.app, &ep.record, Some(1)).await;
    let addr = adapter.running.as_ref().unwrap().ws_addr.unwrap();
    let (mut socket, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
        .await
        .unwrap();
    let frame = tokio::time::timeout(Duration::from_secs(3), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let event: Value = serde_json::from_str(&frame.into_text().unwrap()).unwrap();
    assert_eq!(event["sub_type"], "connect");
    adapter.reconcile(&ep.app, &ep.record, None).await;
    for _ in 0..2 {
        let frame = tokio::time::timeout(Duration::from_secs(7), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let event: Value = serde_json::from_str(&frame.into_text().unwrap()).unwrap();
        assert_eq!(event["meta_event_type"], "heartbeat");
        assert_eq!(event["interval"], 5000);
        assert_eq!(
            event["status"],
            ep.app.manager().unwrap().onebot_status(&ep.record).await
        );
        assert_eq!(event["status"]["online"], false);
    }
    // The same session can still answer get_status while QQ is offline.
    socket
        .send(WsMessage::Text(
            json!({"action":"get_status","echo":"still-open"})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let frame = tokio::time::timeout(Duration::from_secs(3), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let reply: Value = serde_json::from_str(&frame.into_text().unwrap()).unwrap();
    assert_eq!(reply["echo"], "still-open");
    assert_eq!(reply["data"]["online"], false);
    adapter.stop().await;
    ep.app.close().await.unwrap();
}
