use super::*;
use tower::ServiceExt;

struct Auth {
    cookie: String,
    csrf: String,
}
impl Auth {
    fn request(&self, method: &str, path: &str, body: Value) -> Request {
        Request::builder()
            .method(method)
            .uri(format!("/admin/api{path}"))
            .header(header::HOST, "127.0.0.1")
            .header(header::ORIGIN, "http://127.0.0.1")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::COOKIE, &self.cookie)
            .header("x-tong-admin", "1")
            .header("x-csrf-token", &self.csrf)
            .body(axum::body::Body::from(body.to_string()))
            .unwrap()
    }
}

async fn fixture() -> (tempfile::TempDir, Arc<App>, Auth, Vec<Record>, Value) {
    let temp = tempfile::tempdir().unwrap();
    let app = open_client(Config {
        private_dir: temp.path().join(".private/transactions"),
        ui_dir: temp.path().join("web"),
        log_messages: false,
        max_requests: 8,
    })
    .unwrap();
    let watcher = app.adapters.watcher.lock().unwrap().take().unwrap();
    watcher.abort();
    let _ = watcher.await;
    let mut records = Vec::new();
    for uin in ["12345678", "23456789"] {
        let manager = app.manager().unwrap();
        let id = manager
            .add(uin.into(), uin.into(), "test-kernel")
            .await
            .unwrap();
        records.push(manager.record_by_id(id).await.unwrap());
    }
    records.sort_by_key(|record| record.id);
    let mut auth = Auth {
        cookie: String::new(),
        csrf: String::new(),
    };
    let setup = router(app.clone())
        .oneshot(auth.request(
            "POST",
            "/setup",
            json!({
                "username":"operator","password":"synthetic-transaction-password"
            }),
        ))
        .await
        .unwrap();
    assert_eq!(setup.status(), StatusCode::OK);
    auth.cookie = setup.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .into();
    let setup: Value =
        serde_json::from_slice(&to_bytes(setup.into_body(), usize::MAX).await.unwrap()).unwrap();
    auth.csrf = setup["csrf"].as_str().unwrap().into();
    let created = router(app.clone())
        .oneshot(auth.request("POST", "/onebot/connections", input("old-token", 0)))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::OK);
    let created =
        serde_json::from_slice(&to_bytes(created.into_body(), usize::MAX).await.unwrap()).unwrap();
    (temp, app, auth, records, created)
}

fn input(token: &str, revision: u64) -> Value {
    let mut input = json!({"instanceId":"*","name":"Shared","kind":"reverse_ws","enabled":true,
        "url":"ws://127.0.0.1:60001/onebot","accessToken":token});
    if revision > 0 {
        input["revision"] = json!(revision);
    }
    input
}

async fn wait_for_token(app: &Arc<App>, token: &str) {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if read_configured_connections(app).unwrap().unwrap()[0]["accessToken"] == token {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn global_update_finishes_after_http_timeout_and_retains_transaction_gate() {
    let (_temp, app, auth, records, created) = fixture().await;
    let id = created["id"].as_str().unwrap();
    let path = format!("/onebot/connections/{id}");
    let runtime_id = format!("global:{id}");
    // Model lifecycle reconciliation occupying the adapter mutex until after the real HTTP timeout.
    let entries = app.adapters.entries.lock().await;
    let response = router(app.clone())
        .oneshot(auth.request("PUT", &path, input("new-token", 1)))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
    assert_eq!(
        read_configured_connections(&app).unwrap().unwrap()[0]["accessToken"],
        "new-token"
    );
    assert!(app.connection_gate.try_lock().is_err());
    for record in &records {
        assert_eq!(
            entries[&record.id][&runtime_id].settings.reverse_token,
            "old-token"
        );
    }
    // A subsequent delete must wait for the timed-out transaction, then use its committed revision.
    let delete = tokio::spawn(router(app.clone()).oneshot(auth.request(
        "DELETE",
        &path,
        json!({"revision":2}),
    )));
    drop(entries);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(3), delete)
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert!(
        read_configured_connections(&app)
            .unwrap()
            .unwrap()
            .is_empty()
    );
    let entries = app.adapters.entries.lock().await;
    for record in &records {
        assert!(entries[&record.id].is_empty());
    }
    drop(entries);
    app.close().await.unwrap();
}

#[tokio::test]
async fn cancelled_global_update_applies_or_rolls_back_before_releasing_transaction_gate() {
    for fail in [false, true] {
        let (_temp, app, auth, records, created) = fixture().await;
        let id = created["id"].as_str().unwrap();
        let runtime_id = format!("global:{id}");
        if fail {
            // Fail on the second account after the first account has applied its new credentials.
            store::write_private(
                &app.manager().unwrap().root_for(&records[1]),
                "onebot.json",
                b"not-json",
            )
            .unwrap();
        }
        let entries = app.adapters.entries.lock().await;
        let update = tokio::spawn(router(app.clone()).oneshot(auth.request(
            "PUT",
            &format!("/onebot/connections/{id}"),
            input("new-token", 1),
        )));
        wait_for_token(&app, "new-token").await;
        update.abort();
        assert!(update.await.unwrap_err().is_cancelled());
        assert!(app.connection_gate.try_lock().is_err());
        drop(entries);
        let gate = tokio::time::timeout(Duration::from_secs(3), app.connection_gate.lock())
            .await
            .unwrap();
        let expected = if fail { "old-token" } else { "new-token" };
        let persisted = read_configured_connections(&app).unwrap().unwrap();
        assert_eq!(persisted[0]["accessToken"], expected);
        assert_eq!(persisted[0]["revision"], if fail { 1 } else { 2 });
        let entries = app.adapters.entries.lock().await;
        for record in &records {
            assert_eq!(
                entries[&record.id][&runtime_id].settings.reverse_token,
                expected
            );
        }
        drop(entries);
        drop(gate);
        app.close().await.unwrap();
    }
}

#[tokio::test]
async fn cancelled_account_creation_finishes_or_rolls_back_default_node_initialization() {
    for fail in [false, true] {
        let (_temp, app, auth, _records, _created) = fixture().await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let stop = app.stop.clone();
        let signer = tokio::spawn(async move {
            axum::serve(listener, Router::new().route("/api/tong/v1/capabilities", get(|| async {
                axum::Json(json!({"code":0,"value":{"profiles":[{"profile":core::PROFILE,"cold_signing":true,"full_lifecycle":true,"transport":"/api/tong/v1/contexts"}]}}))
            }))).with_graceful_shutdown(stop.cancelled_owned()).await.unwrap();
        });
        app.manager()
            .unwrap()
            .set_endpoint(
                tong_runtime::remote::Endpoint::new_tong(&endpoint, "synthetic-token").unwrap(),
            )
            .await
            .unwrap();
        let default_id = Uuid::new_v4().to_string();
        let response = router(app.clone())
            .oneshot(auth.request("PUT", "/onebot/defaults", json!({
                "revision":0,"connections":[{
                    "id":default_id,"instanceId":"defaults","name":"new account","kind":"reverse_ws",
                    "enabled":true,"url":"ws://127.0.0.1:60001/new","accessToken":"default-token"
                }]
            })))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let entries = app.adapters.entries.lock().await;
        let create = tokio::spawn(router(app.clone()).oneshot(auth.request(
            "POST",
            "/instances",
            json!({"displayName":"cancelled request","profile":core::PROFILE,"deviceName":""}),
        )));
        let copied = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Some(row) = read_configured_connections(&app)
                    .unwrap()
                    .unwrap()
                    .into_iter()
                    .find(|row| row["accessToken"] == "default-token")
                {
                    break row;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let id = Uuid::parse_str(copied["instanceId"].as_str().unwrap()).unwrap();
        let root = app
            .manager()
            .unwrap()
            .root_for(&app.manager().unwrap().record_by_id(id).await.unwrap());
        assert_ne!(copied["id"], default_id);
        assert!(!root.join("onebot.json").exists());
        create.abort();
        assert!(create.await.unwrap_err().is_cancelled());
        assert!(app.connection_gate.try_lock().is_err());
        if fail {
            app.stop.cancel();
        }
        drop(entries);
        let gate = tokio::time::timeout(Duration::from_secs(3), app.connection_gate.lock())
            .await
            .unwrap();
        let rows = read_configured_connections(&app).unwrap().unwrap();
        if fail {
            assert_eq!(rows.len(), 1);
            assert!(app.manager().unwrap().record_by_id(id).await.is_err());
        } else {
            assert_eq!(rows.len(), 2);
            let record = app.manager().unwrap().record_by_id(id).await.unwrap();
            assert!(
                app.manager()
                    .unwrap()
                    .active_status(&record)
                    .await
                    .is_none()
            );
            assert_eq!(
                read_settings(&app, &record).unwrap()[copied["id"].as_str().unwrap()].reverse_token,
                "default-token"
            );
        }
        drop(gate);
        app.close().await.unwrap();
        signer.await.unwrap();
    }
}
