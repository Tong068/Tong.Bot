//! The existing strict Mac signing state machine, multiplexed by context ID.
//! This executable mode is a child process excluded from measured bot RSS.
#[path = "control.rs"]
mod control;
#[allow(dead_code)]
#[path = "../../tests/support/macos.rs"]
mod fixture;
pub use fixture::{GUID, UIN};
pub const KEY: [u8; 16] = [9; 16];
pub fn text(sequence: u64, bytes: usize, random_text: bool) -> String {
    if !random_text {
        return "x".repeat(bytes);
    }
    let mut random = 0x12345678u32 ^ sequence as u32;
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-";
    (0..bytes)
        .map(|_| {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            ALPHABET[(random & 63) as usize] as char
        })
        .collect()
}
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tong_runtime::core::{
    self,
    codec::{Reader, bytes as b, sized32, uint as u},
    sso,
};

pub async fn run() {
    run_with_extra(json!({})).await;
}
pub async fn run_with_extra(mut extra: Value) {
    let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let qq = TcpListener::bind("127.0.0.1:0").await.unwrap();
    extra["http"] = json!(http.local_addr().unwrap().port());
    extra["qq"] = json!(qq.local_addr().unwrap().port());
    println!("{extra}");
    let (pushes, _) = tokio::sync::broadcast::channel::<(usize, usize)>(1);
    let push = pushes.clone();
    tokio::spawn(async move {
        loop {
            let (socket, _) = qq.accept().await.unwrap();
            tokio::spawn(connection(socket, push.subscribe()));
        }
    });
    let states = Arc::new(Mutex::new(HashMap::<String, fixture::State>::new()));
    let mode = std::env::args().nth(3).unwrap_or_default();
    let control = Arc::new(control::Peer::new(mode));
    let timing = Arc::new(Mutex::new((std::time::Instant::now(), Vec::<u128>::new())));
    loop {
        let (mut socket, _) = http.accept().await.unwrap();
        let states = states.clone();
        let control = control.clone();
        let timing = timing.clone();
        let pushes = pushes.clone();
        tokio::spawn(async move {
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                header.push(socket.read_u8().await.unwrap());
                assert!(header.len() < 16384);
            }
            let header = String::from_utf8(header).unwrap();
            let path = header.split_whitespace().nth(1).unwrap();
            if control.unavailable(path == fixture::presence::PATH) {
                let _ = socket.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                return;
            }
            if path == fixture::presence::PATH {
                if header.to_ascii_lowercase().contains("x-tong-control: 2") {
                    control.serve(socket, &header, states).await;
                    return;
                }
                fixture::presence::serve(socket, &header, move |input| {
                    let mut states = states.lock().unwrap();
                    let state = states
                        .get_mut(input["context_id"].as_str().unwrap())
                        .unwrap();
                    Some(state.apply(fixture::presence::PATH, &input))
                });
                return;
            }
            let len = header
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                .map_or(0, |(_, n)| n.trim().parse::<usize>().unwrap());
            assert!(len < 2 * 1024 * 1024);
            let mut body = vec![0; len];
            socket.read_exact(&mut body).await.unwrap();
            let body: Value = if len == 0 {
                Value::Null
            } else {
                serde_json::from_slice(&body).unwrap()
            };
            let value = if path == "/healthz" {
                json!({"boot_id":control.boot()})
            } else if path == "/api/tong/v1/capabilities" {
                json!({"presence_ws":fixture::presence::PATH,"presence_control":if control.enabled() {2} else {1}})
            } else if path == "/benchmark/tasks" {
                let mut states = states.lock().unwrap();
                timing.lock().unwrap().0 = std::time::Instant::now();
                for state in states.values_mut() {
                    state.reports += 1;
                }
                json!({})
            } else if path == "/benchmark/latency" {
                let mut timing = timing.lock().unwrap();
                timing.1.sort_unstable();
                let n = timing.1.len();
                json!({"completed":n,"median_ms":timing.1.get(n/2),"p95_ms":timing.1.get(n*95/100),"max_ms":timing.1.last()})
            } else if path == "/benchmark/push" {
                pushes
                    .send((
                        body["messages"].as_u64().unwrap() as usize,
                        body["bytes"].as_u64().unwrap() as usize,
                    ))
                    .unwrap();
                json!({})
            } else {
                let mut states = states.lock().unwrap();
                if path == "/api/tong/macos/v1/contexts" {
                    let mut state = fixture::State::default();
                    state.boot = control.epoch();
                    state.cached_uin = Some(
                        body["device_id"]
                            .as_str()
                            .unwrap()
                            .strip_prefix("memory-")
                            .unwrap()
                            .into(),
                    );
                    let value = state.apply(path, &body);
                    states.insert(value["context_id"].as_str().unwrap().into(), state);
                    value
                } else {
                    let id = body["context_id"]
                        .as_str()
                        .unwrap_or_else(|| path.split('/').nth(6).unwrap());
                    states
                        .get_mut(id)
                        .expect("known signing owner")
                        .apply(path, &body)
                }
            };
            if body["op"] == "report_complete" {
                let mut timing = timing.lock().unwrap();
                let elapsed = timing.0.elapsed().as_millis();
                timing.1.push(elapsed);
            }
            control.changed.notify_one();
            let body = json!({"code":0,"message":"OK","value":value}).to_string();
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        });
    }
}

async fn request(read: &mut tokio::net::tcp::OwnedReadHalf) -> Option<(u32, String, u32)> {
    let n = read.read_u32().await.ok()? as usize;
    assert!((4..=16 * 1024 * 1024).contains(&n));
    let mut raw = vec![0; n - 4];
    read.read_exact(&mut raw).await.ok()?;
    let mut r = Reader::new(&raw);
    let protocol = r.u32().unwrap();
    let encryption = r.u8().unwrap();
    if protocol == 13 {
        let seq = r.u32().unwrap();
        r.u8().unwrap();
        let uin = std::str::from_utf8(r.sized32().unwrap())
            .unwrap()
            .parse()
            .unwrap();
        return Some((
            seq,
            String::from_utf8(
                Reader::new(r.sized32().unwrap())
                    .sized32()
                    .unwrap()
                    .to_vec(),
            )
            .unwrap(),
            uin,
        ));
    }
    assert_eq!(protocol, 12);
    r.sized32().unwrap();
    r.u8().unwrap();
    let uin = std::str::from_utf8(r.sized32().unwrap())
        .unwrap()
        .parse()
        .unwrap();
    let plain = core::crypto::tea_decrypt(
        r.bytes(r.remaining()).unwrap(),
        if encryption == 1 { &KEY } else { &[0; 16] },
    )
    .unwrap();
    let mut r = Reader::new(&plain);
    let mut h = Reader::new(r.sized32().unwrap());
    let seq = h.u32().unwrap();
    h.u32().unwrap();
    h.bytes(16).unwrap();
    h.sized32().unwrap();
    Some((
        seq,
        String::from_utf8(h.sized32().unwrap().to_vec()).unwrap(),
        uin,
    ))
}

fn response(seq: u32, command: &str, body: Vec<u8>, uin: u32) -> Vec<u8> {
    let alive = command == sso::ALIVE;
    let security = matches!(
        command,
        core::security::ESTABLISH | core::security::A2_ESTABLISH | core::security::REPORT
    );
    let head = [
        seq.to_be_bytes().to_vec(),
        vec![0; 4],
        sized32([]),
        sized32(command),
        sized32([]),
        vec![0; 4],
        sized32([]),
    ]
    .concat();
    let plain = [sized32(head), sized32(body)].concat();
    let encrypted = if alive {
        plain
    } else {
        core::crypto::tea_encrypt(&plain, if security { &[0; 16] } else { &KEY }).unwrap()
    };
    sized32(
        [
            (if alive { 13u32 } else { 12u32 }).to_be_bytes().to_vec(),
            vec![
                if alive {
                    0
                } else if security {
                    2
                } else {
                    1
                },
                0,
            ],
            sized32(if alive {
                String::new()
            } else {
                uin.to_string()
            }),
            encrypted,
        ]
        .concat(),
    )
}

async fn connection(
    socket: TcpStream,
    mut pushes: tokio::sync::broadcast::Receiver<(usize, usize)>,
) {
    let (mut read, write) = socket.into_split();
    let write = Arc::new(tokio::sync::Mutex::new(write));
    let output = write.clone();
    let owner = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let push_owner = owner.clone();
    let random_text = std::env::args().nth(2).as_deref() == Some("random");
    let publisher = tokio::spawn(async move {
        let (messages, bytes) = pushes.recv().await.unwrap();
        let uin = push_owner.load(std::sync::atomic::Ordering::SeqCst);
        assert!(uin > 0);
        for seq in 1..=messages as u64 {
            let raw = [
                b(
                    1,
                    [u(1, 23456789), u(5, uin.into()), b(7, b(6, "Fixture"))].concat(),
                ),
                b(2, [u(1, 166), u(4, seq), u(5, seq), u(6, 100)].concat()),
                b(3, b(1, b(2, b(1, b(1, text(seq, bytes, random_text)))))),
            ]
            .concat();
            output
                .lock()
                .await
                .write_all(&response(1000 + seq as u32, sso::PUSH, b(1, raw), uin))
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    while let Some((seq, command, uin)) = request(&mut read).await {
        owner.store(uin, std::sync::atomic::Ordering::SeqCst);
        let body = match command.as_str() {
            sso::ALIVE => 4u32.to_be_bytes().to_vec(),
            sso::sync::REQUEST => b(7, b(2, "register success")),
            sso::D2_HEARTBEAT => u(3, 120),
            core::security::ESTABLISH | core::security::A2_ESTABLISH | core::security::REPORT => {
                vec![1, 2, 3]
            }
            sso::ACK => continue,
            _ => panic!("unexpected command: {command}"),
        };
        if write
            .lock()
            .await
            .write_all(&response(seq, &command, body, uin))
            .await
            .is_err()
        {
            break;
        }
    }
    publisher.abort();
}
