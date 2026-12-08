use serde_json::json;
use tong_runtime::{core::message::recall::Recall, messages};
fn notice() -> Recall {
    Recall {
        identity: "synthetic".into(),
        time: 200,
        group: Some(77),
        author: "u_author".into(),
        operator: Some("u_owner".into()),
        recipient: None,
        sequence: 33,
        message_time: Some(100),
        random: Some(44),
    }
}
#[test]
fn recalls_reuse_owner_local_message_ids_and_deduplicate_notifications() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/owner");
    messages::remember_identity(&root, "u_author", 456).unwrap();
    let event = json!({"message_type":"group","group_id":77,"user_id":456,"self_id":123,"time":100,"message_seq":33,"message_random":44,"message":[]});
    let stored = messages::insert(&root, "original", event.clone(), 77)
        .unwrap()
        .unwrap();
    let mut other = event.clone();
    other["group_id"] = 78.into();
    messages::insert(&root, "other-group", other, 78).unwrap();
    let recall = messages::recall(&root, 123, "u_owner", notice())
        .unwrap()
        .unwrap();
    assert_eq!(recall["message_id"], stored["message_id"]);
    assert_eq!(recall["operator_id"], 123);
    assert_eq!(recall["notice_type"], "group_recall");
    assert!(
        messages::recall(&root, 123, "u_owner", notice())
            .unwrap()
            .is_none()
    );
    let mut absent = notice();
    absent.identity = "absent".into();
    absent.random = Some(45);
    let recall = messages::recall(&root, 123, "u_owner", absent)
        .unwrap()
        .unwrap();
    assert_eq!(recall["message_id_available"], false);
    assert_eq!(recall["message_id"], 0);
    let other_owner = temp.path().join(".private/other");
    assert_eq!(
        messages::recall(&other_owner, 999, "u_other", notice())
            .unwrap_err()
            .code,
        "ONEBOT_ID_UNRESOLVED"
    );
}
#[test]
fn private_recall_uses_nt_sequence_and_rejects_a_different_owner() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/owner");
    messages::remember_identity(&root, "u_author", 456).unwrap();
    messages::remember_identity(&root, "u_third", 789).unwrap();
    let event = json!({"message_type":"private","user_id":456,"self_id":123,"time":100,"message_seq":22,"nt_sequence":33,"message_random":44,"message":[]});
    let stored = messages::insert(&root, "private", event, 456)
        .unwrap()
        .unwrap();
    let mut n = notice();
    n.group = None;
    n.recipient = Some("u_owner".into());
    n.operator = Some(n.author.clone());
    let value = messages::recall(&root, 123, "u_owner", n.clone())
        .unwrap()
        .unwrap();
    assert_eq!(value["message_id"], stored["message_id"]);
    assert_eq!(value["notice_type"], "friend_recall");
    n.identity = "other-owner".into();
    n.recipient = Some("u_third".into());
    assert_eq!(
        messages::recall(&root, 123, "u_owner", n).unwrap_err().code,
        "RECALL_OWNER_MISMATCH"
    );
}
