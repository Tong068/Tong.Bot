use super::*;

async fn fixture() -> (tempfile::TempDir, Arc<App>, Record, Running) {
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
    // Synthetic listener readiness only; never creates a QQ connection.
    let running = start(
        app.clone(),
        record.clone(),
        Settings {
            http: true,
            ws: true,
            http_listen: Some("127.0.0.1:0".parse().unwrap()),
            ws_listen: Some("127.0.0.1:0".parse().unwrap()),
            http_token: "http-only".into(),
            ws_token: "ws-only".into(),
            ..Settings::default()
        },
    )
    .await
    .unwrap();
    (temp, app, record, running)
}

#[tokio::test]
async fn listener_credentials_cannot_be_switched_by_request_headers_or_paths() {
    let (_temp, app, _record, running) = fixture().await;
    let base = format!("http://{}", running.http_addr.unwrap());
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    for path in ["/", "/get_status", "/ws"] {
        assert_eq!(
            client
                .post(format!("{base}{path}"))
                .header("Sec-WebSocket-Key", "forged")
                .json(&json!({"action":"get_status"}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            client
                .post(format!("{base}{path}"))
                .bearer_auth("ws-only")
                .header("Sec-WebSocket-Key", "forged")
                .json(&json!({"action":"get_status"}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        client
            .post(format!("{base}/get_status"))
            .bearer_auth("http-only")
            .header("Sec-WebSocket-Key", "forged")
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let mut request = format!("ws://{}/api", running.ws_addr.unwrap())
        .into_client_request()
        .unwrap();
    request.headers_mut().insert(
        header::AUTHORIZATION,
        HeaderValue::from_static("Bearer http-only"),
    );
    let error = tokio_tungstenite::connect_async(request).await.unwrap_err();
    assert!(
        matches!(error,tokio_tungstenite::tungstenite::Error::Http(response) if response.status()==StatusCode::UNAUTHORIZED)
    );
    running.stop().await;
    app.close().await.unwrap();
}

async fn next<S>(socket: &mut tokio_tungstenite::WebSocketStream<S>) -> Value
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let frame = tokio::time::timeout(Duration::from_secs(3), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(&frame.into_text().unwrap()).unwrap()
}

#[tokio::test]
async fn standard_websocket_paths_keep_api_and_event_roles_separate() {
    let (_temp, app, record, running) = fixture().await;
    let events = app.events.scoped(&record.id.to_string());
    for path in [
        "/api",
        "/api/",
        "/event",
        "/event/",
        "/",
        "/ws",
        "/universal",
    ] {
        let mut request = format!("ws://{}{path}", running.ws_addr.unwrap())
            .into_client_request()
            .unwrap();
        request.headers_mut().insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer ws-only"),
        );
        let (mut socket, _) = tokio_tungstenite::connect_async(request).await.unwrap();
        let api_only = path.starts_with("/api");
        let event_only = path.starts_with("/event");
        if !api_only {
            assert_eq!(next(&mut socket).await["sub_type"], "connect");
            assert_eq!(next(&mut socket).await["meta_event_type"], "heartbeat");
        }
        socket.send(WsMessage::Text(json!({"action":if event_only {"set_restart"} else {"get_status"},"params":{"delay":60000},"echo":"role"}).to_string().into())).await.unwrap();
        if !event_only {
            let reply = next(&mut socket).await;
            assert_eq!(reply["echo"], "role", "path {path}: {reply}");
        }
        events.publish_onebot(
            &record.uin,
            json!({"post_type":"notice","self_id":12345678,"marker":path}),
        );
        if !api_only {
            assert_eq!(next(&mut socket).await["marker"], path);
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(80), socket.next())
                .await
                .is_err()
        );
        assert!(
            !app.lifecycle.load(Ordering::SeqCst),
            "event-only connection must not execute actions"
        );
        socket.close(None).await.unwrap();
    }
    running.stop().await;
    app.close().await.unwrap();
}
