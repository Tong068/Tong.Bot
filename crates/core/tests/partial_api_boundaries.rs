use tong_core::{
    codec::{bytes as b, uint as u},
    contacts, interactions,
};

#[test]
fn member_roles_use_the_fe7_wire_enum_independent_of_other_rows() {
    let row = |id, role| {
        b(
            4,
            [u(1, 30), b(2, [b(1, u(4, id)), u(107, role)].concat())].concat(),
        )
    };
    // A page containing administrators alone is valid; sibling rows cannot
    // change the meaning of 0xfe7_3's permission field.
    for (role, expected) in [(0, "member"), (1, "owner"), (2, "admin")] {
        let members = contacts::members_page(&row(42, role), 30).unwrap().0;
        assert_eq!(members.len(), 1);
        assert_eq!(members[0].role, expected);
    }
    for role in [3, 4, 5, u64::MAX] {
        assert!(contacts::members_page(&row(42, role), 30).is_err());
    }
    let omitted = b(4, [u(1, 30), b(2, b(1, u(4, 42)))].concat());
    assert_eq!(
        contacts::members_page(&omitted, 30).unwrap().0[0].role,
        "member"
    );
}

#[test]
fn nt_member_title_expiry_preserves_unknown_zero_and_permanent() {
    for (expiry, expected) in [
        (None, None),
        (Some(0), Some(0)),
        (Some(1900000000), Some(1900000000)),
        (Some(u32::MAX as u64), Some(-1)),
    ] {
        let row = [
            b(1, [b(2, "u_member"), u(4, 42)].concat()),
            b(17, "title"),
            expiry.map(|v| u(18, v)).unwrap_or_default(),
        ]
        .concat();
        let raw = b(4, [u(1, 30), b(2, row)].concat());
        let (members, _) = contacts::members_page(&raw, 30).unwrap();
        assert_eq!(members[0].title, "title");
        assert_eq!(members[0].title_expire_time, expected);
    }
    let raw = b(4, b(2, [b(1, u(4, 42)), u(18, 1 << 32)].concat()));
    assert!(contacts::members_page(&raw, 30).is_err());
}

#[test]
fn long_message_upload_never_accepts_rejected_response_with_a_resource_id() {
    for code in [0, 5] {
        let body = b(2, [u(1, code), b(3, "synthetic-resource")].concat());
        let result = tong_core::forward::upload_response(&body);
        if code == 0 {
            assert_eq!(result.unwrap(), "synthetic-resource");
        } else {
            assert_eq!(result.unwrap_err().code, "BUSINESS_REJECTED");
        }
    }
}

#[test]
fn group_details_distinguish_absent_fields_from_explicit_zero() {
    let reply = |fields| b(4, b(1, [u(1, 42), b(3, fields)].concat()));
    let empty = contacts::group_detail_response(&reply(vec![]), 42, 100).unwrap();
    assert_eq!(empty, serde_json::json!({"group_id":42}));
    let zero =
        contacts::group_detail_response(&reply([u(6, 0), u(45, 0), b(15, "")].concat()), 42, 100)
            .unwrap();
    assert_eq!(zero["member_count"], 0);
    assert_eq!(zero["group_all_shut"], 0);
    assert_eq!(zero["group_name"], "");
    assert!(zero.get("max_member_count").is_none());
}

#[test]
fn transcription_replies_require_scene_nonce_and_bounded_business_code() {
    for group in [false, true] {
        let reply = |nonce, code, text| {
            [
                u(1, if group { 1 } else { 2 }),
                b(
                    if group { 2 } else { 3 },
                    [u(1, nonce), u(2, code), b(if group { 9 } else { 8 }, text)].concat(),
                ),
            ]
            .concat()
        };
        assert_eq!(
            interactions::transcription_reply(&reply(7, 0, "fixture"), group, 7).unwrap(),
            (0, Some("fixture".into()))
        );
        assert_eq!(
            interactions::transcription_reply(&reply(7, 9, "ignored"), group, 7).unwrap(),
            (9, None)
        );
        assert_eq!(
            interactions::transcription_reply(&reply(8, 0, "fixture"), group, 7)
                .unwrap_err()
                .code,
            "PTT_REQUEST_MISMATCH"
        );
        assert_eq!(
            interactions::transcription_reply(&reply(7, 1u64 << 32, "fixture"), group, 7)
                .unwrap_err()
                .code,
            "PTT_ACK_INVALID"
        );
        assert_eq!(
            interactions::transcription_reply(&reply(7, 0, ""), group, 7).unwrap(),
            (0, None)
        );
        assert!(interactions::transcription_reply(&reply(7, 0, "fixture"), !group, 7).is_err());
        let implicit_zero = [
            u(1, if group { 1 } else { 2 }),
            b(if group { 2 } else { 3 }, []),
        ]
        .concat();
        assert_eq!(
            interactions::transcription_reply(&implicit_zero, group, 7).unwrap(),
            (0, None)
        );
        assert!(
            interactions::transcription_reply(&u(1, if group { 1 } else { 2 }), group, 7).is_err()
        );
        assert!(interactions::transcription_reply(&[], group, 7).is_err());
    }
}
