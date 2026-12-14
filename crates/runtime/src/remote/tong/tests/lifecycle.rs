use super::*;
use crate::core as test_core;
#[path = "../../../../tests/support/tong.rs"]
mod fixture;
use fixture::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
async fn open(f: &Fixture, easy: bool) -> Context {
    let endpoint = Endpoint::new_tong(&f.url, "fixture").unwrap();
    let device = crate::device::Device::generate("fixture").unwrap();
    let mut c = if easy {
        endpoint.open_easy(&device, UIN).await.unwrap()
    } else {
        endpoint.open(&device, "0").await.unwrap()
    };
    c.owner.as_mut().unwrap().connected().await.unwrap();
    c
}
async fn socket() -> (crate::transport::Connection, tokio::net::TcpStream) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cancel = CancellationToken::new();
    let address = l.local_addr().unwrap().to_string();
    let (c, p) = tokio::join!(
        crate::transport::Connection::connect(&address, 1, None, &cancel),
        l.accept()
    );
    (c.unwrap(), p.unwrap().0)
}
async fn send(
    c: &mut Context,
    p: Option<&Packet>,
    seq: u32,
    cmd: &str,
    uin: u32,
    retcode: i32,
) -> core::sso::Response {
    let (conn, mut peer) = socket().await;
    c.socket = Some(conn.identity());
    let wire = qq_reply(seq, cmd, uin, retcode);
    let task = tokio::spawn(async move {
        let mut b = [0; 4];
        peer.read_exact(&mut b).await.unwrap();
        peer.write_all(&wire).await.unwrap();
    });
    let response = c
        .exchange_signed(
            &conn,
            p,
            seq,
            cmd,
            vec![1, 2, 3, 4],
            Duration::from_secs(1),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    task.await.unwrap();
    conn.close().await;
    response
}
async fn login(c: &mut Context, op: &str, seq: u32, outcome: Value) {
    let cmd = match op {
        "qr_fetch" | "qr_poll" => "wtlogin.trans_emp",
        "a1" => "wtlogin.login",
        "key_exchange" => KEY,
        "easy_login" => EASY,
        _ => panic!(),
    };
    let uin = c.owner.as_ref().unwrap().uin;
    let sig = c
        .sign_login(op, uin, cmd, &[0, 255], seq, "fixture")
        .await
        .unwrap();
    assert_eq!(sig.sign_hex, "11".repeat(48));
    assert_eq!(sig.extra_hex, "120166");
    assert_eq!(
        c.login_dispatched().await.unwrap_err().code,
        "SIGNING_NOT_DISPATCHED"
    );
    send(c, None, seq, cmd, uin, 0).await;
    c.login_completed(outcome).await.unwrap();
}
async fn account(c: &mut Context) {
    login(c, "key_exchange", 1, json!({"kind":"key_exchange_ready"})).await;
    login(
        c,
        "easy_login",
        2,
        json!({"kind":"succeeded","uin":UIN,"uid":"u_fixture"}),
    )
    .await;
    c.initialize_account().await.unwrap();
}
fn due(c: &mut Context) {
    c.owner.as_mut().unwrap().poll_at = Instant::now();
}

#[tokio::test]
async fn easy_sdk_security_priority_report_refresh_idle_and_account_signature() {
    let f = fixture().await;
    let mut c = open(&f, true).await;
    account(&mut c).await;
    assert_eq!(c.owner.as_ref().unwrap().generation, 2);
    assert_eq!(c.owner.as_ref().unwrap().sdk_generation, 2);
    f.state.lock().unwrap().reports = 1;
    let p = c.next(3).await.unwrap().unwrap();
    assert_eq!(p.kind, TaskKind::Security);
    let r = send(&mut c, Some(&p), 3, &p.command, UIN, 0).await;
    c.submit(&p, &r).await.unwrap();
    assert!(c.token_ready());
    c.sign("MessageSvc.PbSendMsg", &[1], 100, "token-status-regression")
        .await
        .unwrap();
    assert!(
        c.token_ready(),
        "signature token bytes are not a lifecycle token status"
    );
    due(&mut c);
    let p = c.next(4).await.unwrap().unwrap();
    assert_eq!(p.kind, TaskKind::Report);
    let r = send(&mut c, Some(&p), 4, &p.command, UIN, -37).await;
    c.submit(&p, &r).await.unwrap();
    assert!(
        f.state
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|(_, v, _)| v["action"]["outcome"]["sso_retcode"] == -37)
    );
    assert!(c.submit(&p, &r).await.is_err()); // consumed callbacks cannot be replayed
    due(&mut c);
    assert!(c.next(5).await.unwrap().is_none());
    let n = f.state.lock().unwrap().calls.len();
    assert!(c.next(6).await.unwrap().is_none());
    assert_eq!(f.state.lock().unwrap().calls.len(), n);
    let sig = c
        .sign("MessageSvc.PbSendMsg", &[1, 2], 7, "fixture")
        .await
        .unwrap();
    assert_eq!(sig.token_hex, "aabb");
    f.state.lock().unwrap().refresh = true;
    due(&mut c);
    let p = c.next(8).await.unwrap().unwrap();
    assert_eq!(p.command, ACCESS);
    let r = send(&mut c, Some(&p), 8, &p.command, UIN, 0).await;
    c.submit(&p, &r).await.unwrap();
    c.owner.as_mut().unwrap().connected().await.unwrap();
    assert_eq!(c.owner.as_ref().unwrap().connection, 2);
    assert!(c.submit(&p, &r).await.is_err());
    c.close().await;
    assert_eq!(f.state.lock().unwrap().phase, "Closed");
}

#[tokio::test]
async fn qr_fetch_poll_a1_keep_explicit_operations_and_owner() {
    let f = fixture().await;
    let mut c = open(&f, false).await;
    login(&mut c, "qr_fetch", 1, json!({"kind":"qr_available"})).await;
    login(&mut c, "qr_poll", 2, json!({"kind":"qr_waiting"})).await;
    login(
        &mut c,
        "qr_poll",
        3,
        json!({"kind":"qr_confirmed","uin":UIN}),
    )
    .await;
    c.owner.as_mut().unwrap().connected().await.unwrap();
    login(
        &mut c,
        "a1",
        4,
        json!({"kind":"succeeded","uin":UIN,"uid":"u_fixture"}),
    )
    .await;
    c.initialize_account().await.unwrap();
    assert_eq!(c.owner.as_ref().unwrap().uin, UIN);
    c.close().await;
    assert_eq!(
        f.state
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|(p, _, _)| p == "/api/tong/v1/contexts")
            .count(),
        1
    );
}

#[tokio::test]
async fn anonymous_report_can_run_on_cold_connection() {
    let f = fixture().await;
    let mut c = open(&f, false).await;
    f.state.lock().unwrap().reports = 1;
    let p = c.next(1).await.unwrap().unwrap();
    let r = send(&mut c, Some(&p), 1, &p.command, 0, 0).await;
    c.submit(&p, &r).await.unwrap();
    login(&mut c, "qr_fetch", 2, json!({"kind":"qr_available"})).await;
    c.close().await;
}

#[tokio::test]
async fn rejects_mismatched_login_callbacks_and_signature_generations() {
    for (pointer, value, code) in [
        (
            "/callback/binding/seq",
            json!(99),
            "SIGNING_CALLBACK_BINDING",
        ),
        (
            "/callback/binding/command",
            json!("Wrong.Command"),
            "SIGNING_CALLBACK_BINDING",
        ),
        (
            "/callback/binding/transport_uin",
            json!(9),
            "SIGNING_CALLBACK_BINDING",
        ),
        (
            "/callback/binding/connection_generation",
            json!(9),
            "SIGNING_CALLBACK_BINDING",
        ),
        (
            "/callback/request_id",
            json!("invalid"),
            "SIGNING_CALLBACK_BINDING",
        ),
        ("/generation", json!(9), "SIGNING_GENERATION_MISMATCH"),
        (
            "/connection_generation",
            json!(9),
            "SIGNING_GENERATION_MISMATCH",
        ),
    ] {
        let f = fixture().await;
        let mut c = open(&f, false).await;
        f.state.lock().unwrap().corrupt = Some((pointer.into(), value));
        assert_eq!(
            c.sign_login("qr_fetch", 0, "wtlogin.trans_emp", &[], 1, "fixture")
                .await
                .err()
                .unwrap()
                .code,
            code
        );
        assert!(c.owner.as_ref().unwrap().failed);
        c.close().await;
    }
}

#[tokio::test]
async fn ordinary_signature_requires_explicit_null_callback() {
    let f = fixture().await;
    let mut c = open(&f, true).await;
    account(&mut c).await;
    f.state.lock().unwrap().token = true;
    f.state.lock().unwrap().corrupt = Some(("/callback".into(), json!({"request_id":"invalid"})));
    assert_eq!(
        c.sign("MessageSvc.PbSendMsg", &[], 3, "fixture")
            .await
            .err()
            .unwrap()
            .code,
        "SIGNING_CALLBACK_BINDING"
    );
    c.close().await;
}

#[tokio::test]
async fn lost_http_response_reconciles_exact_key_body_executes_and_writes_once() {
    let f = fixture().await;
    let mut c = open(&f, false).await;
    f.state.lock().unwrap().lost = Some("sign".into());
    login(&mut c, "qr_fetch", 1, json!({"kind":"qr_available"})).await;
    {
        let s = f.state.lock().unwrap();
        let calls = s
            .calls
            .iter()
            .filter(|(p, _, _)| p == "/api/sign/request")
            .collect::<Vec<_>>();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0], calls[1]);
        assert_eq!(s.calls.len(), s.executions + 1);
        drop(s);
    }
    c.close().await;
}

#[tokio::test]
async fn cancelled_http_retains_receipt_and_prevents_cached_signature_dispatch() {
    let f = fixture().await;
    let mut c = open(&f, false).await;
    f.state.lock().unwrap().delay = Some("sign".into());
    assert!(
        tokio::time::timeout(
            Duration::from_millis(30),
            c.sign_login("qr_fetch", 0, "wtlogin.trans_emp", &[], 1, "fixture")
        )
        .await
        .is_err()
    );
    assert_eq!(
        c.sign_login("qr_fetch", 0, "wtlogin.trans_emp", &[], 1, "fixture")
            .await
            .err()
            .unwrap()
            .code,
        "SIGNING_HTTP_OUTCOME_UNKNOWN"
    );
    c.reconcile().await.unwrap();
    assert_eq!(
        c.owner.as_ref().unwrap().pending.as_ref().unwrap().callback["binding"]["seq"],
        1
    );
    assert!(c.owner.as_ref().unwrap().failed);
    c.close().await;
    let s = f.state.lock().unwrap();
    assert_eq!(
        s.calls
            .iter()
            .filter(|(p, _, _)| p == "/api/sign/request")
            .count(),
        1
    );
    assert!(
        !s.calls
            .iter()
            .any(|(_, v, _)| v["action"]["op"] == "dispatched")
    );
}

#[tokio::test]
async fn cancelled_initialization_receipt_updates_generation_before_close() {
    let f = fixture().await;
    let mut c = open(&f, true).await;
    login(
        &mut c,
        "key_exchange",
        1,
        json!({"kind":"key_exchange_ready"}),
    )
    .await;
    login(
        &mut c,
        "easy_login",
        2,
        json!({"kind":"succeeded","uin":UIN,"uid":"u_fixture"}),
    )
    .await;
    f.state.lock().unwrap().delay = Some("initialize_account".into());
    assert!(
        tokio::time::timeout(Duration::from_millis(30), c.initialize_account())
            .await
            .is_err()
    );
    c.close().await;
    let s = f.state.lock().unwrap();
    assert_eq!(s.generation, 2);
    assert_eq!(s.phase, "Closed");
}

#[tokio::test]
async fn written_login_timeout_dispatches_then_marks_unknown_without_retry() {
    let f = fixture().await;
    let mut c = open(&f, false).await;
    c.sign_login("qr_fetch", 0, "wtlogin.trans_emp", &[], 1, "fixture")
        .await
        .unwrap();
    let (conn, mut peer) = socket().await;
    c.socket = Some(conn.identity());
    let peer_task = tokio::spawn(async move {
        let mut b = [0; 4];
        peer.read_exact(&mut b).await.unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
    });
    let e = c
        .exchange_signed(
            &conn,
            None,
            1,
            "wtlogin.trans_emp",
            vec![1; 4],
            Duration::from_millis(40),
            &CancellationToken::new(),
        )
        .await
        .err()
        .unwrap();
    assert_eq!(e.delivery, crate::transport::Delivery::Unknown);
    assert_eq!(e.code, "REQUEST_TIMEOUT");
    assert!(c.owner.as_mut().unwrap().connected().await.is_err());
    assert!(
        c.login_completed(json!({"kind":"qr_available"}))
            .await
            .is_err()
    );
    c.close().await;
    conn.close().await;
    peer_task.await.unwrap();
    let s = f.state.lock().unwrap();
    let ops = s
        .calls
        .iter()
        .filter_map(|(_, v, _)| v["action"]["op"].as_str())
        .collect::<Vec<_>>();
    assert!(ops.windows(2).any(|v| v == ["dispatched", "timed_out"]));
}

#[tokio::test]
async fn dropped_qq_future_retains_write_state_for_unknown_and_close() {
    let f = fixture().await;
    let mut c = open(&f, false).await;
    c.sign_login("qr_fetch", 0, "wtlogin.trans_emp", &[], 1, "fixture")
        .await
        .unwrap();
    let (conn, mut peer) = socket().await;
    c.socket = Some(conn.identity());
    let cancel = CancellationToken::new();
    let mut send = Box::pin(c.exchange_signed(
        &conn,
        None,
        1,
        "wtlogin.trans_emp",
        vec![1; 4],
        Duration::from_secs(1),
        &cancel,
    ));
    let mut b = [0; 4];
    tokio::select! {_=peer.read_exact(&mut b)=>{},r=&mut send=>panic!("early {}",r.is_ok())};
    drop(send);
    c.unresolved().await.unwrap();
    assert!(c.owner.as_ref().unwrap().pending.as_ref().unwrap().unknown);
    c.close().await;
    conn.close().await;
}

#[tokio::test]
async fn report_unknown_is_terminal_and_security_before_write_is_cancelled() {
    let f = fixture().await;
    let mut c = open(&f, false).await;
    f.state.lock().unwrap().reports = 1;
    let p = c.next(1).await.unwrap().unwrap();
    let (conn, _peer) = socket().await;
    c.socket = Some(conn.identity());
    let e = c
        .exchange_signed(
            &conn,
            Some(&p),
            1,
            &p.command,
            vec![1; 4],
            Duration::from_millis(30),
            &CancellationToken::new(),
        )
        .await
        .err()
        .unwrap();
    assert_eq!(e.code, "REQUEST_TIMEOUT");
    assert!(c.owner.as_ref().unwrap().pending.is_none());
    assert!(c.dispatched(&p).await.is_err());
    c.owner.as_mut().unwrap().connected().await.unwrap();
    c.close().await;
    conn.close().await;
    {
        let s = f.state.lock().unwrap();
        assert_eq!(
            s.calls
                .iter()
                .filter(|(_, v, _)| v["action"]["outcome"]["kind"] == "unknown")
                .count(),
            1
        );
        drop(s);
    }
    let f = fixture().await;
    let mut c = open(&f, true).await;
    account(&mut c).await;
    let p = c.next(3).await.unwrap().unwrap();
    let (conn, _peer) = socket().await;
    c.socket = Some(conn.identity());
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(
        c.exchange_signed(
            &conn,
            Some(&p),
            3,
            &p.command,
            vec![1; 4],
            Duration::from_secs(1),
            &cancel
        )
        .await
        .err()
        .unwrap()
        .delivery,
        crate::transport::Delivery::NotSent
    );
    assert!(
        f.state
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|(_, v, _)| v["action"]["op"] == "cancel_security")
    );
    c.close().await;
    conn.close().await;
}

#[tokio::test]
async fn security_failure_preserves_actual_sso_error_and_idle_does_not_authenticate() {
    let f = fixture().await;
    let mut c = open(&f, true).await;
    account(&mut c).await;
    f.state.lock().unwrap().idle = true;
    assert!(c.next(3).await.unwrap().is_none());
    assert!(!f.state.lock().unwrap().token);
    due(&mut c);
    f.state.lock().unwrap().idle = false;
    let p = c.next(4).await.unwrap().unwrap();
    let r = send(&mut c, Some(&p), 4, &p.command, UIN, -100).await;
    assert_eq!(
        c.submit(&p, &r).await.unwrap_err().code,
        "SECURITY_HOST_REJECTED"
    );
    assert!(
        f.state
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|(_, v, _)| v["action"]["sso_retcode"] == -100)
    );
    c.close().await;
}

#[tokio::test]
async fn rejected_creation_reports_device_conflicts_without_retry_or_local_owner_leaks() {
    for (message, code) in [
        ("DEVICE_SIGNING_BUSY", "SIGNING_DEVICE_BUSY"),
        ("DEVICE_OWNER_BUSY", "SIGNING_DEVICE_BUSY"),
        ("SESSION_STORE_BUSY", "SIGNING_DEVICE_STORE_BUSY"),
        ("SIGN_STORE_BINDING", "SIGNING_DEVICE_BINDING_MISMATCH"),
        ("SIGNING_PLATFORM_UNSUPPORTED", "SIGN_PROFILE_UNAVAILABLE"),
        ("TOKEN_SOURCE_PLATFORM", "SIGN_PROFILE_UNAVAILABLE"),
    ] {
        let f = fixture().await;
        f.state.lock().unwrap().reject = Some(("create".into(), 409, message));
        let endpoint = Endpoint::new_tong(&f.url, "fixture").unwrap();
        let device = crate::device::Device::generate("fixture").unwrap();
        assert_eq!(endpoint.open(&device, "0").await.err().unwrap().code, code);
        assert_eq!(f.state.lock().unwrap().calls.len(), 1);
        assert!(endpoint.owners.lock().unwrap().is_empty());
        f.state.lock().unwrap().reject = None;
        let mut context = endpoint.open(&device, "0").await.unwrap();
        context.close().await;
        assert_eq!(f.state.lock().unwrap().phase, "Closed");
    }
}

#[tokio::test]
async fn quota_conflicts_and_context_expiry_are_stable_and_close_remains_available() {
    for (status, msg, code) in [
        (409, "IDEMPOTENCY_CONFLICT", "SIGNING_IDEMPOTENCY_CONFLICT"),
        (409, "GENERATION_MISMATCH", "SIGNING_GENERATION_MISMATCH"),
        (
            404,
            "CONTEXT_OR_HANDLE_NOT_FOUND",
            "SIGNING_CONTEXT_EXPIRED",
        ),
        (429, "RESOURCE_LIMIT", "SIGNING_RESOURCE_EXHAUSTED"),
        (403, "ACCOUNT_QUOTA_REQUIRED", "SIGNING_QUOTA_REQUIRED"),
        (403, "ACCOUNT_QUOTA_EXCEEDED", "SIGNING_QUOTA_EXCEEDED"),
        (403, "ACCOUNT_REVOKED", "SIGNING_ACCOUNT_REVOKED"),
        (
            403,
            "ACCOUNT_IDENTITY_REQUIRED",
            "SIGNING_IDENTITY_REQUIRED",
        ),
    ] {
        let f = fixture().await;
        let mut c = open(&f, false).await;
        f.state.lock().unwrap().reject = Some(("next".into(), status, msg));
        assert_eq!(c.next(1).await.err().unwrap().code, code);
        assert!(!c.task_ready());
        c.close().await;
        assert_eq!(f.state.lock().unwrap().phase, "Closed");
    }
    let f = fixture().await;
    let mut c = open(&f, false).await;
    f.state.lock().unwrap().quota = true;
    assert_eq!(
        c.next(1).await.err().unwrap().code,
        "SIGNING_RESOURCE_EXHAUSTED"
    );
    c.close().await;
    assert_eq!(f.state.lock().unwrap().phase, "Closed");
}

#[tokio::test]
async fn lifecycle_and_sdk_generations_are_independent() {
    let f = fixture().await;
    let mut c = open(&f, false).await;
    let o = c.owner.as_mut().unwrap();
    o.action(json!({"op":"cancel"})).await.unwrap();
    assert_eq!((o.generation, o.sdk_generation, o.connection), (2, 1, 1));
    o.action(json!({"op":"retry"})).await.unwrap();
    assert_eq!((o.generation, o.sdk_generation, o.connection), (3, 1, 1));
    o.action(json!({"op":"rebuild_same_sdk"})).await.unwrap();
    assert_eq!((o.generation, o.sdk_generation, o.connection), (4, 2, 1));
    c.owner.as_mut().unwrap().connected().await.unwrap();
    assert_eq!(c.owner.as_ref().unwrap().connection, 2);
    c.close().await;
}

#[tokio::test]
async fn reconciliation_exhaustion_retains_original_request_and_blocks_owner_recreation() {
    let f = fixture().await;
    let endpoint = Endpoint::new_tong(&f.url, "fixture").unwrap();
    let device = crate::device::Device::generate("fixture").unwrap();
    let mut c = endpoint.open(&device, "0").await.unwrap();
    c.owner.as_mut().unwrap().connected().await.unwrap();
    f.state.lock().unwrap().drop_all = true;
    assert_eq!(
        c.sign_login("qr_fetch", 0, "wtlogin.trans_emp", &[1, 2], 1, "fixture")
            .await
            .err()
            .unwrap()
            .code,
        "SIGNING_HTTP_OUTCOME_UNKNOWN"
    );
    let journal = c.owner.as_ref().unwrap().journal.as_ref().unwrap();
    assert_eq!(journal.input["body"], "0102");
    assert_eq!(
        c.reconcile().await.err().unwrap().code,
        "SIGNING_HTTP_OUTCOME_UNKNOWN"
    );
    assert_eq!(
        endpoint.open(&device, "0").await.err().unwrap().code,
        "SIGNING_OWNER_UNRESOLVED"
    );
    let s = f.state.lock().unwrap();
    let signs = s
        .calls
        .iter()
        .filter(|(p, _, _)| p == "/api/sign/request")
        .collect::<Vec<_>>();
    assert_eq!(signs.len(), 3);
    assert!(signs.windows(2).all(|v| v[0] == v[1]));
    assert_eq!(s.calls.len(), s.executions + 2);
}

#[tokio::test]
async fn abandoned_creation_recovers_and_closes_without_second_create() {
    let f = fixture().await;
    f.state.lock().unwrap().delay = Some("create".into());
    let endpoint = Endpoint::new_tong(&f.url, "fixture").unwrap();
    let device = crate::device::Device::generate("fixture").unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(30), endpoint.open(&device, "0"))
            .await
            .is_err()
    );
    tokio::time::timeout(Duration::from_secs(2), async {
        while f.state.lock().unwrap().phase != "Closed" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(endpoint.owners.lock().unwrap().is_empty());
    assert_eq!(
        f.state
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|(p, _, _)| p == "/api/tong/v1/contexts")
            .count(),
        1
    );
}

#[tokio::test]
async fn callbacks_cannot_move_to_a_different_physical_socket() {
    let f = fixture().await;
    let endpoint = Endpoint::new_tong(&f.url, "fixture").unwrap();
    let device = crate::device::Device::generate("fixture").unwrap();
    let mut c = endpoint.open(&device, "0").await.unwrap();
    let (conn, _peer) = socket().await;
    c.connected(&conn).await.unwrap();
    c.sign_login("qr_fetch", 0, "wtlogin.trans_emp", &[], 1, "fixture")
        .await
        .unwrap();
    let (other, _other_peer) = socket().await;
    assert_eq!(
        c.exchange_signed(
            &other,
            None,
            1,
            "wtlogin.trans_emp",
            vec![1; 4],
            Duration::from_secs(1),
            &CancellationToken::new()
        )
        .await
        .err()
        .unwrap()
        .code,
        "SIGNING_CONNECTION_MISMATCH"
    );
    assert!(
        !f.state
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|(_, v, _)| v["action"]["op"] == "dispatched")
    );
    c.close().await;
    conn.close().await;
    other.close().await;
}

#[tokio::test]
async fn dispatch_is_observed_before_peer_reply_and_cached_receipt_never_resends() {
    let f = fixture().await;
    let mut c = open(&f, false).await;
    f.state.lock().unwrap().reports = 1;
    let p = c.next(1).await.unwrap().unwrap();
    let (conn, mut peer) = socket().await;
    c.socket = Some(conn.identity());
    let state = f.state.clone();
    let wire = qq_reply(1, &p.command, 0, 0);
    let peer_task = tokio::spawn(async move {
        let mut bytes = [0; 4];
        peer.read_exact(&mut bytes).await.unwrap();
        // A client that waits for the response to report dispatch deadlocks here.
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if state
                    .lock()
                    .unwrap()
                    .calls
                    .iter()
                    .any(|(_, v, _)| v["action"]["op"] == "dispatched")
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .unwrap();
        peer.write_all(&wire).await.unwrap();
        tokio::time::timeout(Duration::from_millis(800), peer.read(&mut bytes)).await
    });
    let r = c
        .exchange_signed(
            &conn,
            Some(&p),
            1,
            &p.command,
            vec![1; 4],
            Duration::from_secs(2),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    f.state.lock().unwrap().lost = Some("complete_report".into());
    c.submit(&p, &r).await.unwrap();
    assert!(
        c.exchange_signed(
            &conn,
            Some(&p),
            1,
            &p.command,
            vec![1; 4],
            Duration::from_secs(1),
            &CancellationToken::new()
        )
        .await
        .is_err()
    );
    assert!(peer_task.await.unwrap().is_err());
    {
        let s = f.state.lock().unwrap();
        let receipts = s
            .calls
            .iter()
            .filter(|(_, v, _)| v["action"]["op"] == "complete_report")
            .collect::<Vec<_>>();
        assert_eq!(receipts.len(), 2);
        assert_eq!(receipts[0], receipts[1]);
        drop(s);
    }
    c.close().await;
    conn.close().await;
}

#[tokio::test]
async fn cancelling_written_security_reports_unknown_without_reauth_or_new_task() {
    let f = fixture().await;
    let mut c = open(&f, true).await;
    account(&mut c).await;
    let p = c.next(3).await.unwrap().unwrap();
    let (conn, mut peer) = socket().await;
    c.socket = Some(conn.identity());
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let task = tokio::spawn(async move {
        let mut b = [0; 4];
        peer.read_exact(&mut b).await.unwrap();
        trigger.cancel();
        tokio::time::sleep(Duration::from_millis(100)).await;
    });
    let e = c
        .exchange_signed(
            &conn,
            Some(&p),
            3,
            &p.command,
            vec![1; 4],
            Duration::from_secs(1),
            &cancel,
        )
        .await
        .err()
        .unwrap();
    assert_eq!(e.delivery, crate::transport::Delivery::Unknown);
    assert_eq!(e.code, "ABORTED");
    assert!(!c.task_ready());
    assert!(!f.state.lock().unwrap().token);
    assert!(c.next(4).await.is_err());
    assert!(
        f.state
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|(_, v, _)| v["action"]["op"] == "timed_out")
    );
    c.close().await;
    conn.close().await;
    task.await.unwrap();
}

#[tokio::test]
async fn security_authentication_rejection_never_enables_account_signatures() {
    let f = fixture().await;
    let mut c = open(&f, true).await;
    account(&mut c).await;
    f.state.lock().unwrap().lost = Some("next".into());
    let p = c.next(3).await.unwrap().unwrap();
    let r = send(&mut c, Some(&p), 3, &p.command, UIN, 0).await;
    f.state.lock().unwrap().reject =
        Some(("complete_security".into(), 409, "SECURITY_ECDSA_REJECTED"));
    assert_eq!(
        c.submit(&p, &r).await.unwrap_err().code,
        "SECURITY_ECDSA_REJECTED"
    );
    assert_eq!(
        c.sign("MessageSvc.PbSendMsg", &[], 4, "fixture")
            .await
            .err()
            .unwrap()
            .code,
        "CONTEXT_FAILED"
    );
    assert!(!f.state.lock().unwrap().token);
    c.close().await;
    let s = f.state.lock().unwrap();
    let requests = s
        .calls
        .iter()
        .filter(|(_, v, _)| v["action"]["op"] == "next")
        .collect::<Vec<_>>();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0], requests[1]);
    assert_eq!(s.phase, "Closed");
}

#[tokio::test]
async fn cancelled_close_reconciles_without_a_second_close_or_invalid_route() {
    let f = fixture().await;
    let mut c = open(&f, false).await;
    f.state.lock().unwrap().delay = Some("close".into());
    assert!(
        tokio::time::timeout(Duration::from_millis(30), c.close())
            .await
            .is_err()
    );
    c.close().await;
    assert!(c.owner.is_none());
    assert_eq!(
        f.state
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|(_, v, _)| v["action"]["op"] == "close")
            .count(),
        1
    );
}
