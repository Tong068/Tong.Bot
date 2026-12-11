use tong_runtime::{
    core::message::{FriendRequest, Notification},
    messages,
};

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
