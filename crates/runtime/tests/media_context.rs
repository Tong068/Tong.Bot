use tong_runtime::{
    core::{
        codec::{bytes as b, uint as u},
        media,
    },
    messages,
};
#[test]
fn received_quotes_preserve_wire_identity_without_inventing_local_ids() {
    use serde_json::json;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private");
    let mut node = tong_runtime::core::message::decode_forward(
        &tong_runtime::core::forward::node_with_group(
            "u_sender",
            42,
            "sender",
            789,
            &[
                tong_runtime::core::message::OutgoingSegment::QuotedReply {
                    sequence: 7,
                    sender: 12,
                    time: 456,
                    text: "quoted preview".into(),
                },
            ],
            Some(30),
        )
        .unwrap(),
    )
    .unwrap();
    let event = messages::receive(&root, "999", &node).unwrap().unwrap();
    let quote = &event["message"][0]["data"];
    assert!(quote.get("id").is_none());
    assert_eq!(quote["id_available"], false);
    assert_eq!(quote["seq"], 7);
    assert_eq!(quote["qq"], 12);
    assert_eq!(quote["time"], 456);
    assert_eq!(quote["message"][0]["data"]["text"], "quoted preview");
    assert_eq!(event["completeText"], true);
    assert!(
        event["raw_message"]
            .as_str()
            .unwrap()
            .contains("seq=7,qq=12,time=456")
    );
    let original = messages::insert(&root,"source",json!({"message_type":"group","group_id":30,"user_id":12,"time":456,"message_seq":7,"message":[]}),30).unwrap().unwrap();
    node.sequence = "2".into();
    let resolved = messages::receive(&root, "999", &node).unwrap().unwrap();
    assert_eq!(
        resolved["message"][0]["data"]["id"],
        original["message_id"].to_string()
    );
    assert_eq!(resolved["message"][0]["data"]["id_available"], true);
    // An identical source in another owner or conversation cannot resolve it.
    messages::insert(&root,"other-source",json!({"message_type":"group","group_id":31,"user_id":12,"time":456,"message_seq":7,"message":[]}),31).unwrap();
    node.sequence = "3".into();
    assert_eq!(
        messages::receive(&root, "999", &node).unwrap().unwrap()["message"][0]["data"]["id"],
        original["message_id"].to_string()
    );
    let other = messages::receive(&temp.path().join(".private/other"), "999", &node)
        .unwrap()
        .unwrap();
    assert_eq!(other["message"][0]["data"]["id_available"], false);
    let child = node.clone();
    node.sequence = "4".into();
    if let tong_runtime::core::message::Segment::Source { content, .. } = &mut node.segments[0]
    {
        *content = Some(Box::new(child));
    }
    let nested = messages::receive(&root, "999", &node).unwrap().unwrap();
    assert_eq!(nested["message"][0]["data"]["message"][0]["type"], "reply");
    assert_eq!(nested["message"][0]["data"]["message"][0]["data"]["seq"], 7);
    assert_eq!(
        nested["message"][0]["data"]["message"][0]["data"]["message"][0]["data"]["text"],
        "quoted preview"
    );
}

#[test]
fn identical_legacy_forward_metadata_retains_only_this_owners_known_context() {
    let base =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.private/media-context-tests");
    std::fs::create_dir_all(&base).unwrap();
    let owner = tempfile::tempdir_in(&base).unwrap();
    let other = tempfile::tempdir_in(&base).unwrap();
    let raw = [
        b(1, "legacy-video"),
        b(2, [7; 16]),
        b(3, "old.mp4"),
        u(6, 100),
    ]
    .concat();
    let original = media::legacy_video(&raw, Some(12345)).unwrap();
    messages::save_resource(owner.path(), &original).unwrap();
    let imported = media::legacy_video(&raw, None).unwrap();
    messages::save_resource(owner.path(), &imported).unwrap();
    let restored = messages::resource(owner.path(), &original.id, Some("video")).unwrap();
    assert_eq!(restored.group, Some(12345));
    assert_eq!(restored.peer, Some(12345));
    messages::save_resource(other.path(), &imported).unwrap();
    let isolated = messages::resource(other.path(), &original.id, Some("video")).unwrap();
    assert!(isolated.group.is_none());
    assert!(isolated.peer.is_none());
    let mut changed = imported.clone();
    changed.md5 = hex::encode([8; 16]);
    messages::save_resource(owner.path(), &changed).unwrap();
    assert!(
        messages::resource(owner.path(), &original.id, None)
            .unwrap()
            .group
            .is_none()
    );
    messages::save_resource(owner.path(), &original).unwrap();
    let mut different_context = imported;
    different_context.peer = Some(23456);
    messages::save_resource(owner.path(), &different_context).unwrap();
    assert!(
        messages::resource(owner.path(), &original.id, None)
            .unwrap()
            .group
            .is_none()
    );
}
