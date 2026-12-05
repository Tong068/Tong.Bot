use axum::{Json, Router, routing::get};
use serde_json::{Value, json};
use tong_runtime::{core, remote::Endpoint};
use tong_server::{Config, open_client, router};
use tower::ServiceExt;

#[tokio::test]
async fn client_readiness_tracks_external_api_without_local_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let app = open_client(Config {
        private_dir: dir.path().join(".private/client"),
        ui_dir: dir.path().join("web"),
        log_messages: false,
        max_requests: 8,
    })
    .unwrap();
    let service = router(app.clone());
    let request = || {
        axum::http::Request::builder()
            .uri("/readyz")
            .body(axum::body::Body::empty())
            .unwrap()
    };
    assert_eq!(
        service.clone().oneshot(request()).await.unwrap().status(),
        503
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = Endpoint::new_tong(
        &format!("http://{}", listener.local_addr().unwrap()),
        "fixture",
    )
    .unwrap();
    let fixture = Router::new().route(
        "/api/tong/v1/capabilities",
        get(|headers: axum::http::HeaderMap| async move {
            assert_eq!(headers["authorization"], "Bearer fixture");
            Json(
                json!({"code":0,"value":{"profiles":[{"profile":core::PROFILE,
            "cold_signing":true,"full_lifecycle":true,"transport":"/api/tong/v1/contexts"}]}}),
            )
        }),
    );
    let task = tokio::spawn(async move {
        axum::serve(listener, fixture).await.unwrap();
    });
    app.manager
        .as_ref()
        .unwrap()
        .set_endpoint(endpoint.clone())
        .await
        .unwrap();
    let caps = endpoint.capabilities("synthetic").await.unwrap();
    assert_eq!(caps["role"], "signing-service");
    assert!(caps["deviceTemplate"]["osVersion"].as_str().is_some());
    assert_eq!(
        service.clone().oneshot(request()).await.unwrap().status(),
        200
    );
    task.abort();
    let _ = task.await;
    assert_eq!(
        service.clone().oneshot(request()).await.unwrap().status(),
        503
    );
    let response = service
        .oneshot(
            axum::http::Request::builder()
                .uri("/v1/capabilities")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let caps: Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(caps["role"], "protocol-client");
    assert_eq!(caps["coldSigning"], false);
    assert_eq!(caps["postLoginSigning"], false);
    assert!(!dir.path().join(".private/tong-signing").exists());
    app.close().await.unwrap();
}

#[test]
fn startup_rejects_invalid_legacy_external_configuration() {
    for (url, token, protocol, expected) in [
        (Some("http://127.0.0.1:9"), None, None, "SIGN_TOKEN_INVALID"),
        (
            Some("file:///sign"),
            Some("fixture"),
            None,
            "SIGN_URL_INVALID",
        ),
        (
            Some("http://127.0.0.1:9/invalid"),
            Some("fixture"),
            None,
            "SIGN_URL_INVALID",
        ),
        (
            Some("http://127.0.0.1:9"),
            Some("fixture"),
            Some("unsupported-v1"),
            "SIGN_PROTOCOL_REMOVED",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_tong-server"));
        cmd.current_dir(dir.path());
        for (key, _) in std::env::vars().filter(|(key, _)| key.starts_with("TONG_BOT_")) {
            cmd.env_remove(key);
        }
        cmd.env("TONG_BOT_DATA", dir.path().join("data"));
        if let Some(v) = url {
            cmd.env("TONG_BOT_SIGN_URL", v);
        }
        if let Some(v) = token {
            cmd.env("TONG_BOT_SIGN_TOKEN", v);
        }
        if let Some(v) = protocol {
            cmd.env("TONG_BOT_SIGN_PROTOCOL", v);
        }
        let result = cmd.output().unwrap();
        assert!(!result.status.success());
        let logs = format!(
            "{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(logs.contains(expected), "expected {expected}: {logs}");
        assert!(!logs.contains("fixture"));
        assert!(
            !dir.path()
                .join("data/.private/tong-client/sign.json")
                .exists()
        );
    }
}

#[tokio::test]
async fn startup_without_credentials_serves_first_run_setup() {
    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    for blank_legacy in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let reserve = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = reserve.local_addr().unwrap().port();
        drop(reserve);
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_tong-server"));
        cmd.current_dir(dir.path())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        for (key, _) in std::env::vars().filter(|(key, _)| key.starts_with("TONG_BOT_")) {
            cmd.env_remove(key);
        }
        cmd.args(["--port", &port.to_string()]);
        if blank_legacy {
            for key in [
                "TONG_BOT_ADMIN_USERNAME",
                "TONG_BOT_ADMIN_PASSWORD",
                "TONG_BOT_ADMIN_ORIGIN",
                "TONG_BOT_SIGN_URL",
            ] {
                cmd.env(key, "");
            }
        }
        let mut process = Child(cmd.spawn().unwrap());
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(1))
            .build()
            .unwrap();
        let base = format!("http://127.0.0.1:{port}");
        let response = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                assert!(
                    process.0.try_wait().unwrap().is_none(),
                    "fresh server exited"
                );
                if let Ok(response) = client.get(format!("{base}/admin/api/session")).send().await {
                    break response;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("fresh server startup deadline");
        assert_eq!(response.status(), 200);
        let session: Value = response.json().await.unwrap();
        assert_eq!(session["initialized"], false);
        assert_eq!(session["authenticated"], false);
        assert_eq!(
            client
                .get(format!("{base}/readyz"))
                .send()
                .await
                .unwrap()
                .status(),
            503
        );
    }
}
