use tong_core::{
    codec::{self, bytes as b, uint as u},
    message, sso,
};

fn push(typ: u64, sub: u64, content: Vec<u8>) -> Vec<u8> {
    [
        b(1, []),
        b(2, [u(1, typ), u(2, sub), u(6, 200)].concat()),
        b(3, b(2, content)),
    ]
    .concat()
}
fn group_content(group: u32) -> Vec<u8> {
    let notify = [
        u(4, group.into()),
        b(
            11,
            [
                b(1, "u_operator"),
                b(
                    3,
                    [u(1, 33), u(2, 100), u(3, 44), b(6, "u_author")].concat(),
                ),
            ]
            .concat(),
        ),
    ]
    .concat();
    [
        group.to_be_bytes().to_vec(),
        vec![1],
        (notify.len() as u16).to_be_bytes().to_vec(),
        notify,
    ]
    .concat()
}
#[test]
fn group_and_private_recalls_are_notifications_with_real_sequences() {
    let raw = push(0x2dc, 17, group_content(77));
    let message::PushNotification::Recall(items) = message::notification(&raw).unwrap().unwrap()
    else {
        panic!()
    };
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].group, Some(77));
    assert_eq!(items[0].sequence, 33);
    assert_eq!(items[0].author, "u_author");
    assert_eq!(items[0].operator.as_deref(), Some("u_operator"));
    assert_eq!(items[0].random, Some(44));
    assert_eq!(items[0].message_time, Some(100));
    for sub in [138, 139] {
        let raw = push(
            0x210,
            sub,
            b(1, [b(1, "u_author"), b(2, "u_owner"), u(20, 55)].concat()),
        );
        let items = message::recall::decode(&raw).unwrap().unwrap();
        assert_eq!(items[0].recipient.as_deref(), Some("u_owner"));
        assert_eq!(items[0].sequence, 55);
        assert_eq!(items[0].group, None);
    }
    for len in 0..7 {
        assert!(message::recall::decode(&push(0x2dc, 17, vec![0; len])).is_err());
    }
    let mut mismatched = group_content(77);
    mismatched[..4].copy_from_slice(&78u32.to_be_bytes());
    assert_eq!(
        message::recall::decode(&push(0x2dc, 17, mismatched))
            .unwrap_err()
            .code,
        "NOTICE_GROUP_MISMATCH"
    );
    let mut extra = group_content(77);
    extra.push(0);
    assert!(message::recall::decode(&push(0x2dc, 17, extra)).is_err());
    assert!(
        message::recall::decode(&push(0x210, 350, vec![]))
            .unwrap()
            .is_none()
    );
    let no_route_or_time = [
        b(2, [u(1, 732), u(2, 17)].concat()),
        b(3, b(2, group_content(77))),
    ]
    .concat();
    assert_eq!(
        message::decode(&no_route_or_time).err().unwrap().code,
        "MESSAGE_TYPE_UNSUPPORTED"
    );
    assert!(matches!(
        message::notification(&no_route_or_time).unwrap(),
        Some(message::PushNotification::Recall(_))
    ));
    for route in [vec![], u(1, 0), u(1, 77), u(1, 78)] {
        let raw = [
            b(1, b(8, &route)),
            b(2, [u(1, 732), u(2, 17)].concat()),
            b(3, b(2, group_content(77))),
        ]
        .concat();
        assert!(
            tong_core::interactions::decode(&raw, 123)
                .unwrap()
                .is_none()
        );
        if route == u(1, 78) {
            assert_eq!(
                message::notification(&raw).err().unwrap().code,
                "NOTICE_GROUP_MISMATCH"
            );
        } else {
            assert!(matches!(
                message::notification(&raw).unwrap(),
                Some(message::PushNotification::Recall(_))
            ));
        }
    }
}
#[test]
fn group_join_operator_is_a_uid_while_kick_operator_is_a_message() {
    for (typ, code, operator, expected) in [
        (33, 130, Some(b(5, "u_operator")), Some("u_operator")),
        (33, 131, Some(b(5, "u_inviter")), Some("u_inviter")),
        (33, 130, None, None),
        (33, 130, Some(b(5, [])), None),
        (
            34,
            131,
            Some(b(5, b(1, b(1, "u_operator")))),
            Some("u_operator"),
        ),
        (
            34,
            3,
            Some(b(5, b(1, b(1, "u_operator")))),
            Some("u_operator"),
        ),
        (34, 130, None, Some("u_member")),
    ] {
        let content = [
            u(1, 77),
            b(3, "u_member"),
            u(4, code),
            operator.unwrap_or_default(),
        ]
        .concat();
        let message::PushNotification::Group(n) = message::notification(&push(typ, 0, content))
            .unwrap()
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(n.group, 77);
        assert_eq!(n.member, "u_member");
        assert_eq!(n.operator.as_deref(), expected);
        assert_eq!(
            n.kind,
            if typ == 33 {
                "group_increase"
            } else {
                "group_decrease"
            }
        );
    }
    for (typ, operator) in [(33, b(1, b(1, "u_operator"))), (34, b"u_operator".to_vec())] {
        assert!(
            message::notification(&push(
                typ,
                0,
                [u(1, 77), b(3, "u_member"), u(4, 131), b(5, operator)].concat()
            ))
            .is_err()
        );
    }
}

#[test]
fn online_devices_come_from_push_params_not_a_bare_sync_ack() {
    let row = |id, state, kind| {
        b(
            4,
            [u(1, id), u(2, kind), u(3, state), b(11, "Synthetic device")].concat(),
        )
    };
    let raw = [u(3, 19), row(50, 1, 5), row(51, 2, 2), row(52, 0, 5)].concat();
    assert_eq!(sso::sync::params_nonce(&raw).unwrap(), Some(19));
    let devices = sso::sync::online_devices(&raw).unwrap();
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].app_id, 50);
    assert_eq!(devices[0].device_kind, "电脑");
    assert_eq!(devices[1].device_kind, "手机");
    assert!(sso::sync::online_devices(&u(3, 19)).unwrap().is_empty());
    // A received authenticated protobuf with all defaults is an empty list;
    // no received push still times out in the account layer.
    assert!(sso::sync::online_devices(&[]).unwrap().is_empty());
    assert_eq!(sso::sync::params_nonce(&row(50, 1, 5)).unwrap(), None);
    assert_eq!(sso::sync::online_devices(&row(50, 1, 5)).unwrap().len(), 1);
    assert!(sso::sync::online_devices(&u(1, 0)).unwrap().is_empty());
    assert!(sso::sync::params_nonce(&u(3, u64::MAX)).is_err());
    assert!(sso::sync::online_devices(&[u(1, 1), raw.clone()].concat()).is_err());
    assert!(sso::sync::online_devices(&[raw, u(4, 1)].concat()).is_err());
    let notice = push(
        0x210,
        349,
        b(
            5,
            [u(1, 1600001602), u(2, 50), u(3, 5), b(5, "Mac")].concat(),
        ),
    );
    let message::PushNotification::OnlineDevices(devices) =
        message::notification(&notice).unwrap().unwrap()
    else {
        panic!()
    };
    assert_eq!(devices[0].app_id, 50);
}
#[test]
fn push_ack_echoes_trans_info_without_copying_response_credentials() {
    let entry = [b(1, "routing-key"), b(2, "synthetic-route")].concat();
    let base = [
        b(15, "trace"),
        b(16, "u_owner"),
        b(23, b(1, "client_conn_seq")),
    ]
    .concat();
    let incoming = [
        b(23, &entry),
        b(23, b(1, "another-route")),
        b(24, "not-a-signature"),
        u(25, 1),
    ]
    .concat();
    let ack = codec::decode(&sso::push_ack_reserve(&base, &incoming).unwrap(), 32).unwrap();
    assert_eq!(codec::blob(&ack, 16).unwrap(), Some(b"u_owner".as_slice()));
    assert_eq!(ack.iter().filter(|f| f.number == 23).count(), 2);
    assert!(ack.iter().all(|f| !matches!(f.number, 24 | 25)));
    assert!(sso::push_ack_reserve(&base, &u(23, 1)).is_err());
}
#[test]
fn unhandled_push_diagnostics_expose_only_numeric_routing_metadata() {
    let raw = push(0x210, 350, b(1, "private-content"));
    assert_eq!(
        message::push_diagnostics(&raw),
        serde_json::json!({"messageType":528,"messageSubType":350})
    );
    assert_eq!(message::push_diagnostics(&[0xff]), serde_json::json!({}));
}

#[test]
fn contact_sync_invalidates_known_changes_and_reports_unknown_operations() {
    let raw = push(528, 39, b(1, u(2, 214)));
    assert!(matches!(
        message::notification(&raw).unwrap(),
        Some(message::PushNotification::RosterChanged(_))
    ));
    assert!(matches!(
        message::notification(&push(528, 38, u(1, 1))).unwrap(),
        Some(message::PushNotification::GroupAppUpdate)
    ));
    for (op, tag) in [(5, 14), (20, 8), (21, 11), (40, 9), (60, 10), (80, 12)] {
        let raw = push(
            528,
            39,
            b(1, [u(2, op), b(tag, b(1, "synthetic"))].concat()),
        );
        let message::PushNotification::RosterChanged(ops) =
            message::notification(&raw).unwrap().unwrap()
        else {
            panic!()
        };
        assert_eq!(ops, vec![op as u32]);
        assert_eq!(
            message::push_diagnostics(&raw)["noticeOperations"],
            serde_json::json!([op])
        );
    }
    let unknown = push(528, 39, b(1, u(2, 999)));
    assert!(message::notification(&unknown).is_err());
    assert_eq!(
        message::push_diagnostics(&unknown)["noticeOperations"],
        serde_json::json!([999])
    );
    assert!(message::notification(&push(528, 39, b(1, u(2, 20)))).is_err());
}

#[test]
fn config_push_ack_matches_independent_icqq_jce_fixture() {
    // Generated by the existing ICQQ JCE encoder, using synthetic data only.
    let raw = "10032c3c403756235151536572766963652e436f6e666967507573685376632e4d61696e53657276616e746607507573685265717d0000310800010607507573685265711d0000210a10032d00001073796e7468657469632d636f6e666967330000011f71fb04cb0b8c980ca80c";
    let ack = "10032c3c403756235151536572766963652e436f6e666967507573685376632e4d61696e53657276616e74660850757368526573707d000032080001060850757368526573701d0000210a1003230000011f71fb04cb3d00001073796e7468657469632d636f6e6669670b8c980ca80c";
    let raw = hex::decode(raw).unwrap();
    let ack = hex::decode(ack).unwrap();
    let config = sso::config_push::parse(&raw).unwrap();
    assert_eq!(config.kind, 3);
    assert_eq!(config.acknowledgement(55), ack);
    let framed = [(raw.len() as u32 + 4).to_be_bytes().to_vec(), raw.clone()].concat();
    assert_eq!(
        sso::config_push::parse(&framed)
            .unwrap()
            .acknowledgement(55),
        [(ack.len() as u32 + 4).to_be_bytes().to_vec(), ack].concat()
    );
    // Timeout/context/status are optional wrapper fields after the payload.
    for len in 0..raw.len() - 6 {
        assert!(
            sso::config_push::parse(&raw[..len]).is_err(),
            "truncated at {len}"
        );
    }
    assert!(sso::config_push::parse(&[0, 0, 0, 5]).is_err());
    let raw=hex::decode("10032c3c403756235151536572766963652e436f6e666967507573685376632e4d61696e53657276616e746607507573685265717d0000310800010607507573685265711d0000210a10012d00001073796e7468657469632d636f6e666967330000011f71fb04cb0b8c980ca80c").unwrap();
    let ack=hex::decode("10032c3c403756235151536572766963652e436f6e666967507573685376632e4d61696e53657276616e74660850757368526573707d00001e080001060850757368526573701d00000d0a1001230000011f71fb04cb0b8c980ca80c").unwrap();
    assert_eq!(
        sso::config_push::parse(&raw).unwrap().acknowledgement(55),
        ack
    );
}
