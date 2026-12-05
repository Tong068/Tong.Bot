//! Public runtime API against the same strict contract peer used by lifecycle tests.
use tong_runtime::{
    core as test_core,
    device::Device,
    remote::{Context, Endpoint},
    transport::Connection,
};
#[path = "../../runtime/tests/support/tong.rs"]
mod fixture;
use fixture::*;
use serde_json::json;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

async fn socket() -> (Connection, tokio::net::TcpStream) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cancel = CancellationToken::new();
    let address = l.local_addr().unwrap().to_string();
    let (conn, peer) = tokio::join!(Connection::connect(&address, 1, None, &cancel), l.accept());
    (conn.unwrap(), peer.unwrap().0)
}
async fn send(
    c: &mut Context,
    conn: &Connection,
    peer: &mut tokio::net::TcpStream,
    seq: u32,
    command: &str,
    uin: u32,
) {
    let wire = qq_reply(seq, command, uin, 0);
    let cancel = CancellationToken::new();
    let read = async {
        let mut b = [0; 4];
        peer.read_exact(&mut b).await.unwrap();
        peer.write_all(&wire).await.unwrap();
    };
    let (_, result) = tokio::join!(
        read,
        c.exchange_signed(
            conn,
            None,
            seq,
            command,
            vec![1; 4],
            Duration::from_secs(1),
            &cancel
        )
    );
    result.unwrap();
}
#[tokio::test]
async fn tong_qr_and_a1_use_one_owner_and_only_the_new_sign_route() {
    let f = fixture().await;
    let endpoint = Endpoint::new_tong(&f.url, "fixture").unwrap();
    let device = Device::generate("fixture").unwrap();
    assert!(endpoint.open(&device, "12345678").await.is_err());
    let mut c = endpoint.open(&device, "0").await.unwrap();
    let (mut conn, mut peer) = socket().await;
    c.connected(&conn).await.unwrap();
    for (seq, op, uin, cmd, outcome) in [
        (
            1,
            "qr_fetch",
            0,
            "wtlogin.trans_emp",
            json!({"kind":"qr_available"}),
        ),
        (
            2,
            "qr_poll",
            0,
            "wtlogin.trans_emp",
            json!({"kind":"qr_confirmed","uin":UIN}),
        ),
        (
            3,
            "a1",
            UIN,
            "wtlogin.login",
            json!({"kind":"succeeded","uin":UIN,"uid":"u_fixture"}),
        ),
    ] {
        if op == "a1" {
            conn.close().await;
            (conn, peer) = socket().await;
            c.connected(&conn).await.unwrap();
        }
        c.sign_login(op, uin, cmd, &[0, 255], seq, "fixture")
            .await
            .unwrap();
        send(&mut c, &conn, &mut peer, seq, cmd, uin).await;
        c.login_completed(outcome).await.unwrap();
    }
    c.initialize_account().await.unwrap();
    conn.close().await;
    let (conn, _peer) = socket().await;
    c.connected(&conn).await.unwrap();
    let p = c.next(4).await.unwrap().unwrap();
    assert_eq!(p.command, SECURITY);
    // No synthetic assertion of authenticated token: this public test closes an unissued task.
    assert!(!f.state.lock().unwrap().token);
    c.close().await;
    conn.close().await;
    let s = f.state.lock().unwrap();
    assert_eq!(s.generation, 2);
    assert_eq!(s.connection, 3);
    assert_eq!(s.phase, "Closed");
    assert_eq!(
        s.calls
            .iter()
            .filter(|(p, _, _)| p == "/api/sign/request")
            .count(),
        3
    );
}
#[tokio::test]
async fn cancelled_http_is_reconciled_without_new_signing_or_qq_dispatch() {
    let f = fixture().await;
    let endpoint = Endpoint::new_tong(&f.url, "fixture").unwrap();
    let device = Device::generate("fixture").unwrap();
    let mut c = endpoint.open(&device, "0").await.unwrap();
    let (conn, _peer) = socket().await;
    c.connected(&conn).await.unwrap();
    f.state.lock().unwrap().delay = Some("sign".into());
    assert!(
        tokio::time::timeout(
            Duration::from_millis(30),
            c.sign_login("qr_fetch", 0, "wtlogin.trans_emp", &[], 1, "fixture")
        )
        .await
        .is_err()
    );
    c.reconcile().await.unwrap();
    assert_eq!(
        c.sign_login("qr_fetch", 0, "wtlogin.trans_emp", &[], 1, "fixture")
            .await
            .err()
            .unwrap()
            .code,
        "CONTEXT_FAILED"
    );
    c.close().await;
    conn.close().await;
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
