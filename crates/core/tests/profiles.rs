//! Independent profile wire assertions; these do not represent QQ acceptance.
use tong_core::{
    codec::{self, Reader},
    crypto, login,
    profile::Profile,
    sso,
};
#[test]
fn pinned_profiles_keep_distinct_login_app_qr_and_device_fields() {
    for p in Profile::ALL {
        let raw = login::qr_fetch_profile(p, &[7; 16], "Synthetic", p.sub_app_id()).unwrap();
        let mut r = Reader::new(&raw[43..raw.len() - 1]);
        assert_eq!(r.u16().unwrap(), 0);
        assert_eq!(r.u32().unwrap(), p.app_id());
        r.bytes(11).unwrap();
        let count = r.u16().unwrap();
        let mut fields = std::collections::BTreeMap::new();
        for _ in 0..count {
            fields.insert(r.u16().unwrap(), r.sized16().unwrap().to_vec());
        }
        r.end().unwrap();
        let mut app = Reader::new(&fields[&0x16]);
        assert_eq!(app.u32().unwrap(), 0);
        assert_eq!(app.u32().unwrap(), p.app_id());
        assert_eq!(app.u32().unwrap(), p.sub_app_id());
        assert_eq!(fields[&0x35], p.sso_version().to_be_bytes());
        assert_eq!(fields[&0x66], p.sso_version().to_be_bytes());
        // BotAppInfo.QrCodeTlvVersion is byte, followed by two uints and a byte.
        assert_eq!(fields[&0x1d], [0, 0, 0, 0x7f, 0xfc, 0, 0, 0, 0, 0]);
        let meta = codec::decode(&fields[&0xd1], 32).unwrap();
        let device = codec::decode(codec::blob(&meta, 1).unwrap().unwrap(), 32).unwrap();
        assert_eq!(codec::blob(&device, 1).unwrap().unwrap(), p.os().as_bytes());
        let transport = login::qr_transport_profile(p, &raw, 123).unwrap();
        assert_eq!(&transport[3..7], &p.app_id().to_be_bytes());
        let keys = login::derive_keys(&[1; 24]).unwrap();
        let wire = login::oicq_profile(p, b"body", 0x812, 7, 0, &keys).unwrap();
        match p {
            Profile::Linux | Profile::Linux55173 => {
                assert_eq!(&wire[7..9], &7u16.to_be_bytes());
                assert_eq!(&wire[16..20], &19u32.to_be_bytes());
                assert_eq!(&wire[20..24], &13172u32.to_be_bytes());
            }
            Profile::Mac => {
                assert_eq!(&wire[7..9], &0u16.to_be_bytes());
                // Independent Mac WtLogin builder: flag/method, reserved dword,
                // type 2, short 0, app-client version, retry 0.
                assert_eq!(
                    &wire[13..28],
                    &[3, 135, 0, 0, 0, 0, 2, 0, 0, 0x33, 0x74, 0, 0, 0, 0]
                );
                assert_eq!(&wire[28..30], &[1, 1]);
            }
        }
        let t = std::collections::BTreeMap::from([
            (0x18, b"synthetic-a1".to_vec()),
            (0x1e, vec![7; 16]),
        ]);
        let a1 = login::a1_profile(p, 12345678, p.sub_app_id(), &[8; 16], "Synthetic", &t).unwrap();
        let mut r = Reader::new(&a1);
        assert_eq!(r.u16().unwrap(), 9);
        let n = r.u16().unwrap();
        let mut fields = std::collections::BTreeMap::new();
        for _ in 0..n {
            fields.insert(r.u16().unwrap(), r.sized16().unwrap().to_vec());
        }
        let app = &fields[&0x100];
        assert_eq!(&app[6..10], &p.app_id().to_be_bytes());
        assert_eq!(&app[10..14], &p.sub_app_id().to_be_bytes());
        let inner = crypto::tea_decrypt(&fields[&0x144], &[7; 16]).unwrap();
        assert!(inner.windows(p.os().len()).any(|b| b == p.os().as_bytes()));
    }
    assert_ne!(Profile::Linux.qua(), Profile::Mac.qua());
    assert!(Profile::parse("macos-arm64-7.0.3-54395").is_err());
}
fn mac_signature() -> tong_core::signing::Signature {
    let mut plain = [0u8; 96];
    plain[87] = 1;
    plain[95] = 2;
    let mut sign = [0; 96];
    let mut previous = 0;
    for left in (0..48).rev() {
        sign[left] = plain[left] ^ previous;
        previous = sign[left];
        let right = 95 - left;
        sign[right] = plain[right] ^ previous;
        previous = sign[right];
    }
    tong_core::signing::Signature {
        sign_hex: hex::encode(sign),
        token_hex: "aabb".into(),
        extra_hex: "120166".into(),
    }
}
#[test]
fn mac_sso_carries_version_and_own_signature_without_linux_reserve() {
    let profile = Profile::Mac;
    let sig = mac_signature();
    let reserve = sso::reserve_for(
        profile,
        "0123456789abcdef0123456789abcdef",
        123,
        Some("u_synthetic"),
        true,
    )
    .unwrap();
    let request = sso::Request {
        profile,
        command: "wtlogin.trans_emp",
        sequence: 77,
        body: b"exact-body",
        app_id: profile.sub_app_id(),
        device: "0123456789abcdef0123456789abcdef",
        reserve: &reserve,
        family: 1,
    };
    let wire = sso::encode_login(&request, &sig).unwrap();
    let mut r = Reader::new(&wire);
    assert_eq!(r.u32().unwrap() as usize, wire.len());
    assert_eq!(r.u32().unwrap(), 12);
    assert_eq!(r.u8().unwrap(), 2);
    r.sized32().unwrap();
    r.u8().unwrap();
    r.sized32().unwrap();
    let plain = crypto::tea_decrypt(r.bytes(r.remaining()).unwrap(), &[0; 16]).unwrap();
    let mut r = Reader::new(&plain);
    let mut h = Reader::new(r.sized32().unwrap());
    assert_eq!(h.u32().unwrap(), 77);
    assert_eq!(h.u32().unwrap(), 537403747);
    h.u32().unwrap();
    assert_eq!(h.bytes(12).unwrap(), &[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    for _ in 0..5 {
        h.sized32().unwrap();
    }
    let n = h.u16().unwrap() as usize;
    assert_eq!(h.bytes(n - 2).unwrap(), b"7.0.3-54395");
    let reserve = codec::decode(h.sized32().unwrap(), 128).unwrap();
    assert!(codec::blob(&reserve, 12).unwrap().is_none());
    assert!(codec::scalar(&reserve, 26).unwrap().is_none());
    let signature = codec::decode(codec::blob(&reserve, 24).unwrap().unwrap(), 32).unwrap();
    assert_eq!(codec::blob(&signature, 1).unwrap().unwrap().len(), 96);
    h.end().unwrap();
    assert_eq!(r.sized32().unwrap(), b"exact-body");
    r.end().unwrap();
    let linux = sso::Request {
        profile: Profile::Linux,
        app_id: 537403759,
        ..request
    };
    assert!(sso::encode_login(&linux, &sig).is_err());
    assert!(tong_core::profile::mac_signature::validate(&[0; 96], 96).is_err());
    assert!(tong_core::profile::mac_signature::validate(&[0; 28], 28).is_err());
}
#[test]
fn mac_registration_missing_result_is_not_an_explicit_rejection() {
    for body in [
        vec![],
        codec::bytes(7, []),
        codec::bytes(7, codec::bytes(2, [])),
    ] {
        assert_eq!(
            sso::mac::registration_response(&body).unwrap_err().code,
            "REGISTER_RESPONSE_EMPTY"
        );
    }
    assert_eq!(
        sso::mac::registration_response(&codec::bytes(7, codec::bytes(2, "rejected")))
            .unwrap_err()
            .code,
        "REGISTER_REJECTED"
    );
}
#[test]
fn mac_registration_heartbeat_and_business_platform_are_explicit() {
    let body = sso::mac::registration("0123456789abcdef0123456789abcdef", "Macmini8_1", 7).unwrap();
    let f = codec::decode(&body, 128).unwrap();
    assert_eq!(codec::scalar(&f, 1).unwrap(), Some(735));
    let reg = codec::decode(codec::blob(&f, 9).unwrap().unwrap(), 64).unwrap();
    assert_eq!(
        codec::blob(&reg, 3).unwrap(),
        Some(b"7.0.3-54395".as_slice())
    );
    let device = codec::decode(codec::blob(&reg, 6).unwrap().unwrap(), 32).unwrap();
    assert_eq!(codec::blob(&device, 2).unwrap(), Some(b"22.6.0".as_slice()));
    assert_eq!(codec::blob(&device, 5).unwrap(), Some(b"mac".as_slice()));
    assert!(sso::mac::registration_response(&[]).is_err());
    assert!(sso::mac::registration_response(&codec::uint(1, 0)).is_err());
    assert!(
        sso::mac::registration_response(&codec::bytes(7, codec::bytes(2, "register success")))
            .is_ok()
    );
    assert_eq!(sso::mac::heartbeat(), codec::uint(1, 1));
    assert!(
        Profile::Mac
            .needs_signature(2, "wtlogin.trans_emp")
            .unwrap()
    );
    assert!(Profile::Mac.needs_signature(2, sso::SEND).unwrap());
    assert!(
        Profile::Mac.needs_signature(0, sso::SEND).unwrap(),
        "Linux policy cannot disable Mac's native required set"
    );
    assert!(
        !Profile::Mac.needs_signature(1, "Unlisted.Command").unwrap(),
        "Linux sign-all does not replace Mac classification"
    );
    let raw = tong_core::forward::download_profile(Profile::Mac, "u_synthetic", "resource");
    let fields = codec::decode(&raw, 64).unwrap();
    let attr = codec::decode(codec::blob(&fields, 15).unwrap().unwrap(), 32).unwrap();
    assert_eq!(codec::scalar(&attr, 2).unwrap(), Some(1));
    assert_eq!(codec::scalar(&attr, 3).unwrap(), Some(7));
}
