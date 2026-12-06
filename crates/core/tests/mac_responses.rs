//! Synthetic replies independently constructed and parsed by Lagrange's actual
//! WtLogin + TransEmpService. Never a real QQ capture or acceptance claim.
use std::collections::BTreeMap;
use tong_core::{
    codec::{self, Reader},
    crypto, login,
    profile::Profile,
};

fn vector(name: &str) -> Vec<u8> {
    let v: BTreeMap<String, String> =
        serde_json::from_str(include_str!("fixtures/mac-lagrange-responses.json")).unwrap();
    hex::decode(&v[name]).unwrap()
}
fn decode(packet: &[u8], keys: &login::LoginKeys) -> tong_core::Result<Vec<u8>> {
    login::decode_oicq_profile(Profile::Mac, packet, 0x812, 13, 0, keys)
}
fn replace_cipher(template: &[u8], cipher: &[u8]) -> Vec<u8> {
    let mut out = template[..16].to_vec();
    out.extend(cipher);
    out.push(3);
    let len = out.len() as u16;
    out[1..3].copy_from_slice(&len.to_be_bytes());
    out
}
#[test]
fn mac_shared_and_nested_ecdh_replies_match_reference_parser_and_validate_binding() {
    let keys = login::derive_keys(&[1; 24]).unwrap();
    let plain = vector("response_qr_plain");
    for name in [
        "response_shared",
        "response_ecdh_compressed",
        "response_ecdh_uncompressed",
    ] {
        let packet = vector(name);
        assert_eq!(decode(&packet, &keys).unwrap(), plain, "{name}");
        let qr = login::decode_qr_profile(Profile::Mac, &decode(&packet, &keys).unwrap()).unwrap();
        assert_eq!(qr.signature, b"synthetic-response-sig");
        assert!(qr.image.starts_with(b"\x89PNG\r\n\x1a\n"));
        // Preserved Linux admission rule; its format cannot silently become Mac.
        assert_eq!(
            login::decode_oicq(&packet, 0x812, 0, 0, &keys)
                .unwrap_err()
                .code,
            "OICQ_RESPONSE_BRANCH"
        );
        for n in 0..packet.len() {
            assert!(decode(&packet[..n], &keys).is_err(), "truncation {n}");
        }
        for (offset, value) in [(0, 3), (3, 0), (5, 9), (8, 1), (12, 1)] {
            let mut bad = packet.clone();
            bad[offset] = value;
            assert!(decode(&bad, &keys).is_err(), "invalid header at {offset}");
        }
        let mut bad = packet.clone();
        *bad.last_mut().unwrap() = 2;
        assert_eq!(decode(&bad, &keys).unwrap_err().code, "OICQ_MARKER");
        assert!(decode(&packet, &login::derive_keys(&[3; 24]).unwrap()).is_err());
    }
    let mut flag = vector("response_shared");
    flag[13] = 3;
    flag[15] = 7;
    assert_eq!(
        decode(&flag, &keys).unwrap(),
        plain,
        "flag/state are not all-zero padding"
    );
}
#[test]
fn mac_random_key_branch_uses_the_key_from_its_own_attempt_and_never_falls_back() {
    let keys = login::derive_keys(&[1; 24]).unwrap();
    let first = login::oicq_profile(Profile::Mac, b"request1", 0x812, 1, 0, &keys).unwrap();
    let second = login::oicq_profile(Profile::Mac, b"request2", 0x812, 2, 0, &keys).unwrap();
    assert_eq!(
        &first[30..46],
        &second[30..46],
        "one random key per login attempt"
    );
    let random: &[u8; 16] = first[30..46].try_into().unwrap();
    let reference = vector("response_random");
    let plain = crypto::tea_decrypt(&reference[16..reference.len() - 1], &[9; 16]).unwrap();
    assert_eq!(plain, vector("response_qr_plain"));
    // Reference uses 09 test randomness. Re-encrypt under the key emitted by
    // this attempt; no production setter or fixed entropy path is introduced.
    let packet = replace_cipher(&reference, &crypto::tea_encrypt(&plain, random).unwrap());
    assert_eq!(decode(&packet, &keys).unwrap(), plain);
    let mut wrong_selector = packet.clone();
    wrong_selector[15] = 0;
    assert!(decode(&wrong_selector, &keys).is_err());
    assert!(
        decode(&packet, &login::derive_keys(&[1; 24]).unwrap()).is_err(),
        "retired attempt key not reusable"
    );
}
#[test]
fn mac_rejects_unsupported_keys_invalid_curve_points_and_incomplete_nested_cipher() {
    let keys = login::derive_keys(&[1; 24]).unwrap();
    let template = vector("response_ecdh_compressed");
    let mut invalid = vec![vec![0], vec![4; 25], vec![2; 24], vec![4; 50]];
    let mut noncanonical = vec![255; 25];
    noncanonical[0] = 2;
    invalid.push(noncanonical);
    let mut off_curve = vec![0; 49];
    off_curve[0] = 4;
    invalid.push(off_curve);
    // x=0 has no square root for x^3+3 on secp192k1.
    let mut no_root = vec![0; 25];
    no_root[0] = 2;
    invalid.push(no_root);
    for peer in invalid {
        let body = [
            (peer.len() as u16).to_be_bytes().to_vec(),
            peer,
            vec![0; 16],
        ]
        .concat();
        let packet = replace_cipher(
            &template,
            &crypto::tea_encrypt(&body, &keys.shared).unwrap(),
        );
        assert_eq!(
            decode(&packet, &keys).unwrap_err().code,
            "LOGIN_ECDH_PEER_INVALID"
        );
    }
    for body in [
        vec![],
        vec![0],
        vec![0, 25, 2],
        [
            25u16.to_be_bytes().to_vec(),
            keys.public.to_vec(),
            vec![1; 7],
        ]
        .concat(),
    ] {
        let packet = replace_cipher(
            &template,
            &crypto::tea_encrypt(&body, &keys.shared).unwrap(),
        );
        assert!(decode(&packet, &keys).is_err());
    }
    for (branch, code) in [
        (3, "MAC_OICQ_SESSION_KEY_UNAVAILABLE"),
        (1, "MAC_OICQ_ENCRYPTION_UNSUPPORTED"),
        (255, "MAC_OICQ_ENCRYPTION_UNSUPPORTED"),
    ] {
        let mut packet = vector("response_shared");
        packet[14] = branch;
        assert_eq!(decode(&packet, &keys).unwrap_err().code, code);
    }
}
fn tlvs(rows: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let mut out = (rows.len() as u16).to_be_bytes().to_vec();
    for (tag, v) in rows {
        out.extend(tag.to_be_bytes());
        out.extend((v.len() as u16).to_be_bytes());
        out.extend(v);
    }
    out
}
fn qr(command: u16, tail: Vec<u8>) -> Vec<u8> {
    let mut out = vector("response_qr_plain")[..54].to_vec();
    out[8..10].copy_from_slice(&command.to_be_bytes());
    out.extend(tail);
    out.push(3);
    let len = (out.len() - 5) as u16;
    out[2..4].copy_from_slice(&len.to_be_bytes());
    out[6..8].copy_from_slice(&len.to_be_bytes());
    out
}
#[test]
fn mac_qr_response_uses_its_metadata_schema_and_client_poll_window() {
    let plain = vector("response_qr_plain");
    let decoded = login::decode_qr_profile(Profile::Mac, &plain).unwrap();
    assert_eq!((decoded.expires, decoded.interval), (120, 2));
    // No Linux 0x1c timing requirement; field4 is GenInfo, not an unknown field.
    let mut r = Reader::new(&plain[54..plain.len() - 1]);
    assert_eq!(r.u8().unwrap(), 0);
    r.sized16().unwrap();
    let count = r.u16().unwrap();
    for _ in 0..count {
        assert_ne!(r.u16().unwrap(), 0x1c);
        r.sized16().unwrap();
    }
    r.end().unwrap();
    assert!(login::decode_qr(&plain).is_err());
    for n in 0..plain.len() {
        assert!(login::decode_qr_profile(Profile::Mac, &plain[..n]).is_err());
    }
    let rows = vec![
        (0x17, b"\x89PNG\r\n\x1a\nsynthetic".to_vec()),
        (0xd1, codec::bytes(2, "synthetic-url")),
    ];
    for bad_rows in [
        vec![],
        vec![rows[0].clone()],
        vec![rows[1].clone()],
        vec![rows[0].clone(), rows[0].clone(), rows[1].clone()],
        vec![
            rows[0].clone(),
            (
                0xd1,
                [
                    codec::bytes(2, "synthetic-url"),
                    codec::bytes(4, codec::bytes(1, "wrong-wire")),
                ]
                .concat(),
            ),
        ],
    ] {
        let body = qr(0x31, [vec![0, 0, 1, 1], tlvs(&bad_rows)].concat());
        assert!(login::decode_qr_profile(Profile::Mac, &body).is_err());
    }
    for (offset, value) in [(1, 1), (5, 1), (9, 0x12), (53, 0), (54, 1)] {
        let mut bad = plain.clone();
        bad[offset] = value;
        assert!(login::decode_qr_profile(Profile::Mac, &bad).is_err());
    }
}
#[test]
fn mac_qr_tag8_real_shape_extension_preserves_strict_boundaries() {
    // Only shape/lengths came from the failed live reply: D1 has 2/bytes/68,
    // 3/bytes/32, 8/varint/1, without DevInfo or GenInfo. All values are fake.
    let url = format!("https://example.invalid/{}", "q".repeat(44));
    assert_eq!(url.len(), 68);
    let base = [codec::bytes(2, &url), codec::bytes(3, "s".repeat(32))].concat();
    let wrap = |meta: Vec<u8>| {
        qr(
            0x31,
            [
                vec![0, 0, 1, 1],
                tlvs(&[(0x17, b"\x89PNG\r\n\x1a\nsynthetic".to_vec()), (0xd1, meta)]),
            ]
            .concat(),
        )
    };
    for value in [0, 1, u32::MAX as u64, u64::MAX] {
        let packet = wrap([base.clone(), codec::uint(8, value)].concat());
        assert!(login::decode_qr_profile(Profile::Mac, &packet).is_ok());
        let shape = login::mac_qr_metadata_shape(&packet).unwrap();
        assert_eq!(
            shape
                .iter()
                .map(|f| (f.layer, f.number, f.wire))
                .collect::<Vec<_>>(),
            vec![("qr.d1", 2, 2), ("qr.d1", 3, 2), ("qr.d1", 8, 0)]
        );
    }
    for (extension, code) in [
        (codec::bytes(8, b"wrong"), "SECURITY_PROTO_FIELDS"),
        ([vec![0x45], vec![0; 4]].concat(), "SECURITY_PROTO_FIELDS"),
        ([vec![0x41], vec![0; 8]].concat(), "SECURITY_PROTO_FIELDS"),
        (
            [codec::uint(8, 1), codec::uint(8, 0)].concat(),
            "PROTO_DUPLICATE",
        ),
        (vec![0x40, 0x81, 0], "SECURITY_PROTO_CANONICAL"),
        (vec![0x40, 0x80], "PACKET_TRUNCATED"),
        (
            [vec![0x40], vec![0xff; 10]].concat(),
            "PROTO_INTEGER_OVERFLOW",
        ),
        (codec::uint(9, 1), "SECURITY_PROTO_FIELDS"),
        (codec::bytes(2, b"duplicate-url"), "PROTO_DUPLICATE"),
        (vec![0x22, 0x7f, 1], "PACKET_TRUNCATED"),
    ] {
        assert_eq!(
            login::decode_qr_profile(Profile::Mac, &wrap([base.clone(), extension].concat()))
                .err()
                .unwrap()
                .code,
            code
        );
    }
    let missing_url = wrap([codec::bytes(3, "fake"), codec::uint(8, 1)].concat());
    assert_eq!(
        login::decode_qr_profile(Profile::Mac, &missing_url)
            .err()
            .unwrap()
            .code,
        "QR_FIELDS_MISSING"
    );
    assert!(login::decode_qr_profile(Profile::Mac, &wrap(codec::bytes(2, []))).is_err());
}

#[test]
fn mac_qr_tag8_shape_was_accepted_by_actual_reference_parser() {
    let plain = vector("response_qr_tag8_plain");
    let qr = login::decode_qr_profile(Profile::Mac, &plain).unwrap();
    assert_eq!(qr.signature, b"synthetic-response-sig");
    let shape = login::mac_qr_metadata_shape(&plain).unwrap();
    assert!(
        shape
            .iter()
            .any(|f| f.layer == "qr.d1" && f.number == 8 && f.wire == 0 && f.length == 1)
    );
}
#[test]
fn mac_poll_states_and_confirmation_require_real_material_not_special_proofs() {
    for (state, label) in [
        (0x30, "waiting"),
        (0x35, "confirm"),
        (0x11, "expired"),
        (0x36, "cancelled"),
    ] {
        let result =
            login::decode_poll_profile(Profile::Mac, &qr(0x12, vec![state, 9, 8, 7])).unwrap();
        let actual = match result {
            login::Poll::Waiting => "waiting",
            login::Poll::Confirmation => "confirm",
            login::Poll::Expired => "expired",
            login::Poll::Cancelled => "cancelled",
            _ => panic!("must not confirm"),
        };
        assert_eq!(actual, label);
    }
    assert_eq!(
        login::decode_poll_profile(Profile::Mac, &qr(0x12, vec![0x90]))
            .err()
            .unwrap()
            .code,
        "MAC_QR_INVALID"
    );
    assert!(login::decode_poll_profile(Profile::Mac, &qr(0x12, vec![0x99])).is_err());
    let tickets = vec![
        (0x18, b"synthetic-A1".to_vec()),
        (0x19, b"synthetic-no-pic".to_vec()),
        (0x1e, vec![7; 16]),
    ];
    let confirmed = |rows: &[(u16, Vec<u8>)]| {
        qr(
            0x12,
            [
                vec![0],
                12345678u64.to_be_bytes().to_vec(),
                vec![0; 4],
                tlvs(rows),
            ]
            .concat(),
        )
    };
    assert!(matches!(
        login::decode_poll_profile(Profile::Mac, &confirmed(&tickets)).unwrap(),
        login::Poll::Confirmed { uin: 12345678, .. }
    ));
    for omitted in 0..tickets.len() {
        let mut rows = tickets.clone();
        rows.remove(omitted);
        assert!(login::decode_poll_profile(Profile::Mac, &confirmed(&rows)).is_err());
    }
    assert_eq!(
        login::decode_poll_profile(Profile::Mac, &confirmed(&[(0x3f, vec![1])]))
            .err()
            .unwrap()
            .code,
        "MAC_QR_SPECIAL_LOGIN_UNSUPPORTED"
    );
}

#[test]
fn mac_device_poll_binds_account_proof_and_branch_and_rejects_malformed_tlvs() {
    for name in [
        "response_device_proof_plain",
        "response_device_proof_extra_plain",
    ] {
        match login::decode_mac_device_poll(&vector(name), 12345678).unwrap() {
            login::MacDevicePoll::Confirmed(proof) => {
                assert_eq!(proof.as_slice(), b"synthetic-device-proof")
            }
            _ => panic!("reference proof required"),
        }
    }
    let confirmed = |uin: u64, rows: &[(u16, Vec<u8>)]| {
        qr(
            0x12,
            [vec![0], uin.to_be_bytes().to_vec(), vec![0; 4], tlvs(rows)].concat(),
        )
    };
    let good = confirmed(12345678, &[(0x3f, b"synthetic-device-proof".to_vec())]);
    match login::decode_mac_device_poll(&good, 12345678).unwrap() {
        login::MacDevicePoll::Confirmed(proof) => {
            assert_eq!(proof.as_slice(), b"synthetic-device-proof")
        }
        _ => panic!("proof required"),
    }
    for length in 0..good.len() {
        assert!(login::decode_mac_device_poll(&good[..length], 12345678).is_err());
    }
    for uin in [0, 87654321, u32::MAX as u64 + 1] {
        assert!(
            login::decode_mac_device_poll(&confirmed(uin, &[(0x3f, vec![1])]), 12345678).is_err()
        );
    }
    for rows in [
        vec![],
        vec![(0x3f, vec![])],
        vec![(0x3f, vec![1; 32769])],
        vec![(0x3f, vec![1]), (0x3f, vec![2])],
    ] {
        assert!(login::decode_mac_device_poll(&confirmed(12345678, &rows), 12345678).is_err());
    }
    assert!(matches!(
        login::decode_mac_device_poll(
            &confirmed(12345678, &[(0x3f, vec![1]), (0x18, vec![2])]),
            12345678
        )
        .unwrap(),
        login::MacDevicePoll::Confirmed(_)
    ));
    assert!(matches!(
        login::decode_mac_device_poll(&qr(0x12, vec![0x35]), 12345678).unwrap(),
        login::MacDevicePoll::Confirmation
    ));
    assert!(matches!(
        login::decode_mac_device_poll(&qr(0x12, vec![0x11]), 12345678).unwrap(),
        login::MacDevicePoll::Expired
    ));
    assert!(matches!(
        login::decode_mac_device_poll(&qr(0x12, vec![0x36]), 12345678).unwrap(),
        login::MacDevicePoll::Cancelled
    ));
}
