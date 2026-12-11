use super::*;
use tower::ServiceExt;

#[tokio::test]
async fn renew_qr_route_requires_session_origin_and_csrf() {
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
            .uri(format!("/admin/api/instances/{missing}/renew-qr"))
            .header(header::HOST, "127.0.0.1")
            .header(header::ORIGIN, origin)
            .header("x-tong-admin", "1")
            .header("x-csrf-token", csrf);
        if with_session {
            request = request.header(header::COOKIE, format!("tong_admin={session_id}"));
        }
        let response = router(app.clone())
            .oneshot(request.body(axum::body::Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), expected_status);
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        let code = body["error"]
            .as_str()
            .or_else(|| body["error"]["code"].as_str())
            .unwrap();
        assert_eq!(code, expected_code);
    }
    assert!(app.manager().unwrap().records().await.is_empty());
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
    let after = renew_instance_qr(State(app.clone()), Path(id))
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
fn qq_online_and_concurrent_login_are_conflicts_not_invalid_instances() {
    for code in ["ACCOUNT_ALREADY_ONLINE", "ACCOUNT_LOGIN_IN_PROGRESS"] {
        let error = crate::ApiError::from(core::Error { code });
        assert_eq!(error.0, code);
        assert_eq!(error.1, 409);
    }
}
