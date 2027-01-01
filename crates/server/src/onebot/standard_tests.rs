use super::*;

async fn fixture() -> (tempfile::TempDir, Arc<App>, Record) {
    let temp = tempfile::tempdir().unwrap();
    let app = crate::open_client(crate::Config {
        private_dir: temp.path().join(".private/onebot"),
        ui_dir: temp.path().join("web"),
        log_messages: false,
        max_requests: 32,
    })
    .unwrap();
    let id = app
        .manager()
        .unwrap()
        .add("12345678".into(), "fixture".into(), "test-kernel")
        .await
        .unwrap();
    let record = app.manager().unwrap().record_by_id(id).await.unwrap();
    (temp, app, record)
}

#[tokio::test]
async fn private_reply_mentions_pass_preflight_without_group_uid_resolution() {
    let (_temp, app, record) = fixture().await;
    for (action, route) in [
        ("send_private_msg", json!({"user_id":42})),
        ("send_msg", json!({"user_id":42,"message_type":"private"})),
    ] {
        for message in [
            json!([{"type":"at","data":{"qq":"42"}},{"type":"text","data":{"text":"reply"}}]),
            json!("[CQ:at,qq=42]reply"),
        ] {
            let mut params = route.clone();
            params["message"] = message;
            let result = last(
                app.clone(),
                record.clone(),
                json!({"action":action,"params":params}),
            )
            .await;
            assert_eq!(result["message"], "CONNECTION_NOT_CONFIGURED", "{result}");
            assert_eq!(result["delivery"], "not-sent");
        }
    }
    app.close().await.unwrap();
}

#[tokio::test]
async fn lain_default_forward_news_passes_preflight_for_group_and_private() {
    let (_temp, app, record) = fixture().await;
    for (action, route) in [
        ("send_group_forward_msg", json!({"group_id":42})),
        ("send_private_forward_msg", json!({"user_id":42})),
    ] {
        let mut params = route;
        params["messages"] = json!([{"type":"node","data":{"nickname":"fixture","user_id":12345678,"content":[{"type":"text","data":{"text":"link accepted"}}]}}]);
        params["news"] = false.into();
        for key in ["prompt", "summary", "source"] {
            params[key] = "".into();
        }
        let result = last(
            app.clone(),
            record.clone(),
            json!({"action":action,"params":params}),
        )
        .await;
        assert_eq!(result["message"], "CONNECTION_NOT_CONFIGURED", "{result}");
        assert_eq!(result["delivery"], "not-sent");
    }
    app.close().await.unwrap();
}

#[test]
fn private_mentions_become_wire_encodable_text_without_changing_other_segments() {
    let root = tempfile::tempdir().unwrap();
    for message in [
        json!([{"type":"at","data":{"qq":42}},{"type":"text","data":{"text":"reply"}},{"type":"at","data":{"qq":"all"}}]),
        json!("[CQ:at,qq=42]reply[CQ:at,qq=all]"),
    ] {
        let mut parts = segments(&json!({"message":message})).unwrap();
        normalize_private_mentions(&mut parts).unwrap();
        assert_eq!(
            parts,
            vec![
                json!({"type":"text","data":{"text":"@42 "}}),
                json!({"type":"text","data":{"text":"reply"}}),
                json!({"type":"text","data":{"text":"@全体成员 "}}),
            ]
        );
        let encoded = outgoing(root.path(), 42, &parts, true).unwrap();
        for target in [
            core::message::Target::Private {
                uid: String::new(),
                uin: Some(42),
            },
            core::message::Target::Temporary {
                group_uin: 30,
                uid: "u_peer".into(),
                uin: 42,
            },
        ] {
            core::message::encode_message(&target, &encoded, 1, 1).unwrap();
        }
        assert_eq!(raw_output(&parts), "@42 reply@全体成员 ");
    }
    let mut literal =
        segments(&json!({"message":"[CQ:at,qq=42]reply","auto_escape":true})).unwrap();
    normalize_private_mentions(&mut literal).unwrap();
    assert_eq!(literal[0]["data"]["text"], "[CQ:at,qq=42]reply");
    let group = segments(&json!({"message":"[CQ:at,qq=all]"})).unwrap();
    assert!(matches!(
        outgoing(root.path(), 42, &group, false).unwrap()[0],
        core::message::OutgoingSegment::At { uin: 0, .. }
    ));
    for qq in [Value::Null, json!(0), json!(-1), json!("invalid")] {
        let mut invalid = vec![json!({"type":"at","data":{"qq":qq}})];
        assert_eq!(
            normalize_private_mentions(&mut invalid).unwrap_err()["retcode"],
            1400
        );
    }
}

#[tokio::test]
async fn all_standard_honor_types_pass_validation_but_unknown_types_fail() {
    let (_temp, app, record) = fixture().await;
    for kind in [
        "all",
        "talkative",
        "performer",
        "legend",
        "strong_newbie",
        "emotion",
    ] {
        let result = last(
            app.clone(),
            record.clone(),
            json!({"action":"get_group_honor_info","params":{"group_id":42,"type":kind}}),
        )
        .await;
        assert_eq!(result["status"], "failed");
        assert_ne!(
            result["message"], "INVALID_PARAMS",
            "standard type rejected: {kind}"
        );
    }
    let result = last(
        app.clone(),
        record.clone(),
        json!({"action":"get_group_honor_info","params":{"group_id":42,"type":"wrong"}}),
    )
    .await;
    assert_eq!(result["message"], "INVALID_PARAMS");
    app.close().await.unwrap();
}

#[tokio::test]
async fn group_dismiss_is_never_silently_treated_as_leave() {
    let (_temp, app, record) = fixture().await;
    for (value, expected) in [
        (json!(true), "GROUP_DISMISS_UNSUPPORTED"),
        (Value::Null, "INVALID_PARAMS"),
        (json!(false), "CONNECTION_NOT_CONFIGURED"),
    ] {
        let result = last(
            app.clone(),
            record.clone(),
            json!({"action":"set_group_leave","params":{"group_id":42,"is_dismiss":value}}),
        )
        .await;
        assert_eq!(result["status"], "failed");
        assert_eq!(result["message"], expected);
    }
    app.close().await.unwrap();
}

#[tokio::test]
async fn standard_restart_is_async_echoed_and_does_not_wait_for_delay() {
    let (_temp, app, record) = fixture().await;
    let result = tokio::time::timeout(
        Duration::from_secs(1),
        last(
            app.clone(),
            record,
            json!({"action":"set_restart","params":{"delay":60000},"echo":{"id":7}}),
        ),
    )
    .await
    .unwrap();
    assert_eq!(result["status"], "async");
    assert_eq!(result["retcode"], 1);
    assert_eq!(result["echo"], json!({"id":7}));
    assert_eq!(result["data"], Value::Null);
    assert!(!app.stop.is_cancelled());
    app.close().await.unwrap();
}

#[test]
fn final_member_output_has_standard_fields_without_overwriting_real_data() {
    let row = profile::member_defaults(
        json!({"sex":"female","age":19,"card_changeable":true,"title_expire_time":-1}),
    );
    assert_eq!(row["sex"], "female");
    assert_eq!(row["age"], 19);
    assert_eq!(row["title_expire_time"], -1);
    assert_eq!(row["card_changeable"], true);
    assert_eq!(row["area"], "");
    assert_eq!(row["unfriendly"], false);
    assert_eq!(row["unknown_fields"], json!(["area", "unfriendly"]));
    let row = profile::member_defaults(json!({}));
    assert_eq!(row["sex"], "unknown");
    assert_eq!(row["age"], 0);
    assert_eq!(row["card_changeable"], false);
    assert_eq!(row["title_expire_time"], 0);
}

#[test]
fn cq_raw_output_keeps_all_segments_and_escapes_parameters() {
    let raw = raw_output(&[
        json!({"type":"text","data":{"text":"a&[b]"}}),
        json!({"type":"share","data":{"url":"https://example.test/?a=1&b=2","title":"[x],y"}}),
        json!({"type":"dice","data":{}}),
        json!({"type":"image","data":{"url":"https://example.test/a.png","file":null}}),
    ]);
    assert!(raw.starts_with("a&amp;&#91;b&#93;[CQ:share,"));
    assert!(raw.contains("title=&#91;x&#93;&#44;y"));
    assert!(raw.contains("[CQ:dice]"));
    assert!(raw.contains("[CQ:image,url=https://example.test/a.png]"));
    assert!(!raw.contains("null"));
}
