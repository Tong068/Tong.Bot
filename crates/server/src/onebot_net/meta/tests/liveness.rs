use super::*;
use tokio::time::{sleep, timeout};
use tokio_tungstenite::{WebSocketStream, tungstenite::protocol::Role};

type Peer = WebSocketStream<tokio::io::DuplexStream>;

async fn receive(peer: &mut Peer) -> Value {
    let frame = timeout(Duration::from_secs(2), peer.next())
        .await
        .expect("WS session stopped making progress")
        .unwrap()
        .unwrap();
    serde_json::from_str(frame.to_text().unwrap()).unwrap()
}

async fn connect(ep: &Endpoint) -> (Peer, JoinHandle<()>) {
    // A real reverse WS over a small, deterministic buffer. No QQ connection.
    let (a, b) = tokio::io::duplex(1024);
    let socket = Peer::from_raw_socket(a, Role::Client, None).await;
    let mut peer = Peer::from_raw_socket(b, Role::Server, None).await;
    let task = tokio::spawn(session(ep.clone(), socket, WsRole::Universal));
    assert_eq!(receive(&mut peer).await["sub_type"], "connect");
    assert_eq!(receive(&mut peer).await["meta_event_type"], "heartbeat");
    (peer, task)
}

async fn queue_lookup(peer: &mut Peer) {
    let request = json!({"action":"get_login_info","echo":42});
    peer.send(WsMessage::json(&request)).await.unwrap();
    // With the clock paused, sleep advances only after runnable tasks park.
    sleep(Duration::from_millis(10)).await;
}

fn fill_writer(ep: &Endpoint) {
    let owner = ep.app.events.scoped(&ep.record.id.to_string());
    let event = json!({"post_type":"notice","text":"x".repeat(65536)});
    owner.publish_onebot(&ep.record.uin, event);
}

async fn check_other_requests(ep: &Endpoint) {
    let mut api = ep.clone();
    Arc::make_mut(&mut api.settings).http = true;
    let lookup = http(api.clone(), json!({"action":"get_status"}));
    let response = timeout(Duration::from_secs(1), lookup)
        .await
        .expect("a WS action stranded the shared account lock");
    assert_eq!(response.status(), StatusCode::OK);
    let send = json!({"action":"send_group_msg","params":{"group_id":1234567,"message":"test"}});
    let response = timeout(Duration::from_secs(1), http(api, send))
        .await
        .expect("send action blocked on another connection");
    let body = to_bytes(response.into_body(), 4096).await.unwrap();
    let result: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(result["message"], "CONNECTION_NOT_CONFIGURED");
    assert_eq!(result["delivery"], "not-sent");
    let status = timeout(Duration::from_secs(1), ep.app.status())
        .await
        .expect("admin account list blocked");
    assert_eq!(status["accounts"][0]["id"], ep.record.id.to_string());
}

#[tokio::test]
async fn heartbeat_does_not_deadlock_a_queued_account_lookup() {
    let (_temp, ep) = fixture().await;
    let (mut peer, task) = connect(&ep).await;
    tokio::time::pause();
    let guard = ep.app.manager().unwrap().hold_accounts_for_test().await;
    queue_lookup(&mut peer).await;
    // The lookup is first in the FIFO. A heartbeat must not stop polling it.
    sleep(Duration::from_secs(ep.settings.heartbeat_seconds)).await;
    drop(guard);
    tokio::time::resume();
    check_other_requests(&ep).await;
    let frames = [receive(&mut peer).await, receive(&mut peer).await];
    assert!(frames.iter().any(|v| v["meta_event_type"] == "heartbeat"));
    assert!(
        frames
            .iter()
            .any(|v| v["echo"] == 42 && v["message"] == "ACCOUNT_OFFLINE")
    );
    ep.stop.cancel();
    task.await.unwrap();
    ep.app.close().await.unwrap();
}

#[tokio::test]
async fn backpressure_does_not_pin_the_account_lock_until_write_timeout() {
    let (_temp, ep) = fixture().await;
    let (mut peer, task) = connect(&ep).await;
    tokio::time::pause();
    let guard = ep.app.manager().unwrap().hold_accounts_for_test().await;
    queue_lookup(&mut peer).await;
    fill_writer(&ep);
    sleep(Duration::from_millis(10)).await;
    drop(guard);
    tokio::time::resume();
    check_other_requests(&ep).await;
    assert_eq!(receive(&mut peer).await["post_type"], "notice");
    assert_eq!(receive(&mut peer).await["echo"], 42);
    ep.stop.cancel();
    task.await.unwrap();
    ep.app.close().await.unwrap();
}

#[tokio::test]
async fn stalled_write_disconnects_and_releases_the_session() {
    let (_temp, mut ep) = fixture().await;
    Arc::make_mut(&mut ep.settings).request_timeout_seconds = 1;
    let (_peer, task) = connect(&ep).await;
    let mut diagnostics = ep.app.events.subscribe();
    tokio::time::pause();
    fill_writer(&ep);
    timeout(Duration::from_secs(2), task)
        .await
        .expect("write deadline not enforced")
        .unwrap();
    assert_eq!(ep.stats.clients.load(Ordering::Relaxed), 0);
    let event = std::iter::from_fn(|| diagnostics.try_recv().ok())
        .find(|event| event.data["code"] == "ONEBOT_WS_WRITE_TIMEOUT")
        .expect("write timeout not reported");
    let log = event.log.as_ref().unwrap();
    assert_eq!(log.level, "WARN");
    assert!(log.summary.contains("写入超时"));
    tokio::time::resume();
    ep.app.close().await.unwrap();
}

#[tokio::test]
async fn overload_preserves_echo_and_stream_order_after_recovery() {
    let (_temp, ep) = fixture().await;
    let (mut peer, task) = connect(&ep).await;
    let guard = ep.app.manager().unwrap().hold_accounts_for_test().await;
    for n in 0..17 {
        let request = json!({"action":"get_status","echo":n});
        peer.send(WsMessage::json(&request)).await.unwrap();
    }
    let rejected = receive(&mut peer).await;
    assert_eq!(rejected["echo"], 16);
    assert_eq!(rejected["message"], "ACTION_QUEUE_FULL");
    assert_eq!(rejected["delivery"], "not-sent");
    drop(guard);
    let mut ids = Vec::new();
    for _ in 0..16 {
        let reply = receive(&mut peer).await;
        assert_eq!(reply["retcode"], 0);
        ids.push(reply["echo"].as_u64().unwrap());
    }
    ids.sort_unstable();
    assert_eq!(ids, (0..16).collect::<Vec<_>>());
    peer.send(WsMessage::Text("{".into())).await.unwrap();
    assert_eq!(receive(&mut peer).await["message"], "INVALID_JSON");
    let request = json!({"action":"test_download_stream","echo":"stream"});
    peer.send(WsMessage::json(&request)).await.unwrap();
    for i in 1..=10 {
        let frame = receive(&mut peer).await;
        assert_eq!(frame["echo"], "stream");
        assert_eq!(frame["data"]["data"], format!("Index-> {i}"));
    }
    assert_eq!(
        receive(&mut peer).await["data"]["data_type"],
        "data_complete"
    );
    ep.stop.cancel();
    task.await.unwrap();
    ep.app.close().await.unwrap();
}

#[tokio::test]
async fn blocked_session_cancels_its_pending_lookups_on_shutdown() {
    let (_temp, ep) = fixture().await;
    let (mut peer, task) = connect(&ep).await;
    let guard = ep.app.manager().unwrap().hold_accounts_for_test().await;
    tokio::time::pause();
    queue_lookup(&mut peer).await;
    fill_writer(&ep);
    sleep(Duration::from_millis(10)).await;
    ep.stop.cancel();
    timeout(Duration::from_millis(50), task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ep.stats.clients.load(Ordering::Relaxed), 0);
    drop(guard);
    tokio::time::resume();
    check_other_requests(&ep).await;
    ep.app.close().await.unwrap();
}
