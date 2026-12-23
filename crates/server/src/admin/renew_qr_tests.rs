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

// 必须经过完整 Router，覆盖认证、公共查询限制及参数提取，不能只调用处理函数。
async fn login_http_request(
    app: &Arc<App>,
    session_id: &str,
    csrf: &str,
    method: &str,
    uri: &str,
    payload: Option<Value>,
) -> (StatusCode, Value) {
    let response = router(app.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header(header::HOST, "127.0.0.1")
                .header(header::ORIGIN, "http://127.0.0.1")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, format!("tong_admin={session_id}"))
                .header("x-tong-admin", "1")
                .header("x-csrf-token", csrf)
                .body(axum::body::Body::from(
                    payload.map_or(String::new(), |v| v.to_string()),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    // 鉴权拒绝发生在公共边界之外；其状态在调用处单独断言。
    if !matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    }
    let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn login_query_parameters_pass_through_http_boundary_without_relaxing_other_routes() {
    let temp = tempfile::tempdir().unwrap();
    let app = open_client(Config {
        private_dir: temp.path().join(".private/http-query"),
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
    let id = Uuid::new_v4();
    let attempt = Uuid::new_v4();
    for (method, suffix, query, payload) in [
        ("POST", "/start", "expectedUin=12345678".to_owned(), None),
        ("POST", "/renew-qr", "expectedUin=12345678".to_owned(), None),
        ("GET", "/qr", format!("loginAttemptId={attempt}"), None),
        (
            "GET",
            "/verification",
            format!("loginAttemptId={attempt}"),
            None,
        ),
        (
            "POST",
            "/verification",
            format!("loginAttemptId={attempt}"),
            Some(json!({"id":Uuid::new_v4(),"answer":{"kind":"device"}})),
        ),
        ("POST", "/stop", format!("loginAttemptId={attempt}"), None),
        ("DELETE", "", format!("loginAttemptId={attempt}"), None),
    ] {
        let uri = format!("/admin/api/instances/{id}{suffix}?{query}");
        let (status, body) =
            login_http_request(&app, &session_id, &session.csrf, method, &uri, payload).await;
        assert_eq!(
            body["error"]["code"], "ACCOUNT_NOT_FOUND",
            "{method} {suffix}: {body}"
        );
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    // 不放宽实例列表、人工登出或不接受参数的其他接口。
    for (method, uri) in [
        (
            "GET",
            format!("/admin/api/instances?loginAttemptId={attempt}"),
        ),
        (
            "POST",
            format!("/admin/api/instances/{id}/logout?loginAttemptId={attempt}"),
        ),
        (
            "PATCH",
            format!("/admin/api/instances/{id}?loginAttemptId={attempt}"),
        ),
    ] {
        let (status, body) =
            login_http_request(&app, &session_id, &session.csrf, method, &uri, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"]["code"], "QUERY_UNSUPPORTED");
    }
    // 任务参数不能绕过认证或 CSRF。
    let uri = format!("/admin/api/instances/{id}/stop?loginAttemptId={attempt}");
    assert_eq!(
        login_http_request(&app, "missing", &session.csrf, "POST", &uri, None)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        login_http_request(&app, &session_id, "", "POST", &uri, None)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    app.close().await.unwrap();
}

#[cfg(feature = "synthetic-peer")]
#[tokio::test]
async fn accepted_login_http_queries_and_cleanup_are_attempt_scoped() {
    let temp = tempfile::tempdir().unwrap();
    let app = open_client(Config {
        private_dir: temp.path().join(".private/http-login"),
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
    let (session_id, session) = app
        .admin
        .as_ref()
        .unwrap()
        .issue_session("operator".into())
        .await
        .unwrap();
    let (id, receipt) = manager
        .add_pending_with_receipt(
            "HTTP QR fixture".into(),
            "fixture",
            None,
            core::profile::Profile::Linux,
        )
        .await
        .unwrap();
    let base = format!("/admin/api/instances/{id}");
    let (status, started) = login_http_request(
        &app,
        &session_id,
        &session.csrf,
        "POST",
        &format!("{base}/start"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{started}");
    let first = started["loginAttemptId"].as_str().unwrap();
    let account = manager.account(Some(id)).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while account.status().await.running {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let (status, qr) = login_http_request(
        &app,
        &session_id,
        &session.csrf,
        "GET",
        &format!("{base}/qr?loginAttemptId={first}"),
        None,
    )
    .await;
    // 模拟模式主动禁用真实扫码，但必须到达二维码处理函数，不能被查询限制提前拒绝。
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(qr["error"]["code"], "SYNTHETIC_LOGIN_DISABLED");
    let (status, challenge) = login_http_request(
        &app,
        &session_id,
        &session.csrf,
        "GET",
        &format!("{base}/verification?loginAttemptId={first}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(challenge["challenge"], Value::Null);
    // 无效参数不能变成无编号操作，更不能停止或删除当前实例。
    for (method, suffix, query) in [
        ("DELETE", "", ""),
        (
            "POST",
            "/stop",
            "loginAttemptId=00000000-0000-4000-8000-000000000001&loginAttemptId=00000000-0000-4000-8000-000000000002",
        ),
        ("DELETE", "", "loginAttemptId="),
        ("POST", "/stop", "loginAttemptId=invalid"),
        ("POST", "/renew-qr", "unexpected=12345678"),
        ("GET", "/qr", "expectedUin=12345678"),
    ] {
        let result = login_http_request(
            &app,
            &session_id,
            &session.csrf,
            method,
            &format!("{base}{suffix}?{query}"),
            None,
        )
        .await;
        assert_eq!(result.0, StatusCode::BAD_REQUEST, "{}", result.1);
        assert_eq!(
            account.status().await.login_attempt_id.unwrap().to_string(),
            first
        );
        assert!(manager.record_by_id(id).await.unwrap().pending_login);
    }
    let (status, renewed) = login_http_request(
        &app,
        &session_id,
        &session.csrf,
        "POST",
        &format!("{base}/renew-qr?expectedUin=12345678"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{renewed}");
    let current = renewed["loginAttemptId"].as_str().unwrap();
    assert_ne!(current, first);
    for (method, suffix, attempt, payload) in [
        ("GET", "/qr", first.to_owned(), None),
        ("GET", "/verification", first.to_owned(), None),
        (
            "POST",
            "/verification",
            first.to_owned(),
            Some(json!({"id":Uuid::new_v4(),"answer":{"kind":"device"}})),
        ),
        ("POST", "/stop", first.to_owned(), None),
        ("DELETE", "", first.to_owned(), None),
        ("DELETE", "", receipt.to_string(), None),
    ] {
        let result = login_http_request(
            &app,
            &session_id,
            &session.csrf,
            method,
            &format!("{base}{suffix}?loginAttemptId={attempt}"),
            payload,
        )
        .await;
        assert_eq!(result.0, StatusCode::CONFLICT, "{}", result.1);
        assert_eq!(result.1["error"]["code"], "LOGIN_ATTEMPT_CHANGED");
    }
    let (status, stopped) = login_http_request(
        &app,
        &session_id,
        &session.csrf,
        "POST",
        &format!("{base}/stop?loginAttemptId={current}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{stopped}");
    let (status, deleted) = login_http_request(
        &app,
        &session_id,
        &session.csrf,
        "DELETE",
        &format!("{base}?loginAttemptId={current}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{deleted}");
    assert!(manager.records().await.is_empty());
    app.close().await.unwrap();
}
