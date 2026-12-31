//! Optional loopback wire meter for the close-after-response synthetic HTTP peer.
//! Counts HTTP/1 headers, bodies and WS frames including masks, never stores payloads.
use super::{Account, Arc, Duration};
use serde_json::{Value, json};
use std::{collections::BTreeMap, io, sync::Mutex};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};

static COUNTS: Mutex<BTreeMap<&str, [u64; 3]>> = Mutex::new(BTreeMap::new());

fn count(route: &'static str, up: usize, down: usize) {
    let mut counts = COUNTS.lock().unwrap();
    let row = counts.entry(route).or_default();
    row[0] += u64::from(up != 0);
    row[1] += up as u64;
    row[2] += down as u64;
}

pub async fn sample(stage: &str, accounts: &[Arc<Account>], seconds: u64) {
    let start = tokio::time::Instant::now();
    let mut min_online = accounts.len();
    for i in 1..=seconds {
        tokio::time::sleep_until(start + Duration::from_secs(i)).await;
        let mut online = 0;
        for account in accounts {
            online += usize::from(account.status().await.online);
        }
        min_online = min_online.min(online);
        if i % 60 == 0 {
            super::snapshot(stage, online);
        }
    }
    let counts = std::mem::take(&mut *COUNTS.lock().unwrap());
    println!(
        "{}",
        json!({"window":stage,"seconds":seconds,"min_online":min_online,"requests_up_down":counts})
    );
    if stage == "steady" || std::env::args().nth(6).as_deref() != Some("restart") {
        assert_eq!(min_online, accounts.len());
    }
}

pub async fn relay(url: &str) -> String {
    let target = url
        .strip_prefix("http://127.0.0.1:")
        .unwrap()
        .parse::<u16>()
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            tokio::spawn(async move { forward(client, target).await });
        }
    });
    format!("http://{address}")
}

async fn header(reader: &mut BufReader<TcpStream>) -> io::Result<String> {
    let mut block = String::new();
    while !block.ends_with("\r\n\r\n") {
        if reader.read_line(&mut block).await? == 0 || block.len() > 16384 {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    Ok(block)
}

async fn forward(client: TcpStream, target: u16) -> io::Result<()> {
    let mut client = BufReader::new(client);
    let head = header(&mut client).await?;
    let path = head.split_whitespace().nth(1).unwrap();
    let len = head
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map_or(0, |(_, n)| n.trim().parse::<usize>().unwrap());
    let mut body = vec![0; len];
    client.read_exact(&mut body).await?;
    let mut server = BufReader::new(TcpStream::connect(("127.0.0.1", target)).await?);
    server.write_all(head.as_bytes()).await?;
    server.write_all(&body).await?;
    if path.ends_with("/presence") {
        let response = header(&mut server).await?;
        count("upgrade", head.len(), response.len());
        client.write_all(response.as_bytes()).await?;
        let (a, b) = tokio::io::split(client);
        let (c, d) = tokio::io::split(server);
        tokio::select! { r = frames(a,d,true) => r, r = frames(c,b,false) => r }
    } else {
        let mut response = Vec::new();
        server.read_to_end(&mut response).await?;
        let input: Value = serde_json::from_slice(&body).unwrap_or_default();
        let op = input["op"]
            .as_str()
            .or_else(|| input["action"]["op"].as_str());
        let route = match (path, op) {
            ("/healthz", _) => "healthz",
            ("/api/tong/v1/capabilities", _) => "capabilities",
            ("/api/sign/request", _) => "sign",
            (_, Some("next" | "report_next")) => {
                let empty = response.windows(14).any(|p| p == br#""request":null"#);
                match (op, empty) {
                    (Some("next"), true) => "empty_next",
                    (_, true) => "empty_report_next",
                    (Some("next"), false) => "next",
                    _ => "report_next",
                }
            }
            _ => "other",
        };
        count(route, head.len() + len, response.len());
        client.write_all(&response).await
    }
}

async fn frames(
    mut read: impl AsyncReadExt + Unpin,
    mut write: impl AsyncWriteExt + Unpin,
    up: bool,
) -> io::Result<()> {
    loop {
        let mut frame = vec![0; 2];
        read.read_exact(&mut frame).await?;
        let n = match frame[1] & 127 {
            126 => {
                let n = read.read_u16().await?;
                frame.extend(n.to_be_bytes());
                usize::from(n)
            }
            127 => return Err(io::ErrorKind::InvalidData.into()),
            n => usize::from(n),
        };
        let start = frame.len();
        let mask = if frame[1] & 128 != 0 { 4 } else { 0 };
        frame.resize(start + mask + n, 0);
        read.read_exact(&mut frame[start..]).await?;
        let first = if n == 0 {
            0
        } else {
            frame[start + mask] ^ if mask == 4 { frame[start] } else { 0 }
        };
        let route = match (frame[0] & 15, first) {
            (1, b'{') if !up && frame[start..].windows(6).any(|part| part == br#""type""#) => {
                "control"
            }
            (1, b'{') | (2, 3 | 4) => "presence",
            _ => "control",
        };
        if up {
            count(route, frame.len(), 0);
        } else {
            count(route, 0, frame.len());
        }
        write.write_all(&frame).await?;
    }
}
