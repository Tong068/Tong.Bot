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
    // Synthetic readiness below exercises real transports without a QQ login.
    let watcher = app.adapters.watcher.lock().unwrap().take().unwrap();
    watcher.abort();
    let _ = watcher.await;
    let id = app
        .manager()
        .unwrap()
        .add("12345678".into(), "fixture".into(), "test-kernel")
        .await
        .unwrap();
    let record = app.manager().unwrap().record_by_id(id).await.unwrap();
    (temp, app, record)
}
type Socket = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;
async fn accept(listener: &TcpListener, token: &str) -> Socket {
    let (socket, _) = tokio::time::timeout(Duration::from_secs(3), listener.accept())
        .await
        .unwrap()
        .unwrap();
    tokio_tungstenite::accept_hdr_async(
        socket,
        |request: &tokio_tungstenite::tungstenite::handshake::server::Request, response| {
            assert_eq!(request.headers()["x-self-id"], "12345678");
            assert_eq!(
                request.headers()["authorization"],
                format!("Bearer {token}")
            );
            Ok(response)
        },
    )
    .await
    .unwrap()
}
async fn receive(socket: &mut Socket) -> Value {
    let frame = tokio::time::timeout(Duration::from_secs(3), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(&frame.into_text().unwrap()).unwrap()
}
async fn roundtrip(socket: &mut Socket, echo: &str) {
    socket
        .send(WsMessage::Text(
            json!({"action":"get_status","echo":echo})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    assert_eq!(receive(socket).await["echo"], echo);
}

#[tokio::test]
async fn small_socket_buffers_preserve_large_actions_events_and_owner_isolation() {
    let (_temp, app, record) = fixture().await;
    let reverse_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let forward = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = forward.local_addr().unwrap();
    drop(forward);
    let settings = [
        ("reverse".into(), reverse(&reverse_listener, "fixture")),
        (
            "forward".into(),
            Settings {
                ws: true,
                ws_listen: Some(address),
                event_types: ["notice".into()].into(),
                ..Settings::default()
            },
        ),
    ]
    .into();
    configure(&app, record.clone(), settings, Some(1))
        .await
        .unwrap();
    let mut reverse = accept(&reverse_listener, "fixture").await;
    let stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let (mut forward, _) = tokio_tungstenite::client_async(format!("ws://{address}/ws"), stream)
        .await
        .unwrap();
    let text = "边界🙂".repeat(20000);
    roundtrip(&mut forward, &text).await;
    roundtrip(&mut reverse, &text).await;
    app.events.scoped("different-owner").publish_onebot(
        &record.uin,
        json!({"post_type":"notice","text":"wrong owner"}),
    );
    app.events
        .scoped(&record.id.to_string())
        .publish_onebot(&record.uin, json!({"post_type":"notice","text":text}));
    assert_eq!(receive(&mut forward).await["text"], text);
    assert_eq!(receive(&mut reverse).await["text"], text);
    forward.close(None).await.unwrap();
    reverse.close(None).await.unwrap();
    app.close().await.unwrap();
}
async fn closed(socket: &mut Socket) {
    let frame = tokio::time::timeout(Duration::from_secs(3), socket.next())
        .await
        .unwrap();
    assert!(frame.is_none_or(|frame| frame.is_err() || frame.unwrap().is_close()));
}
fn reverse(listener: &TcpListener, token: &str) -> Settings {
    Settings {
        reverse_url: format!("ws://{}/ws", listener.local_addr().unwrap()),
        reverse_token: token.into(),
        event_types: ["notice".into()].into(),
        ..Settings::default()
    }
}

#[tokio::test]
async fn reverse_connections_fan_out_and_edit_delete_rollback_preserve_other_sockets() {
    let (_temp, app, record) = fixture().await;
    let first = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let second = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut settings: ConnectionSettings =
        [("a-yunzai".into(), reverse(&first, "yunzai-token"))].into();
    configure(&app, record.clone(), settings.clone(), Some(1))
        .await
        .unwrap();
    let mut yunzai = accept(&first, "yunzai-token").await;
    roundtrip(&mut yunzai, "before-add").await;
    let original = app.adapters.entries.lock().await[&record.id]["a-yunzai"]
        .running
        .as_ref()
        .unwrap()
        .stop
        .clone();

    settings.insert("b-astrbot".into(), reverse(&second, "astr-token"));
    configure(&app, record.clone(), settings.clone(), Some(1))
        .await
        .unwrap();
    let mut astrbot = accept(&second, "astr-token").await;
    roundtrip(&mut astrbot, "second").await;
    roundtrip(&mut yunzai, "after-add").await;
    app.events
        .scoped(&record.id.to_string())
        .publish_onebot(&record.uin, json!({"post_type":"notice","marker":"both"}));
    assert_eq!(receive(&mut yunzai).await["marker"], "both");
    assert_eq!(receive(&mut astrbot).await["marker"], "both");

    let row = |id: &str| json!({"id":id,"kind":"reverse_ws","enabled":true});
    {
        let entries = app.adapters.entries.lock().await;
        for id in ["a-yunzai", "b-astrbot"] {
            assert_eq!(
                connection_state(
                    &record,
                    &row(id),
                    true,
                    entries[&record.id][id].running.as_ref()
                )["state"],
                "connected"
            );
        }
    }
    settings.get_mut("b-astrbot").unwrap().reverse_token = "new-token".into();
    configure(&app, record.clone(), settings.clone(), Some(1))
        .await
        .unwrap();
    closed(&mut astrbot).await;
    let mut astrbot = accept(&second, "new-token").await;
    roundtrip(&mut astrbot, "new-credential").await;
    assert!(!original.is_cancelled());

    // A later bind failure must restore an already changed connection without
    // disconnecting the unchanged Yunzai socket or committing new credentials.
    let occupied = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut invalid = settings.clone();
    invalid.get_mut("b-astrbot").unwrap().reverse_token = "must-roll-back".into();
    invalid.insert(
        "z-bind-failure".into(),
        Settings {
            http: true,
            http_listen: Some(occupied.local_addr().unwrap()),
            ..Settings::default()
        },
    );
    assert_eq!(
        configure(&app, record.clone(), invalid, Some(1))
            .await
            .unwrap_err()
            .0,
        "ONEBOT_BIND_FAILED"
    );
    assert!(read_settings(&app, &record).unwrap() == settings);
    closed(&mut astrbot).await;
    // A failed transaction may have queued a TCP connection before cancellation.
    // Drain that cancelled attempt before accepting the restored credentials.
    let mut restored = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let (stream, _) = second.accept().await.unwrap();
            let result = tokio_tungstenite::accept_hdr_async(
                stream,
                |request: &tokio_tungstenite::tungstenite::handshake::server::Request, response| {
                    if request.headers()["authorization"] != "Bearer new-token" {
                        return Err(tokio_tungstenite::tungstenite::http::Response::builder()
                            .status(401)
                            .body(None)
                            .unwrap());
                    }
                    Ok(response)
                },
            )
            .await;
            if let Ok(socket) = result {
                break socket;
            }
        }
    })
    .await
    .unwrap();
    roundtrip(&mut restored, "rolled-back").await;
    roundtrip(&mut yunzai, "survived-rollback").await;

    // A failing peer has its own error state; a healthy connection stays healthy.
    let dead = TcpListener::bind("127.0.0.1:0").await.unwrap();
    settings.insert("c-failed-peer".into(), reverse(&dead, "unused"));
    drop(dead);
    configure(&app, record.clone(), settings.clone(), Some(1))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            {
                let entries = app.adapters.entries.lock().await;
                let failed = entries[&record.id]["c-failed-peer"].running.as_ref().unwrap();
                if failed.stats.last_error.lock().unwrap().is_some() {
                    assert_eq!(connection_state(&record, &row("c-failed-peer"), true, Some(failed))["state"], "error");
                    assert_eq!(connection_state(&record, &row("a-yunzai"), true, entries[&record.id]["a-yunzai"].running.as_ref())["state"], "connected");
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    settings.remove("b-astrbot");
    settings.remove("c-failed-peer");
    configure(&app, record.clone(), settings, Some(1))
        .await
        .unwrap();
    closed(&mut restored).await;
    assert!(!original.is_cancelled());
    roundtrip(&mut yunzai, "after-delete").await;
    app.adapters.remove(record.id).await;
    closed(&mut yunzai).await;
    assert!(app.adapters.entries.lock().await.is_empty());
    app.close().await.unwrap();
}

#[tokio::test]
async fn offline_restore_preserves_all_connections_and_reads_legacy_settings() {
    let (_temp, app, record) = fixture().await;
    let first = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let second = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let settings: ConnectionSettings = [
        ("one".into(), reverse(&first, "first")),
        ("two".into(), reverse(&second, "second")),
    ]
    .into();
    configure(&app, record.clone(), settings.clone(), None)
        .await
        .unwrap();
    app.adapters.remove(record.id).await;
    restore(&app).await.unwrap();
    assert!(read_settings(&app, &record).unwrap() == settings);
    {
        let entries = app.adapters.entries.lock().await;
        assert_eq!(entries[&record.id].len(), 2);
        assert!(
            entries[&record.id]
                .values()
                .all(|entry| entry.running.is_none())
        );
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(50), first.accept())
            .await
            .is_err()
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(50), second.accept())
            .await
            .is_err()
    );
    store::write_private(
        &app.manager().unwrap().root_for(&record),
        "onebot.json",
        &serde_json::to_vec(&settings["one"]).unwrap(),
    )
    .unwrap();
    restore(&app).await.unwrap();
    let legacy = read_settings(&app, &record).unwrap();
    assert_eq!(legacy.len(), 1);
    assert!(legacy["legacy"] == settings["one"]);
    app.close().await.unwrap();
}
