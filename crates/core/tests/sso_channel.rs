use tong_core::{
    codec::{self, bytes, uint},
    contacts, oidb, sso,
};

#[test]
fn easy_login_uses_zero_key_account_envelope_and_never_admits_business_commands() {
    let signature = tong_core::signing::Signature {
        sign_hex: "11".repeat(48),
        token_hex: String::new(),
        extra_hex: "120166".into(),
    };
    let reserve = sso::reserve("1234567890abcdef1234567890abcdef", 100, None, true).unwrap();
    for command in [
        tong_core::login::easy::KEY_EXCHANGE,
        tong_core::login::easy::EASY_LOGIN,
    ] {
        let r = sso::Request {
            profile: tong_core::profile::Profile::Linux,
            command,
            sequence: 7,
            body: b"encrypted-login",
            app_id: 537403759,
            device: "1234567890abcdef1234567890abcdef",
            reserve: &reserve,
            family: 1,
        };
        let wire = sso::encode_nt_login(&r, 12345678, &signature).unwrap();
        let mut reader = codec::Reader::new(&wire);
        assert_eq!(reader.u32().unwrap() as usize, wire.len());
        assert_eq!(reader.u32().unwrap(), 12);
        assert_eq!(reader.u8().unwrap(), 2);
        assert!(reader.sized32().unwrap().is_empty());
        assert_eq!(reader.u8().unwrap(), 0);
        assert_eq!(reader.sized32().unwrap(), b"12345678");
        let plain =
            tong_core::crypto::tea_decrypt(reader.bytes(reader.remaining()).unwrap(), &[0; 16])
                .unwrap();
        let mut inner = codec::Reader::new(&plain);
        let mut head = codec::Reader::new(inner.sized32().unwrap());
        assert_eq!(head.u32().unwrap(), 7);
        assert_eq!(inner.sized32().unwrap(), b"encrypted-login");
    }
    let r = sso::Request {
        profile: tong_core::profile::Profile::Linux,
        command: sso::SEND,
        sequence: 7,
        body: b"message",
        app_id: 537403759,
        device: "1234567890abcdef1234567890abcdef",
        reserve: &reserve,
        family: 1,
    };
    assert_eq!(
        sso::encode_nt_login(&r, 12345678, &signature)
            .unwrap_err()
            .code,
        "SSO_LIFECYCLE_COMMAND"
    );
}

#[test]
fn fixed_signing_policy_is_not_the_action_registry() {
    assert_eq!(sso::NATIVE_COMMANDS.lines().count(), 136);
    for (cmd, signed) in [
        (sso::SEND, true),
        (contacts::GROUP_DETAIL, true),
        (contacts::PROFILE, false),
        (contacts::LOGIN_DAYS, false),
        ("Synthetic.Echo", false),
    ] {
        assert!(!sso::needs_signature(0, cmd).unwrap());
        assert!(sso::needs_signature(1, cmd).unwrap());
        assert_eq!(sso::needs_signature(2, cmd).unwrap(), signed);
        assert!(sso::needs_signature(3, cmd).is_err());
    }
    assert!(sso::ordinary_command("Synthetic.Echo").is_ok());
    assert!(sso::ordinary_command("trpc.o3.ecdh_access.EcdhAccess.SsoSecureA2Access").is_err());
    assert!(sso::ordinary_command("bad\ncommand").is_err());
}
#[test]
fn oidb_ack_success_and_business_rejection_are_independent() {
    assert!(oidb::response(&[], 0xed3, 1, false).is_ok());
    assert!(oidb::response(&[], 0xfe1, 2, true).is_err());
    assert_eq!(
        oidb::response(&uint(3, 9), 0xed3, 1, false)
            .unwrap_err()
            .code,
        "OIDB_REJECTED"
    );
    assert_eq!(
        oidb::response(&uint(1, 1), 0xed3, 1, false)
            .unwrap_err()
            .code,
        "OIDB_RESPONSE_MISMATCH"
    );
}
#[test]
fn profile_uses_uin_form_and_binds_response_identity() {
    let label = bytes(4, "creator");
    let labels = [bytes(1, label), bytes(1, bytes(4, "gamer"))].concat();
    let req = codec::decode(&contacts::profile_request(12345), 256).unwrap();
    assert_eq!(codec::scalar(&req, 12).unwrap(), Some(1));
    let profile_body = codec::blob(&req, 4).unwrap().unwrap();
    let profile_body = codec::decode(profile_body, 256).unwrap();
    let requested_keys = profile_body
        .iter()
        .filter(|field| field.number == 3)
        .map(|field| {
            let codec::Value::Bytes(key) = &field.value else {
                panic!("profile key uses a bytes wrapper")
            };
            let key = codec::decode(key, 8).unwrap();
            codec::scalar(&key, 1).unwrap().unwrap()
        })
        .collect::<Vec<_>>();
    assert!(requested_keys.contains(&104));
    let props = [
        bytes(2, [uint(1, 20002), bytes(2, "fixture")].concat()),
        bytes(1, [uint(1, 20037), uint(2, 21)].concat()),
        bytes(2, [uint(1, 104), bytes(2, &labels)].concat()),
    ]
    .concat();
    let row = [
        uint(3, 12345),
        bytes(1, "u_fixture"),
        bytes(2, props.clone()),
    ]
    .concat();
    let response = bytes(4, bytes(1, row));
    let v = contacts::profile_response(&response, 12345).unwrap();
    assert_eq!(v["nickname"], "fixture");
    assert_eq!(v["age"], 21);
    assert_eq!(v["labels"], serde_json::json!(["creator", "gamer"]));
    let uid_request =
        codec::decode(&contacts::profile_request_uid("u_fixture").unwrap(), 256).unwrap();
    assert_eq!(codec::scalar(&uid_request, 12).unwrap().unwrap_or(0), 0);
    let uid_body = codec::decode(codec::blob(&uid_request, 4).unwrap().unwrap(), 256).unwrap();
    assert_eq!(codec::blob(&uid_body, 1).unwrap(), Some(&b"u_fixture"[..]));
    assert_eq!(
        contacts::profile_response_uid(&response, "u_fixture").unwrap()["user_id"],
        12345
    );
    assert!(contacts::profile_response_uid(&response, "u_wrong").is_err());
    let numeric = bytes(
        4,
        bytes(
            1,
            [uint(1, 12345), uint(3, 12345), bytes(2, &props)].concat(),
        ),
    );
    let numeric_profile = contacts::profile_response(&numeric, 12345).unwrap();
    assert!(numeric_profile.get("uid").is_none());
    for missing in ["level", "status", "battery_status", "qidian_crew_flag"] {
        assert!(
            numeric_profile.get(missing).is_none(),
            "absent properties must remain unknown"
        );
    }
    assert!(contacts::profile_response(&numeric, 12346).is_err());
    assert_eq!(
        contacts::profile_response(&response, 12346)
            .unwrap_err()
            .code,
        "PROFILE_OWNER_MISMATCH"
    );
    assert!(contacts::profile_response(&[], 12345).is_err());
    let duplicate = bytes(4, bytes(1, bytes(2, [props.clone(), props].concat())));
    assert_eq!(
        contacts::profile_response(&duplicate, 12345)
            .unwrap_err()
            .code,
        "PROFILE_DUPLICATE_PROPERTY"
    );
    let bad = bytes(
        4,
        bytes(
            1,
            bytes(2, bytes(2, [uint(1, 20002), bytes(2, [255])].concat())),
        ),
    );
    assert!(contacts::profile_response(&bad, 12345).is_err());
    let malformed_label = bytes(1, bytes(4, [0xff]));
    let malformed_property = bytes(2, [uint(1, 104), bytes(2, malformed_label)].concat());
    let malformed_labels = bytes(4, bytes(1, bytes(2, malformed_property)));
    assert_eq!(
        contacts::profile_response(&malformed_labels, 12345)
            .unwrap_err()
            .code,
        "CONTACT_TEXT_INVALID"
    );
}

#[test]
fn login_days_request_and_response_are_bound_to_the_requested_uin() {
    let request = contacts::login_days_request(12345).unwrap();
    let fields = codec::decode(&request, 8).unwrap();
    assert_eq!(codec::scalar(&fields, 2).unwrap(), Some(0));
    let query: serde_json::Value =
        serde_json::from_slice(codec::blob(&fields, 3).unwrap().unwrap()).unwrap();
    assert_eq!(
        query["msg_req_basic_info"]["uint64_request_uin"],
        serde_json::json!([12345])
    );
    assert_eq!(query["uint32_req_login_info"], 1);
    assert_eq!(
        contacts::login_days_request(0).unwrap_err().code,
        "LOGIN_DAYS_UIN_INVALID"
    );

    let response = bytes(
        4,
        br#"{"msg_rsp_basic_info":{"rpt_msg_basic_info":[{"uint64_uin":54321,"uint32_login_days":9},{"uint64_uin":"12345","uint32_login_days":365}]}}"#,
    );
    assert_eq!(
        contacts::login_days_response(&response, 12345).unwrap(),
        365
    );
    let zero = bytes(
        4,
        br#"{"msg_rsp_basic_info":{"rpt_msg_basic_info":[{"uint64_uin":12345,"uint32_login_days":0}]}}"#,
    );
    assert_eq!(contacts::login_days_response(&zero, 12345).unwrap(), 0);
    assert_eq!(
        contacts::login_days_response(&response, 12346)
            .unwrap_err()
            .code,
        "LOGIN_DAYS_USER_MISSING"
    );
    for invalid in [
        vec![],
        bytes(4, b"not json"),
        bytes(4, br#"{"msg_rsp_basic_info":{"rpt_msg_basic_info":[{"uint64_uin":12345}]}}"#),
        bytes(4, br#"{"msg_rsp_basic_info":{"rpt_msg_basic_info":[{"uint64_uin":12345,"uint32_login_days":-1}]}}"#),
    ] {
        assert_eq!(
            contacts::login_days_response(&invalid, 12345)
                .unwrap_err()
                .code,
            "LOGIN_DAYS_RESPONSE_INVALID"
        );
    }
    assert_eq!(
        contacts::login_days_response(
            &bytes(4, br#"{"msg_rsp_basic_info":{"rpt_msg_basic_info":[]}}"#),
            12345
        )
        .unwrap_err()
        .code,
        "LOGIN_DAYS_USER_MISSING"
    );
    let duplicate = [
        bytes(4, br#"{"msg_rsp_basic_info":{"rpt_msg_basic_info":[{"uint64_uin":12345,"uint32_login_days":1}]}}"#),
        bytes(4, br#"{"msg_rsp_basic_info":{"rpt_msg_basic_info":[{"uint64_uin":12345,"uint32_login_days":2}]}}"#),
    ]
    .concat();
    assert_eq!(
        contacts::login_days_response(&duplicate, 12345)
            .unwrap_err()
            .code,
        "PROTO_DUPLICATE"
    );
    assert_eq!(
        contacts::login_days_response(&zero, 0).unwrap_err().code,
        "LOGIN_DAYS_UIN_INVALID"
    );
}
#[test]
fn group_detail_requires_results_and_checks_both_group_identifiers() {
    let f = [uint(10, 8), uint(45, 101), bytes(15, "detail")].concat();
    let data = bytes(4, bytes(1, [uint(1, 12345), bytes(3, f.clone())].concat()));
    assert_eq!(
        contacts::group_detail_response(&data, 12345, 100).unwrap()["group_all_shut"],
        -1
    );
    assert_eq!(
        contacts::group_detail_response(&data, 12346, 100)
            .unwrap_err()
            .code,
        "GROUP_DETAIL_MISMATCH"
    );
    let bad = bytes(4, bytes(1, bytes(3, [f, uint(21, 12346)].concat())));
    assert!(contacts::group_detail_response(&bad, 12345, 100).is_err());
    assert!(contacts::group_detail_response(&bytes(4, bytes(1, [])), 12345, 100).is_err());
}

#[test]
fn group_detail_rejects_business_failure_even_with_valid_stale_details() {
    let details = [bytes(15, "stale detail"), uint(56, 1)].concat();
    let row = [uint(1, 12345), bytes(3, &details)].concat();
    for body in [
        [bytes(1, &row), bytes(2, "batch rejected")].concat(),
        bytes(1, [row.clone(), uint(2, 7)].concat()),
    ] {
        let response = bytes(4, body);
        assert_eq!(
            contacts::group_detail_response(&response, 12345, 100)
                .unwrap_err()
                .code,
            "GROUP_DETAIL_REJECTED"
        );
        assert_eq!(
            contacts::group_detail_fields(&response, 12345)
                .unwrap_err()
                .code,
            "GROUP_DETAIL_REJECTED"
        );
    }
    assert!(
        contacts::group_detail_fields(
            &bytes(4, bytes(1, [row, uint(2, 0), uint(2, 0)].concat())),
            12345
        )
        .is_err()
    );
}

#[test]
fn group_detail_distinguishes_public_code_and_internal_uin_at_range_boundaries() {
    for (prefix, offset) in [
        (0, 202),
        (10, 202),
        (11, 469),
        (19, 469),
        (20, 2080),
        (66, 2080),
        (67, 1943),
        (156, 1943),
        (157, 1990),
        (209, 1990),
        (210, 3890),
        (309, 3890),
        (310, 3490),
        (335, 3490),
        (336, 2265),
        (386, 2265),
        (387, 3490),
        (499, 3490),
        (500, 0),
        (4294, 0),
    ] {
        let code = prefix * 1_000_000 + 12345;
        let uin = u64::from(prefix + offset) * 1_000_000 + 12345;
        let response = |public: Option<u64>, internal: u64| {
            bytes(
                4,
                bytes(
                    1,
                    [
                        public.map_or_else(Vec::new, |v| uint(1, v)),
                        bytes(3, [bytes(15, "fixture"), uint(21, internal)].concat()),
                    ]
                    .concat(),
                ),
            )
        };
        for public in [Some(u64::from(code)), None] {
            let actual = contacts::group_detail_response(&response(public, uin), code, 0).unwrap();
            assert_eq!(actual["group_id"], code);
            assert_eq!(actual["group_name"], "fixture");
        }
        for bad in [
            response(Some(u64::from(code) + 1), uin),
            response(Some(u64::from(code)), uin + 1),
        ] {
            assert_eq!(
                contacts::group_detail_response(&bad, code, 0)
                    .unwrap_err()
                    .code,
                "GROUP_DETAIL_MISMATCH"
            );
        }
        if offset != 0 {
            assert_eq!(
                contacts::group_detail_response(
                    &response(Some(u64::from(code)), u64::from(code)),
                    code,
                    0
                )
                .unwrap_err()
                .code,
                "GROUP_DETAIL_MISMATCH"
            );
        }
    }
    assert_eq!(
        contacts::group_detail_response(
            &bytes(4, bytes(1, bytes(3, bytes(15, "unbound")))),
            12345,
            0
        )
        .unwrap_err()
        .code,
        "GROUP_DETAIL_IDENTITY_MISSING"
    );
}

#[test]
fn private_send_uses_c2c_control_and_private_receipt() {
    use tong_core::message::{self, OutgoingSegment, Target};
    let body = message::encode_message(
        &Target::Private {
            uid: "u_fixture".into(),
            uin: Some(12345),
        },
        &[OutgoingSegment::Text("test".into())],
        7,
        8,
    )
    .unwrap();
    let fields = codec::decode(&body, 64).unwrap();
    let route = codec::decode(codec::blob(&fields, 1).unwrap().unwrap(), 16).unwrap();
    let c2c = codec::decode(codec::blob(&route, 1).unwrap().unwrap(), 16).unwrap();
    assert_eq!(codec::scalar(&c2c, 1).unwrap(), Some(12345));
    assert_eq!(codec::blob(&fields, 6).unwrap(), Some([].as_slice()));
    assert!(codec::blob(&fields, 12).unwrap().is_some());
    let mut response = sso::Response {
        received_order: 1,
        protocol: 12,
        encryption: 1,
        packet_type: 0,
        sequence: 1,
        command: sso::SEND.into(),
        return_code: 0,
        uin: "12345".into(),
        error_message: vec![],
        session_id: vec![],
        reserve: vec![],
        body: [uint(3, 123), uint(14, 42)].concat(),
        error_trailer: vec![],
    };
    assert_eq!(
        message::send_result_for(&response, "12345", 1, true)
            .unwrap()
            .delivery,
        "server-accepted"
    );
    assert_eq!(
        message::send_result(&response, "12345", 1)
            .unwrap()
            .delivery,
        "unknown"
    );
    response.body = uint(1, 9);
    assert_eq!(
        message::send_result_for(&response, "12345", 1, true)
            .unwrap()
            .delivery,
        "server-rejected"
    );
}
#[test]
fn history_checks_identity_range_duplicates_and_structural_nulls() {
    use tong_core::history;
    let row = |group, sequence, sender, time| {
        [
            bytes(1, [uint(1, sender), bytes(8, uint(1, group))].concat()),
            bytes(
                2,
                [uint(1, 82), uint(4, 1), uint(5, sequence), uint(6, time)].concat(),
            ),
            bytes(3, bytes(1, bytes(2, bytes(1, bytes(1, "[已删除]"))))),
        ]
        .concat()
    };
    let body = |rows| bytes(3, [uint(3, 123), uint(4, 1), uint(5, 30), rows].concat());
    let valid = row(123, 2, 456, 1700000000);
    let response = body([bytes(6, row(123, 1, 0, 0)), bytes(6, &valid)].concat());
    let parsed = history::group_response(&response, 123, 1, 30).unwrap();
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].text, "[已删除]");
    assert!(
        history::group_response(&body(bytes(6, row(124, 2, 456, 1700000000))), 123, 1, 30).is_err()
    );
    assert!(
        history::group_response(&body(bytes(6, row(123, 31, 456, 1700000000))), 123, 1, 30)
            .is_err()
    );
    assert!(
        history::group_response(
            &body([bytes(6, &valid), bytes(6, &valid)].concat()),
            123,
            1,
            30
        )
        .is_err()
    );
    assert!(history::group_response(&[], 123, 1, 30).is_err());
    assert!(history::group_request(123, 1, 31).is_err());
}
