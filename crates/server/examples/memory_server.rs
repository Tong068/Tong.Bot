//! Full App/Manager, HTTP router, SQLite and one reverse WS per account. The
//! synthetic QQ/signing peers and WebSocket consumers run in a separate process.
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::BufRead,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use tong_runtime::{core::profile::Profile, remote::Endpoint, store::Store};
#[allow(dead_code)]
#[path = "../../runtime/examples/memory_accounts.rs"]
mod fixture;
use fixture::peer;

struct Child(std::process::Child);
impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    if args.get(1).is_some_and(|s| s == "peer") {
        let bytes = args[3].parse().unwrap();
        let random = args[2] == "random";
        tong_runtime::executor::build()
            .unwrap()
            .block_on(consumers(bytes, random));
        return;
    }
    let count = args.get(1).map_or(100, |s| s.parse::<usize>().unwrap());
    let messages = args.get(2).map_or(20, |s| s.parse::<usize>().unwrap());
    let bytes = args.get(3).map_or(1024, |s| s.parse::<usize>().unwrap());
    let random = args.get(4).is_some_and(|s| s == "random");
    assert!((1..=3000).contains(&count) && messages <= 100000 && bytes <= 65536);
    let mut child = Child(
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "peer",
                if random { "random" } else { "repeat" },
                &bytes.to_string(),
            ])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    std::io::BufReader::new(child.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let ports: Value = serde_json::from_str(&line).unwrap();
    // SAFETY: the parent has not started any runtime or thread yet.
    unsafe {
        std::env::set_var("TONG_SYNTHETIC_PORT", ports["qq"].to_string());
    }
    tong_runtime::executor::build()
        .unwrap()
        .block_on(run(count, messages, bytes, random, ports));
}

async fn run(count: usize, messages: usize, bytes: usize, random: bool, ports: Value) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/server");
    let registry = Store::acquire(&root.join("accounts")).unwrap();
    let mut records = Vec::new();
    let mut roots = Vec::new();
    fixture::snapshot("runtime", 0);
    for index in 0..count {
        let id = uuid::Uuid::new_v4();
        let uin = peer::UIN + index as u32;
        let account_root = registry.root.join(id.to_string());
        fixture::seed(&account_root, uin);
        std::fs::write(account_root.join("onebot.json"), serde_json::to_vec(&json!({"connections":{"benchmark":{"reverseUrl":format!("ws://127.0.0.1:{}/ws",ports["ws"]),"eventTypes":["message"]}}})).unwrap()).unwrap();
        records.push(tong_runtime::manager::Record {
            id,
            uin: uin.to_string(),
            label: format!("fixture-{index}"),
            profile: Profile::Mac,
            pending_login: false,
            transfer_suspended: false,
            packet_debug: false,
            roster_cache: true,
        });
        roots.push(account_root);
    }
    registry
        .write(
            "accounts.json",
            &serde_json::to_vec(&json!({"selected":records[0].id,"accounts":records})).unwrap(),
        )
        .unwrap();
    drop(registry);
    let app = tong_server::open_client(tong_server::Config {
        private_dir: root,
        ui_dir: temp.path().join("web"),
        log_messages: true,
        max_requests: 32,
    })
    .unwrap();
    let manager = app.manager.as_ref().unwrap();
    let url = format!("http://127.0.0.1:{}", ports["http"]);
    manager
        .set_endpoint(Endpoint::new_tong(&url, "fixture").unwrap())
        .await
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let stop = app.stop.clone();
    let router = tong_server::router(app.clone());
    let server = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(stop.cancelled_owned())
            .await
            .unwrap();
    });
    tong_server::onebot_net::restore(&app).await.unwrap();
    for record in &records {
        manager.start(Some(record.id), false).await.unwrap();
    }
    println!("{}", json!({"stage":"accounts_started","accounts":count}));
    let client = reqwest::Client::new();
    let report_url = format!("http://127.0.0.1:{}", ports["report"]);
    wait(&client, &report_url, count, 0).await;
    let health: Value = client
        .get(format!("http://{address}/healthz"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health["alive"], true);
    tokio::time::sleep(Duration::from_secs(2)).await;
    fixture::snapshot("online_idle", count);
    let started = std::time::Instant::now();
    client
        .post(format!("{url}/benchmark/push"))
        .json(&json!({"messages":messages,"bytes":bytes}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    wait(&client, &report_url, count, count * messages).await;
    for (index, account_root) in roots.iter().enumerate() {
        let status = manager.active_status(&records[index]).await.unwrap();
        assert!(status.online && status.received_messages == messages as u64);
        if messages > 0 {
            let event = tong_runtime::messages::get(account_root, messages as i64).unwrap();
            // get_msg returns the data projection without self_id/post_type;
            // the live WebSocket consumer verifies self_id for every event.
            assert_eq!(event["user_id"], 23456789);
            assert_eq!(event["message_seq"], messages);
            assert!(
                event["message"][0]["data"]["text"].as_str().unwrap()
                    == peer::text(messages as u64, bytes, random),
                "history differs"
            );
        }
    }
    println!(
        "{}",
        json!({"stage":"verified","messages":count*messages,"elapsed_ms":started.elapsed().as_millis(),"text_bytes":bytes,"reverse_websockets":count})
    );
    fixture::snapshot("after_messages", count);
    tokio::time::sleep(Duration::from_secs(6)).await;
    fixture::snapshot("settled", count);
    app.close().await.unwrap();
    server.await.unwrap();
    fixture::snapshot("stopped", count);
}

async fn wait(client: &reqwest::Client, url: &str, count: usize, messages: usize) {
    tokio::time::timeout(Duration::from_secs(180), async {
        loop {
            let report: Value = client.get(url).send().await.unwrap().json().await.unwrap();
            assert_eq!(
                report["errors"],
                json!([]),
                "consumer verification failed: {report}"
            );
            if report["ready"] == count && report["messages"] == messages {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("all sockets must verify their actions and ordered messages");
}

#[derive(Default)]
struct Report {
    delivered: BTreeMap<u64, usize>,
    errors: Vec<String>,
}
async fn consumers(bytes: usize, random: bool) {
    let ws = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let extra =
        json!({"ws":ws.local_addr().unwrap().port(),"report":http.local_addr().unwrap().port()});
    let state = Arc::new(Mutex::new(Report::default()));
    let reports = state.clone();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = http.accept().await.unwrap();
            let report = reports.clone();
            tokio::spawn(async move {
                let mut headers = Vec::new();
                while !headers.ends_with(b"\r\n\r\n") {
                    headers.push(socket.read_u8().await.unwrap());
                    assert!(headers.len() < 16384);
                }
                let body = {
                    let report = report.lock().unwrap();
                    json!({"ready":report.delivered.len(),"messages":report.delivered.values().sum::<usize>(),"errors":report.errors}).to_string()
                };
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            });
        }
    });
    tokio::spawn(async move {
        loop {
            let (socket, _) = ws.accept().await.unwrap();
            let state = state.clone();
            tokio::spawn(async move {
                let mut uin = 0u64;
                let mut socket = tokio_tungstenite::accept_hdr_async(
                    socket,
                    |request: &tokio_tungstenite::tungstenite::handshake::server::Request,
                     response| {
                        uin = request.headers()["x-self-id"]
                            .to_str()
                            .unwrap()
                            .parse()
                            .unwrap();
                        Ok(response)
                    },
                )
                .await
                .unwrap();
                socket
                    .send(tokio_tungstenite::tungstenite::Message::Text(
                        json!({"action":"get_status","echo":uin}).to_string().into(),
                    ))
                    .await
                    .unwrap();
                let mut sequence = 0;
                while let Some(frame) = socket.next().await {
                    let Ok(frame) = frame else { break };
                    if frame.is_close() {
                        break;
                    }
                    if !frame.is_text() {
                        continue;
                    }
                    let event: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
                    let mut report = state.lock().unwrap();
                    if event["echo"] == uin {
                        if event["retcode"] != 0 || event["data"]["online"] != true {
                            report.errors.push(format!("status failed for {uin}"));
                        }
                        if report.delivered.insert(uin, 0).is_some() {
                            report
                                .errors
                                .push(format!("unexpected reconnect for {uin}"));
                        }
                    } else {
                        sequence += 1;
                        if event["self_id"] != uin
                            || event["message_seq"] != sequence
                            || event["message_id"] != sequence
                            || event["message"][0]["data"]["text"].as_str()
                                != Some(peer::text(sequence, bytes, random).as_str())
                        {
                            report.errors.push(format!(
                                "content/order/owner mismatch for {uin} at {sequence}"
                            ));
                        }
                        *report.delivered.get_mut(&uin).expect("status before push") += 1;
                    }
                }
            });
        }
    });
    peer::run_with_extra(extra).await;
}
