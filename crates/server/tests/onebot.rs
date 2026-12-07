use serde_json::json;
use std::collections::HashSet;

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
