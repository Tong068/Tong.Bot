use super::*;

async fn fixture() -> (tempfile::TempDir, Arc<App>, Record) {
    let temp = tempfile::tempdir().unwrap();
    let app = open_client(Config {
        private_dir: temp.path().join(".private/onebot"),
        ui_dir: temp.path().join("web"),
        log_messages: false,
        max_requests: 32,
    })
    .unwrap();
    let manager = app.manager().unwrap();
    let id = manager
        .add("12345678".into(), "fixture".into(), "test-kernel")
        .await
        .unwrap();
    let record = manager.record_by_id(id).await.unwrap();
    (temp, app, record)
}

async fn free_address() -> SocketAddr {
    TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
}

async fn no_connection(listener: &TcpListener) {
    assert!(
        tokio::time::timeout(Duration::from_millis(80), listener.accept())
            .await
            .is_err()
    );
}

async fn reverse_connection(
    listener: &TcpListener,
) -> tokio_tungstenite::WebSocketStream<tokio::net::TcpStream> {
    let (socket, _) = tokio::time::timeout(Duration::from_secs(3), listener.accept())
        .await
        .unwrap()
        .unwrap();
    tokio_tungstenite::accept_hdr_async(
        socket,
        |request: &tokio_tungstenite::tungstenite::handshake::server::Request, response| {
            assert_eq!(request.headers()["x-self-id"], "12345678");
            Ok(response)
        },
    )
    .await
    .unwrap()
}

async fn check_offline<S>(socket: &mut tokio_tungstenite::WebSocketStream<S>)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    socket
        .send(WsMessage::Text(
            json!({"action":"get_status","echo":"offline"})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(3), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let reply: Value = serde_json::from_str(&reply.into_text().unwrap()).unwrap();
    assert_eq!(reply["echo"], "offline");
    assert_eq!(reply["data"]["online"], false);
}

#[tokio::test]
async fn transports_survive_qq_disconnects_and_do_not_replay_before_activation() {
    let (_temp, app, record) = fixture().await;
    let reverse_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let post_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http_addr = free_address().await;
    let ws_addr = free_address().await;
    let mut adapter = Adapter {
        settings: Settings {
            http: true,
            ws: true,
            http_listen: Some(http_addr),
            ws_listen: Some(ws_addr),
            reverse_url: format!("ws://{}", reverse_listener.local_addr().unwrap()),
            post_url: format!("http://{}", post_listener.local_addr().unwrap()),
            event_types: ["notice".into()].into(),
            ..Settings::default()
        },
        running: None,
    };
    let events = app.events.scoped(&record.id.to_string());
    adapter.reconcile(&app, &record, None).await;
    assert!(tokio::net::TcpStream::connect(http_addr).await.is_err());
    assert!(tokio::net::TcpStream::connect(ws_addr).await.is_err());
    events.publish_onebot(&record.uin, json!({"post_type":"notice","offline":true}));
    no_connection(&reverse_listener).await;
    no_connection(&post_listener).await;

    // Drive the same lifecycle transition used by the watcher, with an explicit
    // synthetic readiness snapshot. No QQ session or signer is created.
    adapter.reconcile(&app, &record, Some(1)).await;
    let mut reverse = reverse_connection(&reverse_listener).await;
    let (mut forward, _) = tokio_tungstenite::connect_async(format!("ws://{ws_addr}/ws"))
        .await
        .unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    assert_eq!(
        client
            .post(format!("http://{http_addr}/get_status"))
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    no_connection(&post_listener).await;
    events.publish_onebot(&record.uin, json!({"post_type":"notice","online":true}));
    let (post, _) = tokio::time::timeout(Duration::from_secs(3), post_listener.accept())
        .await
        .unwrap()
        .unwrap();
    drop(post);
    assert!(
        tokio::time::timeout(Duration::from_secs(3), reverse.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .into_text()
            .unwrap()
            .contains("online")
    );
    assert!(
        tokio::time::timeout(Duration::from_secs(3), forward.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .into_text()
            .unwrap()
            .contains("online")
    );

    let first = adapter.running.as_ref().unwrap().stats.clone();
    adapter.reconcile(&app, &record, Some(1)).await;
    assert!(Arc::ptr_eq(
        &first,
        &adapter.running.as_ref().unwrap().stats
    ));
    no_connection(&reverse_listener).await;
    // QQ generations and offline transitions do not restart OneBot transports.
    adapter.reconcile(&app, &record, Some(2)).await;
    adapter.reconcile(&app, &record, None).await;
    assert!(Arc::ptr_eq(
        &first,
        &adapter.running.as_ref().unwrap().stats
    ));
    no_connection(&reverse_listener).await;
    check_offline(&mut reverse).await;
    check_offline(&mut forward).await;
    // Explicit disabling still closes sockets and releases listeners.
    adapter.stop().await;
    assert!(tokio::net::TcpStream::connect(http_addr).await.is_err());
    assert!(tokio::net::TcpStream::connect(ws_addr).await.is_err());
    app.close().await.unwrap();
}

#[tokio::test]
async fn watcher_preserves_enabled_connections_using_current_owner_state() {
    let (_temp, app, record) = fixture().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gate = app.connection_gate.lock().await;
    configure(
        &app,
        record.clone(),
        [(
            "reverse".into(),
            Settings {
                reverse_url: format!("ws://{}", listener.local_addr().unwrap()),
                event_types: ["notice".into()].into(),
                ..Settings::default()
            },
        )]
        .into(),
        Some(1),
    )
    .await
    .unwrap();
    let mut socket = reverse_connection(&listener).await;
    // A stale online notification is just a wakeup. Current offline state must
    // not disable an already enabled adapter or cause a new connection.
    app.events
        .scoped(&record.id.to_string())
        .publish("account", json!({"online":true,"generation":1}));
    drop(gate);
    socket
        .send(WsMessage::Text(
            json!({"action":"get_status"}).to_string().into(),
        ))
        .await
        .unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(3), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let reply: Value = serde_json::from_str(&reply.into_text().unwrap()).unwrap();
    assert_eq!(reply["data"]["online"], false);
    assert!(
        app.adapters.entries.lock().await[&record.id]["reverse"]
            .running
            .is_some()
    );
    no_connection(&listener).await;
    // Shutdown must not wait forever for a concurrent configuration writer.
    let _gate = app.connection_gate.lock().await;
    tokio::time::timeout(Duration::from_secs(3), app.close())
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn offline_configuration_and_restore_do_not_bind_or_dial() {
    let (_temp, app, record) = fixture().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    // Saving offline must succeed even when the eventual port is occupied.
    let rows = vec![
        json!({"id":"http","kind":"http_api","enabled":true,"host":"127.0.0.1","port":listener.local_addr().unwrap().port()}),
        json!({"id":"reverse","kind":"reverse_ws","enabled":true,"url":format!("ws://{}",listener.local_addr().unwrap())}),
    ];
    apply_tong_connections(&app, record.clone(), &rows)
        .await
        .unwrap();
    for row in &rows {
        let status = connection_status(&app, &record, row).await;
        assert_eq!(status["state"], "waiting_login");
        assert_eq!(status["connected"], false);
        assert_eq!(status["healthy"], false);
        assert!(status["error"].is_null());
    }
    restore(&app).await.unwrap();
    no_connection(&listener).await;
    // A delayed or synthetic event is a wakeup only, not permission to go online.
    app.events
        .scoped(&record.id.to_string())
        .publish("account", json!({"online":true,"generation":1}));
    no_connection(&listener).await;
    assert!(
        app.adapters.entries.lock().await[&record.id]
            .values()
            .all(|adapter| adapter.running.is_none())
    );
    let mut disabled = rows[1].clone();
    disabled["enabled"] = false.into();
    apply_tong_connections(&app, record.clone(), &[disabled.clone()])
        .await
        .unwrap();
    assert_eq!(
        connection_status(&app, &record, &disabled).await["state"],
        "disabled"
    );
    assert!(read_settings(&app, &record).unwrap().is_empty());
    app.adapters.remove(record.id).await;
    app.manager().unwrap().delete(record.id).await.unwrap();
    no_connection(&listener).await;
    assert!(app.adapters.entries.lock().await.is_empty());
    app.close().await.unwrap();
}

#[tokio::test]
async fn failed_listener_can_recover_and_identity_changes_revoke_old_sockets() {
    let (_temp, app, record) = fixture().await;
    let occupied = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = occupied.local_addr().unwrap();
    let mut adapter = Adapter {
        settings: Settings {
            ws: true,
            ws_listen: Some(addr),
            event_types: ["notice".into()].into(),
            ..Settings::default()
        },
        running: None,
    };
    adapter.reconcile(&app, &record, Some(1)).await;
    assert_eq!(
        *adapter
            .running
            .as_ref()
            .unwrap()
            .stats
            .last_error
            .lock()
            .unwrap(),
        Some("ONEBOT_BIND_FAILED")
    );
    drop(occupied);
    adapter.reconcile(&app, &record, Some(1)).await;
    assert!(adapter.running.as_ref().unwrap().ws_addr.is_some());
    for reason in ["pending", "transfer", "identity"] {
        let (mut socket, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
            .await
            .unwrap();
        check_offline(&mut socket).await;
        let mut changed = record.clone();
        match reason {
            "pending" => changed.pending_login = true,
            "transfer" => changed.transfer_suspended = true,
            _ => changed.uin = "87654321".into(),
        }
        adapter.reconcile(&app, &changed, None).await;
        assert!(adapter.running.is_none());
        let closed = tokio::time::timeout(Duration::from_secs(3), socket.next())
            .await
            .unwrap();
        assert!(closed.is_none_or(|item| item.is_err() || item.unwrap().is_close()));
        adapter.reconcile(&app, &record, Some(1)).await;
    }
    adapter.stop().await;
    app.close().await.unwrap();
}
