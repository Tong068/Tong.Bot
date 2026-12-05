use tong_core::{
    codec::{self, bytes as b, uint as u},
    history, message_actions as a,
};
#[test]
fn recall_requires_matching_per_message_confirmation() {
    let group_ack = [b(2, "Success"), u(3, 12345), u(5, 1), b(6, u(1, 0))].concat();
    assert!(a::recall_response_for(&group_ack, false, 123, Some(12345)).is_ok());
    assert!(a::recall_response_for(&b(2, "Success"), false, 123, Some(12345)).is_ok());
    assert!(a::recall_response_for(&u(1, 0), true, 123, None).is_ok());
    assert!(a::recall_response_for(&group_ack, false, 123, Some(12346)).is_err());
    assert!(a::recall_response_for(&[], false, 123, Some(12345)).is_err());
    assert!(
        a::recall_response_for(
            &[group_ack.clone(), u(1, 7)].concat(),
            false,
            123,
            Some(12345)
        )
        .is_err()
    );
    for private in [false, true] {
        let tag = if private { 5 } else { 4 };
        let info = if private { 3 } else { 1 };
        let seq = if private { 6 } else { 1 };
        let result = if private { 1 } else { 2 };
        let row = [b(info, u(seq, 123)), u(result, 0)].concat();
        assert!(a::recall_response(&b(tag, &row), private, 123).is_ok());
        assert!(a::recall_response(&b(tag, &row), private, 124).is_err());
        assert!(a::recall_response(&[], private, 123).is_err());
        assert!(a::recall_response(&[b(tag, &row), b(tag, &row)].concat(), private, 123).is_err());
        assert_eq!(
            a::recall_response(
                &b(tag, [b(info, u(seq, 123)), u(result, 7)].concat()),
                private,
                123
            )
            .unwrap_err()
            .code,
            "BUSINESS_REJECTED"
        );
    }
}
#[test]
fn read_report_binds_targets_and_confirms_progress() {
    let t = a::ReadTarget {
        group: false,
        id: 123,
        uid: "u_peer".into(),
        read: 0,
        latest: 80,
        time: 40,
    };
    let body = |uid: &str, seq| {
        b(
            4,
            [u(3, 123), b(4, uid), u(5, seq), u(6, 80), u(7, 40)].concat(),
        )
    };
    assert!(a::read_response(&body("u_peer", 80), std::slice::from_ref(&t), true).is_ok());
    assert_eq!(
        a::read_response(&body("u_peer", 79), std::slice::from_ref(&t), true)
            .unwrap_err()
            .code,
        "READ_NOT_CONFIRMED"
    );
    assert!(a::read_response(&body("u_wrong", 80), std::slice::from_ref(&t), false).is_err());
    assert!(a::read_response(&[], std::slice::from_ref(&t), false).is_err());
    let req = codec::decode(&a::read_request(&[t], false), 8).unwrap();
    let item = a::nested(&req, 2).unwrap();
    assert!(codec::scalar(&item, 4).unwrap().is_none());
}
#[test]
fn private_history_uses_nt_sequence_and_checks_both_participants() {
    let msg = |to, nt| {
        [
            b(1, [u(1, 123), b(2, "u_peer"), u(5, to)].concat()),
            b(
                2,
                [u(1, 166), u(4, 7), u(5, 900), u(6, 1000), u(11, nt)].concat(),
            ),
            b(3, b(1, b(2, b(1, b(1, "test"))))),
        ]
        .concat()
    };
    let rsp = |m| [b(4, "u_peer"), b(7, m)].concat();
    let parsed =
        history::private_response(&rsp(msg(456, 10)), 456, 123, "u_peer", Some((1, 30))).unwrap();
    assert_eq!(parsed.messages[0].sequence, "900");
    assert_eq!(parsed.messages[0].nt_sequence, Some(10));
    assert!(
        history::private_response(&rsp(msg(457, 10)), 456, 123, "u_peer", Some((1, 30))).is_err()
    );
    assert!(
        history::private_response(&rsp(msg(456, 0)), 456, 123, "u_peer", Some((1, 30))).is_err()
    );
    assert!(
        history::private_response(&rsp(msg(456, 31)), 456, 123, "u_peer", Some((1, 30))).is_err()
    );
    assert!(history::private_response(&u(1, 9), 456, 123, "u_peer", None).is_err());
    assert_eq!(
        history::private_response(&u(4, 2), 456, 123, "u_peer", None)
            .err()
            .unwrap()
            .code,
        "HISTORY_END_INVALID"
    );
    assert!(
        history::private_response(&u(1, 100000301), 456, 123, "u_peer", None)
            .unwrap()
            .complete
    );
}
#[test]
fn packed_confirmation_integers_have_overflow_and_wire_checks() {
    let f = codec::decode(&[u(1, 1), b(1, [2, 128, 1])].concat(), 8).unwrap();
    assert_eq!(codec::repeated_uint(&f, 1).unwrap(), vec![1, 2, 128]);
    assert!(codec::repeated_uint(&codec::decode(&b(1, [128]), 8).unwrap(), 1).is_err());
}
