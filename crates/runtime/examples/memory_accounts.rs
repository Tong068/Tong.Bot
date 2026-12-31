//! Isolated multi-account RSS benchmark. All protocol/signing peers run in a
//! separate child process; no real credentials, servers or accounts are used.
//! cargo run --release -p tong-runtime --features synthetic-peer --example memory_accounts -- 100 20 1024
use serde_json::json;
use std::{io::BufRead, process::Stdio, sync::Arc, time::Duration};
use tong_runtime::{Events, account::Account, core::profile::Profile, device::Device};

#[path = "memory_accounts/meter.rs"]
mod meter;
#[path = "memory_accounts/peer.rs"]
pub mod peer;
#[path = "memory_accounts/traffic.rs"]
mod traffic;

struct Peer(std::process::Child);
impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub fn snapshot(stage: &str, accounts: usize) {
    let mut report = json!({"stage":stage,"accounts":accounts,"rust_live_bytes":meter::live(),"rust_peak_bytes":meter::peak()});
    for (file, names) in [
        (
            "/proc/self/status",
            &["VmRSS", "VmHWM", "VmSwap", "Threads"][..],
        ),
        (
            "/proc/self/smaps_rollup",
            &["Pss", "Private_Dirty", "Anonymous", "Swap"][..],
        ),
    ] {
        if let Ok(text) = std::fs::read_to_string(file) {
            for line in text.lines() {
                if let Some((key, value)) = line.split_once(':')
                    && names.contains(&key)
                    && let Some(n) = value
                        .split_whitespace()
                        .next()
                        .and_then(|v| v.parse::<u64>().ok())
                {
                    report[if key == "Threads" {
                        key.to_owned()
                    } else {
                        format!("{key}_KiB")
                    }] = n.into();
                }
            }
        }
    }
    println!("{report}");
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("peer") {
        tong_runtime::executor::build()
            .unwrap()
            .block_on(peer::run());
        return;
    }
    let number = |i, default| {
        std::env::args()
            .nth(i)
            .map(|s| s.parse::<usize>().unwrap())
            .unwrap_or(default)
    };
    let count = number(1, 100);
    let messages = number(2, 20);
    let bytes = number(3, 1024);
    let random_text = std::env::args().nth(4).as_deref() == Some("random");
    let mode = std::env::args().nth(6).unwrap_or_else(|| "control".into());
    assert!((1..=3000).contains(&count) && bytes <= 65536 && messages <= 100000);
    let mut child = Peer(
        std::process::Command::new(std::env::current_exe().unwrap())
            .arg("peer")
            .arg(if random_text { "random" } else { "repeat" })
            .arg(&mode)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    std::io::BufReader::new(child.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let ports: serde_json::Value = serde_json::from_str(&line).expect("peer startup");
    // SAFETY: no runtime or other threads have been started in this process yet.
    unsafe {
        std::env::set_var(
            "TONG_SYNTHETIC_PORT",
            ports["qq"].as_u64().unwrap().to_string(),
        );
    }
    let url = format!("http://127.0.0.1:{}", ports["http"].as_u64().unwrap());
    tong_runtime::executor::build().unwrap().block_on(run(
        count,
        messages,
        bytes,
        random_text,
        &url,
    ));
}

async fn run(count: usize, messages: usize, bytes: usize, random_text: bool, url: &str) {
    let temp = tempfile::tempdir().unwrap();
    let idle = std::env::args().nth(5).map(|v| v.parse::<u64>().unwrap());
    let target = if idle.is_some() {
        traffic::relay(url).await
    } else {
        url.to_owned()
    };
    let endpoint = tong_runtime::remote::Endpoint::new_tong(&target, "fixture").unwrap();
    let events = Events::new();
    let mut status_events = events.subscribe();
    tokio::spawn(async move {
        while let Ok(event) = status_events.recv().await {
            if event.kind == "message-status" && event.data["state"] == "onebot-message-unavailable"
            {
                eprintln!("message persistence failed: {}", event.data);
            }
        }
    });
    let mut accounts = Vec::new();
    let mode = std::env::args().nth(6).unwrap_or_default();
    let mut receivers = Vec::new();
    let mut roots = Vec::new();
    snapshot("runtime", 0);
    for index in 0..count {
        let uin = peer::UIN + index as u32;
        let root = temp.path().join(format!(".private/{index}"));
        seed(&root, uin);
        let scoped = events.scoped(&index.to_string());
        receivers.push(scoped.onebot_events(&uin.to_string()));
        let account = Account::for_profile(
            Account::with_remote(
                root.clone(),
                scoped,
                true,
                endpoint.clone(),
                uin.to_string(),
            ),
            Profile::Mac,
        );
        if mode != "burst" {
            account.start().await.unwrap();
        }
        accounts.push(account);
        roots.push(root);
    }
    if mode == "burst" {
        futures_util::future::try_join_all(accounts.iter().map(|a| a.start()))
            .await
            .unwrap();
    }
    println!("{}", json!({"stage":"accounts_started","accounts":count}));
    wait_for(&accounts, 0).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    snapshot("online_idle", count);
    if let Some(seconds) = idle {
        traffic::sample("warmup", &accounts, 100).await;
        if matches!(mode.as_str(), "tasks" | "legacy-tasks" | "lost-hint") {
            reqwest::Client::new()
                .post(format!("{url}/benchmark/tasks"))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap();
        }
        traffic::sample("steady", &accounts, seconds).await;
        if matches!(mode.as_str(), "tasks" | "legacy-tasks" | "lost-hint") {
            let latency: serde_json::Value = reqwest::get(format!("{url}/benchmark/latency"))
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            println!("{latency}");
            assert_eq!(latency["value"]["completed"], count);
        }
        println!("{}", endpoint.signing_traffic());
    }

    let readers: Vec<_> = receivers
        .into_iter()
        .enumerate()
        .map(|(index, mut receiver)| {
            tokio::spawn(async move {
                for sequence in 1..=messages {
                    let event = tokio::time::timeout(Duration::from_secs(120), receiver.recv())
                        .await
                        .unwrap()
                        .unwrap();
                    assert_eq!(event["self_id"], peer::UIN + index as u32);
                    assert_eq!(event["message_id"], sequence);
                    assert_eq!(
                        event["message_seq"], sequence,
                        "account {index}, local ID {sequence}"
                    );
                    let text = event["message"][0]["data"]["text"].as_str().unwrap();
                    assert!(
                        text == peer::text(sequence as u64, bytes, random_text),
                        "account {index}, sequence {sequence}: content mismatch ({} bytes)",
                        text.len()
                    );
                }
            })
        })
        .collect();
    let started = std::time::Instant::now();
    reqwest::Client::new()
        .post(format!("{url}/benchmark/push"))
        .json(&json!({"messages":messages,"bytes":bytes}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    wait_for(&accounts, messages as u64).await;
    for reader in readers {
        reader.await.unwrap();
    }
    // Read through the public history API: every account must have persisted
    // the last message before OneBot publication, including the original text.
    for root in &roots {
        if messages > 0 {
            let event = tong_runtime::messages::get(root, messages as i64);
            let event = event.unwrap();
            assert_eq!(event["message_seq"], messages);
            assert!(
                event["message"][0]["data"]["text"].as_str().unwrap()
                    == peer::text(messages as u64, bytes, random_text),
                "history content mismatch"
            );
        }
    }
    println!(
        "{}",
        json!({"stage":"verified","messages":count*messages,"elapsed_ms":started.elapsed().as_millis(),"text_bytes":bytes})
    );
    snapshot("after_messages", count);
    tokio::time::sleep(Duration::from_secs(6)).await;
    snapshot("settled", count);
    for account in accounts {
        account.stop().await.unwrap();
    }
    snapshot("stopped", count);
}

pub fn seed(root: &std::path::Path, uin: u32) {
    // Fixture setup uses a new owned temporary directory. The measured account
    // still acquires its real store lock and commits messages through SQLite.
    let root = tong_runtime::store::private_directory(root).unwrap();
    let mut device = Device::generate_profile(Profile::Mac, "fixture").unwrap();
    device.sdk_device_label = Some(format!("memory-{uin}"));
    device.device_id = peer::GUID.into();
    device.validate().unwrap();
    std::fs::write(
        root.join("device.json"),
        serde_json::to_vec(&device).unwrap(),
    )
    .unwrap();
    let key = hex::encode(peer::KEY);
    let uid = hex::encode(tong_runtime::core::codec::bytes(
        9,
        tong_runtime::core::codec::bytes(11, tong_runtime::core::codec::bytes(1, "u_synthetic")),
    ));
    let state = json!({"schema":1,"format":"Tong/session/v1","profile":Profile::Mac.id(),"phase":"tickets-issued","deviceId":peer::GUID,"deviceName":device.device_name,"ssoAppId":537403747,"uin":uin.to_string(),"authenticated":false,"registered":false,"d2":"01","d2Key":key,"tgt":"02","ticketTlvs":{"323":"01","773":key,"266":"02","1347":uid},"outerTlvs":{},"signingMode":2});
    std::fs::write(
        root.join("session-state.json"),
        serde_json::to_vec(&state).unwrap(),
    )
    .unwrap();
}

async fn wait_for(accounts: &[Arc<Account>], messages: u64) {
    tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            let mut ready = 0;
            for account in accounts {
                let status = account.status().await;
                assert!(status.running, "account failed: {}", status.code);
                if status.online && status.received_messages >= messages {
                    ready += 1;
                }
            }
            if ready == accounts.len() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("all accounts must become online and receive every message");
}
