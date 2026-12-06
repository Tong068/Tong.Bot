use tong_core::{codec, crypto, message, security, sso};
#[test]
fn authenticated_envelopes_reject_changes() {
    let key = [7; 32];
    let n = [3; 12];
    let b = security::encrypt(&key, &n, b"synthetic authenticated payload").unwrap();
    assert_eq!(
        security::decrypt(&key, &b).unwrap(),
        b"synthetic authenticated payload"
    );
    for at in [0, 12, b.len() - 1] {
        let mut corrupted = b.clone();
        corrupted[at] ^= 1;
        assert_eq!(
            security::decrypt(&key, &corrupted).unwrap_err().code,
            "SECURITY_GCM_REJECTED"
        );
    }
    assert!(security::decrypt(&[8; 32], &b).is_err());
}
#[test]
fn canonical_security_proto_has_no_ambiguity() {
    assert!(security::strict_fields(&[0x08, 0x80, 0], &[(1, 0)]).is_err());
    assert!(security::strict_fields(&[8, 1, 8, 1], &[(1, 0)]).is_err());
    assert!(security::strict_fields(&[16, 1], &[(1, 0)]).is_err());
    assert!(security::strict_fields(&[10, 1, 1], &[(1, 0)]).is_err());
}
#[test]
fn tea_and_proto_reject_truncation() {
    let b = crypto::tea_encrypt_with(b"synthetic", &[1; 16], &[2; 10]).unwrap();
    assert!(crypto::tea_decrypt(&b[..b.len() - 1], &[1; 16]).is_err());
    assert!(crypto::tea_decrypt(&b, &[4; 16]).is_err());
    for b in [&[0x80][..], &[10, 255, 255, 255, 255, 127][..], &[0][..]] {
        assert!(codec::decode(b, 10).is_err());
    }
}
fn response(body: Vec<u8>) -> sso::Response {
    sso::Response {
        received_order: 0,
        protocol: 12,
        encryption: 1,
        packet_type: 0,
        sequence: 1,
        command: sso::SEND.into(),
        return_code: 0,
        uin: "12345678".into(),
        error_message: vec![],
        session_id: vec![],
        reserve: vec![],
        body,
        error_trailer: vec![],
    }
}
#[test]
fn message_receipt_does_not_invent_success() {
    let accepted = [codec::uint(3, 1795943500), codec::uint(11, 42)].concat();
    assert_eq!(
        message::send_result(&response(accepted.clone()), "12345678", 1)
            .unwrap()
            .delivery,
        "server-accepted"
    );
    assert_eq!(
        message::send_result(&response(vec![]), "12345678", 1)
            .unwrap()
            .reason,
        "missing-message-identity"
    );
    for extra in [
        codec::uint(6, 1),
        codec::uint(10, 1),
        codec::uint(12, 1795943501),
        codec::uint(17, 1),
    ] {
        assert_eq!(
            message::send_result(&response([accepted.clone(), extra].concat()), "12345678", 1)
                .unwrap()
                .delivery,
            "server-accepted"
        );
    }
    assert_eq!(
        message::send_result(
            &response([codec::uint(3, 1795943500), codec::uint(11, 0)].concat()),
            "12345678",
            1
        )
        .unwrap()
        .reason,
        "missing-message-identity"
    );
    assert_eq!(
        message::send_result(&response(codec::uint(11, 42)), "12345678", 1)
            .unwrap()
            .delivery,
        "server-accepted"
    );
    assert_eq!(
        message::send_result(
            &response(
                [
                    accepted.clone(),
                    codec::bytes(7, [codec::uint(1, 2), codec::uint(2, 1)].concat()),
                ]
                .concat()
            ),
            "12345678",
            1
        )
        .unwrap()
        .delivery,
        "server-rejected"
    );
    assert_eq!(
        message::send_result(&response(codec::uint(1, 123)), "12345678", 1)
            .unwrap()
            .delivery,
        "server-rejected"
    );
    assert_eq!(
        message::send_result(&response(codec::uint(1, 241)), "12345678", 1)
            .unwrap()
            .delivery,
        "unknown"
    );
    let mut r = response(accepted);
    r.encryption = 2;
    assert!(message::send_result(&r, "12345678", 1).is_err());
    r.encryption = 1;
    assert!(message::send_result(&r, "12345679", 1).is_err());
}
