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
