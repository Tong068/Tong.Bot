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
