use tong_core::{
    codec,
    message::{self, OutgoingSegment as S, Target},
};

#[test]
fn private_voice_retains_only_server_playback_and_checks_shape() {
    use codec::{bytes as b, uint as u};
    let private = Target::Private {
        uid: "u_receiver".into(),
        uin: Some(123),
    };
    let compatibility = [b(4, [u(1, 4), b(99, "opaque")].concat()), u(77, 9)].concat();
    let media = |bytes| S::Media {
        info: b(1, []),
        business: 12,
        compatibility: bytes,
    };
    let raw = message::encode_message(&private, &[media(compatibility.clone())], 1, 2).unwrap();
    let nested = |raw: &[u8], tag| {
        codec::blob(&codec::decode(raw, 64).unwrap(), tag)
            .unwrap()
            .unwrap()
            .to_vec()
    };
    let rich = nested(&nested(&raw, 3), 1);
    let f = codec::decode(&rich, 64).unwrap();
    assert_eq!(codec::scalar(&f, 77).unwrap(), Some(9));
    assert!(nested(&nested(&raw, 3), 1).ends_with(&compatibility));
    for invalid in [u(1, 4), b(4, []), [b(4, [8, 1]), b(2, [8, 1])].concat()] {
        assert_eq!(
            message::encode_message(&private, &[media(invalid)], 1, 2)
                .unwrap_err()
                .code,
            "VOICE_COMPATIBILITY_INVALID"
        );
    }
    let group = Target::Group {
        group_uin: "456".into(),
    };
    let raw = message::encode_message(&group, &[media(compatibility)], 1, 2).unwrap();
    assert!(
        codec::blob(&codec::decode(&nested(&nested(&raw, 3), 1), 64).unwrap(), 4)
            .unwrap()
            .is_none()
    );
}

#[test]
fn group_send_preserves_order_reply_and_mentions() {
    let group = Target::Group {
        group_uin: "123456".into(),
    };
    let parts = [
        S::Text("a&b".into()),
        S::At {
            uin: 12345679,
            uid: "u_synthetic".into(),
        },
        S::Face(14),
        S::Reply {
            sequence: 55,
            sender: 12345679,
            time: 100,
        },
    ];
    let wire = message::encode_message(&group, &parts, 3, 4).unwrap();
    let fields = codec::decode(&wire, 32).unwrap();
    let body = codec::blob(&fields, 3).unwrap().unwrap();
    let raw = [
        codec::bytes(
            1,
            [
                codec::uint(1, 12345679),
                codec::bytes(8, codec::uint(1, 123456)),
            ]
            .concat(),
        ),
        codec::bytes(
            2,
            [
                codec::uint(1, 82),
                codec::uint(4, 1),
                codec::uint(5, 2),
                codec::uint(6, 100),
            ]
            .concat(),
        ),
        codec::bytes(3, body),
    ]
    .concat();
    let decoded = message::decode(&raw).unwrap();
    assert!(decoded.complete_text);
    let data = serde_json::json!(decoded.segments);
    assert_eq!(data[0]["data"]["text"], "a&b");
    assert_eq!(data[1]["data"]["qq"], "12345679");
    assert_eq!(data[2]["data"]["id"], "14");
    assert_eq!(data[3]["data"]["sequence"], 55);
    assert!(message::encode_message(&group, &[S::Face(401)], 3, 4).is_err());
    assert!(
        message::encode_message(
            &group,
            &[S::At {
                uin: 12345679,
                uid: String::new()
            }],
            3,
            4
        )
        .is_err()
    );
}
