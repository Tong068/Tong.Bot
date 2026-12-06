use serde_json::{Value, json};
use std::collections::HashSet;
use tong_server::{Config, open_client};
use uuid::Uuid;

#[test]
fn catalog_claims_every_public_name_once() {
    let catalog = tong_server::onebot_catalog();
    let docs = catalog["actions"].as_array().unwrap();
    let mut names = HashSet::new();
    for d in docs {
        assert!(names.insert(d["name"].as_str().unwrap()));
        for alias in d["aliases"].as_array().unwrap() {
            assert!(names.insert(alias.as_str().unwrap()));
        }
        assert_eq!(
            d["implementation"] == "Unsupported",
            d["coverage"] == "未支持"
        );
        if d["coverage"] != "已实现" {
            assert!(!d["reason"].as_str().unwrap().is_empty())
        }
    }
    assert_eq!((docs.len(), names.len()), (223, 231));
    assert_eq!(docs.iter().filter(|d| d["stream"] == true).count(), 5);
    assert!(names.contains("recall_poke"));
    assert!(names.contains("upload_foward_msg"));
    assert!(names.contains(".handle_quick_operation_async"));
    let stranger = docs
        .iter()
        .find(|action| action["name"] == "get_stranger_info")
        .unwrap();
    assert!(
        stranger["params"]
            .as_array()
            .unwrap()
            .iter()
            .any(|param| { param["name"] == "no_cache" && param["required"] == false })
    );
    assert_eq!(
        stranger["returnsSchema"]["properties"]["labels"]["type"],
        "array"
    );
    assert_eq!(
        stranger["returnsSchema"]["properties"]["login_days"]["type"],
        "integer"
    );
    let upload = docs
        .iter()
        .find(|action| action["name"] == "upload_forward_msg")
        .unwrap();
    assert_eq!(
        upload["returnsSchema"]["properties"]["message_id_available"]["const"],
        false
    );
    let flash = docs
        .iter()
        .find(|action| action["name"] == "send_flash_msg")
        .unwrap();
    assert_eq!(
        flash["returnsSchema"]["properties"]["delivery"]["const"],
        "server-accepted"
    );
}
#[test]
fn sent_receipt_and_own_push_share_one_stable_index_in_both_orders() {
    use tong_runtime::messages;
    let tmp = tempfile::tempdir().unwrap();
    for push_first in [true, false] {
        let root = tmp.path().join(".private").join(push_first.to_string());
        let sent = json!({"post_type":"message_sent","message_type":"group","group_id":99,"self_id":123,"user_id":123,"time":100,"message_seq":500,"message_random":777,"client_sequence":333,"message":[{"type":"text","data":{"text":"actual"}}],"raw_message":"actual"});
        let mut push = sent.clone();
        push["post_type"] = "message".into();
        push["client_sequence"] = 500.into();
        push["qq_message_uid"] = "9007199254740999".into();
        let (first, last) = if push_first {
            (push.clone(), sent.clone())
        } else {
            (sent.clone(), push.clone())
        };
        let a = messages::insert(&root, "first", first, 99)
            .unwrap()
            .unwrap();
        let b = messages::insert(&root, "last", last.clone(), 99)
            .unwrap()
            .unwrap();
        assert_eq!(a["message_id"], b["message_id"]);
        assert!(messages::insert(&root, "last", last, 99).unwrap().is_none());
        let indexed = messages::get(&root, a["message_id"].as_i64().unwrap()).unwrap();
        assert_eq!(indexed["client_sequence"], 333);
        assert_eq!(indexed["qq_message_uid"], "9007199254740999");
        assert_eq!(
            messages::by_group_sequence(&root, 99, 500)
                .unwrap()
                .unwrap()["message_id"],
            a["message_id"]
        );
        let mut conflicting = push;
        conflicting["message_random"] = 778.into();
        assert!(messages::insert(&root, "first", conflicting.clone(), 99).is_err());
        messages::insert(&root, "other", conflicting, 99).unwrap();
        assert!(messages::by_group_sequence(&root, 99, 500).is_err());
    }
}
#[test]
fn identical_sequences_in_distinct_owners_keep_their_own_message() {
    use tong_runtime::{
        core::{codec, message},
        messages,
    };
    let tmp = tempfile::tempdir().unwrap();
    for (owner, body) in [("12345678", "first owner"), ("12345679", "second owner")] {
        let dir = tmp.path().join(".private").join(owner);
        let raw = [
            codec::bytes(
                1,
                [
                    codec::uint(1, 99999),
                    codec::bytes(8, codec::uint(1, 12345)),
                ]
                .concat(),
            ),
            codec::bytes(
                2,
                [
                    codec::uint(1, 82),
                    codec::uint(4, 9),
                    codec::uint(5, 7),
                    codec::uint(6, 100),
                ]
                .concat(),
            ),
            codec::bytes(
                3,
                codec::bytes(
                    1,
                    codec::bytes(2, codec::bytes(1, codec::bytes(1, body.as_bytes()))),
                ),
            ),
        ]
        .concat();
        let mut decoded = message::decode(&raw).unwrap();
        decoded.message_uid = Some("9007199254740993".into());
        let event = messages::receive(&dir, owner, &decoded).unwrap().unwrap();
        assert_eq!(event["message_id"], 1);
        assert_eq!(event["message_seq"], 7);
        assert!(messages::receive(&dir, owner, &decoded).unwrap().is_none());
        decoded.message_uid = Some("9007199254740994".into());
        assert_eq!(
            messages::history_message(&dir, owner, &decoded)
                .unwrap_err()
                .code,
            "MESSAGE_IDENTITY_CONFLICT"
        );
    }
    for (owner, body) in [("12345678", "first owner"), ("12345679", "second owner")] {
        let result = messages::get(&tmp.path().join(".private").join(owner), 1).unwrap();
        assert_eq!(result["message"][0]["data"]["text"], body);
    }
}

#[tokio::test]
async fn isolated_push_feed_is_bounded_and_does_not_follow_another_owner() {
    use tokio::sync::broadcast::error::TryRecvError;
    use tong_runtime::Events;
    let events = Events::new();
    let a = events.activity("12345678");
    let mut slow = a.subscribe();
    let mut other = events.activity("12345679").subscribe();
    let mut adapter = events.onebot_events("12345678");
    for id in 0..202 {
        a.send(std::sync::Arc::new(json!({"event":id}))).unwrap();
    }
    assert!(matches!(slow.try_recv(), Err(TryRecvError::Lagged(_))));
    assert!(matches!(other.try_recv(), Err(TryRecvError::Empty)));
    assert!(events.recent().is_empty());
    assert!(matches!(adapter.try_recv(), Err(TryRecvError::Empty)));
    events.publish_onebot("12345678", json!({"post_type":"message"}));
    assert_eq!(adapter.try_recv().unwrap()["post_type"], "message");
}
#[tokio::test]
async fn configuration_failure_restores_bound_listener_and_preserves_token() {
    const ADMIN: &str = "onebot-admin";
    const PASSWORD: &str = "synthetic-onebot-admin-password";
    let previous = [
        std::env::var_os("TONG_BOT_ADMIN_USERNAME"),
        std::env::var_os("TONG_BOT_ADMIN_PASSWORD"),
        std::env::var_os("TONG_BOT_ADMIN_ORIGIN"),
    ];
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    unsafe {
        std::env::set_var("TONG_BOT_ADMIN_USERNAME", ADMIN);
        std::env::set_var("TONG_BOT_ADMIN_PASSWORD", PASSWORD);
        std::env::set_var("TONG_BOT_ADMIN_ORIGIN", &base);
    }
    let temp = tempfile::tempdir().unwrap();
    let app = open_client(Config {
        private_dir: temp.path().join(".private/onebot"),
        ui_dir: temp.path().join("web"),
        log_messages: false,
        max_requests: 32,
    })
    .unwrap();
    let instance = app
        .manager
        .as_ref()
        .unwrap()
        .add("12345678".into(), "fixture".into(), "test-kernel")
        .await
        .unwrap();
    let stop = app.stop.clone();
    let router = tong_server::router(app.clone());
    let server = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(stop.cancelled_owned())
            .await
            .unwrap()
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let login = client
        .post(format!("{base}/admin/api/auth/login"))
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
    assert_eq!(json!(catalog), tong_server::onebot_catalog()["actions"]);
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
    assert_eq!(partial.len(), 0);
    assert_eq!(
        partial
            .iter()
            .map(|action| 1 + action["aliases"].as_array().unwrap().len())
            .sum::<usize>(),
        0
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
    assert_eq!(created["status"]["state"], "listening");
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
    let failed_update = request(
        reqwest::Method::PUT,
        &format!("/admin/api/onebot/connections/{id}"),
    )
    .json(&input)
    .send()
    .await
    .unwrap();
    assert_eq!(failed_update.status(), 409);
    assert_eq!(
        failed_update.json::<Value>().await.unwrap()["error"]["code"],
        "ONEBOT_BIND_FAILED"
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
