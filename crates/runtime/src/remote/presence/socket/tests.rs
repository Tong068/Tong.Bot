use super::super::{Binding, Presence};
use super::*;
use crate::{
    core::{profile::Profile, sso},
    store::Store,
};
use serde_json::{Value, json};
use std::{
    io::{Read, Seek},
    sync::Arc,
};
use tokio::{net::TcpListener, sync::oneshot};
use tokio_tungstenite::{accept_hdr_async, tungstenite::handshake::server};

const PATH: &str = "/custom/presence";
type Peer = WebSocketStream<TcpStream>;

fn bind(endpoint: &Endpoint, profile: Profile, context_id: Uuid, generation: u64) -> Presence {
    Presence(Some(Binding {
        endpoint: Arc::new(endpoint.clone()),
        profile,
        context_id,
        generation,
        connection_generation: 1,
        disconnected: Default::default(),
        seq: 0,
        last: None,
    }))
}

async fn fixture() -> (TcpListener, Endpoint) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = Endpoint::new_tong(
        &format!("http://{}", listener.local_addr().unwrap()),
        "private-token",
    )
    .unwrap();
    endpoint.presence.observe_path(&json!(PATH));
    (listener, endpoint)
}

#[expect(
    clippy::result_large_err,
    reason = "tungstenite fixes the handshake callback error type"
)]
async fn accept(listener: &TcpListener) -> (Peer, Uuid) {
    let (stream, _) = timeout(Duration::from_secs(2), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut id = None;
    let socket = accept_hdr_async(stream, |request: &server::Request, response| {
        assert_eq!(request.uri().to_string(), PATH);
        let headers = request.headers();
        assert_eq!(headers["authorization"], "Bearer private-token");
        assert!(!headers.contains_key("idempotency-key"));
        id = Some(Uuid::try_parse_ascii(headers["x-tong-client-id"].as_bytes()).unwrap());
        Ok(response)
    })
    .await
    .unwrap();
    (socket, id.unwrap())
}

async fn read(socket: &mut Peer) -> Message {
    timeout(Duration::from_secs(2), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
}

async fn reply(socket: &mut Peer, body: Value) {
    socket
        .send(Message::Text(body.to_string().into()))
        .await
        .unwrap();
}

async fn settled(binding: &mut Presence) {
    let receipt = binding.0.as_mut().unwrap().last.take().unwrap();
    timeout(Duration::from_secs(2), receipt)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn revocation_targets_one_or_all_without_consuming_a_receipt() {
    let (listener, endpoint) = fixture().await;
    let context = Uuid::new_v4();
    let mut linux = bind(&endpoint, Profile::Linux, context, 1);
    let register = |id, uin| {
        let revoked = tokio_util::sync::CancellationToken::new();
        endpoint.presence.targets.lock().unwrap().insert(
            id,
            super::super::RevokeTarget {
                uin,
                revoked: revoked.clone(),
            },
        );
        revoked
    };
    let first = register(context, 10001);
    let second = register(Uuid::new_v4(), 10002);
    linux.record(sso::REGISTER, &Ok(()));
    let (mut socket, _) = accept(&listener).await;
    assert!(read(&mut socket).await.is_text());
    reply(&mut socket, json!({"type":"revoke","uin":"10001"})).await;
    reply(&mut socket, json!({"ok":true,"seq":1,"context_id":context})).await;
    settled(&mut linux).await;
    assert!(first.is_cancelled());
    assert!(!second.is_cancelled());
    reply(&mut socket, json!({"type":"revoke","uin":null})).await;
    timeout(TIMEOUT, second.cancelled()).await.unwrap();
}

#[tokio::test]
async fn profiles_share_one_socket_and_each_context_has_its_own_seq() {
    let (listener, endpoint) = fixture().await;
    let linux_id = Uuid::new_v4();
    let mac_id = Uuid::new_v4();
    let mut linux = bind(&endpoint, Profile::Linux, linux_id, 4);
    let mut mac = bind(&endpoint, Profile::Mac, mac_id, 3);
    linux.record(sso::REGISTER, &Ok(()));
    mac.record(sso::D2_HEARTBEAT, &Ok(()));
    let (mut socket, _) = accept(&listener).await;
    for (id, profile, generation, cmd) in [
        (linux_id, Profile::Linux, 4, sso::REGISTER),
        (mac_id, Profile::Mac, 3, sso::D2_HEARTBEAT),
    ] {
        let event: Value =
            serde_json::from_str(read(&mut socket).await.to_text().unwrap()).unwrap();
        assert_eq!(
            event,
            json!({
                "seq":1,"context_id":id,"profile":profile.id(),"generation":generation,
                "connection_generation":1,"cmd":cmd,"outcome":"success"
            })
        );
    }
    reply(
        &mut socket,
        json!({"ok":true,"seq":1,"context_id":linux_id}),
    )
    .await;
    reply(&mut socket, json!({"ok":false,"error":"JSON_INVALID"})).await;
    settled(&mut linux).await;
    settled(&mut mac).await;
    socket.send(Message::Ping(vec![123].into())).await.unwrap();
    assert_eq!(read(&mut socket).await, Message::Pong(vec![123].into()));
    linux.record(sso::D2_HEARTBEAT, &Ok(()));
    let next: Value = serde_json::from_str(read(&mut socket).await.to_text().unwrap()).unwrap();
    assert_eq!(next["seq"], 2);
    reply(
        &mut socket,
        json!({"ok":true,"seq":2,"context_id":linux_id}),
    )
    .await;
    settled(&mut linux).await;
    drop((linux, mac, endpoint));
    assert!(read(&mut socket).await.is_close());
}

#[tokio::test]
async fn reconnect_replays_only_latest_unconfirmed_event_and_keeps_client_identity() {
    let (listener, endpoint) = fixture().await;
    let context = Uuid::new_v4();
    let mut linux = bind(&endpoint, Profile::Linux, context, 1);
    linux.record(sso::REGISTER, &Ok(()));
    linux.record(sso::D2_HEARTBEAT, &Ok(()));
    let (mut first, client) = accept(&listener).await;
    let register = read(&mut first).await;
    let heartbeat = read(&mut first).await;
    assert_ne!(register, heartbeat);
    drop(first);
    let (mut second, reconnected) = accept(&listener).await;
    assert_eq!(client, reconnected);
    assert_eq!(read(&mut second).await, heartbeat);
    reply(
        &mut second,
        json!({"ok":true,"context_id":context,"seq":2,"replayed":true}),
    )
    .await;
    settled(&mut linux).await;
    linux.record(sso::D2_HEARTBEAT, &Ok(()));
    let current = read(&mut second).await;
    let event: Value = serde_json::from_str(current.to_text().unwrap()).unwrap();
    assert_eq!(event["seq"], 3);
    reply(
        &mut second,
        json!({"ok":true,"context_id":Uuid::new_v4(),"seq":3}),
    )
    .await;
    let (mut third, _) = accept(&listener).await;
    assert_eq!(read(&mut third).await, current);
    reply(&mut third, json!({"ok":true,"context_id":context,"seq":3})).await;
    settled(&mut linux).await;
}

#[tokio::test]
async fn receipt_timeout_drops_retired_bindings_before_reconnecting() {
    let (listener, endpoint) = fixture().await;
    let mut old = bind(&endpoint, Profile::Linux, Uuid::new_v4(), 1);
    let context = Uuid::new_v4();
    let mut active = bind(&endpoint, Profile::Mac, context, 2);
    old.record(sso::D2_HEARTBEAT, &Ok(()));
    active.record(sso::D2_HEARTBEAT, &Ok(()));
    let (mut first, _) = accept(&listener).await;
    let _old = read(&mut first).await;
    let latest = read(&mut first).await;
    tokio::time::pause();
    old.finish().await;
    tokio::time::advance(TIMEOUT).await;
    tokio::time::resume();
    let (mut second, _) = accept(&listener).await;
    assert_eq!(read(&mut second).await, latest);
    reply(&mut second, json!({"ok":true,"context_id":context,"seq":1})).await;
    settled(&mut active).await;
}

#[test]
fn private_instance_id_survives_restart_and_is_distinct_between_stores() {
    let temp = tempfile::tempdir().unwrap();
    let id = |name| {
        let store = Store::acquire(&temp.path().join(".private").join(name)).unwrap();
        let endpoint = Endpoint::new_tong("https://example.invalid:443", "private-token").unwrap();
        endpoint.use_presence_store(&store);
        let req = request(&endpoint, PATH).unwrap();
        assert_eq!(req.uri(), "wss://example.invalid/custom/presence");
        assert!(req.headers()["authorization"].is_sensitive());
        Uuid::try_parse_ascii(req.headers()["x-tong-client-id"].as_bytes()).unwrap()
    };
    assert_eq!(id("first"), id("first"));
    assert_ne!(id("first"), id("second"));
}

#[test]
fn capability_cannot_change_authority_or_add_credentials() {
    let endpoint = Endpoint::new_tong("https://example.invalid", "private-token").unwrap();
    for path in [
        "wss://elsewhere.invalid/",
        "//elsewhere.invalid/",
        "/\\other",
        "/../admin",
        "/status?token=test",
        "/status#test",
        "relative",
        "",
    ] {
        endpoint.presence.observe_path(&json!(path));
        assert!(endpoint.presence.path.lock().unwrap().is_none());
    }
}

#[test]
fn receipts_require_exact_identifiers_and_do_not_log_untrusted_data() {
    let context = Uuid::new_v4();
    let report = Report {
        context_id: context,
        seq: 123456789,
        binding: Default::default(),
        body: "private-body".into(),
        done: oneshot::channel().0,
    };
    for reply in [
        json!({"ok":true}),
        json!({"ok":true,"context_id":context,"seq":7}),
        json!({"ok":false,"error":"JSON_INVALID","seq":7}),
        json!({"ok":true,"context_id":context}),
        json!({"ok":true,"seq":123456789}),
        json!({"ok":false}),
    ] {
        assert!(acknowledge(&report, &reply.to_string()).is_err());
    }
    let mut logs = tempfile::tempfile().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_writer(Arc::new(logs.try_clone().unwrap()))
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        acknowledge(
            &report,
            &json!({"ok":false,"context_id":context,"seq":123456789,"error":"private-remote-text"})
                .to_string(),
        )
        .unwrap();
    });
    logs.rewind().unwrap();
    let mut text = String::new();
    logs.read_to_string(&mut text).unwrap();
    assert!(text.contains("PRESENCE_REJECTED"));
    assert!(!text.contains("private-"));
    assert!(!text.contains("123456789"));
    assert!(!text.contains(&context.to_string()));
}

#[tokio::test]
async fn reconnect_keeps_the_latest_report_even_beyond_the_in_flight_limit() {
    let (listener, endpoint) = fixture().await;
    let mut accounts: Vec<_> = (0..MAX_PENDING + 3)
        .map(|_| bind(&endpoint, Profile::Linux, Uuid::new_v4(), 1))
        .collect();
    for account in &mut accounts {
        account.record(sso::REGISTER, &Ok(()));
    }
    let (mut first, _) = accept(&listener).await;
    for _ in 0..MAX_PENDING {
        assert!(read(&mut first).await.is_text());
    }
    for account in &mut accounts {
        account.record(sso::D2_HEARTBEAT, &Ok(()));
    }
    drop(first);
    let (mut next, _) = accept(&listener).await;
    for account in &mut accounts {
        let event: Value = serde_json::from_str(read(&mut next).await.to_text().unwrap()).unwrap();
        let context = account.0.as_ref().unwrap().context_id;
        assert_eq!(event["context_id"], json!(context));
        assert_eq!(event["cmd"], sso::D2_HEARTBEAT);
        assert_eq!(event["seq"], 2);
        reply(&mut next, json!({"ok":true,"context_id":context,"seq":2})).await;
    }
    for account in &mut accounts {
        settled(account).await;
    }
}
