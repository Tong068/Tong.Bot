use std::collections::BTreeSet;
use tong_core::{codec, profile::Profile, sso};

#[test]
fn linux_profiles_preserve_default_and_native_command_sets() {
    assert_eq!(Profile::default(), Profile::Linux);
    assert_eq!(Profile::Linux.sub_app_id(), 537403759);
    assert_eq!(Profile::Linux55173.sub_app_id(), 537404842);
    let old: BTreeSet<_> = Profile::Linux.signed_commands().lines().collect();
    let new: BTreeSet<_> = Profile::Linux55173.signed_commands().lines().collect();
    assert_eq!(old.len(), 167);
    assert_eq!(new.len(), 179);
    assert!(old.is_subset(&new));
    for command in new.difference(&old) {
        assert!(!Profile::Linux.needs_signature(2, command).unwrap());
        assert!(Profile::Linux55173.needs_signature(2, command).unwrap());
    }
    let qr = "trpc.login.ecdh.EcdhService.SsoNTLoginQrLogin";
    assert!(new.contains(qr));
    assert_eq!(
        sso::ordinary_command(qr).unwrap_err().code,
        "SSO_LIFECYCLE_COMMAND"
    );
    for p in [Profile::Linux, Profile::Linux55173] {
        assert_eq!(Profile::parse(p.id()).unwrap(), p);
        assert_eq!(
            serde_json::from_str::<Profile>(&serde_json::to_string(&p).unwrap()).unwrap(),
            p
        );
        assert!(!p.needs_signature(0, sso::SEND).unwrap());
        assert!(p.needs_signature(1, "Synthetic.Command").unwrap());
        assert!(p.needs_signature(3, sso::SEND).is_err());
        let reserve =
            sso::reserve_for(p, "0123456789abcdef0123456789abcdef", 42, None, false).unwrap();
        assert!(
            codec::blob(&codec::decode(&reserve, 128).unwrap(), 12)
                .unwrap()
                .is_some()
        );
    }
}

#[test]
fn explicit_sso_profile_rejects_other_versions_appid_and_requires_new_commands_signature() {
    let request = sso::Request {
        profile: Profile::Linux55173,
        command: "OidbSvcTrpcTcp.0x123_1",
        sequence: 1,
        body: b"synthetic",
        app_id: Profile::Linux.sub_app_id(),
        device: "0123456789abcdef0123456789abcdef",
        reserve: &[],
        family: 1,
    };
    let tickets = sso::Tickets {
        uin: "12345678",
        d2: &[1],
        key: &[2; 16],
        tgt: &[3],
        session_id: &[],
    };
    assert_eq!(
        sso::encode_authenticated(&request, &tickets, 0, None)
            .unwrap_err()
            .code,
        "SSO_PROFILE_APP_ID_MISMATCH"
    );
    let command = Profile::Linux55173
        .signed_commands()
        .lines()
        .find(|c| {
            !Profile::Linux
                .signed_commands()
                .lines()
                .any(|old| old == *c)
        })
        .unwrap();
    let request = sso::Request {
        app_id: Profile::Linux55173.sub_app_id(),
        command,
        ..request
    };
    assert_eq!(
        sso::encode_authenticated(&request, &tickets, 2, None)
            .unwrap_err()
            .code,
        "SIGNATURE_REQUIRED"
    );
}
