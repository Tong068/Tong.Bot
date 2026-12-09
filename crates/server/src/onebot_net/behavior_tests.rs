use super::*;

#[test]
fn persisted_behavior_survives_restore_and_legacy_settings_keep_defaults() {
    let old: Settings = serde_json::from_value(json!({"reverseUrl":"ws://127.0.0.1/"})).unwrap();
    assert_eq!(old.heartbeat_seconds, 30);
    assert_eq!(old.reconnect_seconds, 2);
    assert!(old.report_self_message);
    let rows = [json!({"id":"configured","kind":"reverse_ws","enabled":true,
        "url":"ws://127.0.0.1/","heartbeatSeconds":7,"reconnectSeconds":1,
        "requestTimeoutSeconds":4,"reportSelfMessage":false})];
    let configured = settings_from_connections(&rows).unwrap();
    let saved = serde_json::to_vec(&SavedConnections {
        connections: configured,
    })
    .unwrap();
    let restored: SavedConnections = serde_json::from_slice(&saved).unwrap();
    let settings = &restored.connections["configured"];
    assert_eq!(settings.heartbeat_seconds, 7);
    assert_eq!(settings.reconnect_seconds, 1);
    assert_eq!(settings.request_timeout_seconds, 4);
    assert!(!settings.accepts(&json!({"post_type":"message_sent"})));
    assert!(!settings.accepts(&json!({"post_type":"message","self_id":123,"user_id":123})));
    assert!(settings.accepts(&json!({"post_type":"message","self_id":123,"user_id":456})));
    assert!(!settings.accepts(&json!({"post_type":"unknown"})));
}

#[tokio::test]
async fn reverse_connections_obey_self_message_filter_reconnect_and_handshake_timeout() {
    let temp = tempfile::tempdir().unwrap();
    let app = open_client(Config {
        private_dir: temp.path().join(".private/behavior"),
        ui_dir: temp.path().join("web"),
        log_messages: false,
        max_requests: 8,
    })
    .unwrap();
    let watcher = app.adapters.watcher.lock().unwrap().take().unwrap();
    watcher.abort();
    let _ = watcher.await;
    let manager = app.manager().unwrap();
    let id = manager
        .add("12345678".into(), "behavior".into(), "test-kernel")
        .await
        .unwrap();
    let record = manager.record_by_id(id).await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let rows = [false, true].map(|enabled| {
        json!({
            "id":if enabled {"self"} else {"others"},"kind":"reverse_ws","enabled":true,
            "url":format!("ws://{}/", listener.local_addr().unwrap()),
            "accessToken":if enabled {"self"} else {"others"},
            "reportSelfMessage":enabled,"reconnectSeconds":1,"requestTimeoutSeconds":1
        })
    });
    let mut settings = settings_from_connections(&rows).unwrap();
    for settings in settings.values_mut() {
        settings.event_types = ["message".into()].into();
    }
    configure(&app, record.clone(), settings, Some(1))
        .await
        .unwrap();
    let mut sockets = HashMap::new();
    for _ in 0..2 {
        let (stream, _) = tokio::time::timeout(Duration::from_secs(3), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut token = String::new();
        let socket = tokio_tungstenite::accept_hdr_async(
            stream,
            |request: &tokio_tungstenite::tungstenite::handshake::server::Request, response| {
                token = request.headers()[header::AUTHORIZATION]
                    .to_str()
                    .unwrap()
                    .to_owned();
                Ok(response)
            },
        )
        .await
        .unwrap();
        sockets.insert(token, socket);
    }
    // An action reply establishes that the session has subscribed to events.
    for socket in sockets.values_mut() {
        socket
            .send(WsMessage::Text(
                json!({"action":"get_status","params":{}})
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
        assert_eq!(
            serde_json::from_str::<Value>(&reply.into_text().unwrap()).unwrap()["retcode"],
            0
        );
    }
    let events = app.events.scoped(&id.to_string());
    events.publish_onebot(
        &record.uin,
        json!({"post_type":"message_sent","self_id":12345678,"user_id":12345678,"marker":"self"}),
    );
    events.publish_onebot(
        &record.uin,
        json!({"post_type":"message","self_id":12345678,"user_id":87654321,"marker":"other"}),
    );
    for (token, expected) in [("Bearer self", "self"), ("Bearer others", "other")] {
        let message = tokio::time::timeout(
            Duration::from_secs(3),
            sockets.get_mut(token).unwrap().next(),
        )
        .await
        .unwrap()
        .unwrap()
        .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&message.into_text().unwrap()).unwrap()["marker"],
            expected
        );
    }
    let mut socket = sockets.remove("Bearer others").unwrap();
    socket.close(None).await.unwrap();
    drop(socket);
    assert!(
        tokio::time::timeout(Duration::from_millis(200), listener.accept())
            .await
            .is_err()
    );
    let (stalled, _) = tokio::time::timeout(Duration::from_millis(1500), listener.accept())
        .await
        .unwrap()
        .unwrap();
    // Leave the new TCP connection unhandshaken: the configured one-second
    // deadline must release it, record a failure and permit another attempt.
    tokio::time::timeout(Duration::from_millis(1700), async {
        loop {
            let failed = {
                let entries = app.adapters.entries.lock().await;
                let error = entries[&id]["others"]
                    .running
                    .as_ref()
                    .unwrap()
                    .stats
                    .last_error
                    .lock()
                    .unwrap();
                *error == Some("REVERSE_WS_CONNECT_FAILED")
            };
            if failed {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    drop(stalled);
    app.close().await.unwrap();
}
