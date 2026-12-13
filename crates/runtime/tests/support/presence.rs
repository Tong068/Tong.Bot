use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio::{io::AsyncWriteExt, net::TcpStream};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, handshake::derive_accept_key, protocol::Role},
};

pub(crate) const PATH: &str = "/api/tong/v1/presence";

pub(crate) fn serve(
    mut stream: TcpStream,
    request: &str,
    mut handle: impl FnMut(Value) -> Option<Value> + Send + 'static,
) {
    let mut lines = request.lines();
    assert_eq!(lines.next().unwrap(), format!("GET {PATH} HTTP/1.1"));
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_ascii_lowercase(), value.trim()))
        .collect::<HashMap<_, _>>();
    assert_eq!(headers["authorization"], "Bearer fixture");
    assert!(uuid::Uuid::parse_str(headers["x-tong-client-id"]).is_ok());
    assert!(!headers.contains_key("idempotency-key"));
    assert_eq!(headers["upgrade"], "websocket");
    let accept = derive_accept_key(headers["sec-websocket-key"].as_bytes());
    tokio::spawn(async move {
        let response = format!(
            "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        if stream.write_all(response.as_bytes()).await.is_err() {
            return;
        }
        let mut socket = WebSocketStream::from_raw_socket(stream, Role::Server, None).await;
        while let Some(Ok(frame)) = socket.next().await {
            let Message::Text(text) = frame else {
                assert!(frame.is_close());
                break;
            };
            assert!(text.len() <= 4096);
            let Some(reply) = handle(serde_json::from_str(&text).unwrap()) else {
                break;
            };
            if socket
                .send(Message::Text(reply.to_string().into()))
                .await
                .is_err()
            {
                break;
            }
        }
    });
}

pub(super) fn record(
    input: &Value,
    profile: &str,
    context: &str,
    generation: u64,
    connection: u64,
) -> Value {
    let seq = input["seq"].as_u64().unwrap();
    assert!(seq > 0);
    let command = input["cmd"].as_str().unwrap();
    let outcome = input["outcome"].as_str().unwrap();
    assert!(matches!(outcome, "success" | "failed"));
    match command {
        "trpc.qq_new_tech.status_svc.StatusService.Register" => {
            assert!(profile.starts_with("linux"))
        }
        "trpc.qq_new_tech.status_svc.StatusService.SsoHeartBeat" => {}
        "Heartbeat.Alive" => assert_eq!(outcome, "failed"),
        _ => panic!("unexpected presence command"),
    }
    assert_eq!(
        *input,
        json!({
            "profile": profile, "context_id": context, "generation": generation,
            "connection_generation": connection, "cmd": command, "outcome": outcome, "seq": seq,
        })
    );
    json!({"ok":true,"seq":seq,"context_id":context})
}
