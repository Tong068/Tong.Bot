use super::*;
use crate::core::{self as test_core, profile::Profile};
#[allow(dead_code)]
#[path = "../../../../tests/support/tong.rs"]
mod fixture;

#[tokio::test]
async fn legacy_creation_receipts_only_work_for_default_and_mismatch_closes_owner() {
    for profile in [Profile::Linux, Profile::Linux55173] {
        for legacy in [true, false] {
            let f = fixture::fixture().await;
            {
                let mut state = f.state.lock().unwrap();
                state.profile = profile;
                state.legacy_receipt = legacy;
                state.wrong_profile_receipt = !legacy;
            }
            let endpoint = Endpoint::new_tong(&f.url, "fixture").unwrap();
            let device = crate::device::Device::generate_profile(profile, "fixture").unwrap();
            match endpoint.open(&device, "0").await {
                Ok(mut ctx) => {
                    assert!(legacy && profile == Profile::Linux);
                    ctx.close().await;
                }
                Err(error) => {
                    assert!(!legacy || profile == Profile::Linux55173);
                    assert_eq!(error.code, "CONTEXT_PROFILE_MISMATCH");
                }
            }
            assert_eq!(f.state.lock().unwrap().phase, "Closed");
            assert!(endpoint.owners.lock().unwrap().is_empty());
        }
    }
}

#[tokio::test]
async fn mismatch_is_terminal_and_new_profile_is_preserved_on_recreation() {
    let f = fixture::fixture().await;
    f.state.lock().unwrap().profile = Profile::Linux55173;
    let endpoint = Endpoint::new_tong(&f.url, "fixture").unwrap();
    let device = crate::device::Device::generate_profile(Profile::Linux55173, "fixture").unwrap();
    let mut ctx = endpoint.open(&device, "0").await.unwrap();
    let owner = ctx.owner.as_mut().unwrap();
    owner.connected().await.unwrap();
    f.state.lock().unwrap().reject = Some(("sign".into(), 409, "CONTEXT_PROFILE_MISMATCH"));
    assert_eq!(
        owner
            .sign(Some("qr_fetch"), 0, "wtlogin.trans_emp", b"synthetic", 1)
            .await
            .err()
            .unwrap()
            .code,
        "CONTEXT_PROFILE_MISMATCH"
    );
    assert!(owner.failed);
    assert!(owner.recovery_error.is_none());
    assert!(!super::super::super::recoverable(
        "CONTEXT_PROFILE_MISMATCH"
    ));
    assert_eq!(
        f.state
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|(p, _, _)| p == "/api/sign/request")
            .count(),
        1
    );
    ctx.close().await;
    f.state.lock().unwrap().reject = None;
    let mut fresh = endpoint.open(&device, "0").await.unwrap();
    assert_eq!(fresh.owner.as_ref().unwrap().profile, Profile::Linux55173);
    fresh.close().await;
}

#[test]
fn signature_qua_is_bound_even_when_lengths_are_valid() {
    for profile in [Profile::Linux, Profile::Linux55173] {
        let v = json!({"sign":"11".repeat(48),"token":"","extra":hex::encode(core::codec::bytes(2,profile.qua()))});
        assert!(signature_for(profile, &v, true).is_ok());
        let other = if profile == Profile::Linux {
            Profile::Linux55173
        } else {
            Profile::Linux
        };
        assert_eq!(
            signature_for(other, &v, true).err().unwrap().code,
            "CONTEXT_PROFILE_MISMATCH"
        );
    }
}

/// Actual service test, synthetic body only. No QQ connection or fabricated callbacks.
#[tokio::test]
#[ignore = "requires isolated local Tong.sign; TONG_TEST_SIGN_URL and TONG_ACCESS_TOKEN"]
async fn actual_tong_sign_dual_profile_http() {
    let endpoint = Endpoint::new_tong(
        &std::env::var("TONG_TEST_SIGN_URL").unwrap(),
        &std::env::var("TONG_ACCESS_TOKEN").unwrap(),
    )
    .unwrap();
    let old = crate::device::Device::generate("fixture").unwrap();
    let mut new = crate::device::Device::generate_profile(Profile::Linux55173, "fixture").unwrap();
    new.device_id = old.device_id.clone();
    let mut contexts = Vec::new();
    for device in [&old, &new] {
        let mut ctx = endpoint.open(device, "0").await.unwrap();
        ctx.owner.as_mut().unwrap().connected().await.unwrap();
        contexts.push(ctx);
    }
    assert_eq!(endpoint.owners.lock().unwrap().len(), 2);
    assert_ne!(
        contexts[0].owner.as_ref().unwrap().id,
        contexts[1].owner.as_ref().unwrap().id
    );
    for ctx in &mut contexts {
        let owner = ctx.owner.as_mut().unwrap();
        let profile = owner.profile;
        let other = if profile == Profile::Linux {
            Profile::Linux55173
        } else {
            Profile::Linux
        };
        let mut input = json!({"context_id":owner.id,"profile":other,"generation":owner.generation,"connection_generation":owner.connection,"command":"wtlogin.trans_emp","operation":"qr_fetch","seq":42,"body":"00ff"});
        let reject = |input: Value| {
            let endpoint = endpoint.clone();
            async move {
                let response = endpoint
                    .http
                    .post(format!("{}/api/sign/request", endpoint.url))
                    .bearer_auth(endpoint.token.as_str())
                    .header("Idempotency-Key", uuid::Uuid::new_v4().to_string())
                    .json(&input)
                    .send()
                    .await
                    .unwrap();
                assert_eq!(response.status(), 409);
                let value: Value = response.json().await.unwrap();
                assert_eq!(value["message"], "CONTEXT_PROFILE_MISMATCH");
            }
        };
        reject(input.clone()).await;
        if profile == Profile::Linux55173 {
            input.as_object_mut().unwrap().remove("profile");
            reject(input.clone()).await;
        }
        // The rejected request must not consume this sequence or signing state.
        let sign = owner
            .sign(Some("qr_fetch"), 0, "wtlogin.trans_emp", &[0, 255], 42)
            .await
            .unwrap();
        assert_eq!(sign.sign_hex.len(), 96);
        // Cross-profile replay is rejected even after an accepted signature.
        input["profile"] = json!(other);
        reject(input).await;
        println!(
            "{}: create/sign/extra-QUA/409/sequence-preservation passed",
            profile.id()
        );
    }
    let before = contexts[1].owner.as_ref().unwrap().id.clone();
    for ctx in &mut contexts {
        ctx.close().await;
    }
    assert!(endpoint.owners.lock().unwrap().is_empty());
    let mut rebuilt = endpoint.open(&new, "0").await.unwrap();
    assert_ne!(rebuilt.owner.as_ref().unwrap().id, before);
    assert_eq!(rebuilt.owner.as_ref().unwrap().profile, Profile::Linux55173);
    rebuilt.close().await;
    println!("same GUID version isolation and fresh context recreation passed");
}
