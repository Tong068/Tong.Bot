use super::*;
use crate::{Config, open_client};

async fn fixture_online(app: &Arc<App>, record: &Record) {
    configure(
        app,
        record.clone(),
        read_settings(app, record).unwrap(),
        Some(1),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn configuration_failure_restores_bound_listener_and_preserves_token() {
    const ADMIN: &str = "onebot-admin";
    const PASSWORD: &str = "synthetic-onebot-admin-password";
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = open_client(Config {
        private_dir: temp.path().join(".private/onebot"),
        ui_dir: temp.path().join("web"),
        log_messages: false,
        max_requests: 32,
    })
    .unwrap();
    // Transport/contract fixture: drive readiness explicitly below; it has no QQ session.
    let watcher = app.adapters.watcher.lock().unwrap().take().unwrap();
    watcher.abort();
    let _ = watcher.await;
    let instance = app
        .manager
        .as_ref()
        .unwrap()
        .add("12345678".into(), "fixture".into(), "test-kernel")
        .await
        .unwrap();
    let stop = app.stop.clone();
    let router = crate::router(app.clone());
    let server = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(stop.cancelled_owned())
            .await
            .unwrap()
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let login = client
        .post(format!("{base}/admin/api/setup"))
        .header("Origin", &base)
        .header("X-Tong-Admin", "1")
        .json(&json!({"username":ADMIN,"password":PASSWORD}))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), 200);
    let cookie = login.headers()[reqwest::header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let csrf = login.json::<Value>().await.unwrap()["csrf"]
        .as_str()
        .unwrap()
        .to_owned();
    let token = Uuid::new_v4().simple().to_string();
    let mut port_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    while port_listener.local_addr().unwrap().port() < 1024 {
        drop(port_listener);
        port_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    }
    let port = port_listener.local_addr().unwrap().port();
    drop(port_listener);
    let request = |method: reqwest::Method, path: &str| {
        client
            .request(method, format!("{base}{path}"))
            .header("Origin", &base)
            .header("X-Tong-Admin", "1")
            .header("X-CSRF-Token", &csrf)
            .header(reqwest::header::COOKIE, &cookie)
    };
    let catalog_response = request(reqwest::Method::GET, "/admin/api/catalog")
        .send()
        .await
        .unwrap();
    assert_eq!(catalog_response.status(), 200);
    let catalog = catalog_response.json::<Vec<Value>>().await.unwrap();
    assert_eq!(json!(catalog), crate::onebot_catalog()["actions"]);
    if let Some(path) = std::env::var_os("TONG_TEST_CATALOG_EXPORT") {
        // Only public contracts; never export the fixture's auth/session data.
        std::fs::write(path, serde_json::to_vec_pretty(&catalog).unwrap()).unwrap();
    }
    assert_eq!(catalog.len(), 223);
    assert_eq!(
        catalog
            .iter()
            .map(|action| 1 + action["aliases"].as_array().unwrap().len())
            .sum::<usize>(),
        231
    );
    let partial: Vec<_> = catalog
        .iter()
        .filter(|action| action["coverage"] == "部分支持")
        .collect();
    assert_eq!(partial.len(), 3);
    assert_eq!(
        partial
            .iter()
            .map(|action| 1 + action["aliases"].as_array().unwrap().len())
            .sum::<usize>(),
        3
    );
    let action = |name: &str| {
        catalog
            .iter()
            .find(|action| action["name"] == name)
            .unwrap()
    };
    for name in [
        "get_login_info",
        "get_profile_like",
        "get_group_info",
        "get_group_info_ex",
        "get_group_detail_info",
        "send_packet",
        "send_flash_msg",
        "get_stranger_info",
        "get_msg",
        "get_group_msg_history",
        "get_friend_msg_history",
        "get_group_system_msg",
        "get_group_ignored_notifies",
        "get_group_ignore_add_request",
        "download_file_stream",
        "download_file_image_stream",
        "download_file_record_stream",
        "set_group_add_request",
        "recall_poke",
        "get_recent_contact",
        "get_msg_emoji_likes",
        "get_qzone_feeds",
        "create_collection",
        "fetch_ptt_text",
        "set_group_anonymous",
        "set_group_anonymous_ban",
        "_set_model_show",
        "set_qzone_msg_right",
        "send_msg",
        "send_private_msg",
        "send_group_msg",
        "upload_forward_msg",
        "forward_friend_single_msg",
        "forward_group_single_msg",
        "send_forward_msg",
        "send_group_forward_msg",
        "send_private_forward_msg",
        "get_forward_msg",
        ".handle_quick_operation",
    ] {
        assert_eq!(action(name)["coverage"], "已实现", "{name}");
        assert!(
            !action(name)["reason"].as_str().unwrap().is_empty(),
            "keep operating conditions for {name}"
        );
    }
    assert_eq!(
        action("set_group_anonymous")["params"][0]["name"],
        "group_id"
    );
    assert_eq!(action("_set_model_show")["params"][0]["name"], "model");
    assert_eq!(
        action("get_group_system_msg")["returnsSchema"]["oneOf"][0]["items"]["properties"]["next_cursor"]
            ["type"],
        "object"
    );
    let mut input = json!({
        "name":"synthetic-http","instanceId":instance.to_string(),"kind":"http_api",
        "enabled":true,"host":"127.0.0.1","port":port,"url":"",
        "accessToken":token,"httpSecret":"","heartbeatSeconds":15,
        "reconnectSeconds":3,"requestTimeoutSeconds":15,"reportSelfMessage":true
    });
    let created = request(reqwest::Method::POST, "/admin/api/onebot/connections")
        .json(&input)
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), 200);
    let created = created.json::<Value>().await.unwrap();
    assert_eq!(created["status"]["state"], "waiting_login");
    assert!(
        tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_err()
    );
    let record = app.manager().unwrap().record_by_id(instance).await.unwrap();
    fixture_online(&app, &record).await;
    assert_eq!(created["hasAccessToken"], true);
    assert!(!created.to_string().contains(&token));
    let id = created["id"].as_str().unwrap();

    // This account has a generated fixture device and no QQ login. All requests
    // below stay on the isolated loopback adapter and cannot send real packets.
    let api = format!("http://127.0.0.1:{port}/");
    assert_eq!(
        client
            .post(&api)
            .json(&json!({"action":"get_status"}))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    for doc in &catalog {
        if doc["coverage"] != "部分支持" && doc["aliases"].as_array().unwrap().is_empty() {
            continue;
        }
        for params in [Value::Null, json!({})] {
            let invoke = |name: &str| {
                client
                    .post(&api)
                    .bearer_auth(&token)
                    .json(&json!({"action":name,"params":params,"echo":{"fixture":[1,"x",null]}}))
            };
            let canonical = invoke(doc["name"].as_str().unwrap()).send().await.unwrap();
            // Streaming actions have a separate framing contract tested below.
            if doc["stream"] == true {
                continue;
            }
            let canonical = canonical.json::<Value>().await.unwrap();
            assert_eq!(canonical["status"], "failed", "{}", doc["name"]);
            assert_eq!(canonical["echo"], json!({"fixture":[1,"x",null]}));
            for alias in doc["aliases"].as_array().unwrap() {
                let actual = invoke(alias.as_str().unwrap())
                    .send()
                    .await
                    .unwrap()
                    .json::<Value>()
                    .await
                    .unwrap();
                assert_eq!(actual, canonical, "{alias}");
            }
        }
    }
    for name in [
        "get_group_system_msg",
        "get_group_ignored_notifies",
        "get_group_ignore_add_request",
    ] {
        let result=client.post(&api).bearer_auth(&token).json(&json!({"action":name,"params":{"cursor":{"normal":null,"filtered":null,"cards":null},"with_metadata":true}})).send().await.unwrap().json::<Value>().await.unwrap();
        assert_eq!(result["status"], "ok", "{name}");
        assert_eq!(result["data"]["requests"], json!([]));
        assert_eq!(result["data"]["has_more"], false);
    }
    let boundary_cases = [
        (
            "set_group_anonymous",
            json!({"group_id":42,"enable":null}),
            "INVALID_PARAMS",
        ),
        (
            "set_group_anonymous_ban",
            json!({"group_id":42,"flag":"a|b","anonymous_flag":"c|b"}),
            "INVALID_PARAMS",
        ),
        ("_set_model_show", json!({"model":""}), "INVALID_PARAMS"),
        (
            "send_msg",
            json!({"message_type":"other","message":"fixture"}),
            "INVALID_PARAMS",
        ),
        (
            "send_private_msg",
            json!({"message_type":"group","user_id":42,"message":"fixture"}),
            "INVALID_PARAMS",
        ),
        (
            "send_group_msg",
            json!({"message_type":"private","group_id":42,"message":"fixture"}),
            "INVALID_PARAMS",
        ),
        (
            "get_msg",
            json!({"message_id":1,"message_seq":2,"group_id":42}),
            "INVALID_PARAMS",
        ),
        ("get_stranger_info", json!({"user_id":0}), "INVALID_PARAMS"),
        ("get_group_info", json!({"group_id":0}), "INVALID_PARAMS"),
        ("get_group_info_ex", json!({"group_id":0}), "INVALID_PARAMS"),
        (
            "get_group_detail_info",
            json!({"group_id":0}),
            "INVALID_PARAMS",
        ),
        (
            "get_group_member_info",
            json!({"group_id":42,"user_id":0}),
            "INVALID_PARAMS",
        ),
        (
            "get_group_system_msg",
            json!({"count":101}),
            "INVALID_PARAMS",
        ),
        (
            "set_group_add_request",
            json!({"flag":"1","type":"invite","sub_type":"add"}),
            "INVALID_PARAMS",
        ),
        ("recall_poke", json!({"poke_id":"bad"}), "INVALID_PARAMS"),
        (
            "get_group_msg_history",
            json!({"group_id":42,"count":0,"reverse_order":"bad"}),
            "INVALID_PARAMS",
        ),
        (
            "get_friend_msg_history",
            json!({"user_id":42,"count":0,"reverse_order":"bad"}),
            "INVALID_PARAMS",
        ),
        (
            "get_group_ignored_notifies",
            json!({"cursor":{"normal":1.5}}),
            "INVALID_PARAMS",
        ),
        (
            "get_group_ignore_add_request",
            json!({"cursor":{"unknown":1}}),
            "INVALID_PARAMS",
        ),
        (
            "get_profile_like",
            json!({"start":4294967295u64,"count":1}),
            "PROFILE_LIKE_COUNT_LIMIT",
        ),
        (
            "get_recent_contact",
            json!({"count":0,"local_only":true,"no_cache":true}),
            "INVALID_PARAMS",
        ),
        (
            "send_packet",
            json!({"cmd":"wtlogin.login","rsp":false}),
            "SSO_LIFECYCLE_COMMAND",
        ),
        (
            ".send_packet",
            json!({"cmd":"wtlogin.login","rsp":false}),
            "SSO_LIFECYCLE_COMMAND",
        ),
        (
            "create_collection",
            json!({"type":"unsupported"}),
            "INVALID_PARAMS",
        ),
        ("get_qzone_feeds", json!({"count":51}), "INVALID_PARAMS"),
        (
            "send_qzone_msg",
            json!({"content":"fixture","images":[7]}),
            "INVALID_PARAMS",
        ),
        (
            "set_qzone_msg_right",
            json!({"tid":"fixture","ugc_right":16,"target_uins":[0]}),
            "INVALID_PARAMS",
        ),
        (
            "comment_qzone",
            json!({"tid":"fixture","content":"fixture","comment_id":"x"}),
            "INVALID_PARAMS",
        ),
        (
            "send_flash_msg",
            json!({"fileset_id":"fixture","group_id":42,"user_id":43}),
            "INVALID_PARAMS",
        ),
        (
            ".handle_quick_operation",
            json!({"context":{"self_id":12345678,"post_type":"request","request_type":"friend"},"operation":{"remark":"must-not-ignore"}}),
            "INVALID_PARAMS",
        ),
        (
            ".handle_quick_operation_async",
            json!({"context":{"self_id":12345678,"post_type":"request","request_type":"friend"},"operation":{"remark":"must-not-ignore"}}),
            "INVALID_PARAMS",
        ),
    ];
    for (name, params, code) in boundary_cases {
        let result = client
            .post(&api)
            .bearer_auth(&token)
            .json(&json!({"action":name,"params":params}))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(result["status"], "failed", "{name}");
        assert_eq!(result["wording"], code, "{name}");
        assert_ne!(result["delivery"], "server-accepted", "{name}");
    }
    let media_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let media_url = format!("http://{}/fixture", media_listener.local_addr().unwrap());
    let media_server = tokio::spawn(async move {
        axum::serve(
            media_listener,
            axum::Router::new().route(
                "/fixture",
                axum::routing::get(|| async { "synthetic-stream" }),
            ),
        )
        .await
        .unwrap()
    });
    for name in [
        "download_file_stream",
        "download_file_image_stream",
        "download_file_record_stream",
    ] {
        use sha2::Digest;
        for correct in [true, false] {
            let hash = hex::encode(sha2::Sha256::digest(if correct {
                b"synthetic-stream".as_slice()
            } else {
                b"wrong".as_slice()
            }));
            let response=client.post(&api).bearer_auth(&token).json(&json!({"action":name,"params":{"file":media_url,"chunk_size":3,"expected_sha256":hash}})).send().await.unwrap().text().await.unwrap();
            let frames: Vec<Value> = response
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(frames[0]["data"]["file_size_known"], true);
            let last = frames.last().unwrap();
            if correct {
                assert_eq!(last["data"]["total_bytes"], 16);
                assert_eq!(last["data"]["total_chunks"], 6);
            } else {
                assert_eq!(last["wording"], "MEDIA_INTEGRITY_FAILED");
                assert_eq!(last["data"]["type"], "error");
            }
        }
    }
    media_server.abort();
    for name in [
        "download_file_stream",
        "download_file_image_stream",
        "download_file_record_stream",
    ] {
        for size in [0, 262145] {
            let body = client
                .post(&api)
                .bearer_auth(&token)
                .json(&json!({"action":name,"params":{"chunk_size":size},"echo":7}))
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap();
            let frame: Value = serde_json::from_str(body.trim()).unwrap();
            assert_eq!(frame["retcode"], 1400);
            assert_eq!(frame["data"]["type"], "error");
            assert_eq!(frame["echo"], 7);
        }
    }
    let empty_recent = client
        .post(&api)
        .bearer_auth(&token)
        .json(&json!({"action":"get_recent_contact","params":{"count":0}}))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(empty_recent["status"], "ok");
    assert_eq!(empty_recent["data"], json!([]));
    for (params, scope) in [
        (json!({"count":0,"with_metadata":true}), "not_queried"),
        (
            json!({"count":10,"local_only":true,"with_metadata":true}),
            "owner_local_index",
        ),
    ] {
        let result = client
            .post(&api)
            .bearer_auth(&token)
            .json(&json!({"action":"get_recent_contact","params":params}))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(result["status"], "ok");
        assert_eq!(
            result["data"],
            json!({"contacts":[],"scope":scope,"snapshot_available":false,"sync_unsupported_entries":null,"sync_skipped":null})
        );
    }
    for (name, params, code) in [
        (
            "get_recent_contact",
            json!({"count":0,"with_metadata":"invalid"}),
            "INVALID_PARAMS",
        ),
        (
            "get_profile_like",
            json!({"count":101}),
            "PROFILE_LIKE_COUNT_LIMIT",
        ),
    ] {
        let result = client
            .post(&api)
            .bearer_auth(&token)
            .json(&json!({"action":name,"params":params}))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(result["status"], "failed");
        assert_eq!(result["wording"], code);
    }

    let manager = app.manager.as_ref().unwrap();
    let record = manager.record_by_id(instance).await.unwrap();
    let root = manager.root_for(&record);
    let indexed=tong_runtime::messages::insert(&root,"partial-fixture",json!({"message_type":"private","user_id":42,"self_id":12345678,"time":100,"message":[{"type":"text","data":{"text":"fixture"}}]}),42).unwrap().unwrap();
    let message_id = indexed["message_id"].clone();
    for (params, code) in [
        (json!({"message_id":message_id,"user_id":42}), None),
        (json!({"message_id":message_id,"user_id":"42"}), None),
        (
            json!({"message_id":message_id,"user_id":43}),
            Some("MESSAGE_TARGET_MISMATCH"),
        ),
        (
            json!({"message_id":message_id,"group_id":42}),
            Some("MESSAGE_TARGET_MISMATCH"),
        ),
        (
            json!({"message_id":message_id,"user_id":42,"group_id":42}),
            Some("INVALID_PARAMS"),
        ),
        (
            json!({"message_id":message_id,"user_id":0}),
            Some("INVALID_PARAMS"),
        ),
    ] {
        let response = client
            .post(&api)
            .bearer_auth(&token)
            .json(&json!({"action":"get_msg","params":params}))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        if let Some(code) = code {
            assert_eq!(response["wording"], code);
        } else {
            assert_eq!(response["status"], "ok");
            assert_eq!(response["data"]["message_id"], message_id);
        }
    }
    for name in [
        "fetch_ptt_text",
        "get_ptt_text",
        "get_record_text",
        "get_msg_emoji_likes",
    ] {
        let result = client
            .post(&api)
            .bearer_auth(&token)
            .json(&json!({"action":name,"params":{"message_id":message_id}}))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(
            result["wording"],
            if name == "get_msg_emoji_likes" {
                "GROUP_MESSAGE_REQUIRED"
            } else {
                "PTT_MESSAGE_NOT_UNIQUE"
            },
            "{name}"
        );
    }
    for name in [
        "send_forward_msg",
        "send_private_forward_msg",
        "send_group_forward_msg",
        "upload_forward_msg",
        "upload_foward_msg",
    ] {
        let params = json!({"group_id":42,"user_id":43,"messages":[{"type":"node","data":{"user_id":42,"content":"fixture","time":-1}}]});
        let result = client
            .post(&api)
            .bearer_auth(&token)
            .json(&json!({"action":name,"params":params}))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(result["status"], "failed", "{name}");
        assert_eq!(result["wording"], "INVALID_PARAMS", "{name}");
    }
    for name in ["forward_group_single_msg", "forward_friend_single_msg"] {
        let params = if name == "forward_group_single_msg" {
            json!({"group_id":42,"message_type":"private","message_id":message_id})
        } else {
            json!({"user_id":42,"message_type":"group","message_id":message_id})
        };
        let result = client
            .post(&api)
            .bearer_auth(&token)
            .json(&json!({"action":name,"params":params}))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(result["wording"], "INVALID_PARAMS", "{name}");
    }
    let result = client
        .post(&api)
        .bearer_auth(&token)
        .json(&json!({"action":"get_forward_msg","params":{"message_id":message_id}}))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(result["wording"], "FORWARD_RESOURCE_MISSING");
    for name in ["get_group_msg_history", "get_friend_msg_history"] {
        let result = client
            .post(&api)
            .bearer_auth(&token)
            .json(&json!({"action":name,"params":{"group_id":42,"user_id":42,"count":0}}))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(result["data"]["source"], "not_queried");
        assert_eq!(result["data"]["partial"], false);
    }
    let occupied = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let occupied_port = occupied.local_addr().unwrap().port();
    input["port"] = json!(occupied_port);
    input["revision"] = created["revision"].clone();
    let mut unavailable = read_settings(&app, &record).unwrap();
    unavailable.get_mut(id).unwrap().http_listen = Some(occupied.local_addr().unwrap());
    let error = configure(&app, record.clone(), unavailable, Some(1))
        .await
        .unwrap_err();
    assert_eq!(error.0, "ONEBOT_BIND_FAILED");
    assert_eq!(
        read_settings(&app, &record).unwrap()[id]
            .http_listen
            .unwrap()
            .port(),
        port
    );
    let restored = request(reqwest::Method::GET, "/admin/api/onebot/connections")
        .send()
        .await
        .unwrap()
        .json::<Vec<Value>>()
        .await
        .unwrap();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0]["port"], port);
    assert_eq!(restored[0]["revision"], created["revision"]);
    drop(occupied);

    // No token, a one-character token, and a token beyond the former upper
    // bound must work through both real loopback listeners.
    use tokio_tungstenite::tungstenite::{Error as WsError, client::IntoClientRequest};
    let ws_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_port = ws_listener.local_addr().unwrap().port();
    drop(ws_listener);
    let mut ws_input = input.clone();
    ws_input["name"] = json!("synthetic-ws");
    ws_input["kind"] = json!("forward_ws");
    ws_input["port"] = json!(ws_port);
    ws_input.as_object_mut().unwrap().remove("accessToken");
    ws_input.as_object_mut().unwrap().remove("revision");
    let ws_created = request(reqwest::Method::POST, "/admin/api/onebot/connections")
        .json(&ws_input)
        .send()
        .await
        .unwrap();
    assert_eq!(ws_created.status(), 200);
    let mut ws_view = ws_created.json::<Value>().await.unwrap();
    assert_eq!(ws_view["hasAccessToken"], false);
    let ws_id = ws_view["id"].as_str().unwrap().to_owned();
    fixture_online(&app, &record).await;
    let ws_url = format!("ws://127.0.0.1:{ws_port}/ws");
    let (mut socket, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    socket.close(None).await.unwrap();

    input["port"] = json!(port);
    let mut current = created.clone();
    for token in [String::new(), "x".into(), "a".repeat(4097)] {
        input["accessToken"] = json!(token);
        input["revision"] = current["revision"].clone();
        ws_input["accessToken"] = json!(token);
        ws_input["revision"] = ws_view["revision"].clone();
        for (connection_id, payload, view) in [
            (id, &input, &mut current),
            (ws_id.as_str(), &ws_input, &mut ws_view),
        ] {
            let updated = request(
                reqwest::Method::PUT,
                &format!("/admin/api/onebot/connections/{connection_id}"),
            )
            .json(payload)
            .send()
            .await
            .unwrap();
            assert_eq!(updated.status(), 200);
            *view = updated.json::<Value>().await.unwrap();
            assert_eq!(view["hasAccessToken"], !token.is_empty());
        }
        fixture_online(&app, &record).await;
        let unauthed_status = if token.is_empty() { 200 } else { 401 };
        for authorization in [None, Some("Bearer incorrect")] {
            let mut invoke = client.post(&api).json(&json!({"action":"get_status"}));
            if let Some(authorization) = authorization {
                invoke = invoke.header(reqwest::header::AUTHORIZATION, authorization);
            }
            assert_eq!(invoke.send().await.unwrap().status(), unauthed_status);

            let mut ws_request = ws_url.as_str().into_client_request().unwrap();
            if let Some(authorization) = authorization {
                ws_request.headers_mut().insert(
                    reqwest::header::AUTHORIZATION,
                    authorization.parse().unwrap(),
                );
            }
            match tokio_tungstenite::connect_async(ws_request).await {
                Ok((mut socket, _)) if token.is_empty() => socket.close(None).await.unwrap(),
                Err(WsError::Http(response)) if !token.is_empty() => {
                    assert_eq!(response.status(), 401);
                }
                _ => panic!("WebSocket token authentication result differed from HTTP"),
            }
        }
        if !token.is_empty() {
            let result = client
                .post(&api)
                .bearer_auth(&token)
                .json(&json!({"action":"get_status"}))
                .send()
                .await
                .unwrap();
            assert_eq!(result.status(), 200);
            let mut ws_request = ws_url.as_str().into_client_request().unwrap();
            ws_request.headers_mut().insert(
                reqwest::header::AUTHORIZATION,
                format!("Bearer {token}").parse().unwrap(),
            );
            let (mut socket, _) = tokio_tungstenite::connect_async(ws_request).await.unwrap();
            socket.close(None).await.unwrap();
        }
    }

    let deleted = request(
        reqwest::Method::DELETE,
        &format!("/admin/api/onebot/connections/{ws_id}"),
    )
    .json(&json!({"revision":ws_view["revision"]}))
    .send()
    .await
    .unwrap();
    assert_eq!(deleted.status(), 200);
    let deleted = request(
        reqwest::Method::DELETE,
        &format!("/admin/api/onebot/connections/{id}"),
    )
    .json(&json!({"revision":current["revision"]}))
    .send()
    .await
    .unwrap();
    assert_eq!(deleted.status(), 200);
    assert!(
        tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_err()
    );
    app.close().await.unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn other_accounts_connection_changes_preserve_existing_reverse_websocket() {
    let temp = tempfile::tempdir().unwrap();
    let app = open_client(Config {
        private_dir: temp.path().join(".private/onebot"),
        ui_dir: temp.path().join("web"),
        log_messages: false,
        max_requests: 32,
    })
    .unwrap();
    // Explicit readiness avoids a QQ session or signer in this transport fixture.
    let watcher = app.adapters.watcher.lock().unwrap().take().unwrap();
    watcher.abort();
    let _ = watcher.await;
    let manager = app.manager().unwrap();
    let first = manager
        .add("12345678".into(), "existing".into(), "test-kernel")
        .await
        .unwrap();
    let second = manager
        .add("23456789".into(), "new".into(), "test-kernel")
        .await
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = crate::router(app.clone());
    let stop = app.stop.clone();
    let server = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(stop.cancelled_owned())
            .await
            .unwrap()
    });
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let setup = client
        .post(format!("{base}/admin/api/setup"))
        .header("Origin", &base)
        .header("X-Tong-Admin", "1")
        .json(&json!({"username":"operator","password":"synthetic-test-password"}))
        .send()
        .await
        .unwrap();
    assert_eq!(setup.status(), 200);
    let cookie = setup.headers()[reqwest::header::SET_COOKIE]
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
    let request = |method: reqwest::Method, path: &str| {
        client
            .request(method, format!("{base}/admin/api{path}"))
            .header("Origin", &base)
            .header("X-Tong-Admin", "1")
            .header("X-CSRF-Token", &csrf)
            .header(reqwest::header::COOKIE, &cookie)
    };
    let reverse_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let input = json!({
        "name":"Yunzai-Tong","instanceId":first.to_string(),"kind":"reverse_ws",
        "enabled":true,"url":format!("ws://{}",reverse_listener.local_addr().unwrap())
    });
    let created = request(reqwest::Method::POST, "/onebot/connections")
        .json(&input)
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), 200);
    let created = created.json::<Value>().await.unwrap();
    let connection_id = created["id"].as_str().unwrap();
    // The reported AstrBot request is a second, initially disabled reverse WS
    // for the same account. Saving and later enabling it must both succeed.
    let mut astrbot = input.clone();
    astrbot["name"] = json!("AstrBot");
    astrbot["enabled"] = json!(false);
    astrbot["url"] = json!("ws://127.0.0.1:6199/ws");
    let response = request(reqwest::Method::POST, "/onebot/connections")
        .json(&astrbot)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let mut view = response.json::<Value>().await.unwrap();
    assert_eq!(view["status"]["state"], "disabled");
    let astrbot_id = view["id"].as_str().unwrap().to_owned();
    for enabled in [true, false] {
        astrbot["enabled"] = json!(enabled);
        astrbot["revision"] = view["revision"].clone();
        let response = request(
            reqwest::Method::PUT,
            &format!("/onebot/connections/{astrbot_id}"),
        )
        .json(&astrbot)
        .send()
        .await
        .unwrap();
        assert_eq!(response.status(), 200);
        view = response.json().await.unwrap();
        assert_eq!(
            view["status"]["state"],
            if enabled { "waiting_login" } else { "disabled" }
        );
    }
    let record = manager.record_by_id(first).await.unwrap();
    let mut settings = read_settings(&app, &record).unwrap();
    // Omit lifecycle metadata, which waits for a real authenticated QQ session.
    settings.get_mut(connection_id).unwrap().event_types = ["notice".into()].into();
    configure(&app, record, settings, Some(1)).await.unwrap();
    let (socket, _) = tokio::time::timeout(Duration::from_secs(3), reverse_listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut socket = tokio_tungstenite::accept_async(socket).await.unwrap();
    let original_stop = app.adapters.entries.lock().await[&first][connection_id]
        .running
        .as_ref()
        .unwrap()
        .stop
        .clone();

    let mut new_input = input.clone();
    new_input["instanceId"] = json!(second.to_string());
    let created = request(reqwest::Method::POST, "/onebot/connections")
        .json(&new_input)
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), 200);
    assert!(
        !original_stop.is_cancelled(),
        "adding another account closed the old WS"
    );
    let created = created.json::<Value>().await.unwrap();
    let id = created["id"].as_str().unwrap();
    new_input["revision"] = created["revision"].clone();
    new_input["url"] = json!("ws://127.0.0.1:12345/updated");
    let updated = request(reqwest::Method::PUT, &format!("/onebot/connections/{id}"))
        .json(&new_input)
        .send()
        .await
        .unwrap();
    assert_eq!(updated.status(), 200);
    assert!(
        !original_stop.is_cancelled(),
        "updating another account closed the old WS"
    );
    let updated = updated.json::<Value>().await.unwrap();
    let deleted = request(
        reqwest::Method::DELETE,
        &format!("/onebot/connections/{id}"),
    )
    .json(&json!({"revision":updated["revision"]}))
    .send()
    .await
    .unwrap();
    assert_eq!(deleted.status(), 200);
    assert!(
        !original_stop.is_cancelled(),
        "deleting another account closed the old WS"
    );

    // The same socket must still carry actions and responses after all changes.
    socket
        .send(WsMessage::Text(
            json!({"action":"get_status","echo":"original-socket"})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(3), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let reply: Value = serde_json::from_str(&reply.into_text().unwrap()).unwrap();
    assert_eq!(reply["echo"], "original-socket");
    assert!(
        tokio::time::timeout(Duration::from_millis(80), reverse_listener.accept())
            .await
            .is_err(),
        "existing account unexpectedly established a replacement WS"
    );
    app.close().await.unwrap();
    server.await.unwrap();
}
