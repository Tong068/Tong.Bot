use super::*;
use axum::http::Method;
use tower::ServiceExt;

struct Auth {
    id: String,
    csrf: String,
}

async fn fixture() -> (tempfile::TempDir, Config, Arc<App>) {
    let temp = tempfile::tempdir().unwrap();
    let config = Config {
        private_dir: temp.path().join(".private/global-connections"),
        ui_dir: temp.path().join("web"),
        log_messages: false,
        max_requests: 8,
    };
    let app = open_client(config.clone()).unwrap();
    (temp, config, app)
}

async fn authorize(app: &Arc<App>) -> Auth {
    let (id, session) = app
        .admin
        .as_ref()
        .unwrap()
        .issue_session("operator".into())
        .await
        .unwrap();
    Auth {
        id,
        csrf: session.csrf,
    }
}

async fn call(
    app: &Arc<App>,
    auth: &Auth,
    method: Method,
    path: &str,
    body: Value,
) -> (StatusCode, Value) {
    let response = router(app.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(format!("/admin/api{path}"))
                .header(header::HOST, "127.0.0.1")
                .header(header::ORIGIN, "http://127.0.0.1")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, format!("tong_admin={}", auth.id))
                .header("x-tong-admin", "1")
                .header("x-csrf-token", &auth.csrf)
                .body(axum::body::Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

fn input(instance_id: &str, name: &str) -> Value {
    json!({
        "instanceId":instance_id,"name":name,"kind":"reverse_ws","enabled":true,
        "url":"ws://127.0.0.1:60001/onebot"
    })
}

async fn account_file(app: &Arc<App>, id: Uuid) -> PathBuf {
    let manager = app.manager().unwrap();
    manager
        .root_for(&manager.record_by_id(id).await.unwrap())
        .join("onebot.json")
}

fn assert_no_global_copy(path: &std::path::Path) {
    let bytes = std::fs::read(path).unwrap();
    let saved: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(
        saved["connections"]
            .as_object()
            .unwrap()
            .keys()
            .all(|id| !id.starts_with("global:"))
    );
    assert!(!String::from_utf8(bytes).unwrap().contains("shared-token"));
}

#[tokio::test]
async fn global_configuration_without_accounts_is_authenticated_validated_and_revisioned() {
    let (_temp, _config, app) = fixture().await;
    let auth = authorize(&app).await;
    let unauthorized = router(app.clone())
        .oneshot(
            Request::builder()
                .uri("/admin/api/onebot/connections")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

    let mut body = input("*", "Shared");
    body["accessToken"] = json!("shared-token");
    let (status, created) = call(
        &app,
        &auth,
        Method::POST,
        "/onebot/connections",
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(created["instanceId"], "*");
    assert_eq!(created["status"]["state"], "waiting_login");
    assert_eq!(created["status"]["accountCount"], 0);
    assert_eq!(created["status"]["connected"], false);
    assert_eq!(created["status"]["accounts"], json!([]));
    assert_eq!(created["hasAccessToken"], true);
    assert!(created.get("accessToken").is_none());
    assert!(!created.to_string().contains("shared-token"));
    let id = created["id"].as_str().unwrap();
    let path = format!("/onebot/connections/{id}");
    let persisted = std::fs::read(app.config.private_dir.join("onebot-connections.json")).unwrap();

    for kind in ["http_api", "forward_ws", "http_post"] {
        for enabled in [false, true] {
            let mut invalid = body.clone();
            invalid["kind"] = json!(kind);
            invalid["enabled"] = json!(enabled);
            let (status, response) =
                call(&app, &auth, Method::POST, "/onebot/connections", invalid).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(response["error"]["code"], "ONEBOT_GLOBAL_REVERSE_WS_ONLY");
        }
    }
    let mut duplicate = body.clone();
    duplicate["name"] = json!("shared");
    assert_eq!(
        call(&app, &auth, Method::POST, "/onebot/connections", duplicate)
            .await
            .0,
        StatusCode::CONFLICT
    );
    let mut invalid_url = body.clone();
    invalid_url["name"] = json!("Other");
    invalid_url["url"] = json!("ws://127.0.0.1/onebot?token=secret");
    assert_eq!(
        call(
            &app,
            &auth,
            Method::POST,
            "/onebot/connections",
            invalid_url
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    body["revision"] = json!(0);
    let (status, response) = call(&app, &auth, Method::PUT, &path, body).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(response["error"]["code"], "ONEBOT_REVISION_CONFLICT");
    assert_eq!(
        call(&app, &auth, Method::DELETE, &path, json!({"revision":0}))
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        std::fs::read(app.config.private_dir.join("onebot-connections.json")).unwrap(),
        persisted
    );
    assert_eq!(
        call(&app, &auth, Method::GET, "/nodes", Value::Null)
            .await
            .1,
        json!([])
    );
    app.close().await.unwrap();
}

#[tokio::test]
async fn global_crud_preserves_local_connections_and_restarts_from_one_shared_source() {
    let (_temp, config, app) = fixture().await;
    let auth = authorize(&app).await;
    let first = app
        .manager()
        .unwrap()
        .add("12345678".into(), "first".into(), "test-kernel")
        .await
        .unwrap();
    let pending = app
        .manager()
        .unwrap()
        .add_pending("pending".into(), "test-kernel", None)
        .await
        .unwrap();
    let mut local = input(&first.to_string(), "Shared");
    local["accessToken"] = json!("private-token");
    let (status, local) = call(&app, &auth, Method::POST, "/onebot/connections", local).await;
    assert_eq!(status, StatusCode::OK);
    let local_id = local["id"].as_str().unwrap();
    let first_path = account_file(&app, first).await;
    let local_bytes = std::fs::read(&first_path).unwrap();

    let mut global = input("*", "Shared");
    global["accessToken"] = json!("shared-token");
    let (status, created) = call(
        &app,
        &auth,
        Method::POST,
        "/onebot/connections",
        global.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let global_id = created["id"].as_str().unwrap().to_owned();
    let path = format!("/onebot/connections/{global_id}");
    assert_eq!(created["status"]["accountCount"], 2);
    assert_eq!(created["status"]["waitingCount"], 2);
    assert_eq!(std::fs::read(&first_path).unwrap(), local_bytes);
    for id in [first, pending] {
        assert_no_global_copy(&account_file(&app, id).await);
    }

    global.as_object_mut().unwrap().remove("accessToken");
    global["revision"] = json!(1);
    let (status, kept) = call(&app, &auth, Method::PUT, &path, global.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(kept["revision"], 2);
    assert_eq!(
        load_connections(&app)
            .unwrap()
            .iter()
            .find(|row| row.id == global_id)
            .unwrap()
            .access_token,
        "shared-token"
    );
    global["revision"] = json!(2);
    global["accessToken"] = json!("");
    let (status, cleared) = call(&app, &auth, Method::PUT, &path, global.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cleared["hasAccessToken"], false);
    global["revision"] = json!(3);
    global["accessToken"] = json!("shared-token-rotated");
    assert_eq!(
        call(&app, &auth, Method::PUT, &path, global.clone())
            .await
            .0,
        StatusCode::OK
    );
    global["revision"] = json!(4);
    global["enabled"] = json!(false);
    let (status, disabled) = call(&app, &auth, Method::PUT, &path, global.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(disabled["status"]["state"], "disabled");
    assert!(
        disabled["status"]["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["state"] == "disabled")
    );
    global["revision"] = json!(5);
    global["enabled"] = json!(true);
    assert_eq!(
        call(&app, &auth, Method::PUT, &path, global).await.0,
        StatusCode::OK
    );
    assert_eq!(std::fs::read(&first_path).unwrap(), local_bytes);
    assert_eq!(
        load_connections(&app)
            .unwrap()
            .iter()
            .find(|row| row.id == local_id)
            .unwrap()
            .access_token,
        "private-token"
    );

    let future = app
        .manager()
        .unwrap()
        .add("23456789".into(), "future".into(), "test-kernel")
        .await
        .unwrap();
    app.close().await.unwrap();
    drop(app);
    let reopened = open_client(config).unwrap();
    onebot_net::restore(&reopened).await.unwrap();
    let auth = authorize(&reopened).await;
    let (status, listed) = call(
        &reopened,
        &auth,
        Method::GET,
        "/onebot/connections",
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(listed.as_array().unwrap().len(), 2);
    let restored = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == global_id)
        .unwrap();
    assert_eq!(restored["revision"], 6);
    assert_eq!(restored["status"]["accountCount"], 3);
    assert_eq!(restored["status"]["waitingCount"], 3);
    assert!(!listed.to_string().contains("shared-token"));
    assert_eq!(
        load_connections(&reopened)
            .unwrap()
            .iter()
            .filter(|row| row.instance_id == "*")
            .count(),
        1
    );
    for id in [first, pending, future] {
        assert_no_global_copy(&account_file(&reopened, id).await);
        assert!(
            reopened
                .manager()
                .unwrap()
                .active_status(&reopened.manager().unwrap().record_by_id(id).await.unwrap())
                .await
                .is_none()
        );
    }
    let nodes = call(&reopened, &auth, Method::GET, "/nodes", Value::Null)
        .await
        .1;
    let nodes = nodes.as_array().unwrap();
    assert_eq!(nodes.len(), 4);
    assert_eq!(
        nodes
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect::<std::collections::HashSet<_>>()
            .len(),
        4
    );
    assert_eq!(
        nodes
            .iter()
            .filter(|row| row["connectionId"] == global_id)
            .count(),
        3
    );
    assert!(nodes.iter().all(|row| row["instanceId"] != "*"));

    assert_eq!(
        call(
            &reopened,
            &auth,
            Method::DELETE,
            &format!("/instances/{first}"),
            Value::Null
        )
        .await
        .0,
        StatusCode::OK
    );
    let remaining = load_connections(&reopened).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, global_id);
    assert_eq!(
        call(&reopened, &auth, Method::GET, "/nodes", Value::Null)
            .await
            .1
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        call(
            &reopened,
            &auth,
            Method::DELETE,
            &path,
            json!({"revision":6})
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call(
            &reopened,
            &auth,
            Method::GET,
            "/onebot/connections",
            Value::Null
        )
        .await
        .1,
        json!([])
    );
    onebot_net::restore(&reopened).await.unwrap();
    assert_eq!(
        call(&reopened, &auth, Method::GET, "/nodes", Value::Null)
            .await
            .1,
        json!([])
    );
    reopened.close().await.unwrap();
}

#[tokio::test]
async fn moving_between_global_and_account_scopes_removes_only_the_previous_adapters() {
    let (_temp, _config, app) = fixture().await;
    let auth = authorize(&app).await;
    let first = app
        .manager()
        .unwrap()
        .add("12345678".into(), "first".into(), "test-kernel")
        .await
        .unwrap();
    let second = app
        .manager()
        .unwrap()
        .add("23456789".into(), "second".into(), "test-kernel")
        .await
        .unwrap();
    let mut body = input("*", "Shared");
    let (status, created) = call(
        &app,
        &auth,
        Method::POST,
        "/onebot/connections",
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let id = created["id"].as_str().unwrap();
    let path = format!("/onebot/connections/{id}");
    body["instanceId"] = json!(first);
    body["revision"] = json!(1);
    let (status, moved) = call(&app, &auth, Method::PUT, &path, body.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(moved["instanceId"], first.to_string());
    let first_file: Value =
        serde_json::from_slice(&std::fs::read(account_file(&app, first).await).unwrap()).unwrap();
    assert_eq!(first_file["connections"].as_object().unwrap().len(), 1);
    assert!(first_file["connections"].get(id).is_some());
    assert_eq!(
        call(&app, &auth, Method::GET, "/nodes", Value::Null)
            .await
            .1
            .as_array()
            .unwrap()
            .len(),
        1
    );

    body["instanceId"] = json!("*");
    body["revision"] = json!(2);
    assert_eq!(
        call(&app, &auth, Method::PUT, &path, body).await.0,
        StatusCode::OK
    );
    for account in [first, second] {
        let saved: Value =
            serde_json::from_slice(&std::fs::read(account_file(&app, account).await).unwrap())
                .unwrap();
        assert_eq!(saved["connections"], json!({}));
    }
    let (status, local) = call(
        &app,
        &auth,
        Method::POST,
        "/onebot/connections",
        input(&first.to_string(), "Local"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        call(
            &app,
            &auth,
            Method::DELETE,
            &format!("/onebot/connections/{}", local["id"].as_str().unwrap()),
            json!({"revision":1})
        )
        .await
        .0,
        StatusCode::OK
    );
    onebot_net::restore(&app).await.unwrap();
    assert_eq!(
        call(&app, &auth, Method::GET, "/nodes", Value::Null)
            .await
            .1
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let saved: Value =
        serde_json::from_slice(&std::fs::read(account_file(&app, first).await).unwrap()).unwrap();
    assert_eq!(saved["connections"], json!({}));
    app.close().await.unwrap();
}

fn migration_bundle() -> tong_runtime::transfer::Envelope {
    let mut device = tong_runtime::device::Device::generate("test-kernel").unwrap();
    device.machine_id.clear();
    let key = hex::encode([9u8; 16]);
    let uid = hex::encode(core::codec::bytes(
        9,
        core::codec::bytes(11, core::codec::bytes(1, "u_synthetic")),
    ));
    let session = json!({
        "schema":1,"format":"Tong/session/v1","profile":core::PROFILE,"phase":"tickets-issued",
        "deviceId":device.device_id,"deviceName":device.device_name,"ssoAppId":537403759,
        "uin":"12345678","authenticated":false,"registered":false,"d2":"01","d2Key":key,"tgt":"02",
        "ticketTlvs":{"323":"01","773":key,"266":"02","1347":uid},"outerTlvs":{},"signingMode":2
    });
    tong_runtime::transfer::encrypt(
        &tong_runtime::transfer::AccountData {
            format: tong_runtime::transfer::FORMAT.into(),
            transfer_id: Uuid::new_v4().to_string(),
            exported_at: 1,
            source_stopped: true,
            uin: "12345678".into(),
            label: "imported".into(),
            device_json: serde_json::to_string(&device).unwrap(),
            session_json: session.to_string(),
        },
        "synthetic import password",
    )
    .unwrap()
}

#[tokio::test]
async fn created_and_imported_accounts_inherit_defaults_and_globals_without_starting_qq() {
    let (_temp, _config, app) = fixture().await;
    let auth = authorize(&app).await;
    assert_eq!(
        call(
            &app,
            &auth,
            Method::POST,
            "/onebot/connections",
            input("*", "Shared")
        )
        .await
        .0,
        StatusCode::OK
    );
    let defaults = ["http_api", "forward_ws", "reverse_ws", "http_post"]
        .into_iter()
        .enumerate()
        .map(|(index, kind)| {
            json!({
                "id":Uuid::new_v4(),"instanceId":"defaults","name":kind,"kind":kind,
                "enabled":true,"host":"127.0.0.1","port":35001 + index,
                "url":if kind == "reverse_ws" {"ws://127.0.0.1:60001/events"} else {"http://127.0.0.1:60002/events"},
                "accessToken":"default-secret","httpSecret":""
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(
        call(
            &app,
            &auth,
            Method::PUT,
            "/onebot/defaults",
            json!({"revision":0,"connections":defaults})
        )
        .await
        .0,
        StatusCode::OK
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let stop = app.stop.clone();
    let signer = tokio::spawn(async move {
        axum::serve(listener, Router::new().route("/api/tong/v1/capabilities", get(|| async {
            Json(json!({"code":0,"value":{"profiles":[{"profile":core::PROFILE,"cold_signing":true,"full_lifecycle":true,"transport":"/api/tong/v1/contexts"}]}}))
        }))).with_graceful_shutdown(stop.cancelled_owned()).await.unwrap();
    });
    app.manager()
        .unwrap()
        .set_endpoint(
            tong_runtime::remote::Endpoint::new_tong(&endpoint, "synthetic-token").unwrap(),
        )
        .await
        .unwrap();
    let create = json!({"displayName":"created","profile":core::PROFILE,"deviceName":""});
    let (status, created) = call(&app, &auth, Method::POST, "/instances", create.clone()).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let created_id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();
    assert_eq!(created["connected"], false);

    let preview_id = Uuid::new_v4().to_string();
    app.admin.as_ref().unwrap().previews.lock().await.insert(
        preview_id.clone(),
        MigrationPreviewState {
            session_id: auth.id.clone(),
            envelope: migration_bundle(),
            password: Zeroizing::new("synthetic import password".into()),
            created: Instant::now(),
        },
    );
    let (status, imported) = call(
        &app,
        &auth,
        Method::POST,
        "/migration/import",
        json!({"previewId":preview_id}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{imported}");
    let imported_id = Uuid::parse_str(imported["id"].as_str().unwrap()).unwrap();
    assert_eq!(imported["hasTickets"], true);
    assert_eq!(imported["connected"], false);
    assert!(
        !app.admin
            .as_ref()
            .unwrap()
            .previews
            .lock()
            .await
            .contains_key(&preview_id)
    );
    for id in [created_id, imported_id] {
        let record = app.manager().unwrap().record_by_id(id).await.unwrap();
        assert!(
            app.manager()
                .unwrap()
                .active_status(&record)
                .await
                .is_none()
        );
        assert_no_global_copy(&account_file(&app, id).await);
        let rows = load_connections(&app).unwrap();
        let inherited = rows
            .iter()
            .filter(|row| row.instance_id == id.to_string())
            .collect::<Vec<_>>();
        assert_eq!(inherited.len(), 4);
        assert!(
            inherited
                .iter()
                .all(|row| row.access_token == "default-secret")
        );
        let expected = if id == created_id {
            vec![35001, 35002]
        } else {
            vec![35003, 35004]
        };
        assert_eq!(
            inherited
                .iter()
                .filter(|row| matches!(row.kind.as_str(), "http_api" | "forward_ws"))
                .map(|row| row.port)
                .collect::<Vec<_>>(),
            expected
        );
    }
    assert_eq!(load_connections(&app).unwrap().len(), 9);
    let listed = call(&app, &auth, Method::GET, "/onebot/connections", Value::Null)
        .await
        .1;
    assert_eq!(listed[0]["status"]["accountCount"], 2);
    assert_eq!(listed[0]["status"]["waitingCount"], 2);

    // Provisioning failure must roll back the newly created account, not publish a partial success.
    let config_path = app.config.private_dir.join("onebot-connections.json");
    let saved = std::fs::read(&config_path).unwrap();
    std::fs::write(&config_path, b"not-json").unwrap();
    let (status, failed) = call(&app, &auth, Method::POST, "/instances", create).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(failed["error"]["code"], "ONEBOT_CONFIG_INVALID");
    assert_eq!(app.manager().unwrap().records().await.len(), 2);
    std::fs::write(config_path, saved).unwrap();
    app.close().await.unwrap();
    signer.await.unwrap();
}

#[tokio::test]
async fn local_crud_global_scope_moves_and_failed_transactions_preserve_legacy_connections() {
    let (_temp, _config, app) = fixture().await;
    let auth = authorize(&app).await;
    let first = app
        .manager()
        .unwrap()
        .add("12345678".into(), "first".into(), "test-kernel")
        .await
        .unwrap();
    let second = app
        .manager()
        .unwrap()
        .add("23456789".into(), "second".into(), "test-kernel")
        .await
        .unwrap();
    // Account application order is deterministic; fail only after the legacy owner was applied.
    let (owner, other) = if first < second {
        (first, second)
    } else {
        (second, first)
    };
    let root = app
        .manager()
        .unwrap()
        .root_for(&app.manager().unwrap().record_by_id(owner).await.unwrap());
    let owner_path = root.join("onebot.json");
    store::write_private(
        &root,
        "onebot.json",
        &json!({"reverseUrl":"ws://127.0.0.1:60002/legacy","reverseToken":"legacy-private-token"})
            .to_string()
            .into_bytes(),
    )
    .unwrap();
    let (status, global) = call(
        &app,
        &auth,
        Method::POST,
        "/onebot/connections",
        input("*", "Shared"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let global_id = global["id"].as_str().unwrap();
    let global_path = format!("/onebot/connections/{global_id}");
    let legacy_only = std::fs::read(&owner_path).unwrap();
    let (status, local) = call(
        &app,
        &auth,
        Method::POST,
        "/onebot/connections",
        input(&owner.to_string(), "New local"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let local_id = local["id"].as_str().unwrap();
    let saved: Value = serde_json::from_slice(&std::fs::read(&owner_path).unwrap()).unwrap();
    assert_eq!(saved["connections"].as_object().unwrap().len(), 2);
    assert_eq!(
        saved["connections"]["legacy"]["reverseToken"],
        "legacy-private-token"
    );
    assert!(saved["connections"].get(local_id).is_some());
    assert_eq!(
        call(
            &app,
            &auth,
            Method::DELETE,
            &format!("/onebot/connections/{local_id}"),
            json!({"revision":1})
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(std::fs::read(&owner_path).unwrap(), legacy_only);

    let other_path = account_file(&app, other).await;
    let other_saved = std::fs::read(&other_path).unwrap();
    std::fs::write(&other_path, b"not-json").unwrap();
    let central_path = app.config.private_dir.join("onebot-connections.json");
    let central_saved = std::fs::read(&central_path).unwrap();
    let mut moved = input(&owner.to_string(), "Shared");
    moved["revision"] = json!(1);
    let (status, response) = call(&app, &auth, Method::PUT, &global_path, moved.clone()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(response["error"]["code"], "ONEBOT_CONFIG_INVALID");
    assert_eq!(std::fs::read(&central_path).unwrap(), central_saved);
    // The first account's temporary local ID must be removed on rollback, while its legacy survives.
    assert_eq!(std::fs::read(&owner_path).unwrap(), legacy_only);
    assert_eq!(load_connections(&app).unwrap().len(), 1);
    assert_eq!(load_connections(&app).unwrap()[0].instance_id, "*");
    std::fs::write(other_path, other_saved).unwrap();

    assert_eq!(
        call(&app, &auth, Method::PUT, &global_path, moved.clone())
            .await
            .0,
        StatusCode::OK
    );
    let saved: Value = serde_json::from_slice(&std::fs::read(&owner_path).unwrap()).unwrap();
    assert_eq!(saved["connections"].as_object().unwrap().len(), 2);
    assert_eq!(
        saved["connections"]["legacy"]["reverseToken"],
        "legacy-private-token"
    );
    assert!(saved["connections"].get(global_id).is_some());
    moved["instanceId"] = json!("*");
    moved["revision"] = json!(2);
    assert_eq!(
        call(&app, &auth, Method::PUT, &global_path, moved).await.0,
        StatusCode::OK
    );
    assert_eq!(std::fs::read(&owner_path).unwrap(), legacy_only);
    assert_eq!(
        call(
            &app,
            &auth,
            Method::DELETE,
            &global_path,
            json!({"revision":3})
        )
        .await
        .0,
        StatusCode::OK
    );
    onebot_net::restore(&app).await.unwrap();
    assert_eq!(std::fs::read(owner_path).unwrap(), legacy_only);
    app.close().await.unwrap();
}
