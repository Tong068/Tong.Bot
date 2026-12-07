use reqwest::{Client, Method};
use serde_json::{Value, json};
use std::time::Duration;
use tong_runtime::remote::Endpoint;
use tong_server::{Config, open_client, router};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login_failure_is_visible_and_delete_cleans_connections_and_persistent_data() {
    let temp = tempfile::tempdir().unwrap();
    let config = Config {
        private_dir: temp.path().join(".private/client"),
        ui_dir: temp.path().join("ui"),
        log_messages: false,
        max_requests: 16,
    };
    let app = open_client(config.clone()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/admin/api", listener.local_addr().unwrap());
    let origin = base.trim_end_matches("/admin/api");
    let service = router(app.clone());
    let task = tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    let http = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let setup = http
        .post(format!("{base}/setup"))
        .header("origin", origin)
        .header("x-tong-admin", "1")
        .json(&json!({"username":"operator","password":"synthetic-test-password"}))
        .send()
        .await
        .unwrap();
    assert_eq!(setup.status(), 200);
    let cookie = setup.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let csrf = setup.json::<Value>().await.unwrap()["csrf"]
        .as_str()
        .unwrap()
        .to_owned();
    let request = |method: Method, path: &str| {
        http.request(method, format!("{base}{path}"))
            .header("origin", origin)
            .header("x-tong-admin", "1")
            .header("cookie", &cookie)
            .header("x-csrf-token", &csrf)
    };
    let manager = app.manager.as_ref().unwrap();
    let keep = manager
        .add_pending("keep".into(), "test-kernel", None)
        .await
        .unwrap();
    let id = manager
        .add("12345678".into(), "delete".into(), "test-kernel")
        .await
        .unwrap();
    let root = manager.root_for(&manager.record_by_id(id).await.unwrap());
    // A local signing fixture rejects authentication without contacting a real signer or QQ.
    let unavailable = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", unavailable.local_addr().unwrap());
    let signer = tokio::spawn(async move {
        axum::serve(
            unavailable,
            axum::Router::new().fallback(|| async {
                (
                    axum::http::StatusCode::UNAUTHORIZED,
                    axum::Json(json!({"error":"unauthorized"})),
                )
            }),
        )
        .await
        .unwrap();
    });
    manager
        .set_endpoint(Endpoint::new_tong(&endpoint, "synthetic-token").unwrap())
        .await
        .unwrap();
    let start = request(Method::POST, &format!("/instances/{id}/start"))
        .send()
        .await
        .unwrap();
    assert_eq!(start.status(), 200);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if !manager
                .account(Some(id))
                .await
                .unwrap()
                .status()
                .await
                .running
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let qr = request(Method::GET, &format!("/instances/{id}/qr"))
        .send()
        .await
        .unwrap();
    assert_eq!(qr.status(), 409);
    let failure = qr.json::<Value>().await.unwrap()["error"]["code"].clone();
    assert_eq!(failure, "SIGNING_UNAUTHORIZED");
    let rows = request(Method::GET, "/instances")
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(
        rows.as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id.to_string())
            .unwrap()["error"],
        failure
    );

    let port = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = port.local_addr().unwrap();
    drop(port);
    let connection = request(Method::POST, "/onebot/connections")
        .json(&json!({
            "name":"test listener","instanceId":id,"kind":"http_api","enabled":true,
            "host":"127.0.0.1","port":address.port(),"accessToken":"synthetic-onebot-token"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(connection.status(), 200);
    assert_eq!(
        connection.json::<Value>().await.unwrap()["status"]["state"],
        "waiting_login"
    );
    assert!(tokio::net::TcpStream::connect(address).await.is_err());
    let forbidden = http
        .delete(format!("{base}/instances/{id}"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(forbidden.status(), 403);
    assert!(root.exists());
    let deleted = request(Method::DELETE, &format!("/instances/{id}"))
        .send()
        .await
        .unwrap();
    assert_eq!(deleted.status(), 200);
    assert!(!root.exists());
    assert_eq!(manager.records().await.len(), 1);
    assert_eq!(manager.records().await[0].id, keep);
    assert!(tokio::net::TcpListener::bind(address).await.is_ok());
    let connections = request(Method::GET, "/onebot/connections")
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(connections, json!([]));
    assert_eq!(
        request(Method::DELETE, &format!("/instances/{id}"))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    app.close().await.unwrap();
    task.abort();
    let _ = task.await;
    signer.abort();
    drop(app);
    let reopened = open_client(config).unwrap();
    assert_eq!(reopened.manager.as_ref().unwrap().records().await.len(), 1);
    reopened.close().await.unwrap();
}
