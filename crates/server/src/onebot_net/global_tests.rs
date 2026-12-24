use super::*;

async fn fixture(watch: bool) -> (tempfile::TempDir, Config, Arc<App>) {
    let temp = tempfile::tempdir().unwrap();
    let config = Config {
        private_dir: temp.path().join(".private/global-onebot"),
        ui_dir: temp.path().join("web"),
        log_messages: false,
        max_requests: 16,
    };
    let app = open_client(config.clone()).unwrap();
    if !watch {
        let watcher = app.adapters.watcher.lock().unwrap().take().unwrap();
        watcher.abort();
        let _ = watcher.await;
    }
    (temp, config, app)
}

async fn add(app: &Arc<App>, uin: &str, label: &str) -> Record {
    let manager = app.manager().unwrap();
    let id = manager
        .add(uin.into(), label.into(), "test-kernel")
        .await
        .unwrap();
    manager.record_by_id(id).await.unwrap()
}

fn shared(listener: &TcpListener) -> Value {
    json!({
        "id":"shared","instanceId":"*","name":"Shared","kind":"reverse_ws","enabled":true,
        "url":format!("ws://{}/onebot",listener.local_addr().unwrap()),"accessToken":"shared-token"
    })
}

async fn configure_rows(app: &Arc<App>, record: &Record, rows: &[Value]) {
    let mut settings = settings_for_account(app, record, Some(rows), &[]).unwrap();
    // Readiness is synthetic; real sockets and action dispatch are exercised without QQ I/O.
    for settings in settings.values_mut() {
        settings.event_types = ["notice".into()].into();
    }
    configure(app, record.clone(), settings, Some(1))
        .await
        .unwrap();
}

type Socket = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;
async fn accept_token(listener: &TcpListener, token: &str) -> (String, Socket) {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let mut uin = String::new();
            let result = tokio_tungstenite::accept_hdr_async(
                stream,
                |request: &tokio_tungstenite::tungstenite::handshake::server::Request, response| {
                    let matches = if token.is_empty() {
                        request.headers().get("authorization").is_none()
                    } else {
                        request
                            .headers()
                            .get("authorization")
                            .is_some_and(|value| value == &format!("Bearer {token}"))
                    };
                    if !matches {
                        return Err(tokio_tungstenite::tungstenite::http::Response::builder()
                            .status(401)
                            .body(None)
                            .unwrap());
                    }
                    uin = request.headers()["x-self-id"].to_str().unwrap().to_owned();
                    assert_eq!(request.headers()["x-client-role"], "Universal");
                    Ok(response)
                },
            )
            .await;
            // A cancelled, partially applied connection can still be in the accept queue.
            if let Ok(socket) = result {
                return (uin, socket);
            }
        }
    })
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

async fn action(socket: &mut Socket, echo: &str) {
    socket
        .send(WsMessage::Text(
            json!({"action":"get_status","echo":echo})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let reply = receive(socket).await;
    assert_eq!(reply["echo"], echo);
    assert_eq!(reply["retcode"], 0);
}

async fn closed(socket: &mut Socket) {
    let next = tokio::time::timeout(Duration::from_secs(3), socket.next())
        .await
        .unwrap();
    assert!(next.is_none_or(|frame| frame.is_err() || frame.unwrap().is_close()));
}

async fn pair(listener: &TcpListener, token: &str) -> BTreeMap<String, Socket> {
    let mut sockets = BTreeMap::new();
    for _ in 0..2 {
        let (uin, socket) = accept_token(listener, token).await;
        assert!(sockets.insert(uin, socket).is_none());
    }
    assert_eq!(
        sockets.keys().map(String::as_str).collect::<Vec<_>>(),
        ["12345678", "23456789"]
    );
    sockets
}

#[tokio::test]
async fn global_reverse_ws_has_independent_identities_events_actions_and_granular_reconfiguration()
{
    let (_temp, _config, app) = fixture(false).await;
    let first = add(&app, "12345678", "first").await;
    let second = add(&app, "23456789", "second").await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let private_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local = json!({
        "id":"local","instanceId":first.id,"kind":"reverse_ws","enabled":true,
        "url":format!("ws://{}/local",private_listener.local_addr().unwrap()),"accessToken":"private-token"
    });
    let mut rows = vec![shared(&listener), local];
    configure_rows(&app, &first, &rows).await;
    configure_rows(&app, &second, &rows).await;
    let mut sockets = pair(&listener, "shared-token").await;
    let (uin, mut private) = accept_token(&private_listener, "private-token").await;
    assert_eq!(uin, first.uin);
    let original_private = app.adapters.entries.lock().await[&first.id]["local"]
        .running
        .as_ref()
        .unwrap()
        .stop
        .clone();

    // The same URL and credentials must still dispatch actions with their own account owner.
    let mut diagnostics = app.events.subscribe();
    for record in [&first, &second] {
        action(sockets.get_mut(&record.uin).unwrap(), &record.uin).await;
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let event = diagnostics.recv().await.unwrap();
                if event.kind == "onebot" && event.data["action"] == "get_status" {
                    assert_eq!(event.data["uin"], record.uin);
                    assert_eq!(event.data["accountId"], record.id.to_string());
                    break;
                }
            }
        })
        .await
        .unwrap();
    }
    app.events.scoped("wrong-owner").publish_onebot(
        &first.uin,
        json!({"post_type":"notice","marker":"wrong-owner"}),
    );
    app.events.scoped(&first.id.to_string()).publish_onebot(
        &first.uin,
        json!({"post_type":"notice","self_id":12345678,"marker":"first"}),
    );
    assert_eq!(
        receive(sockets.get_mut(&first.uin).unwrap()).await["marker"],
        "first"
    );
    assert_eq!(receive(&mut private).await["marker"], "first");
    action(sockets.get_mut(&second.uin).unwrap(), "no-first-event").await;
    app.events.scoped(&second.id.to_string()).publish_onebot(
        &second.uin,
        json!({"post_type":"notice","self_id":23456789,"marker":"second"}),
    );
    assert_eq!(
        receive(sockets.get_mut(&second.uin).unwrap()).await["marker"],
        "second"
    );
    action(sockets.get_mut(&first.uin).unwrap(), "no-second-event").await;
    action(&mut private, "private-owner").await;
    {
        let entries = app.adapters.entries.lock().await;
        assert_eq!(entries[&first.id].len(), 2);
        assert_eq!(entries[&second.id].len(), 1);
        let states = [&first, &second].map(|record| {
            connection_state(
                record,
                &rows[0],
                true,
                entries[&record.id]["global:shared"].running.as_ref(),
            )
        });
        let summary = global_connection_state(&rows[0], states.into());
        assert_eq!(summary["state"], "connected");
        assert_eq!(summary["onlineCount"], 2);
        assert_eq!(summary["connectedCount"], 2);
        assert_eq!(summary["connections"], 2);
        assert_eq!(summary["healthy"], true);
    }

    // Rotate credentials and URL globally; the first account's private socket stays open.
    let updated_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    rows[0]["url"] = json!(format!(
        "ws://{}/updated",
        updated_listener.local_addr().unwrap()
    ));
    rows[0]["accessToken"] = json!("shared-token-new");
    for record in [&first, &second] {
        configure_rows(&app, record, &rows).await;
        closed(sockets.get_mut(&record.uin).unwrap()).await;
    }
    let mut sockets = pair(&updated_listener, "shared-token-new").await;
    assert!(!original_private.is_cancelled());
    action(&mut private, "survived-global-edit").await;
    for record in [&first, &second] {
        action(sockets.get_mut(&record.uin).unwrap(), "new-credentials").await;
    }
    rows[0]["enabled"] = json!(false);
    for record in [&first, &second] {
        configure_rows(&app, record, &rows).await;
        closed(sockets.get_mut(&record.uin).unwrap()).await;
    }
    assert!(!original_private.is_cancelled());
    action(&mut private, "survived-global-disable").await;
    rows[0]["enabled"] = json!(true);
    for record in [&first, &second] {
        configure_rows(&app, record, &rows).await;
    }
    let mut sockets = pair(&updated_listener, "shared-token-new").await;
    for record in [&first, &second] {
        action(sockets.get_mut(&record.uin).unwrap(), "re-enabled").await;
    }

    // Failed local configuration restores shared runtime settings even though
    // those settings are intentionally absent from the account-local file.
    let occupied = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut invalid = settings_for_account(&app, &first, Some(&rows), &[]).unwrap();
    for settings in invalid.values_mut() {
        settings.event_types = ["notice".into()].into();
    }
    invalid.get_mut("global:shared").unwrap().reverse_token = "must-roll-back".into();
    invalid.insert(
        "z-bind-failure".into(),
        Settings {
            http: true,
            http_listen: Some(occupied.local_addr().unwrap()),
            ..Settings::default()
        },
    );
    assert_eq!(
        configure(&app, first.clone(), invalid, Some(1))
            .await
            .unwrap_err()
            .0,
        "ONEBOT_BIND_FAILED"
    );
    closed(sockets.get_mut(&first.uin).unwrap()).await;
    let (uin, mut restored) = accept_token(&updated_listener, "shared-token-new").await;
    assert_eq!(uin, first.uin);
    action(&mut restored, "restored-global-credential").await;
    action(
        sockets.get_mut(&second.uin).unwrap(),
        "other-account-survived-rollback",
    )
    .await;
    action(&mut private, "private-survived-rollback").await;
    assert!(!original_private.is_cancelled());
    {
        let entries = app.adapters.entries.lock().await;
        assert_eq!(
            entries[&first.id]["global:shared"].settings.reverse_token,
            "shared-token-new"
        );
    }
    let local_settings = read_settings(&app, &first).unwrap();
    assert_eq!(local_settings.len(), 1);
    assert!(local_settings.contains_key("local"));
    assert!(read_settings(&app, &second).unwrap().is_empty());
    rows.remove(0);
    for record in [&first, &second] {
        configure_rows(&app, record, &rows).await;
    }
    closed(&mut restored).await;
    closed(sockets.get_mut(&second.uin).unwrap()).await;
    assert!(!original_private.is_cancelled());
    action(&mut private, "survived-global-delete").await;
    app.close().await.unwrap();
}

#[test]
fn global_status_reports_partial_failures_and_counts_only_online_accounts_as_healthy() {
    let row = json!({"id":"shared","instanceId":"*","kind":"reverse_ws","enabled":true});
    let connected = json!({"instanceId":"first","online":true,"connected":true,"state":"connected","connections":1,"error":null});
    let waiting = json!({"instanceId":"offline","online":false,"connected":false,"state":"waiting_login","connections":0,"error":null});
    let failed = json!({"instanceId":"second","online":true,"connected":false,"state":"error","connections":0,"error":"REVERSE_WS_FAILED"});
    let partial = global_connection_state(
        &row,
        vec![connected.clone(), failed.clone(), waiting.clone()],
    );
    assert_eq!(partial["state"], "partial");
    assert_eq!(partial["accountCount"], 3);
    assert_eq!(partial["onlineCount"], 2);
    assert_eq!(partial["connectedCount"], 1);
    assert_eq!(partial["waitingCount"], 1);
    assert_eq!(partial["errorCount"], 1);
    assert_eq!(partial["healthy"], false);
    assert_eq!(partial["connected"], true);
    assert_eq!(partial["error"], "REVERSE_WS_FAILED");
    let healthy = global_connection_state(&row, vec![connected, waiting.clone()]);
    assert_eq!(healthy["state"], "connected");
    assert_eq!(healthy["healthy"], true);
    assert_eq!(healthy["accountCount"], 2);
    assert_eq!(healthy["waitingCount"], 1);
    assert_eq!(
        global_connection_state(&row, vec![failed])["state"],
        "error"
    );
    assert_eq!(
        global_connection_state(&row, vec![waiting])["state"],
        "waiting_login"
    );
    assert_eq!(global_connection_state(&row, vec![])["healthy"], false);
    let disabled = json!({"id":"shared","instanceId":"*","kind":"reverse_ws","enabled":false});
    assert_eq!(
        global_connection_state(&disabled, vec![])["state"],
        "disabled"
    );
}

async fn wait_for_inherited(app: &Arc<App>, id: Uuid) {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if app
                .adapters
                .entries
                .lock()
                .await
                .get(&id)
                .is_some_and(|entries| entries.contains_key("global:shared"))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn watcher_inherits_globals_for_future_accounts_and_restart_never_logs_them_in() {
    let (_temp, config, app) = fixture(true).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let rows = vec![shared(&listener)];
    store::write_private(
        &app.config.private_dir,
        "onebot-connections.json",
        &serde_json::to_vec(&rows).unwrap(),
    )
    .unwrap();
    restore(&app).await.unwrap();
    let pending = app
        .manager()
        .unwrap()
        .add_pending("pending".into(), "test-kernel", None)
        .await
        .unwrap();
    wait_for_inherited(&app, pending).await;
    let bound = add(&app, "12345678", "bound").await;
    wait_for_inherited(&app, bound.id).await;
    for id in [pending, bound.id] {
        let record = app.manager().unwrap().record_by_id(id).await.unwrap();
        assert!(
            app.manager()
                .unwrap()
                .active_status(&record)
                .await
                .is_none()
        );
        assert!(
            app.adapters.entries.lock().await[&id]["global:shared"]
                .running
                .is_none()
        );
        assert!(read_settings(&app, &record).unwrap().is_empty());
        app.events
            .scoped(&id.to_string())
            .publish("account", json!({"online":true,"generation":1}));
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(80), listener.accept())
            .await
            .is_err()
    );
    app.close().await.unwrap();
    drop(app);
    let reopened = open_client(config).unwrap();
    restore(&reopened).await.unwrap();
    for id in [pending, bound.id] {
        assert!(reopened.adapters.entries.lock().await[&id].contains_key("global:shared"));
        assert!(
            reopened.adapters.entries.lock().await[&id]["global:shared"]
                .running
                .is_none()
        );
        let record = reopened.manager().unwrap().record_by_id(id).await.unwrap();
        assert!(read_settings(&reopened, &record).unwrap().is_empty());
        assert!(
            reopened
                .manager()
                .unwrap()
                .active_status(&record)
                .await
                .is_none()
        );
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(80), listener.accept())
            .await
            .is_err()
    );
    store::write_private(
        &reopened.config.private_dir,
        "onebot-connections.json",
        b"[]",
    )
    .unwrap();
    restore(&reopened).await.unwrap();
    for id in [pending, bound.id] {
        assert!(reopened.adapters.entries.lock().await[&id].is_empty());
    }
    reopened.close().await.unwrap();
}

#[tokio::test]
async fn global_only_changes_preserve_legacy_account_local_settings() {
    let (_temp, _config, app) = fixture(false).await;
    let record = add(&app, "12345678", "legacy").await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let legacy = Settings {
        reverse_url: "ws://127.0.0.1:60001/private".into(),
        reverse_token: "private-token".into(),
        ..Settings::default()
    };
    store::write_private(
        &app.manager().unwrap().root_for(&record),
        "onebot.json",
        &serde_json::to_vec(&legacy).unwrap(),
    )
    .unwrap();
    let rows = vec![shared(&listener)];
    store::write_private(
        &app.config.private_dir,
        "onebot-connections.json",
        &serde_json::to_vec(&rows).unwrap(),
    )
    .unwrap();
    restore(&app).await.unwrap();
    {
        let entries = app.adapters.entries.lock().await;
        assert_eq!(entries[&record.id].len(), 2);
        assert!(entries[&record.id]["legacy"].settings == legacy);
        assert!(entries[&record.id].contains_key("global:shared"));
    }
    let saved = read_settings(&app, &record).unwrap();
    assert_eq!(saved.len(), 1);
    assert!(saved["legacy"] == legacy);
    store::write_private(&app.config.private_dir, "onebot-connections.json", b"[]").unwrap();
    restore(&app).await.unwrap();
    assert_eq!(app.adapters.entries.lock().await[&record.id].len(), 1);
    assert!(read_settings(&app, &record).unwrap()["legacy"] == legacy);
    app.close().await.unwrap();
}

#[test]
fn offline_transports_do_not_distort_online_global_health() {
    let result = global_connection_state(
        &json!({"id":"shared","enabled":true}),
        vec![
            json!({"online":true,"connected":true,"state":"connected"}),
            json!({"online":false,"connected":true,"state":"connected"}),
        ],
    );
    assert_eq!(result["state"], "connected");
    assert_eq!(result["healthy"], true);
    assert_eq!(result["onlineCount"], 1);
    assert_eq!(result["connectedCount"], 1);
}

#[tokio::test]
async fn same_qq_switch_closes_only_the_previous_instances_socket() {
    let (_temp, _, app) = fixture(false).await;
    let first = add(&app, "12345678", "旧设备").await;
    let other = add(&app, "23456789", "其他账号").await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let rows = [shared(&listener)];
    configure_rows(&app, &first, &rows).await;
    let (_, mut old) = accept_token(&listener, "shared-token").await;
    configure_rows(&app, &other, &rows).await;
    let (_, mut unrelated) = accept_token(&listener, "shared-token").await;
    let mut next = add(&app, "34567890", "新设备").await;
    next.uin = first.uin.clone();
    configure_rows(&app, &next, &rows).await;
    closed(&mut old).await;
    let (uin, mut new) = accept_token(&listener, "shared-token").await;
    assert_eq!(uin, first.uin);
    action(&mut unrelated, "unrelated").await;
    action(&mut new, "switched").await;
    let entries = app.adapters.entries.lock().await;
    assert_eq!(entries[&first.id].len(), 1);
    assert!(
        entries[&first.id]
            .values()
            .all(|adapter| adapter.running.is_none())
    );
    drop(entries);
    app.close().await.unwrap();
}
