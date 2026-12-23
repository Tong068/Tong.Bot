use super::*;
use tower::ServiceExt;

#[tokio::test]
async fn login_routes_require_session_origin_and_csrf() {
    let temp = tempfile::tempdir().unwrap();
    let app = open_client(Config {
        private_dir: temp.path().join(".private/renew-qr"),
        ui_dir: temp.path().join("web"),
        log_messages: false,
        max_requests: 8,
    })
    .unwrap();
    let (session_id, session) = app
        .admin
        .as_ref()
        .unwrap()
        .issue_session("operator".into())
        .await
        .unwrap();
    let missing = Uuid::new_v4();
    for (route, payload) in [
        ("renew-qr", json!({})),
        (
            "password-login",
            json!({"uin":"12345678","password":"test-only"}),
        ),
        (
            "verification",
            json!({"id":Uuid::new_v4(),"answer":{"kind":"sms","code":"012345"}}),
        ),
    ] {
        for (with_session, origin, csrf, expected_status, expected_code) in [
            (
                false,
                "http://127.0.0.1",
                session.csrf.as_str(),
                StatusCode::UNAUTHORIZED,
                "ADMIN_SESSION_REQUIRED",
            ),
            (
                true,
                "http://127.0.0.1",
                "",
                StatusCode::FORBIDDEN,
                "ADMIN_CSRF_REJECTED",
            ),
            (
                true,
                "http://example.invalid",
                session.csrf.as_str(),
                StatusCode::FORBIDDEN,
                "ADMIN_ORIGIN_REJECTED",
            ),
            (
                true,
                "http://127.0.0.1",
                session.csrf.as_str(),
                StatusCode::NOT_FOUND,
                "ACCOUNT_NOT_FOUND",
            ),
        ] {
            let mut request = Request::builder()
                .method("POST")
                .uri(format!("/admin/api/instances/{missing}/{route}"))
                .header(header::HOST, "127.0.0.1")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ORIGIN, origin)
                .header("x-tong-admin", "1")
                .header("x-csrf-token", csrf);
            if with_session {
                request = request.header(header::COOKIE, format!("tong_admin={session_id}"));
            }
            let response = router(app.clone())
                .oneshot(
                    request
                        .body(axum::body::Body::from(payload.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), expected_status);
            let body: Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap())
                    .unwrap();
            let code = body["error"]
                .as_str()
                .or_else(|| body["error"]["code"].as_str())
                .unwrap();
            assert_eq!(code, expected_code);
        }
    }
    assert!(app.manager().unwrap().records().await.is_empty());
    app.close().await.unwrap();
}

#[tokio::test]
async fn password_login_and_verification_reject_invalid_input_without_echoing_secrets() {
    let temp = tempfile::tempdir().unwrap();
    let app = open_client(Config {
        private_dir: temp.path().join(".private/password"),
        ui_dir: temp.path().join("web"),
        log_messages: false,
        max_requests: 8,
    })
    .unwrap();
    let manager = app.manager().unwrap();
    manager
        .set_endpoint(
            tong_runtime::remote::Endpoint::new_tong("http://127.0.0.1:9", "fixture").unwrap(),
        )
        .await
        .unwrap();
    let id = manager
        .add("12345678".into(), "login test".into(), "fixture")
        .await
        .unwrap();
    let (session_id, session) = app
        .admin
        .as_ref()
        .unwrap()
        .issue_session("operator".into())
        .await
        .unwrap();
    let verification = format!("/admin/api/instances/{id}/verification");
    let response = router(app.clone())
        .oneshot(
            Request::builder()
                .uri(&verification)
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = router(app.clone())
        .oneshot(
            Request::builder()
                .uri(&verification)
                .header(header::COOKIE, format!("tong_admin={session_id}"))
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let value: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(value.get("challenge"), Some(&Value::Null));
    for (route, payload, status, code) in [
        (
            "password-login",
            json!({"uin":"0000","password":"test-only"}),
            422,
            "ACCOUNT_UIN_INVALID",
        ),
        (
            "password-login",
            json!({"uin":"12345678","password":""}),
            422,
            "LOGIN_PASSWORD_REQUIRED",
        ),
        (
            "password-login",
            json!({"uin":"87654321","password":"test-only"}),
            409,
            "LOGIN_ACCOUNT_MISMATCH",
        ),
        (
            "password-login",
            json!({"uin":"12345678","password":"test-only","other":1}),
            400,
            "INVALID_REQUEST",
        ),
        (
            "verification",
            json!({"id":Uuid::new_v4(),"answer":{"kind":"sms","code":123456}}),
            400,
            "INVALID_REQUEST",
        ),
        (
            "verification",
            json!({"id":Uuid::new_v4(),"answer":{"kind":"captcha","ticket":"test-only","randstr":"sample"}}),
            409,
            "LOGIN_CHALLENGE_EXPIRED",
        ),
    ] {
        let request = Request::builder()
            .method("POST")
            .uri(format!("/admin/api/instances/{id}/{route}"))
            .header(header::HOST, "127.0.0.1")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ORIGIN, "http://127.0.0.1")
            .header(header::COOKIE, format!("tong_admin={session_id}"))
            .header("x-tong-admin", "1")
            .header("x-csrf-token", &session.csrf)
            .body(axum::body::Body::from(payload.to_string()))
            .unwrap();
        let response = router(app.clone()).oneshot(request).await.unwrap();
        assert_eq!(response.status().as_u16(), status);
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        let text = String::from_utf8(body.to_vec()).unwrap();
        assert!(text.contains(code));
        assert!(!text.contains("test-only"));
    }
    assert!(
        !manager
            .account(Some(id))
            .await
            .unwrap()
            .status()
            .await
            .running
    );
    app.close().await.unwrap();
}

#[cfg(feature = "synthetic-peer")]
#[tokio::test]
async fn renew_qr_returns_the_updated_instance_without_deleting_it() {
    let temp = tempfile::tempdir().unwrap();
    let app = open_client(Config {
        private_dir: temp.path().join(".private/renew-qr"),
        ui_dir: temp.path().join("web"),
        log_messages: false,
        max_requests: 8,
    })
    .unwrap();
    let manager = app.manager().unwrap();
    manager
        .set_endpoint(
            tong_runtime::remote::Endpoint::new_tong("http://127.0.0.1:9", "fixture").unwrap(),
        )
        .await
        .unwrap();
    let id = manager
        .add("12345678".into(), "renew fixture".into(), "fixture")
        .await
        .unwrap();
    let before = instance_rows(&manager.snapshot().await).remove(0);
    let mismatch = renew_instance_qr(
        State(app.clone()),
        Path(id),
        Query(StartQuery {
            expected_uin: Some("87654321".into()),
        }),
    )
    .await
    .err()
    .unwrap();
    assert_eq!((mismatch.0, mismatch.1), ("LOGIN_ACCOUNT_MISMATCH", 409));
    assert!(
        manager
            .account(Some(id))
            .await
            .unwrap()
            .status()
            .await
            .login_attempt_id
            .is_none()
    );
    let after = renew_instance_qr(State(app.clone()), Path(id), Query(StartQuery::default()))
        .await
        .unwrap()
        .0;
    assert_eq!(after["id"], id.to_string());
    assert_eq!(after["uin"], 12345678);
    assert_eq!(after["device"], before["device"]);
    assert_eq!(after["online"], false);
    assert_eq!(manager.records().await.len(), 1);
    // Synthetic QR fails before opening either a Sign or a QQ connection.
    let account = manager.account(Some(id)).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while account.status().await.running {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(account.status().await.code, "SYNTHETIC_LOGIN_DISABLED");
    app.close().await.unwrap();
}

#[test]
fn online_qq_is_a_conflict_not_an_invalid_instance() {
    let code = "ACCOUNT_ALREADY_ONLINE";
    let error = crate::ApiError::from(core::Error { code });
    assert_eq!(error.0, code);
    assert_eq!(error.1, 409);
}

#[cfg(feature = "synthetic-peer")]
#[tokio::test]
async fn replaced_login_cannot_read_or_cancel_the_new_attempt() {
    let temp = tempfile::tempdir().unwrap();
    let app = open_client(Config {
        private_dir: temp.path().join(".private/attempt"),
        ui_dir: temp.path().join("web"),
        log_messages: false,
        max_requests: 8,
    })
    .unwrap();
    let manager = app.manager().unwrap();
    manager
        .set_endpoint(
            tong_runtime::remote::Endpoint::new_tong("http://127.0.0.1:9", "fixture").unwrap(),
        )
        .await
        .unwrap();
    let id = manager
        .add_pending("fixture".into(), "fixture", None)
        .await
        .unwrap();
    let first = start_instance(
        State(app.clone()),
        Path(id),
        Query(StartQuery {
            expected_uin: Some("12345678".into()),
        }),
    )
    .await
    .unwrap()
    .0;
    let next = password_login(
        State(app.clone()),
        Path(id),
        Bytes::from_static(br#"{"uin":"12345678","password":"fixture"}"#),
    )
    .await
    .unwrap()
    .0;
    let attempt = |row: &Value| {
        Query(AttemptQuery {
            login_attempt_id: Some(serde_json::from_value(row["loginAttemptId"].clone()).unwrap()),
        })
    };
    assert_ne!(first["loginAttemptId"], next["loginAttemptId"]);
    for err in [
        instance_qr(State(app.clone()), Path(id), attempt(&first))
            .await
            .err(),
        verification(State(app.clone()), Path(id), attempt(&first))
            .await
            .err(),
        verify(
            State(app.clone()),
            Path(id),
            attempt(&first),
            Bytes::from(
                json!({"id":Uuid::new_v4(),"answer":{"kind":"sms","code":"012345"}}).to_string(),
            ),
        )
        .await
        .err(),
        stop_instance(State(app.clone()), Path(id), attempt(&first))
            .await
            .err(),
        delete_instance(State(app.clone()), Path(id), attempt(&first))
            .await
            .err(),
    ] {
        let ApiError(code, status) = err.unwrap();
        assert_eq!((code, status), ("LOGIN_ATTEMPT_CHANGED", 409));
    }
    let current = instance_rows(&manager.snapshot().await).remove(0);
    assert_eq!(current["loginAttemptId"], next["loginAttemptId"]);
    stop_instance(State(app.clone()), Path(id), attempt(&next))
        .await
        .unwrap();
    delete_instance(State(app.clone()), Path(id), attempt(&next))
        .await
        .unwrap();
    assert!(manager.records().await.is_empty());
    app.close().await.unwrap();
}

#[cfg(feature = "synthetic-peer")]
#[tokio::test]
async fn guarded_recycle_never_rewrites_connections_or_deletes_configured_instances() {
    let temp = tempfile::tempdir().unwrap();
    let app = open_client(Config {
        private_dir: temp.path().join(".private/recycle"),
        ui_dir: temp.path().join("web"),
        log_messages: false,
        max_requests: 8,
    })
    .unwrap();
    let manager = app.manager().unwrap();
    manager
        .set_endpoint(
            tong_runtime::remote::Endpoint::new_tong("http://127.0.0.1:9", "fixture").unwrap(),
        )
        .await
        .unwrap();
    let id = manager
        .add_pending("keep".into(), "fixture", None)
        .await
        .unwrap();
    let first = manager.start_tracked(id, true).await.unwrap();
    let existing: StoredConnection = serde_json::from_value(json!({
        "id":"keep","name":"保留连接","instanceId":id,"kind":"reverse_ws","enabled":false,
        "host":"127.0.0.1","port":3000,"url":"ws://127.0.0.1:3000","accessToken":"",
        "httpSecret":"","heartbeatSeconds":5,"reconnectSeconds":5,
        "requestTimeoutSeconds":5,"reportSelfMessage":false,"revision":1
    }))
    .unwrap();
    save_connections(&app, std::slice::from_ref(&existing)).unwrap();
    let config = app.config.private_dir.join("onebot-connections.json");
    // 保存同一份带空白的 JSON；即使回滚后内容相同，也能检测重新序列化。
    let mut bytes = std::fs::read(&config).unwrap();
    bytes.extend_from_slice(b"  \n");
    std::fs::write(&config, &bytes).unwrap();
    let delete = |attempt| {
        delete_instance(
            State(app.clone()),
            Path(id),
            Query(AttemptQuery {
                login_attempt_id: Some(attempt),
            }),
        )
    };
    let gate = app.connection_gate.lock().await;
    let mut stale = std::pin::pin!(delete(first));
    tokio::select! { biased; _ = &mut stale => panic!("删除绕过了连接锁"), _ = tokio::task::yield_now() => {} }
    let second = manager.start_tracked(id, true).await.unwrap();
    drop(gate);
    for result in [stale.await, delete(second).await] {
        let error = result.err().unwrap();
        assert_eq!((error.0, error.1), ("LOGIN_ATTEMPT_CHANGED", 409));
        assert_eq!(std::fs::read(&config).unwrap(), bytes);
    }
    assert!(load_connections(&app).unwrap() == vec![existing]);
    assert_eq!(
        manager
            .account(Some(id))
            .await
            .unwrap()
            .status()
            .await
            .login_attempt_id,
        Some(second)
    );
    app.close().await.unwrap();
}
