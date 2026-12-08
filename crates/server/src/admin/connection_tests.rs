use super::*;
use tower::ServiceExt;

#[tokio::test]
async fn connections_above_3000_can_be_created_edited_deleted_and_restored() {
    let temp = tempfile::tempdir().unwrap();
    let config = Config {
        private_dir: temp.path().join(".private/connections"),
        ui_dir: temp.path().join("web"),
        log_messages: false,
        max_requests: 4,
    };
    let app = open_client(config.clone()).unwrap();
    let instance = app
        .manager()
        .unwrap()
        .add(
            "12345678".into(),
            "connection capacity".into(),
            "test-kernel",
        )
        .await
        .unwrap();
    let rows: Vec<StoredConnection> = (0..3001)
        .map(|index| {
            serde_json::from_value(json!({
                "id":Uuid::new_v4().to_string(), "instanceId":instance,
                "name":format!("connection-{index}"), "kind":"reverse_ws", "enabled":true,
                "host":"127.0.0.1", "port":3001,
                "url":format!("ws://127.0.0.1:3001/{}", "events".repeat(256)),
                "accessToken":"x".repeat(1024), "httpSecret":"", "heartbeatSeconds":15,
                "reconnectSeconds":3, "requestTimeoutSeconds":15,
                "reportSelfMessage":true, "revision":1
            }))
            .unwrap()
        })
        .collect();
    // The bound synthetic account is offline: enabled settings are saved without network I/O.
    apply_connection_changes(&app, &[], &rows).await.unwrap();
    let global_path = app.config.private_dir.join("onebot-connections.json");
    let account_path = app
        .manager()
        .unwrap()
        .root_for(&app.manager().unwrap().record_by_id(instance).await.unwrap())
        .join("onebot.json");
    for path in [&global_path, &account_path] {
        assert!(std::fs::metadata(path).unwrap().len() > 3 * 1024 * 1024);
    }
    let (session_id, _) = app
        .admin
        .as_ref()
        .unwrap()
        .issue_session("operator".into())
        .await
        .unwrap();
    let response = router(app.clone())
        .oneshot(
            Request::builder()
                .uri("/admin/api/onebot/connections")
                .header(header::COOKIE, format!("tong_admin={session_id}"))
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert!(body.len() > 4 * 1024 * 1024);
    let listed: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 3001);
    assert!(listed[0].get("accessToken").is_none());

    let input = json!({
        "instanceId":instance, "name":"one-more", "kind":"reverse_ws", "enabled":true,
        "url":"ws://127.0.0.1:3001/events"
    });
    let created = create_connection(State(app.clone()), input.to_string().into())
        .await
        .unwrap()
        .0;
    let id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(load_connections(&app).unwrap().len(), 3002);
    assert_eq!(created["status"]["state"], "waiting_login");

    let duplicate = create_connection(State(app.clone()), input.to_string().into())
        .await
        .err()
        .unwrap();
    assert_eq!(duplicate.0, "ONEBOT_NAME_CONFLICT");
    assert_eq!(load_connections(&app).unwrap().len(), 3002);

    let mut updated = input;
    updated["name"] = json!("renamed");
    updated["revision"] = json!(1);
    let saved = update_connection(
        State(app.clone()),
        Path(id.clone()),
        updated.to_string().into(),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(saved["revision"], 2);
    app.close().await.unwrap();
    drop(app);

    let reopened = open_client(config).unwrap();
    onebot_net::restore(&reopened).await.unwrap();
    let loaded = load_connections(&reopened).unwrap();
    assert_eq!(loaded.len(), 3002);
    assert_eq!(loaded.last().unwrap().name, "renamed");
    assert_eq!(loaded.last().unwrap().revision, 2);
    let settings: Value = serde_json::from_slice(&std::fs::read(&account_path).unwrap()).unwrap();
    assert_eq!(settings["connections"].as_object().unwrap().len(), 3002);

    delete_connection(
        State(reopened.clone()),
        Path(id),
        json!({"revision":2}).to_string().into(),
    )
    .await
    .unwrap();
    assert_eq!(load_connections(&reopened).unwrap().len(), 3001);
    reopened.close().await.unwrap();
}
