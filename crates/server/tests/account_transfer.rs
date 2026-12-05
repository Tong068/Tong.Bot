use serde_json::{Value, json};
use tong_runtime::{
    core,
    device::Device,
    transfer::{AccountData, Envelope, FORMAT, encrypt},
};
use tong_server::{Config, open_client, router};
use std::time::Duration;
use tokio::net::TcpListener;
use zeroize::Zeroizing;

const ADMIN: &str = "synthetic-admin";
const ADMIN_PASSWORD: &str = "synthetic-admin-password-32-chars";
const TRANSFER_PASSWORD: &str = "synthetic-transfer-password";

struct AdminClient {
    http: reqwest::Client,
    base: String,
    cookie: String,
    csrf: String,
}
impl AdminClient {
    async fn login(base: String) -> Self {
        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap();
        let response = http
            .post(format!("{base}/admin/api/auth/login"))
            .header("Origin", &base)
            .header("X-Tong-Admin", "1")
            .json(&json!({"username":ADMIN,"password":ADMIN_PASSWORD}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let cookie = response.headers()[reqwest::header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let body = response.json::<Value>().await.unwrap();
        Self {
            http,
            base,
            cookie,
            csrf: body["csrf"].as_str().unwrap().to_owned(),
        }
    }
    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.base))
            .header("Origin", &self.base)
            .header("X-Tong-Admin", "1")
            .header("X-CSRF-Token", &self.csrf)
            .header(reqwest::header::COOKIE, &self.cookie)
    }
    async fn json(&self, method: reqwest::Method, path: &str, body: Value) -> reqwest::Response {
        self.request(method, path).json(&body).send().await.unwrap()
    }
    async fn preview(&self, file: &[u8], password: &str) -> reqwest::Response {
        let boundary = "tong-synthetic-migration-boundary";
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"password\"\r\n\r\n{password}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"state.tongaccount\"\r\nContent-Type: application/json\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(file);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        self.request(reqwest::Method::POST, "/admin/api/migration/preview")
            .header(
                reqwest::header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body)
            .send()
            .await
            .unwrap()
    }
}

fn sample_envelope() -> Envelope {
    let device = Device::generate("synthetic-kernel").unwrap();
    let key = hex::encode([9u8; 16]);
    let uid = hex::encode(core::codec::bytes(
        9,
        core::codec::bytes(11, core::codec::bytes(1, "u_synthetic")),
    ));
    let session = json!({
        "schema":1,"format":"Tong/session/v1","profile":core::PROFILE,
        "phase":"tickets-issued","deviceId":device.device_id,"deviceName":device.device_name,
        "ssoAppId":537403759,"uin":"12345678","authenticated":false,"registered":false,
        "d2":"01","d2Key":key,"tgt":"02",
        "ticketTlvs":{"323":"01","773":key,"266":"02","1347":uid},
        "outerTlvs":{},"signingMode":2
    });
    let data = AccountData {
        format: FORMAT.into(),
        transfer_id: uuid::Uuid::new_v4().to_string(),
        exported_at: 1,
        source_stopped: true,
        uin: "12345678".into(),
        label: "synthetic offline account".into(),
        device_json: serde_json::to_string(&device).unwrap(),
        session_json: serde_json::to_string(&session).unwrap(),
    };
    encrypt(&data, TRANSFER_PASSWORD).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tong_admin_http_migration_is_authenticated_private_and_offline() {
    let previous = [
        std::env::var_os("TONG_BOT_ADMIN_USERNAME"),
        std::env::var_os("TONG_BOT_ADMIN_PASSWORD"),
        std::env::var_os("TONG_BOT_ADMIN_ORIGIN"),
    ];
    unsafe {
        std::env::set_var("TONG_BOT_ADMIN_USERNAME", ADMIN);
        std::env::set_var("TONG_BOT_ADMIN_PASSWORD", ADMIN_PASSWORD);
    }
    let temp = tempfile::tempdir().unwrap();
    let source_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let source_base = format!("http://{}", source_listener.local_addr().unwrap());
    let target_base = format!("http://{}", target_listener.local_addr().unwrap());
    let config = |name: &str| Config {
        private_dir: temp.path().join(".private").join(name),
        ui_dir: temp.path().join("web"),
        log_messages: false,
        max_requests: 16,
    };
    unsafe { std::env::set_var("TONG_BOT_ADMIN_ORIGIN", &source_base) };
    let source = open_client(config("source")).unwrap();
    unsafe { std::env::set_var("TONG_BOT_ADMIN_ORIGIN", &target_base) };
    let target = open_client(config("target")).unwrap();
    let source_manager = source.manager.as_ref().unwrap().clone();
    let target_manager = target.manager.as_ref().unwrap().clone();
    let seed = sample_envelope();
    let source_id = source_manager
        .import(seed, Zeroizing::new(TRANSFER_PASSWORD.to_owned()), true)
        .await
        .unwrap();
    let source_stop = source.stop.clone();
    let source_task = tokio::spawn(async move {
        axum::serve(source_listener, router(source))
            .with_graceful_shutdown(source_stop.cancelled_owned())
            .await
            .unwrap();
    });
    let target_stop = target.stop.clone();
    let target_task = tokio::spawn(async move {
        axum::serve(target_listener, router(target))
            .with_graceful_shutdown(target_stop.cancelled_owned())
            .await
            .unwrap();
    });
    let source = AdminClient::login(source_base).await;
    let target = AdminClient::login(target_base).await;

    let no_session = source
        .http
        .get(format!("{}/admin/api/instances", source.base))
        .send()
        .await
        .unwrap();
    assert_eq!(no_session.status(), 401);
    let rows = source
        .request(reqwest::Method::GET, "/admin/api/instances")
        .send()
        .await
        .unwrap()
        .json::<Vec<Value>>()
        .await
        .unwrap();
    let source_row = rows
        .iter()
        .find(|row| row["id"] == source_id.to_string())
        .unwrap();

    let exported = source
        .json(
            reqwest::Method::POST,
            &format!("/admin/api/instances/{source_id}/export"),
            json!({"password":TRANSFER_PASSWORD,"stopSource":true}),
        )
        .await;
    assert_eq!(exported.status(), 200);
    assert_eq!(
        exported.headers()[reqwest::header::CACHE_CONTROL],
        "no-store"
    );
    assert!(
        exported.headers()[reqwest::header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .ends_with(".tongaccount\"")
    );
    let file = exported.bytes().await.unwrap();
    assert!(!file.windows(8).any(|part| part == b"12345678"));
    let stopped = source_manager.snapshot().await["accounts"][0]["transferSuspended"] == true;
    assert!(stopped);
    let rejected_start = source
        .request(
            reqwest::Method::POST,
            &format!("/admin/api/instances/{source_id}/start"),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(rejected_start.status(), 409);
    assert_eq!(
        rejected_start.json::<Value>().await.unwrap()["error"]["code"],
        "ACCOUNT_TRANSFER_SUSPENDED"
    );

    let wrong_password = target.preview(&file, "incorrect synthetic password").await;
    assert_eq!(wrong_password.status(), 422);
    assert_eq!(
        wrong_password.json::<Value>().await.unwrap()["error"]["code"],
        "TRANSFER_AUTHENTICATION_FAILED"
    );
    let mut tampered = file.to_vec();
    let last = tampered.len() - 1;
    tampered[last] ^= 1;
    assert_eq!(
        target.preview(&tampered, TRANSFER_PASSWORD).await.status(),
        422
    );
    let preview = target.preview(&file, TRANSFER_PASSWORD).await;
    assert_eq!(preview.status(), 200);
    let preview = preview.json::<Value>().await.unwrap();
    let imported = target
        .json(
            reqwest::Method::POST,
            "/admin/api/migration/import",
            json!({"previewId":preview["previewId"]}),
        )
        .await;
    assert_eq!(imported.status(), 200);
    let imported = imported.json::<Value>().await.unwrap();
    assert_eq!(imported["device"]["name"], source_row["device"]["name"]);
    assert_eq!(imported["online"], false);
    assert_eq!(imported["transferSuspended"], false);

    let duplicate_preview = target.preview(&file, TRANSFER_PASSWORD).await;
    let duplicate_preview = duplicate_preview.json::<Value>().await.unwrap();
    let duplicate = target
        .json(
            reqwest::Method::POST,
            "/admin/api/migration/import",
            json!({"previewId":duplicate_preview["previewId"]}),
        )
        .await;
    assert_eq!(duplicate.status(), 409);
    assert_eq!(
        duplicate.json::<Value>().await.unwrap()["error"]["code"],
        "ACCOUNT_ALREADY_EXISTS"
    );

    let resumed = source
        .request(
            reqwest::Method::POST,
            &format!("/admin/api/instances/{source_id}/resume"),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(resumed.status(), 200);
    assert_eq!(resumed.json::<Value>().await.unwrap()["resumed"], true);
    let logout = target
        .request(reqwest::Method::POST, "/admin/api/auth/logout")
        .send()
        .await
        .unwrap();
    assert_eq!(logout.status(), 200);
    assert_eq!(
        target
            .http
            .get(format!("{}/admin/api/instances", target.base))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );

    source_manager.close().await.unwrap();
    target_manager.close().await.unwrap();
    drop(source);
    drop(target);
    source_task.abort();
    target_task.abort();
    for (key, value) in [
        "TONG_BOT_ADMIN_USERNAME",
        "TONG_BOT_ADMIN_PASSWORD",
        "TONG_BOT_ADMIN_ORIGIN",
    ]
    .into_iter()
    .zip(previous)
    {
        unsafe {
            if let Some(value) = value {
                std::env::set_var(key, value);
            } else {
                std::env::remove_var(key);
            }
        }
    }
}
