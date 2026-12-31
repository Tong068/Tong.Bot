use tong_runtime::{
    core::{
        codec::{bytes as b, uint as u},
        interactions::{self, Notice},
        message::{FriendRequest, Notification},
    },
    messages,
};

#[test]
fn private_poke_keeps_peer_separate_from_actor_target_and_recall_reference() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/notices");
    let tip = [
        u(1, 12),
        u(2, 1061),
        u(10, 9_007_199_254_740_993),
        b(7, [b(1, "uin_str1"), b(2, "123")].concat()),
        b(7, [b(1, "uin_str2"), b(2, "123")].concat()),
        b(7, [b(1, "action_str"), b(2, "戳了戳")].concat()),
        b(7, [b(1, "alt_str1"), b(2, "备用动作")].concat()),
        b(
            7,
            [b(1, "action_img_url"), b(2, "https://example.invalid/img")].concat(),
        ),
        b(7, [b(1, "suffix_str"), b(2, "的肩膀")].concat()),
    ]
    .concat();
    let raw = [
        b(1, [u(1, 123), u(5, 456)].concat()),
        b(2, [u(1, 528), u(2, 290), u(5, 42), u(6, 123456)].concat()),
        b(3, b(2, tip)),
    ]
    .concat();
    let Some(Notice::Poke(poke)) = interactions::decode(&raw, 123).unwrap() else {
        panic!("expected a private poke");
    };
    let publish = |p| messages::poke(&root, 123, "u_owner", p);
    let event = publish(poke.clone()).unwrap().unwrap();
    assert_eq!(event["peer_id"], 456);
    assert!(event.get("group_id").is_none());
    assert_eq!(event["user_id"], 123);
    assert_eq!(event["target_id"], 123);
    assert_eq!(event["action"], "戳了戳");
    assert_eq!(event["action_img_url"], "https://example.invalid/img");
    assert_eq!(event["suffix"], "的肩膀");
    let saved = messages::poke_target(&root, event["poke_id"].as_str().unwrap()).unwrap();
    assert_eq!(saved.peer, 456);
    assert_eq!(saved.tips, 9_007_199_254_740_993);
    assert_eq!(saved.sequence, 42);
    assert!(publish(poke.clone()).unwrap().is_none());

    for invalid in ["", "0", "+123", "4294967296", "u_unknown"] {
        let mut bad = poke.clone();
        bad.actor = invalid.into();
        assert_eq!(publish(bad).unwrap_err().code, "ONEBOT_ID_UNRESOLVED");
    }
    let mut incoming = poke;
    incoming.actor = "456".into();
    incoming.target = "u_owner".into();
    let event = publish(incoming).unwrap().unwrap();
    assert_eq!(event["user_id"], 456);
    assert_eq!(event["target_id"], 123);
    assert!(event.get("poke_id").is_none());
}

#[test]
fn unknown_operator_does_not_erase_known_member_notice_and_notices_deduplicate() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/notices");
    std::fs::create_dir_all(&root).unwrap();
    for (kind, subtype) in [("group_increase", "approve"), ("group_decrease", "kick")] {
        let notice = || Notification {
            identity: format!("{kind}:fixture"),
            time: 1,
            group: 42,
            member: "u_owner".into(),
            operator: Some("u_unknown".into()),
            kind,
            subtype,
        };
        let event = messages::notify(&root, "12345678", "u_owner", notice())
            .unwrap()
            .unwrap();
        assert_eq!(event["user_id"], 12345678);
        assert_eq!(event["operator_id"], 0);
        assert_eq!(event["operator_id_available"], false);
        assert_eq!(event["notice_type"], kind);
        assert!(
            messages::notify(&root, "12345678", "u_owner", notice())
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn request_flags_and_comments_are_preserved_and_unknown_targets_are_not_fabricated() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/notices");
    std::fs::create_dir_all(&root).unwrap();
    let request = FriendRequest {
        identity: "friend:fixture".into(),
        time: 1,
        source_uid: "u_friend".into(),
        source_uin: Some(42),
        comment: "hello".into(),
    };
    let event = messages::friend_request(&root, 12345678, "u_owner", request)
        .unwrap()
        .unwrap();
    assert_eq!(event["user_id"], 42);
    assert_eq!(event["flag"], "u_friend");
    assert_eq!(event["comment"], "hello");
    let notice = || Notification {
        identity: "group:fixture".into(),
        time: 1,
        group: 42,
        member: "u_owner".into(),
        operator: None,
        kind: "group_request",
        subtype: "invite",
    };
    let event = messages::notify(&root, "12345678", "u_owner", notice())
        .unwrap()
        .unwrap();
    assert_eq!(event["flag"], "invite:42:u_owner");
    assert_eq!(event["request_type"], "group");
    let mut unknown = notice();
    unknown.member = "u_unknown".into();
    assert_eq!(
        messages::notify(&root, "12345678", "u_owner", unknown)
            .unwrap_err()
            .code,
        "ONEBOT_ID_UNRESOLVED"
    );
}
