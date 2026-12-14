use axum::{Json, Router, routing::get};
use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc, time::Duration};
use tong_server::{Config, open_client, router};

#[path = "setup/quota.rs"]
mod quota;

async fn launch(root: &Path) -> (Arc<tong_server::App>, String, tokio::task::JoinHandle<()>) {
    let app = open_client(Config {
        private_dir: root.join(".private/client"),
        ui_dir: root.join("ui"),
        log_messages: false,
        max_requests: 16,
    })
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let service = router(app.clone());
    let stop = app.stop.clone();
    let task = tokio::spawn(async move {
        axum::serve(listener, service)
            .with_graceful_shutdown(stop.cancelled_owned())
            .await
            .unwrap();
    });
    (app, base, task)
}
fn write(
    http: &Client,
    base: &str,
    method: Method,
    path: &str,
    cookie: &str,
    csrf: &str,
    body: Value,
) -> reqwest::RequestBuilder {
    http.request(method, format!("{base}/admin/api{path}"))
        .header("origin", base)
        .header("x-tong-admin", "1")
        .header("cookie", cookie)
        .header("x-csrf-token", csrf)
        .json(&body)
}
async fn login(http: &Client, base: &str, password: &str) -> (String, String) {
    let response = write(
        http,
        base,
        Method::POST,
        "/auth/login",
        "",
        "",
        json!({"username":"operator","password":password}),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(response.status(), 200);
    let cookie = response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let data: Value = response.json().await.unwrap();
    (cookie, data["csrf"].as_str().unwrap().to_owned())
}

#[tokio::test]
async fn music_settings_require_admin_and_survive_restart_with_revision_conflicts() {
    let root = tempfile::tempdir().unwrap();
    let http = Client::builder().no_proxy().build().unwrap();
    let (app, base, task) = launch(root.path()).await;
    let route = format!("{base}/admin/api/settings/music");
    assert_eq!(http.get(&route).send().await.unwrap().status(), 401);
    let password = "music-fixture-password";
    let response = write(
        &http,
        &base,
        Method::POST,
        "/setup",
        "",
        "",
        json!({"username":"operator","password":password}),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(response.status(), 200);
    let cookie = response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let data: Value = response.json().await.unwrap();
    let csrf = data["csrf"].as_str().unwrap();
    let initial: Value = http
        .get(&route)
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(initial["musicSignUrl"], "");
    assert_eq!(
        initial["defaultUrl"],
        "https://api-arksign.9e.nz:442/music_card/card?key=snowluma-wing-tong"
    );
    assert_eq!(initial["revision"], 0);
    let endpoint = "https://example.invalid:442/music_card/card?key=fixture%2Bkey";
    let save = json!({"musicSignUrl":format!("  {endpoint}  "),"revision":0});
    assert_eq!(
        write(
            &http,
            &base,
            Method::PUT,
            "/settings/music",
            &cookie,
            "",
            save.clone()
        )
        .send()
        .await
        .unwrap()
        .status(),
        403
    );
    let response = write(
        &http,
        &base,
        Method::PUT,
        "/settings/music",
        &cookie,
        csrf,
        save.clone(),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(response.status(), 200);
    let saved: Value = response.json().await.unwrap();
    assert_eq!(saved["musicSignUrl"], endpoint);
    assert_eq!(saved["revision"], 1);
    assert_eq!(
        write(
            &http,
            &base,
            Method::PUT,
            "/settings/music",
            &cookie,
            csrf,
            save
        )
        .send()
        .await
        .unwrap()
        .status(),
        409
    );
    assert_eq!(
        write(
            &http,
            &base,
            Method::PUT,
            "/settings/music",
            &cookie,
            csrf,
            json!({"musicSignUrl":"ftp://example.invalid","revision":1})
        )
        .send()
        .await
        .unwrap()
        .status(),
        422
    );
    app.close().await.unwrap();
    task.await.unwrap();
    drop(app);
    let (app, base, task) = launch(root.path()).await;
    let (cookie, csrf) = login(&http, &base, password).await;
    let restored: Value = http
        .get(format!("{base}/admin/api/settings/music"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    for field in ["musicSignUrl", "defaultUrl", "revision"] {
        assert_eq!(restored[field], saved[field]);
    }
    let reset = write(
        &http,
        &base,
        Method::PUT,
        "/settings/music",
        &cookie,
        &csrf,
        json!({"musicSignUrl":"","revision":1}),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(reset.status(), 200);
    let reset: Value = reset.json().await.unwrap();
    assert_eq!(reset["musicSignUrl"], "");
    assert_eq!(reset["revision"], 2);
    app.close().await.unwrap();
    task.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn linux_mac_admin_profiles_capability_gates_and_restart_do_not_create_signing_contexts() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let password = "synthetic".repeat(3);
    let root = tempfile::tempdir().unwrap();
    let http = Client::builder().no_proxy().build().unwrap();
    let mac_available = Arc::new(AtomicBool::new(true));
    let writes = Arc::new(AtomicUsize::new(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let sign_url = format!("http://{}", listener.local_addr().unwrap());
    let available = mac_available.clone();
    let unexpected = writes.clone();
    let sign_task = tokio::spawn(async move {
        let routes = Router::new()
            .route("/api/tong/v1/capabilities", get(move |headers: axum::http::HeaderMap| {
                let available = available.clone();
                async move {
                    assert_eq!(headers["authorization"], "Bearer fixture");
                    Json(json!({"code":0,"value":{"host_os":"linux","host_arch":"x86_64","profiles":[
                        {"profile":tong_runtime::core::PROFILE,"cold_signing":true,"full_lifecycle":true,"transport":"/api/tong/v1/contexts"},
                        {"profile":"macos-x64-7.0.3-54395","cold_signing":available.load(Ordering::SeqCst),"full_lifecycle":available.load(Ordering::SeqCst),"transport":"/api/tong/macos/v1/contexts","policy":"macos-fixed-no-hit-v1"}
                    ]}}))
                }
            }))
            .route("/api/tong/v1/account/quota", get(|| async { StatusCode::NOT_FOUND }))
            .fallback(move || {
                let writes = unexpected.clone();
                async move {
                    writes.fetch_add(1, Ordering::SeqCst);
                    StatusCode::NOT_FOUND
                }
            });
        axum::serve(listener, routes).await.unwrap();
    });
    let (app, base, task) = launch(root.path()).await;
    let response = write(
        &http,
        &base,
        Method::POST,
        "/setup",
        "",
        "",
        json!({"username":"operator","password":password}),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(response.status(), 200);
    let cookie = response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let value: Value = response.json().await.unwrap();
    let csrf = value["csrf"].as_str().unwrap();
    let config = json!({"url":sign_url,"token":"fixture","revision":0});
    let test = write(
        &http,
        &base,
        Method::POST,
        "/settings/sign/test",
        &cookie,
        csrf,
        config.clone(),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(test.status(), 200);
    let value: Value = test.json().await.unwrap();
    assert_eq!(value["profiles"][1]["available"], true);
    assert_eq!(value["healthy"], true);
    assert_eq!(value["quota"], Value::Null);
    assert_eq!(value["quotaError"], "QUOTA_ENDPOINT_UNAVAILABLE");
    assert_eq!(app.manager.as_ref().unwrap().records().await.len(), 0);
    assert_eq!(writes.load(Ordering::SeqCst), 0);
    assert_eq!(
        write(
            &http,
            &base,
            Method::PUT,
            "/settings/sign",
            &cookie,
            csrf,
            config
        )
        .send()
        .await
        .unwrap()
        .status(),
        200
    );
    let mut ids = Vec::new();
    let mut guids = Vec::new();
    for (profile, name) in [
        (tong_runtime::core::PROFILE, "Linux synthetic"),
        ("macos-x64-7.0.3-54395", "Mac synthetic"),
    ] {
        let created = write(
            &http,
            &base,
            Method::POST,
            "/instances",
            &cookie,
            csrf,
            json!({"displayName":name,"profile":profile,"deviceName":"Synthetic"}),
        )
        .send()
        .await
        .unwrap();
        let status = created.status();
        let value: Value = created.json().await.unwrap();
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["profile"], profile);
        assert_eq!(value["online"], false);
        assert_eq!(value["tokenReady"], false);
        let manager = app.manager.as_ref().unwrap();
        let record = manager
            .record_by_id(value["id"].as_str().unwrap().parse().unwrap())
            .await
            .unwrap();
        let store = tong_runtime::store::Store::acquire(&manager.root_for(&record)).unwrap();
        let device = tong_runtime::device::Device::load(&store).unwrap();
        if profile == tong_runtime::core::PROFILE {
            assert!(tong_runtime::core::signing::valid_device(&device.device_id));
        } else {
            assert!(device.device_id.is_empty());
        }
        assert_eq!(value["device"]["guidHex"], device.device_id);
        guids.push(device.device_id);
        ids.push(value["id"].as_str().unwrap().to_owned());
    }
    // The first Mac login persists an SDK GUID after the initial snapshot was cached.
    // Exercise the actual binding path without contacting a signer or QQ.
    {
        let manager = app.manager.as_ref().unwrap();
        let record = manager.record_by_id(ids[1].parse().unwrap()).await.unwrap();
        let store = tong_runtime::store::Store::acquire(&manager.root_for(&record)).unwrap();
        let mut device = tong_runtime::device::Device::load(&store).unwrap();
        guids[1] = "0123456789abcdef0123456789abcdef".into();
        device.bind_sdk_guid(&store, &guids[1]).unwrap();
    }
    assert_eq!(
        http.get(format!("{base}/admin/api/instances"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let response = http
        .get(format!("{base}/admin/api/instances"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let rows: Value = response.json().await.unwrap();
    for (i, guid) in guids.iter().enumerate() {
        assert_eq!(rows[i]["device"]["guidHex"], *guid);
        assert_ne!(rows[i]["device"]["signDeviceId"], *guid);
    }
    mac_available.store(false, Ordering::SeqCst);
    let rejected = write(
        &http,
        &base,
        Method::POST,
        "/instances",
        &cookie,
        csrf,
        json!({"displayName":"unsupported","profile":"macos-x64-7.0.3-54395"}),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(rejected.status(), 503);
    assert!(
        rejected
            .text()
            .await
            .unwrap()
            .contains("SIGN_PROFILE_UNAVAILABLE")
    );
    assert_eq!(
        write(
            &http,
            &base,
            Method::PATCH,
            &format!("/instances/{}", ids[1]),
            &cookie,
            csrf,
            json!({"profile":tong_runtime::core::PROFILE})
        )
        .send()
        .await
        .unwrap()
        .status(),
        400
    );
    app.close().await.unwrap();
    task.await.unwrap();
    drop(app);
    let (app, base, task) = launch(root.path()).await;
    let (cookie, _) = login(&http, &base, &password).await;
    let response = http
        .get(format!("{base}/admin/api/instances"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    let rows: Value = response.json().await.unwrap();
    assert_eq!(rows[0]["profile"], tong_runtime::core::PROFILE);
    assert_eq!(rows[1]["profile"], "macos-x64-7.0.3-54395");
    assert_eq!(rows[1]["online"], false);
    for (i, guid) in guids.iter().enumerate() {
        assert_eq!(rows[i]["device"]["guidHex"], *guid);
    }
    assert_eq!(writes.load(Ordering::SeqCst), 0);
    app.close().await.unwrap();
    task.await.unwrap();
    sign_task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn first_run_auth_signing_and_restart_are_durable_and_private() {
    let root = tempfile::tempdir().unwrap();
    let http = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(40))
        .build()
        .unwrap();
    let (app, base, task) = launch(root.path()).await;
    let session: Value = http
        .get(format!("{base}/admin/api/session"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(session["authenticated"], false);
    assert_eq!(session["initialized"], false);
    assert_eq!(
        http.get(format!("{base}/admin/api/settings/sign"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let init = json!({"username":"operator","password":"setup-test-password-123"});
    let cross = http
        .post(format!("{base}/admin/api/setup"))
        .header("origin", "https://evil.invalid")
        .header("x-tong-admin", "1")
        .json(&init)
        .send()
        .await
        .unwrap();
    assert_eq!(cross.status(), 403);
    let weak = write(
        &http,
        &base,
        Method::POST,
        "/setup",
        "",
        "",
        json!({"username":"operator","password":"short"}),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(weak.status(), 422);
    let (a, b) = tokio::join!(
        write(&http, &base, Method::POST, "/setup", "", "", init.clone()).send(),
        write(&http, &base, Method::POST, "/setup", "", "", init).send()
    );
    let a = a.unwrap();
    let b = b.unwrap();
    let mut statuses = [a.status().as_u16(), b.status().as_u16()];
    statuses.sort();
    assert_eq!(statuses, [200, 409]);
    let winner = if a.status().is_success() { a } else { b };
    let cookie = winner.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let created: Value = winner.json().await.unwrap();
    assert_eq!(created["initialized"], true);
    assert_eq!(created["username"], "operator");
    let csrf = created["csrf"].as_str().unwrap().to_owned();
    let session: Value = http
        .get(format!("{base}/admin/api/session"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        session["authenticated"], true,
        "setup must establish a session without a login request"
    );
    let saved = std::fs::read_to_string(root.path().join(".private/client/admin.json")).unwrap();
    assert!(!saved.contains("setup-test-password"));
    let unsigned = json!({"url":"http://127.0.0.1:9","token":"synthetic-sign-token-1234567890123456","revision":0});
    assert_eq!(
        write(
            &http,
            &base,
            Method::PUT,
            "/settings/sign",
            &cookie,
            "",
            unsigned.clone()
        )
        .send()
        .await
        .unwrap()
        .status(),
        403
    );
    let fixture = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let sign_url = format!("http://{}", fixture.local_addr().unwrap());
    let signing = tokio::spawn(async move {
        axum::serve(
            fixture,
            Router::new().route(
                "/api/tong/v1/capabilities",
                get(|| async {
                    Json(
                        json!({"code":0,"value":{"profiles":[{"profile":tong_runtime::core::PROFILE,"cold_signing":true,"full_lifecycle":true,"transport":"/api/tong/v1/contexts"}]}}),
                    )
                }),
            ),
        )
        .await
        .unwrap();
    });
    let config = json!({"url":format!("{sign_url}/api/"),"token":"synthetic-sign-token-1234567890123456","revision":0});
    let mut old = config.clone();
    old["protocol"] = json!("unsupported-v1");
    for (method, path) in [
        (Method::PUT, "/settings/sign"),
        (Method::POST, "/settings/sign/test"),
    ] {
        let rejected = write(&http, &base, method, path, &cookie, &csrf, old.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(rejected.status(), 422);
        assert!(
            rejected
                .text()
                .await
                .unwrap()
                .contains("SIGN_PROTOCOL_REMOVED")
        );
    }
    let tested = write(
        &http,
        &base,
        Method::POST,
        "/settings/sign/test",
        &cookie,
        &csrf,
        config.clone(),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(tested.status(), 200, "{}", tested.text().await.unwrap());
    assert!(
        !root.path().join(".private/client/sign.json").exists(),
        "test must not save"
    );
    let response = write(
        &http,
        &base,
        Method::PUT,
        "/settings/sign",
        &cookie,
        &csrf,
        config.clone(),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(response.status(), 200);
    let value: Value = response.json().await.unwrap();
    assert_eq!(value["url"], sign_url);
    assert_eq!(value["revision"], 1);
    assert_eq!(value["hasToken"], true);
    assert!(value.get("token").is_none());
    assert!(value.get("protocol").is_none());
    let saved: Value = serde_json::from_slice(
        &std::fs::read(root.path().join(".private/client/sign.json")).unwrap(),
    )
    .unwrap();
    assert!(saved.get("protocol").is_none());
    assert!(!value.to_string().contains("synthetic-sign"));
    assert_eq!(
        write(
            &http,
            &base,
            Method::PUT,
            "/settings/sign",
            &cookie,
            &csrf,
            config
        )
        .send()
        .await
        .unwrap()
        .status(),
        409
    );
    let preserve = json!({"url":sign_url,"revision":1});
    assert_eq!(
        write(
            &http,
            &base,
            Method::PUT,
            "/settings/sign",
            &cookie,
            &csrf,
            preserve
        )
        .send()
        .await
        .unwrap()
        .status(),
        200
    );
    let changed = json!({"url":"http://127.0.0.1:9","revision":2});
    assert_eq!(
        write(
            &http,
            &base,
            Method::PUT,
            "/settings/sign",
            &cookie,
            &csrf,
            changed
        )
        .send()
        .await
        .unwrap()
        .status(),
        422
    );
    let invalid =
        json!({"url":"http://127.0.0.1:9?token=private","token":"test-token","revision":2});
    assert_eq!(
        write(
            &http,
            &base,
            Method::PUT,
            "/settings/sign",
            &cookie,
            &csrf,
            invalid
        )
        .send()
        .await
        .unwrap()
        .status(),
        422
    );
    app.close().await.unwrap();
    task.await.unwrap();
    drop(app);
    let (app, base, task) = launch(root.path()).await;
    let (cookie, csrf) = login(&http, &base, "setup-test-password-123").await;
    let settings: Value = http
        .get(format!("{base}/admin/api/settings/sign"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(settings["url"], sign_url);
    assert_eq!(settings["revision"], 2);
    assert!(settings.get("token").is_none());
    assert!(settings.get("protocol").is_none());
    assert!(
        app.manager
            .as_ref()
            .unwrap()
            .endpoint
            .read()
            .await
            .is_some()
    );
    assert_eq!(
        write(
            &http,
            &base,
            Method::POST,
            "/setup",
            "",
            "",
            json!({"username":"intruder","password":"another-password-123"})
        )
        .send()
        .await
        .unwrap()
        .status(),
        409
    );
    let response = write(&http,&base,Method::POST,"/auth/password",&cookie,&csrf,json!({"currentPassword":"setup-test-password-123","newPassword":"replacement-password-456"})).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        http.get(format!("{base}/admin/api/settings/sign"))
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        write(
            &http,
            &base,
            Method::POST,
            "/auth/login",
            "",
            "",
            json!({"username":"operator","password":"setup-test-password-123"})
        )
        .send()
        .await
        .unwrap()
        .status(),
        401
    );
    login(&http, &base, "replacement-password-456").await;
    app.close().await.unwrap();
    task.await.unwrap();
    signing.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn signing_health_is_nonblocking_shared_and_discards_old_revisions() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let root = tempfile::tempdir().unwrap();
    let (app, base, task) = launch(root.path()).await;
    let http = Client::builder().no_proxy().build().unwrap();
    let response = write(
        &http,
        &base,
        Method::POST,
        "/setup",
        "",
        "",
        json!({"username":"operator","password":"health-test-password-long"}),
    )
    .send()
    .await
    .unwrap();
    let cookie = response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let created: Value = response.json().await.unwrap();
    let csrf = created["csrf"].as_str().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(tokio::sync::Notify::new());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let signing = {
        let calls = calls.clone();
        let release = release.clone();
        tokio::spawn(async move {
            axum::serve(listener, Router::new().route("/api/tong/v1/capabilities", get(move || {
                let calls = calls.clone(); let release = release.clone();
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    release.notified().await;
                    Json(json!({"code":0,"value":{"profiles":[{"profile":tong_runtime::core::PROFILE,"cold_signing":true,"full_lifecycle":true,"transport":"/api/tong/v1/contexts"}]}}))
                }
            }))).await.unwrap();
        })
    };
    let save = |url: String, revision: u64| {
        write(
            &http,
            &base,
            Method::PUT,
            "/settings/sign",
            &cookie,
            csrf,
            json!({"url":url,"token":"fixture-key","revision":revision}),
        )
    };
    assert_eq!(save(url.clone(), 0).send().await.unwrap().status(), 200);
    let health = || {
        http.get(format!("{base}/admin/api/sign/status"))
            .header("cookie", &cookie)
            .send()
    };
    // The signing fixture is blocked: every status response must still finish.
    for _ in 0..8 {
        let response = tokio::time::timeout(Duration::from_millis(500), health())
            .await
            .unwrap()
            .unwrap();
        let data: Value = response.json().await.unwrap();
        assert_eq!(data["state"], "checking");
        assert_eq!(data["error"], Value::Null);
    }
    tokio::time::timeout(Duration::from_secs(2), async {
        while calls.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let data: Value = health().await.unwrap().json().await.unwrap();
            if data["state"] == "healthy" {
                assert!(data["checkedAt"].is_number());
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    for _ in 0..4 {
        health().await.unwrap();
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1, "fresh results are cached");
    tokio::time::sleep(Duration::from_millis(15_050)).await;
    for _ in 0..4 {
        let data: Value = health().await.unwrap().json().await.unwrap();
        assert_eq!(
            data["state"], "checking",
            "expired results start a shared refresh"
        );
    }
    tokio::time::timeout(Duration::from_secs(2), async {
        while calls.load(Ordering::SeqCst) < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let data: Value = health().await.unwrap().json().await.unwrap();
            if data["state"] == "healthy" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(save(url, 1).send().await.unwrap().status(), 200);
    health().await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while calls.load(Ordering::SeqCst) < 3 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        save("http://127.0.0.1:9".into(), 2)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let data: Value = health().await.unwrap().json().await.unwrap();
            assert_ne!(
                data["state"], "healthy",
                "old successful probe cannot replace new configuration"
            );
            if data["state"] == "unhealthy" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    app.close().await.unwrap();
    task.await.unwrap();
    signing.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn signing_errors_and_timeouts_leave_the_console_available() {
    let root = tempfile::tempdir().unwrap();
    let (app, base, task) = launch(root.path()).await;
    let http = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap();
    let response = write(
        &http,
        &base,
        Method::POST,
        "/setup",
        "",
        "",
        json!({"username":"operator","password":"timeout-test-password-long"}),
    )
    .send()
    .await
    .unwrap();
    let cookie = response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let created: Value = response.json().await.unwrap();
    let csrf = created["csrf"].as_str().unwrap();
    let health = || {
        http.get(format!("{base}/admin/api/sign/status"))
            .header("cookie", &cookie)
            .send()
    };
    let initial: Value = health().await.unwrap().json().await.unwrap();
    assert_eq!(initial["state"], "unconfigured");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let signing = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new().route(
                "/api/tong/v1/capabilities",
                get(|headers: axum::http::HeaderMap| async move {
                    if headers.get("authorization").and_then(|v| v.to_str().ok())
                        == Some("Bearer wrong-key")
                    {
                        return (
                            StatusCode::UNAUTHORIZED,
                            Json(json!({"code":"UNAUTHORIZED"})),
                        );
                    }
                    std::future::pending::<()>().await;
                    unreachable!()
                }),
            ),
        )
        .await
        .unwrap();
    });
    let wrong: Value = write(
        &http,
        &base,
        Method::POST,
        "/settings/sign/test",
        &cookie,
        csrf,
        json!({"url":url,"token":"wrong-key","revision":0}),
    )
    .send()
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(wrong["error"]["code"], "SIGNING_UNAUTHORIZED");
    let config = json!({"url":url,"token":"blocked-key","revision":0});
    assert_eq!(
        write(
            &http,
            &base,
            Method::PUT,
            "/settings/sign",
            &cookie,
            csrf,
            config
        )
        .send()
        .await
        .unwrap()
        .status(),
        200
    );
    let started = std::time::Instant::now();
    let checking: Value = health().await.unwrap().json().await.unwrap();
    assert_eq!(checking["state"], "checking");
    let test = write(
        &http,
        &base,
        Method::POST,
        "/settings/sign/test",
        &cookie,
        csrf,
        json!({"url":url,"token":"blocked-key","revision":1}),
    );
    let (tested, available) = tokio::join!(test.send(), async {
        // Ordinary panel reads complete while both probes are waiting.
        let read = http
            .get(format!("{base}/admin/api/instances"))
            .header("cookie", &cookie)
            .send();
        tokio::time::timeout(Duration::from_millis(500), read)
            .await
            .unwrap()
            .unwrap()
    });
    assert_eq!(available.status(), 200);
    let tested = tested.unwrap();
    assert_eq!(tested.status(), 504);
    assert_eq!(
        tested.json::<Value>().await.unwrap()["error"]["code"],
        "SIGNING_SERVER_TIMEOUT"
    );
    assert!(started.elapsed() < Duration::from_secs(13));
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let data: Value = health().await.unwrap().json().await.unwrap();
            if data["state"] == "unhealthy" {
                assert_eq!(data["error"], "SIGNING_SERVER_TIMEOUT");
                assert!(data["checkedAt"].is_number());
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    app.close().await.unwrap();
    task.await.unwrap();
    signing.abort();
}
