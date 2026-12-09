use super::*;
use axum::http::Method;
use tower::ServiceExt;

async fn fixture() -> (tempfile::TempDir, Config, Arc<App>, String, String) {
    let temp = tempfile::tempdir().unwrap();
    let config = Config {
        private_dir: temp.path().join(".private/defaults"),
        ui_dir: temp.path().join("web"),
        log_messages: false,
        max_requests: 8,
    };
    let app = open_client(config.clone()).unwrap();
    let (session, auth) = app
        .admin
        .as_ref()
        .unwrap()
        .issue_session("operator".into())
        .await
        .unwrap();
    (temp, config, app, session, auth.csrf)
}

async fn call(
    app: &Arc<App>,
    session: &str,
    csrf: &str,
    method: Method,
    body: Value,
) -> (StatusCode, Value) {
    let response = router(app.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri("/admin/api/onebot/defaults")
                .header(header::HOST, "127.0.0.1")
                .header(header::ORIGIN, "http://127.0.0.1")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, format!("tong_admin={session}"))
                .header("x-tong-admin", "1")
                .header("x-csrf-token", csrf)
                .body(axum::body::Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let mut value: Value = serde_json::from_slice(&bytes).unwrap();
    if let Some(object) = value.as_object_mut() {
        object.remove("requestId");
    }
    (status, value)
}

fn template() -> Value {
    let rows = ["http_api", "forward_ws", "reverse_ws", "http_post"]
        .into_iter()
        .enumerate()
        .map(|(index, kind)| {
            json!({
                "id":Uuid::new_v4(),"instanceId":"defaults","name":kind,"kind":kind,
                "enabled":true,"host":"127.0.0.1","port":34001 + index,
                "url":if kind == "reverse_ws" {"ws://127.0.0.1:60001/events"} else {"http://127.0.0.1:60002/events"},
                "accessToken":"template-secret","httpSecret":if kind == "http_post" {"post-secret"} else {""},
                "heartbeatSeconds":15,"reconnectSeconds":3,"requestTimeoutSeconds":15,
                "reportSelfMessage":false
            })
        })
        .collect::<Vec<_>>();
    json!({"revision":0,"connections":rows})
}

async fn add_account(app: &Arc<App>, uin: &str) -> Uuid {
    app.manager()
        .unwrap()
        .add(uin.into(), uin.into(), "test-kernel")
        .await
        .unwrap()
}

async fn account_path(app: &Arc<App>, id: Uuid) -> PathBuf {
    let manager = app.manager().unwrap();
    manager
        .root_for(&manager.record_by_id(id).await.unwrap())
        .join("onebot.json")
}

#[tokio::test]
async fn defaults_support_all_kinds_with_authentication_cas_and_secret_preservation() {
    let (_temp, _config, app, session, csrf) = fixture().await;
    assert_eq!(
        call(&app, "", "", Method::GET, Value::Null).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (status, empty) = call(&app, &session, &csrf, Method::GET, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(empty, json!({"revision":0,"connections":[]}));
    assert!(!app.config.private_dir.join(FILE).exists());
    let mut input = template();
    assert_eq!(
        call(&app, &session, "wrong", Method::PUT, input.clone())
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let (status, saved) = call(&app, &session, &csrf, Method::PUT, input.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["revision"], 1);
    assert_eq!(saved["connections"].as_array().unwrap().len(), 4);
    assert_eq!(saved["connections"][0]["status"], Value::Null);
    assert_eq!(saved["connections"][0]["hasAccessToken"], true);
    assert_eq!(saved["connections"][3]["hasHttpSecret"], true);
    assert!(!saved.to_string().contains("template-secret"));
    assert!(!saved.to_string().contains("post-secret"));
    assert_eq!(
        call(&app, &session, &csrf, Method::GET, Value::Null)
            .await
            .1,
        saved
    );
    let (status, error) = call(&app, &session, &csrf, Method::PUT, input.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(error["error"]["code"], "ONEBOT_REVISION_CONFLICT");

    input["revision"] = json!(1);
    for row in input["connections"].as_array_mut().unwrap() {
        row.as_object_mut().unwrap().remove("accessToken");
        row.as_object_mut().unwrap().remove("httpSecret");
    }
    assert_eq!(
        call(&app, &session, &csrf, Method::PUT, input.clone())
            .await
            .0,
        StatusCode::OK
    );
    let loaded = load(&app).unwrap();
    assert_eq!(loaded.connections[0].access_token, "template-secret");
    assert_eq!(loaded.connections[3].http_secret, "post-secret");
    input["revision"] = json!(2);
    input["connections"][0]["accessToken"] = json!("");
    input["connections"][3]["httpSecret"] = json!("");
    let (status, cleared) = call(&app, &session, &csrf, Method::PUT, input.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cleared["connections"][0]["hasAccessToken"], false);
    assert_eq!(cleared["connections"][3]["hasHttpSecret"], false);

    let before = std::fs::read(app.config.private_dir.join(FILE)).unwrap();
    input["revision"] = json!(3);
    input["connections"][1]["id"] = input["connections"][0]["id"].clone();
    let (status, error) = call(&app, &session, &csrf, Method::PUT, input).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(error["error"]["code"], "ONEBOT_DEFAULT_ID_INVALID");
    assert_eq!(
        std::fs::read(app.config.private_dir.join(FILE)).unwrap(),
        before
    );
    let duplicate_fields = template()
        .to_string()
        .replace("\"enabled\":true", "\"enabled\":true,\"enabled\":false");
    let error = save(State(app.clone()), duplicate_fields.into())
        .await
        .err()
        .unwrap();
    assert_eq!(error.0, "INVALID_REQUEST");
    assert_eq!(
        std::fs::read(app.config.private_dir.join(FILE)).unwrap(),
        before
    );
    assert!(load_connections(&app).unwrap().is_empty());
    app.close().await.unwrap();
}

#[tokio::test]
async fn defaults_copy_once_to_future_accounts_with_independent_ids_ports_and_credentials() {
    let (_temp, config, app, session, csrf) = fixture().await;
    let existing = add_account(&app, "12345678").await;
    inherit_instance_connections(&app, existing).await.unwrap();
    let existing_path = account_path(&app, existing).await;
    let before = std::fs::read(&existing_path).unwrap();
    let mut input = template();
    assert_eq!(
        call(&app, &session, &csrf, Method::PUT, input.clone())
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(std::fs::read(&existing_path).unwrap(), before);
    assert!(load_connections(&app).unwrap().is_empty());

    let first = app
        .manager()
        .unwrap()
        .add_pending("pending".into(), "test-kernel", None)
        .await
        .unwrap();
    inherit_instance_connections(&app, first).await.unwrap();
    let second = add_account(&app, "12345679").await;
    inherit_instance_connections(&app, second).await.unwrap();
    let rows = load_connections(&app).unwrap();
    assert_eq!(rows.len(), 8);
    let ids = rows.iter().map(|row| &row.id).collect::<HashSet<_>>();
    assert_eq!(ids.len(), 8);
    assert!(rows.iter().all(|row| row.access_token == "template-secret"));
    assert_eq!(
        rows.iter()
            .filter(|row| row.kind == "http_post" && row.http_secret == "post-secret")
            .count(),
        2
    );
    assert_eq!(
        rows.iter()
            .filter(|row| row.instance_id == first.to_string())
            .map(|row| row.port)
            .take(2)
            .collect::<Vec<_>>(),
        vec![34001, 34002]
    );
    assert_eq!(
        rows.iter()
            .filter(|row| row.instance_id == second.to_string())
            .map(|row| row.port)
            .take(2)
            .collect::<Vec<_>>(),
        vec![34003, 34004]
    );
    assert!(
        app.manager()
            .unwrap()
            .active_status(&app.manager().unwrap().record_by_id(first).await.unwrap())
            .await
            .is_none()
    );
    assert!(
        app.manager()
            .unwrap()
            .active_status(&app.manager().unwrap().record_by_id(second).await.unwrap())
            .await
            .is_none()
    );

    input["revision"] = json!(1);
    input["connections"][2]["accessToken"] = json!("changed-template-secret");
    assert_eq!(
        call(&app, &session, &csrf, Method::PUT, input).await.0,
        StatusCode::OK
    );
    assert!(
        load_connections(&app)
            .unwrap()
            .iter()
            .all(|row| row.access_token == "template-secret")
    );

    let kept = rows
        .iter()
        .filter(|row| row.instance_id != first.to_string())
        .cloned()
        .collect::<Vec<_>>();
    apply_connection_changes(&app, &rows, &kept).await.unwrap();
    onebot_net::restore(&app).await.unwrap();
    assert_eq!(load_connections(&app).unwrap().len(), 4);
    assert_eq!(std::fs::read(&existing_path).unwrap(), before);
    app.close().await.unwrap();
    drop(app);

    let reopened = open_client(config).unwrap();
    onebot_net::restore(&reopened).await.unwrap();
    let loaded = load_connections(&reopened).unwrap();
    assert_eq!(loaded.len(), 4);
    assert!(
        loaded
            .iter()
            .all(|row| row.instance_id == second.to_string())
    );
    assert!(
        loaded
            .iter()
            .all(|row| row.access_token == "template-secret")
    );
    reopened.close().await.unwrap();
}

#[tokio::test]
async fn empty_templates_and_existing_global_connections_remain_independent() {
    let (_temp, _config, app, session, csrf) = fixture().await;
    create_connection(State(app.clone()), json!({"instanceId":"*","name":"shared","kind":"reverse_ws","enabled":true,"url":"ws://127.0.0.1:60001/events","accessToken":"global-secret"}).to_string().into()).await.unwrap();
    let first = add_account(&app, "12345678").await;
    inherit_instance_connections(&app, first).await.unwrap();
    assert_eq!(
        call(&app, &session, &csrf, Method::PUT, template()).await.0,
        StatusCode::OK
    );
    let second = add_account(&app, "12345679").await;
    inherit_instance_connections(&app, second).await.unwrap();
    let rows = load_connections(&app).unwrap();
    assert_eq!(rows.len(), 5);
    assert_eq!(rows.iter().filter(|row| row.instance_id == "*").count(), 1);
    assert!(
        !std::fs::read_to_string(account_path(&app, second).await)
            .unwrap()
            .contains("global-secret")
    );
    assert_eq!(
        call(
            &app,
            &session,
            &csrf,
            Method::PUT,
            json!({"revision":1,"connections":[]})
        )
        .await
        .0,
        StatusCode::OK
    );
    let third = add_account(&app, "12345680").await;
    inherit_instance_connections(&app, third).await.unwrap();
    assert_eq!(load_connections(&app).unwrap().len(), 5);
    assert!(account_path(&app, third).await.exists());
    assert_eq!(
        call(&app, &session, &csrf, Method::PUT, {
            let mut input = template();
            input["revision"] = json!(2);
            input
        })
        .await
        .0,
        StatusCode::OK
    );
    onebot_net::restore(&app).await.unwrap();
    assert_eq!(load_connections(&app).unwrap().len(), 5);
    app.close().await.unwrap();
}

#[tokio::test]
async fn initialization_failure_rolls_back_central_copy_and_account_creation() {
    let (_temp, _config, app, session, csrf) = fixture().await;
    assert_eq!(
        call(&app, &session, &csrf, Method::PUT, template()).await.0,
        StatusCode::OK
    );
    let id = add_account(&app, "12345678").await;
    app.stop.cancel();
    let error = inherit_instance_connections(&app, id).await.err().unwrap();
    assert_eq!(error.0, "ONEBOT_MANAGER_STOPPED");
    assert!(app.manager().unwrap().record_by_id(id).await.is_err());
    assert!(
        !app.config
            .private_dir
            .join("onebot-connections.json")
            .exists()
    );
    app.close().await.unwrap();
}

#[tokio::test]
async fn restore_initializes_missing_accounts_and_corrupt_templates_fail_closed() {
    let (_temp, config, app, session, csrf) = fixture().await;
    assert_eq!(
        call(&app, &session, &csrf, Method::PUT, template()).await.0,
        StatusCode::OK
    );
    let first = add_account(&app, "12345678").await;
    let second = add_account(&app, "12345679").await;
    assert!(!account_path(&app, first).await.exists());
    app.close().await.unwrap();
    drop(app);
    let app = open_client(config).unwrap();
    onebot_net::restore(&app).await.unwrap();
    assert_eq!(load_connections(&app).unwrap().len(), 8);
    assert!(account_path(&app, first).await.exists());
    assert!(account_path(&app, second).await.exists());
    let before = std::fs::read(app.config.private_dir.join("onebot-connections.json")).unwrap();
    store::write_private(&app.config.private_dir, FILE, b"{broken").unwrap();
    // Recover the crash window between central and per-account writes from
    // the existing independent rows, without re-reading the changed template.
    let first_root = app
        .manager()
        .unwrap()
        .root_for(&app.manager().unwrap().record_by_id(first).await.unwrap());
    store::remove_private(&first_root, "onebot.json").unwrap();
    onebot_net::restore(&app).await.unwrap();
    assert!(account_path(&app, first).await.exists());
    assert_eq!(
        std::fs::read(app.config.private_dir.join("onebot-connections.json")).unwrap(),
        before
    );
    let third = add_account(&app, "12345680").await;
    assert_eq!(
        inherit_instance_connections(&app, third)
            .await
            .err()
            .unwrap()
            .0,
        "ONEBOT_DEFAULTS_INVALID"
    );
    assert!(app.manager().unwrap().record_by_id(third).await.is_err());
    assert_eq!(
        std::fs::read(app.config.private_dir.join("onebot-connections.json")).unwrap(),
        before
    );
    app.close().await.unwrap();
}

#[tokio::test]
async fn exhausted_template_port_does_not_leave_an_account_or_partial_connection_copy() {
    let (_temp, _config, app, session, csrf) = fixture().await;
    let mut input = template();
    input["connections"].as_array_mut().unwrap().truncate(1);
    input["connections"][0]["port"] = json!(65535);
    assert_eq!(
        call(&app, &session, &csrf, Method::PUT, input).await.0,
        StatusCode::OK
    );
    let first = add_account(&app, "12345678").await;
    inherit_instance_connections(&app, first).await.unwrap();
    let before = std::fs::read(app.config.private_dir.join("onebot-connections.json")).unwrap();
    let second = add_account(&app, "12345679").await;
    let error = inherit_instance_connections(&app, second)
        .await
        .err()
        .unwrap();
    assert_eq!(error.0, "ONEBOT_PORT_EXHAUSTED");
    assert!(app.manager().unwrap().record_by_id(second).await.is_err());
    assert_eq!(
        std::fs::read(app.config.private_dir.join("onebot-connections.json")).unwrap(),
        before
    );
    app.close().await.unwrap();
}
