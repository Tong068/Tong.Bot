//! Cross-language vectors emitted by the actual Lagrange packet builders.
//! Synthetic inputs only; see scripts/mac-reference/README.md for reproduction.
use std::collections::BTreeMap;
use tong_core::{codec::Reader, crypto, login, profile::Profile, signing::Signature, sso};
const GUID: &str = "00112233445566778899aabbccddeeff";
fn vector(name: &str) -> Vec<u8> {
    let rows: BTreeMap<String, String> =
        serde_json::from_str(include_str!("fixtures/mac-lagrange-wire.json")).unwrap();
    hex::decode(&rows[name]).unwrap()
}
fn inner(packet: &[u8]) -> Vec<u8> {
    crypto::tea_decrypt(
        &packet[75..packet.len() - 1],
        &login::derive_keys(&[1; 24]).unwrap().shared,
    )
    .unwrap()
}
fn tlvs(body: &[u8]) -> BTreeMap<u16, Vec<u8>> {
    let mut r = Reader::new(body);
    let mut result = BTreeMap::new();
    for _ in 0..r.u16().unwrap() {
        assert!(
            result
                .insert(r.u16().unwrap(), r.sized16().unwrap().to_vec())
                .is_none()
        );
    }
    r.end().unwrap();
    result
}
#[test]
fn reference_ecdh_qr_poll_and_a1_match_actual_builders() {
    let p = Profile::Mac;
    let guid = hex::decode(GUID).unwrap().try_into().unwrap();
    let key = login::derive_keys(&[1; 24]).unwrap();
    assert_eq!(key.public.as_slice(), vector("ecdh_public"));
    assert_eq!(key.shared.as_slice(), vector("ecdh_shared"));
    for (name, uin, code2d) in [
        (
            "qr",
            0,
            login::qr_fetch_profile(p, &guid, "Synthetic", p.sub_app_id()).unwrap(),
        ),
        (
            "poll",
            0,
            login::qr_poll_profile(p, b"synthetic-qr-signature").unwrap(),
        ),
        (
            "qr_owned",
            12345678,
            login::qr_fetch_for_account(p, &guid, "Synthetic", p.sub_app_id(), 12345678).unwrap(),
        ),
        (
            "poll_owned",
            12345678,
            login::qr_poll_for_account(p, b"synthetic-qr-signature", 12345678).unwrap(),
        ),
        (
            "qr_device",
            12345678,
            login::mac_device_qr_fetch(&guid, "Synthetic", 12345678, b"synthetic-device-challenge")
                .unwrap(),
        ),
    ] {
        let expected = vector(name);
        let plain = inner(&expected);
        let seconds = u32::from_be_bytes(plain[14..18].try_into().unwrap());
        let body = login::qr_transport_profile(p, &code2d, seconds).unwrap();
        assert_eq!(body, plain, "{name} complete decrypted QR body");
        let wire = login::oicq_profile(p, &body, 0x812, 9, uin, &key).unwrap();
        assert_eq!(
            &wire[..30],
            &expected[..30],
            "{name} OICQ header including length"
        );
        // Only the 16 random bytes and TEA padding vary between builders.
        assert_eq!(&wire[46..75], &expected[46..75]);
        assert_eq!(inner(&wire), plain);
    }
    let expected = vector("a1");
    let plain = inner(&expected);
    let tickets = BTreeMap::from([(0x18, b"synthetic-A1".to_vec()), (0x1e, vec![7; 16])]);
    let body =
        login::a1_profile(p, 12345678, p.sub_app_id(), &guid, "Synthetic", &tickets).unwrap();
    assert_eq!(&body[..2], &plain[..2]);
    let mut ours = tlvs(&body[2..]);
    let mut theirs = tlvs(&plain[2..]);
    assert_eq!(
        crypto::tea_decrypt(&ours.remove(&0x144).unwrap(), &[7; 16]).unwrap(),
        crypto::tea_decrypt(&theirs.remove(&0x144).unwrap(), &[7; 16]).unwrap(),
        "A1 nested device TLVs"
    );
    assert_eq!(ours, theirs, "all A1 TLVs");
    let wire = login::oicq_profile(p, &body, 0x810, 9, 12345678, &key).unwrap();
    assert_eq!(&wire[..30], &expected[..30]);
    assert!(
        login::qr_fetch_for_account(
            Profile::Linux,
            &guid,
            "Synthetic",
            Profile::Linux.sub_app_id(),
            12345678
        )
        .is_err()
    );
    assert!(login::qr_poll_for_account(Profile::Linux, b"sig", 12345678).is_err());
}
fn signature() -> Signature {
    let mut raw = [0; 96];
    raw[87] = 1;
    raw[95] = 2;
    let mut sign = [0; 96];
    let mut previous = 0;
    for left in (0..48).rev() {
        sign[left] = raw[left] ^ previous;
        previous = sign[left];
        let right = 95 - left;
        sign[right] = raw[right] ^ previous;
        previous = sign[right];
    }
    Signature {
        sign_hex: hex::encode(sign),
        token_hex: "aabb".into(),
        extra_hex: "120166".into(),
    }
}
fn canonical_sso(wire: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut r = Reader::new(wire);
    assert_eq!(r.u32().unwrap() as usize, wire.len());
    let protocol = r.u32().unwrap();
    let enc = r.u8().unwrap();
    if protocol == 12 {
        assert!(r.sized32().unwrap().is_empty());
    } else {
        assert_eq!(protocol, 13);
        assert_eq!(r.u32().unwrap(), 78);
    }
    assert_eq!(r.u8().unwrap(), 0);
    let uin = r.sized32().unwrap().to_vec();
    let payload = r.bytes(r.remaining()).unwrap();
    let mut plain = match enc {
        0 => payload.to_vec(),
        2 => crypto::tea_decrypt(payload, &[0; 16]).unwrap(),
        _ => panic!("unexpected encryption"),
    };
    // Trace ID and TEA random padding are the only nondeterministic SSO fields.
    let traces: Vec<_> = plain
        .windows(55)
        .enumerate()
        .filter(|(_, v)| {
            v.starts_with(b"01-")
                && v[35] == b'-'
                && &v[52..] == b"-01"
                && v[3..35]
                    .iter()
                    .chain(v[36..52].iter())
                    .all(u8::is_ascii_hexdigit)
        })
        .map(|(i, _)| i)
        .collect();
    assert_eq!(traces.len(), 1);
    let i = traces[0];
    plain[i + 3..i + 35].fill(b'0');
    plain[i + 36..i + 52].fill(b'0');
    (uin, plain)
}
#[test]
fn reference_full_sso_envelopes_match_for_qr_a1_security_report_and_alive() {
    let p = Profile::Mac;
    let reserve = sso::reserve_for(p, GUID, 0, None, true).unwrap();
    for (name, command, uin, body) in [
        ("sso_qr", "wtlogin.trans_emp", 0, vector("qr")),
        (
            "sso_qr_owned",
            "wtlogin.trans_emp",
            12345678,
            vector("qr_owned"),
        ),
        ("sso_a1", "wtlogin.login", 12345678, vector("a1")),
        (
            "sso_security",
            "trpc.o3.ecdh_access.EcdhAccess.SsoEstablishShareKey",
            0,
            vec![1, 2, 3],
        ),
        (
            "sso_report",
            "trpc.o3.report.Report.SsoReport",
            12345678,
            vec![4, 5, 6],
        ),
    ] {
        let request = sso::Request {
            profile: p,
            command,
            sequence: 77,
            body: &body,
            app_id: p.sub_app_id(),
            device: GUID,
            reserve: &reserve,
            family: 1,
        };
        let ours = if command.starts_with("wtlogin.") {
            sso::encode_login_with_uin(&request, uin, &signature())
        } else {
            sso::encode_sign_task(&request, uin, &signature())
        }
        .unwrap();
        assert_eq!(canonical_sso(&ours), canonical_sso(&vector(name)), "{name}");
    }
    let alive = sso::alive_mac(78, GUID, 0, None, 0).unwrap();
    assert_eq!(canonical_sso(&alive), canonical_sso(&vector("alive")));
}
