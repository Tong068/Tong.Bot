use super::*;
use crate::core as test_core;
#[path = "../../tests/support/macos.rs"]
mod fixture;
#[allow(dead_code)]
#[path = "../../tests/support/tong.rs"]
mod linux_fixture;
use fixture::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
async fn open(f: &Fixture, uin: u32) -> Context {
    let endpoint = Endpoint::new_tong(&f.url, "fixture").unwrap();
    let device = crate::device::Device::generate_profile(Profile::Mac, "fixture").unwrap();
    let mut c = Owner::open(endpoint, &device, uin).await.unwrap();
    c.mac.as_mut().unwrap().connected().await.unwrap();
    c
}
fn due(c: &mut Context) {
    c.mac.as_mut().unwrap().poll_at = Instant::now();
}
async fn socket() -> (crate::transport::Connection, tokio::net::TcpStream) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let cancel = CancellationToken::new();
    let (conn, peer) = tokio::join!(
        crate::transport::Connection::connect(&address, 1, None, &cancel),
        listener.accept()
    );
    (conn.unwrap(), peer.unwrap().0)
}
async fn send(
    c: &mut Context,
    p: Option<&Packet>,
    seq: u32,
    command: &str,
    uin: u32,
    retcode: i32,
) -> core::sso::Response {
    let (conn, mut peer) = socket().await;
    c.socket = Some(conn.identity());
    let fallback = Signature {
        sign_hex: signature(),
        token_hex: "aabb".into(),
        extra_hex: "120166".into(),
    };
    let signature = p.map(|p| &p.signature).unwrap_or(&fallback);
    let body = p.map_or(&b"local-login"[..], |p| p.body.as_slice());
    let reserve = core::sso::reserve(GUID, 1, None, true).unwrap();
    let request = core::sso::Request {
        command,
        sequence: seq,
        body,
        app_id: Profile::Mac.sub_app_id(),
        device: GUID,
        reserve: &reserve,
        family: 1,
    };
    let wire = if p.is_some() {
        core::sso::encode_sign_task(&request, uin, signature)
    } else if command.starts_with("wtlogin") {
        core::sso::encode_login(&request, signature)
    } else {
        core::sso::encode_nt_login(&request, uin, signature)
    }
    .unwrap();
    let expected = wire.clone();
    let reply = linux_fixture::qq_reply(seq, command, uin, retcode);
    let task = tokio::spawn(async move {
        let mut len = [0; 4];
        peer.read_exact(&mut len).await.unwrap();
        let mut bytes = vec![0; u32::from_be_bytes(len) as usize];
        bytes[..4].copy_from_slice(&len);
        peer.read_exact(&mut bytes[4..]).await.unwrap();
        assert_eq!(bytes, expected);
        peer.write_all(&reply).await.unwrap();
    });
    let response = c
        .exchange_signed(
            &conn,
            p,
            seq,
            command,
            wire,
            Duration::from_secs(1),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    task.await.unwrap();
    conn.close().await;
    response
}
async fn authenticate(c: &mut Context, seq: &mut u32) {
    for _ in 0..2 {
        due(c);
        let p = c.next(*seq).await.unwrap().unwrap();
        assert_eq!(p.kind, TaskKind::Security);
        let r = send(
            c,
            Some(&p),
            *seq,
            &p.command,
            c.mac.as_ref().unwrap().uin,
            0,
        )
        .await;
        c.submit(&p, &r).await.unwrap();
        *seq += 1;
    }
    assert!(c.token_ready());
}
#[tokio::test]
async fn mac_sms_signing_requires_a_password_challenge_and_matching_command() {
    let fixture = fixture().await;
    fixture.state.lock().unwrap().login_sms = true;
    fixture.state.lock().unwrap().login_sms_nt = true;
    let mut ordinary = open(&fixture, UIN).await;
    assert!(!ordinary.supports_login_sms() && !ordinary.supports_nt_sms());
    ordinary.close().await;

    let endpoint = Endpoint::new_tong(&fixture.url, "fixture").unwrap();
    let device = crate::device::Device::generate_profile(Profile::Mac, "fixture").unwrap();
    let mut context = endpoint.open_password(&device, UIN).await.unwrap();
    context.mac.as_mut().unwrap().connected().await.unwrap();
    assert!(context.supports_login_sms() && context.supports_nt_sms());
    let mut seq = 1;
    authenticate(&mut context, &mut seq).await;
    assert_eq!(
        context
            .sign_login("query_verify_method", UIN, ESTABLISH, b"body", seq, "test")
            .await
            .err()
            .unwrap()
            .code,
        "SSO_LIFECYCLE_COMMAND"
    );
    let password = core::login::password::PASSWORD;
    context
        .sign_login("password", UIN, password, b"fixture", seq, "test")
        .await
        .unwrap();
    send(&mut context, None, seq, password, UIN, 0).await;
    context
        .login_completed(json!({"kind":"challenge","challenge":{"kind":"account_protection"}}))
        .await
        .unwrap();
    for (operation, command) in [
        ("query_verify_method", ESTABLISH),
        ("query_verify_list", ACCESS),
        ("get_security_sms", REPORT),
    ] {
        assert_eq!(
            context
                .sign_login(operation, UIN, command, b"body", seq + 1, "test")
                .await
                .err()
                .unwrap()
                .code,
            "SSO_LIFECYCLE_COMMAND"
        );
    }
    context.close().await;
}

#[tokio::test]
async fn mac_qr_a1_identity_security_refresh_report_and_reconnect() {
    let f = fixture().await;
    let mut c = open(&f, 0).await;
    let mut seq = 1;
    authenticate(&mut c, &mut seq).await;
    for (op, command, outcome) in [
        (
            "qr_fetch",
            "wtlogin.trans_emp",
            json!({"kind":"qr_available"}),
        ),
        ("qr_poll", "wtlogin.trans_emp", json!({"kind":"qr_waiting"})),
        (
            "qr_poll",
            "wtlogin.trans_emp",
            json!({"kind":"qr_confirmed","uin":UIN}),
        ),
        (
            "a1",
            "wtlogin.login",
            json!({"kind":"succeeded","uin":UIN,"uid":"u_fixture"}),
        ),
    ] {
        if op == "a1" {
            assert!(!c.token_ready());
            c.mac.as_mut().unwrap().connected().await.unwrap();
            authenticate(&mut c, &mut seq).await;
        }
        let uin = c.mac.as_ref().unwrap().uin;
        c.sign_login(op, uin, command, &[0, 255], seq, "fixture")
            .await
            .unwrap();
        assert!(c.login_dispatched().await.is_err());
        send(&mut c, None, seq, command, uin, 0).await;
        c.login_completed(outcome).await.unwrap();
        seq += 1;
    }
    c.initialize_account().await.unwrap();
    assert_eq!(c.mac.as_ref().unwrap().generation, 2);
    assert_eq!(c.mac.as_ref().unwrap().connection, 2);
    let refresh = c.next(seq).await.unwrap().unwrap();
    assert_eq!(refresh.command, core::security::A2_ESTABLISH);
    let response = send(&mut c, Some(&refresh), seq, &refresh.command, UIN, 0).await;
    c.submit(&refresh, &response).await.unwrap();
    seq += 1;
    f.state.lock().unwrap().reports = 1;
    due(&mut c);
    c.mac.as_mut().unwrap().report_next = true;
    let p = c.next(seq).await.unwrap().unwrap();
    assert_eq!(p.kind, TaskKind::Report);
    let r = send(&mut c, Some(&p), seq, &p.command, UIN, 0).await;
    c.submit(&p, &r).await.unwrap();
    assert!(c.submit(&p, &r).await.is_err());
    seq += 1;
    let sig = c
        .sign("MessageSvc.PbSendMsg", &[0, 255], seq, "fixture")
        .await
        .unwrap();
    assert_eq!(sig.sign_hex, signature());
    assert_eq!(sig.token_hex, "aabb");
    assert_eq!(sig.extra_hex, "120166");
    assert!(c.needs_signature(2, "Custom.MacSigned").unwrap());
    f.state.lock().unwrap().security = 1;
    due(&mut c);
    seq += 1;
    let p = c.next(seq).await.unwrap().unwrap();
    let r = send(&mut c, Some(&p), seq, &p.command, UIN, 0).await;
    c.submit(&p, &r).await.unwrap();
    c.mac.as_mut().unwrap().connected().await.unwrap();
    assert_eq!(c.mac.as_ref().unwrap().connection, 3);
    assert!(c.submit(&p, &r).await.is_err());
    due(&mut c);
    assert!(c.next(seq + 1).await.unwrap().is_none());
    let calls = f.state.lock().unwrap().calls.len();
    assert!(c.next(seq + 2).await.unwrap().is_none());
    assert_eq!(calls, f.state.lock().unwrap().calls.len());
    c.close().await;
    assert!(f.state.lock().unwrap().closed);
    assert!(
        f.state
            .lock()
            .unwrap()
            .calls
            .iter()
            .all(|(_, v, _)| v.get("action").is_none() && v.get("operation").is_none())
    );
}
#[tokio::test]
async fn mac_easy_uses_new_owner_identity_and_flat_actions() {
    let f = fixture().await;
    let mut c = open(&f, UIN).await;
    let mut seq = 1;
    authenticate(&mut c, &mut seq).await;
    for (op, cmd, outcome) in [
        (
            "key_exchange",
            core::login::easy::KEY_EXCHANGE,
            json!({"kind":"key_exchange_ready"}),
        ),
        (
            "easy_login",
            core::login::easy::EASY_LOGIN,
            json!({"kind":"succeeded","uin":UIN,"uid":"u_fixture"}),
        ),
    ] {
        c.sign_login(op, UIN, cmd, b"encrypted-body", seq, "fixture")
            .await
            .unwrap();
        send(&mut c, None, seq, cmd, UIN, 0).await;
        c.login_completed(outcome).await.unwrap();
        seq += 1;
    }
    assert_eq!(c.mac.as_ref().unwrap().generation, 2);
    assert!(c.mac.as_ref().unwrap().logged_in);
    assert_eq!(
        f.state
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|(_, v, _)| v["op"] == "login_state")
            .count(),
        1
    );
    c.close().await;
}

#[tokio::test]
async fn mac_login_observation_retries_once_preserves_pending_and_survives_reconnect() {
    let f = fixture().await;
    f.state.lock().unwrap().cached_uin = Some(UIN.to_string());
    let mut c = open(&f, UIN).await;
    assert!(c.token_ready());
    assert!(!c.mac.as_ref().unwrap().logged_in);
    f.state.lock().unwrap().security = 1;
    let pending = c.next(1).await.unwrap().unwrap();
    assert_eq!(pending.command, core::security::ESTABLISH);
    f.state.lock().unwrap().lost = Some("login_state".into());
    c.mac_login_verified().await.unwrap();
    c.mac.as_ref().unwrap().validate_packet(&pending).unwrap();
    {
        let s = f.state.lock().unwrap();
        let calls = s
            .calls
            .iter()
            .filter(|(_, v, _)| v["op"] == "login_state")
            .collect::<Vec<_>>();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0], calls[1]);
        assert!(s.force_refresh);
    }
    let r = send(&mut c, Some(&pending), 1, &pending.command, UIN, 0).await;
    c.submit(&pending, &r).await.unwrap();
    let refresh = c.next(2).await.unwrap().unwrap();
    assert_eq!(refresh.command, core::security::A2_ESTABLISH);
    assert!(c.token_ready());
    let r = send(&mut c, Some(&refresh), 2, &refresh.command, UIN, 0).await;
    c.submit(&refresh, &r).await.unwrap();
    c.mac.as_mut().unwrap().connected().await.unwrap();
    c.mac_login_verified().await.unwrap();
    assert!(!f.state.lock().unwrap().force_refresh);
    assert!(c.mac.as_ref().unwrap().logged_in);
    assert_eq!(
        f.state
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|(_, v, _)| v["op"] == "login_state")
            .count(),
        2
    );
    c.mac.as_mut().unwrap().login_state(false).await.unwrap();
    assert!(!c.mac.as_ref().unwrap().logged_in);
    f.state.lock().unwrap().security = 1;
    due(&mut c);
    c.mac.as_mut().unwrap().report_next = false;
    assert_eq!(
        c.next(3).await.unwrap().unwrap().command,
        core::security::ESTABLISH
    );
    c.unresolved().await.unwrap();
    c.mac.as_mut().unwrap().login_state(true).await.unwrap();
    c.mac.as_mut().unwrap().identity(UIN + 1).await.unwrap();
    assert!(!c.mac.as_ref().unwrap().logged_in);
    assert!(!c.token_ready());
    c.close().await;
}

#[tokio::test]
async fn mac_all_sdk_channel_routes_and_empty_signatures_reach_the_wire() {
    for command in [
        core::security::ESTABLISH,
        core::security::ACCESS,
        core::security::A2_ESTABLISH,
        core::security::A2_ACCESS,
        core::security::REPORT,
    ] {
        for report in [false, true] {
            if command == core::security::REPORT && !report {
                continue;
            }
            let f = fixture().await;
            let mut c = open(&f, UIN).await;
            {
                let mut s = f.state.lock().unwrap();
                s.empty_sign = true;
                s.task_command = Some(command.into());
                if report {
                    s.security = 0;
                    s.reports = 1;
                }
            }
            c.mac.as_mut().unwrap().report_next = report;
            if report {
                assert!(c.next(1).await.unwrap().is_none());
                due(&mut c);
                c.mac.as_mut().unwrap().report_next = true;
            }
            let p = c.next(2).await.unwrap().unwrap();
            assert_eq!(p.command, command);
            assert!(p.signature.sign_hex.is_empty());
            let mut r = send(&mut c, Some(&p), 2, command, UIN, 0).await;
            if report {
                r.body = vec![0x10, 0];
            }
            c.submit(&p, &r).await.unwrap();
            c.close().await;
        }
    }
    let f = fixture().await;
    let mut c = open(&f, UIN).await;
    let mut seq = 1;
    authenticate(&mut c, &mut seq).await;
    f.state.lock().unwrap().empty_sign = true;
    let signature = c
        .sign(core::sso::SEND, b"body", seq, "fixture")
        .await
        .unwrap();
    assert!(signature.sign_hex.is_empty());
    assert_eq!(signature.token_hex, "aabb");
    assert_eq!(signature.extra_hex, "120166");
    let owner = c.mac.as_mut().unwrap();
    owner.progress["short_mode"] = json!(0);
    let short = MAC_SHORT.lines().next().unwrap();
    let tuple = json!({"sign":"","token":"aabb","extra":"120166"});
    assert!(owner.signature(&tuple, short, false).is_ok());
    assert!(
        owner
            .signature(
                &json!({"sign":"","token":"","extra":"120166"}),
                short,
                false
            )
            .is_err()
    );
    assert!(
        owner
            .signature(&json!({"sign":"","token":"aabb","extra":""}), short, false)
            .is_err()
    );
    c.close().await;
}

#[tokio::test]
async fn mac_reserve_status_preserves_signed_fields_absence_and_failed_security_body() {
    use crate::core::codec::{bytes, uint};
    for (reserve, expected, retcode, failed) in [
        (vec![], Value::Null, 0, false),
        (bytes(22, []), json!({"field1":0,"field2":0}), 0, false),
        (
            bytes(22, uint(2, (-7i64) as u64)),
            json!({"field1":0,"field2":-7}),
            0,
            true,
        ),
        (
            bytes(22, [uint(1, u32::MAX as u64), uint(2, 37)].concat()),
            json!({"field1":-1,"field2":37}),
            -9,
            true,
        ),
    ] {
        for report in [false, true] {
            let f = fixture().await;
            let mut c = open(&f, UIN).await;
            if report {
                f.state.lock().unwrap().security = 0;
                f.state.lock().unwrap().reports = 1;
                assert!(c.next(1).await.unwrap().is_none());
                due(&mut c);
                c.mac.as_mut().unwrap().report_next = true;
            }
            let p = c.next(2).await.unwrap().unwrap();
            let mut r = send(&mut c, Some(&p), 2, &p.command, UIN, retcode).await;
            r.reserve = reserve.clone();
            if report {
                r.body = vec![0x10, 0];
            }
            let result = c.submit(&p, &r).await;
            assert_eq!(result.is_err(), failed && !report);
            let action = f.state.lock().unwrap().calls.last().unwrap().1.clone();
            if report || failed {
                assert_eq!(
                    action["op"],
                    if report {
                        "report_complete"
                    } else {
                        "security_failed"
                    }
                );
                assert_eq!(action["outcome"]["host_status"], 0);
                assert_eq!(action["outcome"]["sso_ret_code"], retcode);
                assert_eq!(action["outcome"]["sso_reserve_status"], expected);
                assert_eq!(
                    action["outcome"]["response"],
                    if report { "1000" } else { "" }
                );
            } else {
                assert_eq!(action["op"], "complete");
            }
            c.close().await;
        }
    }
}

#[tokio::test]
async fn mac_malformed_reserve_cannot_be_reported_as_success() {
    use crate::core::codec::{bytes, uint};
    for reserve in [
        bytes(22, uint(1, 1u64 << 32)),
        bytes(22, bytes(2, [])),
        [bytes(22, []), bytes(22, [])].concat(),
        bytes(22, [uint(1, 0), uint(1, 1)].concat()),
    ] {
        let f = fixture().await;
        let mut c = open(&f, UIN).await;
        let p = c.next(1).await.unwrap().unwrap();
        let mut r = send(&mut c, Some(&p), 1, &p.command, UIN, 0).await;
        r.reserve = reserve;
        let calls = f.state.lock().unwrap().calls.len();
        assert!(c.submit(&p, &r).await.is_err());
        assert_eq!(f.state.lock().unwrap().calls.len(), calls);
        c.close().await;
    }
}
#[tokio::test]
async fn mac_http_loss_reuses_original_body_key_and_never_replays_socket() {
    let f = fixture().await;
    let mut c = open(&f, 0).await;
    f.state.lock().unwrap().lost = Some("next".into());
    let p = c.next(1).await.unwrap().unwrap();
    let r = send(&mut c, Some(&p), 1, &p.command, 0, 0).await;
    assert!(
        c.exchange_signed(
            &socket().await.0,
            Some(&p),
            1,
            &p.command,
            vec![0; 4],
            Duration::from_secs(1),
            &CancellationToken::new()
        )
        .await
        .is_err()
    );
    c.submit(&p, &r).await.unwrap();
    {
        let s = f.state.lock().unwrap();
        let calls = s
            .calls
            .iter()
            .filter(|(_, v, _)| v["op"] == "next")
            .collect::<Vec<_>>();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0], calls[1]);
        assert_eq!(s.calls.len(), s.executions + 1);
        drop(s);
    }
    c.close().await;
}
#[tokio::test]
async fn mac_cancelled_http_task_is_retired_unknown_without_qq_dispatch() {
    let f = fixture().await;
    let mut c = open(&f, 0).await;
    f.state.lock().unwrap().delay = Some("next".into());
    assert!(
        tokio::time::timeout(Duration::from_millis(30), c.next(1))
            .await
            .is_err()
    );
    assert_eq!(
        c.next(2).await.err().unwrap().code,
        "SIGNING_HTTP_OUTCOME_UNKNOWN"
    );
    c.reconcile().await.unwrap();
    assert!(c.mac.as_ref().unwrap().failed);
    c.close().await;
    let s = f.state.lock().unwrap();
    assert_eq!(
        s.calls.iter().filter(|(_, v, _)| v["op"] == "next").count(),
        1
    );
    assert!(
        s.calls
            .iter()
            .any(|(_, v, _)| v["op"] == "security_failed" && v["outcome"]["kind"] == "unknown")
    );
    assert!(s.closed);
}
#[tokio::test]
async fn mac_written_timeout_retires_handle_unknown_and_rejects_late_completion() {
    let f = fixture().await;
    let mut c = open(&f, 0).await;
    let p = c.next(1).await.unwrap().unwrap();
    let (conn, mut peer) = socket().await;
    c.socket = Some(conn.identity());
    let peer_task = tokio::spawn(async move {
        let mut b = [0; 4];
        peer.read_exact(&mut b).await.unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
    });
    let error = c
        .exchange_signed(
            &conn,
            Some(&p),
            1,
            &p.command,
            vec![0; 4],
            Duration::from_millis(40),
            &CancellationToken::new(),
        )
        .await
        .err()
        .unwrap();
    assert_eq!(error.delivery, crate::transport::Delivery::Unknown);
    assert!(c.mac.as_ref().unwrap().pending.is_none());
    let r = core::sso::decode(&linux_fixture::qq_reply(1, &p.command, 0, 0), None).unwrap();
    assert!(c.submit(&p, &r).await.is_err());
    c.close().await;
    conn.close().await;
    peer_task.await.unwrap();
    assert_eq!(
        f.state
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|(_, v, _)| v["op"] == "security_failed")
            .count(),
        1
    );
}
#[tokio::test]
async fn mac_prepared_dispatched_mismatch_host_failure_and_report_unknown_are_distinct() {
    let f = fixture().await;
    let mut c = open(&f, 0).await;
    let p = c.next(1).await.unwrap().unwrap();
    assert!(c.dispatched(&p).await.is_err());
    let mut r = send(&mut c, Some(&p), 1, &p.command, 0, 0).await;
    r.sequence = 2;
    assert!(c.submit(&p, &r).await.is_err());
    r.sequence = 1;
    r.reserve = core::codec::bytes(22, core::codec::uint(1, 37));
    assert_eq!(
        c.submit(&p, &r).await.unwrap_err().code,
        "SECURITY_HOST_REJECTED"
    );
    assert!(!c.token_ready());
    f.state.lock().unwrap().security = 0;
    f.state.lock().unwrap().reports = 1;
    due(&mut c);
    c.mac.as_mut().unwrap().report_next = true;
    assert!(c.next(2).await.unwrap().is_none());
    due(&mut c);
    let p = c.next(3).await.unwrap().unwrap();
    assert_eq!(p.kind, TaskKind::Report);
    c.unresolved().await.unwrap();
    assert!(c.mac.as_ref().unwrap().pending.is_none());
    c.close().await;
    assert!(
        f.state
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|(_, v, _)| v["op"] == "security_failed"
                && v["outcome"]["host_status"] == 0
                && v["outcome"]["sso_reserve_status"] == json!({"field1":37,"field2":0}))
    );
}
#[tokio::test]
async fn mac_policy_guid_generation_and_signature_rejections_close_owner() {
    for (pointer, value) in [
        ("/detection_policy_revision", json!(2)),
        ("/qua", json!(core::QUA)),
        ("/guid", json!("bad")),
    ] {
        let f = fixture().await;
        f.state.lock().unwrap().corrupt = Some((pointer.into(), value));
        let endpoint = Endpoint::new_tong(&f.url, "fixture").unwrap();
        let device = crate::device::Device::generate_profile(Profile::Mac, "fixture").unwrap();
        assert!(endpoint.open(&device, "0").await.is_err());
        assert!(f.state.lock().unwrap().closed);
    }
    for (pointer, value) in [
        ("/progress/generation", json!(99)),
        ("/request/connection_generation", json!(9)),
        ("/request/sign", json!("11".repeat(48))),
        ("/request/handle", json!("bad")),
    ] {
        let f = fixture().await;
        let mut c = open(&f, 0).await;
        f.state.lock().unwrap().corrupt = Some((pointer.into(), value));
        assert!(c.next(1).await.is_err());
        c.close().await;
        assert!(f.state.lock().unwrap().closed);
    }
}
#[tokio::test]
async fn mac_quota_platform_rejection_redaction_and_close() {
    for (status, message, expected) in [
        (
            501,
            "MACOS_PROFILE_REQUIRES_LINUX_X64",
            "SIGN_PROFILE_UNAVAILABLE",
        ),
        (429, "RESOURCE_LIMIT", "SIGNING_RESOURCE_EXHAUSTED"),
        (409, "LOGIN_CHALLENGE_EXPIRED", "LOGIN_CHALLENGE_EXPIRED"),
        (409, "untrusted-secret-body", "SIGNING_REMOTE_REJECTED"),
    ] {
        let f = fixture().await;
        let mut c = open(&f, 0).await;
        f.state.lock().unwrap().reject = Some(("next".into(), status, message.into()));
        assert_eq!(c.next(1).await.err().unwrap().code, expected);
        f.state.lock().unwrap().quota = true;
        c.close().await;
        assert!(f.state.lock().unwrap().closed);
    }
}
#[tokio::test]
async fn mac_abandoned_creation_closes_and_same_label_can_be_reopened() {
    let f = fixture().await;
    let endpoint = Endpoint::new_tong(&f.url, "fixture").unwrap();
    let device = crate::device::Device::generate_profile(Profile::Mac, "fixture").unwrap();
    f.state.lock().unwrap().delay = Some("create".into());
    assert!(
        tokio::time::timeout(Duration::from_millis(25), endpoint.open(&device, "0"))
            .await
            .is_err()
    );
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let closed = f.state.lock().unwrap().closed;
            let released = endpoint.owners.lock().unwrap().is_empty();
            if closed && released {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let mut c = endpoint.open(&device, "0").await.unwrap();
    c.close().await;
}
#[tokio::test]
async fn mac_sign_loss_and_cancelled_sign_reconcile_without_second_qq_send() {
    let f = fixture().await;
    let mut c = open(&f, UIN).await;
    let mut seq = 1;
    authenticate(&mut c, &mut seq).await;
    f.state.lock().unwrap().lost = Some("sign".into());
    c.sign_login(
        "key_exchange",
        UIN,
        core::login::easy::KEY_EXCHANGE,
        b"cipher",
        seq,
        "fixture",
    )
    .await
    .unwrap();
    send(&mut c, None, seq, core::login::easy::KEY_EXCHANGE, UIN, 0).await;
    c.login_completed(json!({"kind":"key_exchange_ready"}))
        .await
        .unwrap();
    {
        let s = f.state.lock().unwrap();
        let calls = s
            .calls
            .iter()
            .filter(|(p, _, _)| p == "/api/sign/request")
            .collect::<Vec<_>>();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0], calls[1]);
    }
    f.state.lock().unwrap().delay = Some("sign".into());
    assert!(
        tokio::time::timeout(
            Duration::from_millis(30),
            c.sign_login(
                "easy_login",
                UIN,
                core::login::easy::EASY_LOGIN,
                b"cipher",
                seq + 1,
                "fixture"
            )
        )
        .await
        .is_err()
    );
    c.reconcile().await.unwrap();
    assert!(c.mac.as_ref().unwrap().failed);
    assert!(c.mac.as_ref().unwrap().pending.is_none());
    c.close().await;
    assert!(f.state.lock().unwrap().closed);
}
#[tokio::test]
async fn mac_expired_task_cannot_be_dispatched_and_not_sent_close_retires_it() {
    let f = fixture().await;
    let mut c = open(&f, 0).await;
    let p = c.next(1).await.unwrap().unwrap();
    c.mac
        .as_mut()
        .unwrap()
        .pending
        .as_mut()
        .unwrap()
        .prepared_at = Instant::now() - Duration::from_secs(61);
    assert_eq!(
        c.mac
            .as_ref()
            .unwrap()
            .validate_packet(&p)
            .unwrap_err()
            .code,
        "SIGNING_HANDLE_EXPIRED"
    );
    c.close().await;
    let state = f.state.lock().unwrap();
    assert!(state.closed);
    assert!(
        state
            .calls
            .iter()
            .any(|(_, v, _)| v["op"] == "security_failed" && v["outcome"]["kind"] == "unknown")
    );
}
#[tokio::test]
async fn mac_sdk_task_bytes_and_signature_cannot_be_substituted_before_dispatch() {
    let f = fixture().await;
    let mut c = open(&f, 0).await;
    let mut p = c.next(1).await.unwrap().unwrap();
    p.body.push(9);
    assert!(c.mac.as_ref().unwrap().validate_packet(&p).is_err());
    p.body.pop();
    p.signature.extra_hex.push_str("ff");
    assert!(c.mac.as_ref().unwrap().validate_packet(&p).is_err());
    c.close().await;
    assert!(f.state.lock().unwrap().closed);
}
#[tokio::test]
async fn mac_http_reconciliation_exhaustion_keeps_original_request_and_fences_recreation() {
    let f = fixture().await;
    let endpoint = Endpoint::new_tong(&f.url, "fixture").unwrap();
    let device = crate::device::Device::generate_profile(Profile::Mac, "fixture").unwrap();
    let mut c = endpoint.open(&device, "0").await.unwrap();
    c.mac.as_mut().unwrap().connected().await.unwrap();
    f.state.lock().unwrap().drop_all = true;
    assert_eq!(
        c.next(1).await.err().unwrap().code,
        "SIGNING_HTTP_OUTCOME_UNKNOWN"
    );
    assert_eq!(
        endpoint.open(&device, "0").await.err().unwrap().code,
        "SIGNING_OWNER_UNRESOLVED"
    );
    assert!(c.mac.as_ref().unwrap().journal.is_some());
    assert_eq!(
        c.mac.as_mut().unwrap().close().await.err().unwrap().code,
        "SIGNING_HTTP_OUTCOME_UNKNOWN"
    );
    let s = f.state.lock().unwrap();
    let calls = s
        .calls
        .iter()
        .filter(|(_, v, _)| v["op"] == "next")
        .collect::<Vec<_>>();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0], calls[1]);
    assert_eq!(calls[1], calls[2]);
    assert_eq!(
        s.calls
            .iter()
            .filter(|(p, _, _)| p == "/api/tong/macos/v1/contexts")
            .count(),
        1
    );
}
