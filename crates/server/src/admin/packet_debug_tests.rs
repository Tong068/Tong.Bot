use super::*;
use tower::ServiceExt;

#[tokio::test]
async fn packet_debug_is_authenticated_account_scoped_and_persistent() {
    let temp = tempfile::tempdir().unwrap();
    let config = Config {
        private_dir: temp.path().join(".private/debug-api"),
        ui_dir: temp.path().join("web"),
        log_messages: false,
        max_requests: 8,
    };
    let app = open_client(config.clone()).unwrap();
    let manager = app.manager().unwrap();
    let first = manager
        .add("12345678".into(), "debug".into(), "test")
        .await
        .unwrap();
    let second = manager
        .add("12345679".into(), "normal".into(), "test")
        .await
        .unwrap();
    let (session_id, session) = app
        .admin
        .as_ref()
        .unwrap()
        .issue_session("operator".into())
        .await
        .unwrap();
    for (session_header, csrf, body, expected) in [
        (
            false,
            session.csrf.as_str(),
            json!({"packetDebug":true}),
            StatusCode::UNAUTHORIZED,
        ),
        (true, "", json!({"packetDebug":true}), StatusCode::FORBIDDEN),
        (
            true,
            session.csrf.as_str(),
            json!({"packetDebug":"true"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            true,
            session.csrf.as_str(),
            json!({"packetDebug":true}),
            StatusCode::OK,
        ),
    ] {
        let mut request = Request::builder()
            .method("PATCH")
            .uri(format!("/admin/api/instances/{first}"))
            .header(header::HOST, "127.0.0.1")
            .header(header::ORIGIN, "http://127.0.0.1")
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-tong-admin", "1")
            .header("x-csrf-token", csrf);
        if session_header {
            request = request.header(header::COOKIE, format!("tong_admin={session_id}"));
        }
        let response = router(app.clone())
            .oneshot(
                request
                    .body(axum::body::Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
        if expected == StatusCode::OK {
            let value: Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 16384).await.unwrap())
                    .unwrap();
            assert_eq!(value["packetDebug"], true);
            assert_eq!(value["id"], first.to_string());
            assert_eq!(value["online"], false);
            assert!(
                value["packetDebugStatus"]["directory"]
                    .as_str()
                    .unwrap()
                    .ends_with("packet-debug")
            );
        } else {
            assert!(!manager.record_by_id(first).await.unwrap().packet_debug);
        }
        assert!(!manager.record_by_id(second).await.unwrap().packet_debug);
    }
    let rows = instance_rows(&manager.snapshot().await);
    assert_eq!(
        rows.iter().find(|r| r["id"] == second.to_string()).unwrap()["packetDebug"],
        false
    );
    assert!(
        !config
            .private_dir
            .join("accounts")
            .join(second.to_string())
            .join("packet-debug")
            .exists()
    );
    app.close().await.unwrap();
    drop(app);
    let reopened = open_client(config).unwrap();
    let manager = reopened.manager().unwrap();
    assert!(manager.record_by_id(first).await.unwrap().packet_debug);
    assert!(!manager.record_by_id(second).await.unwrap().packet_debug);
    manager.set_packet_debug(first, false).await.unwrap();
    assert!(!manager.record_by_id(first).await.unwrap().packet_debug);
    reopened.close().await.unwrap();
}
