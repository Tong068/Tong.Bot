use serde_json::{Value, json};
use tong_server::{Config, open_client, router};
use std::{
    io::Write,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Clone)]
struct Capture(Arc<Mutex<Vec<u8>>>);
impl Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Self;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_http_auth_errors_and_request_logs_do_not_expose_secrets() {
    let capture = Capture(Arc::new(Mutex::new(Vec::new())));
    tracing_subscriber::fmt()
        .json()
        .with_ansi(false)
        .with_writer(capture.clone())
        .with_max_level(tracing::Level::INFO)
        .try_init()
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let token = uuid::Uuid::new_v4().to_string();
    let sentinel = "SYNTHETIC-NEVER-LOG-THIS-987654321";
    let app = open_client(Config {
        private_dir: directory.path().join(".private/signing"),
        ui_dir: directory.path().join("web"),
        log_messages: false,
        max_requests: 8,
    })
    .unwrap();
    let stop = app.stop.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, router(app))
            .with_graceful_shutdown(stop.cancelled_owned())
            .await
            .unwrap();
    });
    let http = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();

    let request_id = uuid::Uuid::new_v4().to_string();
    let unauthorized = http
        .get(format!("{base}/admin/api/instances"))
        .header("x-request-id", &request_id)
        .send()
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), 401);
    let body = unauthorized.json::<Value>().await.unwrap();
    assert_eq!(body["error"], "ADMIN_SESSION_REQUIRED");

    let authorized = http
        .get(format!("{base}/v1/contexts"))
        .header("x-request-id", &request_id)
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(authorized.status(), 404);
    assert_eq!(authorized.headers()["x-request-id"], request_id);
    assert_eq!(
        authorized.json::<Value>().await.unwrap()["requestId"],
        request_id
    );

    let malformed = http
        .get(format!("{base}/v1/contexts/invalid-id"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(malformed.status(), 404);
    let unsupported = http
        .get(format!("{base}/v1/not-implemented"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(unsupported.status(), 404);
    assert_eq!(
        unsupported.json::<Value>().await.unwrap()["error"]["code"],
        "ROUTE_NOT_FOUND"
    );

    let hostile_origin = http
        .get(format!("{base}/v1/contexts"))
        .bearer_auth(&token)
        .header("Origin", "https://hostile.invalid")
        .send()
        .await
        .unwrap();
    assert_eq!(hostile_origin.status(), 403);
    let malformed_body = http
        .post(format!("{base}/v1/contexts"))
        .bearer_auth(&token)
        .json(&json!({"password":sentinel}))
        .send()
        .await
        .unwrap();
    assert_eq!(malformed_body.status(), 404);

    let logs = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    for secret in [token.as_str(), sentinel, &hex::encode(sentinel)] {
        assert!(
            !logs.contains(secret),
            "sensitive request data appeared in logs"
        );
    }
    server.abort();
}
