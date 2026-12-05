use tong_runtime::{
    core::{
        codec::{bytes as b, uint as u},
        message,
    },
    messages,
};

fn frame(source: Option<u64>, group_header: Option<u64>, command: u64) -> Vec<u8> {
    let mut route = [u(1, 20), b(2, "u_peer"), u(5, 10), b(6, "u_owner")].concat();
    if let Some(group) = source {
        route.extend(b(7, [u(5, group), b(6, "synthetic peer")].concat()));
    }
    if let Some(group) = group_header {
        route.extend(b(8, [u(1, group), b(4, "synthetic card")].concat()));
    }
    [
        b(1, route),
        b(
            2,
            [
                u(1, 141),
                u(3, command),
                u(4, 44),
                u(5, 5),
                u(6, 1000),
                u(11, 200),
            ]
            .concat(),
        ),
        b(3, b(1, b(2, b(1, b(1, "fixture text"))))),
    ]
    .concat()
}

#[test]
fn incoming_temp_message_preserves_private_peer_source_group_and_stable_index() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private");
    for (source, header) in [(Some(30), None), (None, Some(30)), (Some(30), Some(30))] {
        let decoded = message::decode(&frame(source, header, 0)).unwrap();
        assert_eq!(decoded.kind, "private");
        assert!(decoded.group_uin.is_none());
        assert_eq!(decoded.temporary_group_uin.as_deref(), Some("30"));
        let value = messages::history_message(&root, "10", &decoded).unwrap();
        assert_eq!(
            value["message_id"], 1,
            "receive/history routes reuse the original ID"
        );
        assert_eq!(value["target_id"], 20);
        assert_eq!(value["group_id"], 30);
        assert_eq!(value["sub_type"], "group");
        assert_eq!(value["message_type"], "private");
        assert_eq!(value["nt_sequence"], 200);
    }
    let recent = messages::recent_local(&root, 10).unwrap();
    assert_eq!(recent[0]["chatType"], 1);
    assert_eq!(recent[0]["peerUin"], "20");
    let conflict = message::decode(&frame(Some(31), None, 0)).unwrap();
    assert_eq!(
        messages::history_message(&root, "10", &conflict)
            .unwrap_err()
            .code,
        "MESSAGE_IDENTITY_CONFLICT"
    );
    assert_eq!(messages::get(&root, 1).unwrap()["group_id"], 30);
}

#[test]
fn temp_routes_reject_conflicting_or_missing_source_and_non_chat_control_packets() {
    for (raw, code) in [
        (frame(Some(30), Some(31), 0), "MESSAGE_TEMP_GROUP_MISMATCH"),
        (frame(None, None, 0), "MESSAGE_TEMP_GROUP_MISSING"),
        (frame(Some(0), None, 0), "MESSAGE_TEMP_GROUP_MISSING"),
        (frame(Some(30), None, 73), "MESSAGE_TYPE_UNSUPPORTED"),
    ] {
        assert_eq!(message::decode(&raw).err().unwrap().code, code);
    }
}
