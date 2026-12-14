use super::*;
use axum::{http::HeaderMap, response::IntoResponse};
use tracing_subscriber::util::SubscriberInitExt;

fn personal() -> Value {
    json!({"kind":"personal","quota":3,"used":1,"remaining":2,"any_account":false})
}

fn shared() -> Value {
    json!({"kind":"shared","quota":null,"used":null,"remaining":null,"any_account":true})
}

async fn upstream(headers: HeaderMap) -> axum::response::Response {
    let bearer = headers["authorization"].to_str().unwrap();
    let mut value = match bearer {
        "Bearer quota-fixture-personal" => personal(),
        "Bearer quota-fixture-shared" => shared(),
        "Bearer quota-fixture-old" => return (StatusCode::NOT_FOUND, "missing").into_response(),
        "Bearer quota-fixture-slow" => return std::future::pending().await,
        "Bearer quota-fixture-invalid" => json!({"kind":bearer,"any_account":false}),
        _ => return (StatusCode::UNAUTHORIZED, bearer.to_owned()).into_response(),
    };
    value["token"] = json!(bearer);
    value["bound_accounts"] = json!(["private-uin"]);
    Json(json!({"code":0,"message":bearer,"value":value})).into_response()
}

async fn read(request: reqwest::RequestBuilder) -> Value {
    let response = request.send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let text = response.text().await.unwrap();
    assert!(!text.contains("quota-fixture-") && !text.contains("private-uin"));
    serde_json::from_str(&text).unwrap()
}

#[tokio::test]
async fn saved_and_candidate_quotas_are_private_and_do_not_control_health() {
    let root = tempfile::tempdir().unwrap();
    let log_path = root.path().join("test.log");
    let _subscriber = tracing_subscriber::fmt()
        .with_writer(std::fs::File::create(&log_path).unwrap())
        .with_max_level(tracing::Level::DEBUG)
        .set_default();
    let http = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(12))
        .build()
        .unwrap();
    let (app, base, task) = launch(root.path()).await;
    let route = format!("{base}/admin/api/settings/sign/quota");
    assert_eq!(http.get(&route).send().await.unwrap().status(), 401);
    let setup = write(
        &http,
        &base,
        Method::POST,
        "/setup",
        "",
        "",
        json!({"username":"operator","password":uuid::Uuid::new_v4()}),
    )
    .send()
    .await
    .unwrap();
    let cookie = setup.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let session: Value = setup.json().await.unwrap();
    let csrf = session["csrf"].as_str().unwrap();
    let get_quota = || read(http.get(&route).header("cookie", &cookie));
    let send = |method, path, body| read(write(&http, &base, method, path, &cookie, csrf, body));
    let initial = get_quota().await;
    assert_eq!(initial["configured"], false);
    assert_eq!(initial.get("quota"), Some(&Value::Null));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let routes = Router::new()
        .route("/api/tong/v1/account/quota", get(upstream))
        .route(
            "/api/tong/v1/capabilities",
            get(|| async {
                Json(json!({"code":0,"value":{"profiles":[{
                    "profile":tong_runtime::core::PROFILE,"cold_signing":true,
                    "full_lifecycle":true,"transport":"/api/tong/v1/contexts"
                }]}}))
            }),
        );
    let signing = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let save = |kind: &str, revision| {
        send(
            Method::PUT,
            "/settings/sign",
            json!({"url":url,"token":format!("quota-fixture-{kind}"),"revision":revision}),
        )
    };
    save("personal", 0).await;
    let saved = get_quota().await;
    assert_eq!(saved["configured"], true);
    assert_eq!(saved["quota"], personal());
    assert!(saved.get("quotaError").is_none());
    let test = |body| send(Method::POST, "/settings/sign/test", body);
    let tested = test(json!({"url":url,"revision":1})).await;
    assert_eq!(tested["healthy"], true);
    assert_eq!(tested["profile"], tong_runtime::core::PROFILE);
    assert_eq!(tested["profiles"][0]["available"], true);
    assert_eq!(tested["quota"], personal());
    let candidate = test(json!({"url":url,"token":"quota-fixture-shared","revision":1})).await;
    assert_eq!(candidate["quota"], shared());
    assert_eq!(get_quota().await["quota"], personal());
    save("shared", 1).await;
    assert_eq!(get_quota().await["quota"], shared());
    for (revision, kind, code) in [
        (2, "old", "QUOTA_ENDPOINT_UNAVAILABLE"),
        (3, "invalid", "QUOTA_INVALID_RESPONSE"),
        (4, "denied", "QUOTA_UNAUTHORIZED"),
        (5, "slow", "QUOTA_TIMEOUT"),
    ] {
        save(kind, revision).await;
        let (saved, tested) =
            tokio::join!(get_quota(), test(json!({"url":url,"revision":revision+1})));
        assert_eq!(saved["configured"], true);
        assert_eq!(tested["healthy"], true);
        for result in [saved, tested] {
            assert_eq!(result.get("quota"), Some(&Value::Null));
            assert_eq!(result["quotaError"], code);
        }
    }
    let unused = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let offline = format!("http://{}", unused.local_addr().unwrap());
    drop(unused);
    send(
        Method::PUT,
        "/settings/sign",
        json!({"url":offline,"token":"quota-fixture-offline","revision":6}),
    )
    .await;
    assert_eq!(get_quota().await["quotaError"], "QUOTA_NETWORK_ERROR");
    read(
        http.get(format!("{base}/admin/api/logs"))
            .header("cookie", &cookie),
    )
    .await;
    let logs = std::fs::read_to_string(log_path).unwrap();
    assert!(!logs.is_empty() && !logs.contains("quota-fixture-"));
    app.close().await.unwrap();
    task.await.unwrap();
    signing.abort();
}
