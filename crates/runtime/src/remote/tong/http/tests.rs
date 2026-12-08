use super::*;
use crate::core as test_core;
use crate::core::profile::Profile;
#[allow(dead_code)]
#[path = "../../../../tests/support/tong.rs"]
mod linux_fixture;
#[allow(dead_code)]
#[path = "../../../../tests/support/macos.rs"]
mod mac_fixture;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpSocket, TcpStream},
};
use tracing::instrument::WithSubscriber;

// Reserve the port without listening, so connection refusal cannot race with
// another test taking the port. Later listen on this same socket to recover.
fn offline_endpoint() -> (TcpSocket, Endpoint) {
    let socket = TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let endpoint = Endpoint::new_tong(
        &format!("http://{}", socket.local_addr().unwrap()),
        "fixture",
    )
    .unwrap();
    (socket, endpoint)
}

#[tokio::test]
async fn recovery_settles_lost_create_and_close_receipts_before_opening_another_owner() {
    for profile in Profile::ALL {
        let linux;
        let mac;
        let url = if profile.is_linux() {
            linux = Some(linux_fixture::fixture().await);
            mac = None;
            &linux.as_ref().unwrap().url
        } else {
            linux = None;
            mac = Some(mac_fixture::fixture().await);
            &mac.as_ref().unwrap().url
        };
        let lost = |value| {
            if let Some(f) = &linux {
                f.state.lock().unwrap().drop_all = value;
            }
            if let Some(f) = &mac {
                f.state.lock().unwrap().drop_all = value;
            }
        };
        if let Some(f) = &linux {
            f.state.lock().unwrap().profile = profile;
        }
        let endpoint = Endpoint::new_tong(url, "fixture").unwrap();
        let device = crate::device::Device::generate_profile(profile, "fixture").unwrap();
        lost(true);
        assert_eq!(
            endpoint.open(&device, "0").await.err().unwrap().code,
            "SIGNING_HTTP_OUTCOME_UNKNOWN"
        );
        lost(false);
        endpoint.settle_creation(&device).await.unwrap();
        let mut owner = endpoint.open(&device, "0").await.unwrap();
        lost(true);
        assert_eq!(
            owner.retire_for_recovery().await.unwrap_err().code,
            "SIGNING_HTTP_OUTCOME_UNKNOWN"
        );
        lost(false);
        owner.retire_for_recovery().await.unwrap();
        let mut fresh = endpoint.open(&device, "0").await.unwrap();
        if let Some(f) = &linux {
            f.state.lock().unwrap().restart();
        }
        if let Some(f) = &mac {
            f.state.lock().unwrap().restart();
        }
        fresh.close().await;
        assert!(endpoint.owners.lock().unwrap().is_empty());
        let mut after_restart = endpoint.open(&device, "0").await.unwrap();
        after_restart.close().await;
    }
}

#[tokio::test]
async fn connection_refusal_releases_creation_and_same_endpoint_device_can_recover() {
    for profile in Profile::ALL {
        let (socket, endpoint) = offline_endpoint();
        let device = crate::device::Device::generate_profile(profile, "fixture").unwrap();
        assert_eq!(
            endpoint.open(&device, "0").await.err().unwrap().code,
            "SIGNING_SERVER_DISCONNECTED"
        );
        assert!(endpoint.owners.lock().unwrap().is_empty());
        let listener = socket.listen(128).unwrap();
        // Keep the exact Endpoint and Device, matching a second start in the
        // running Bot process after the signing service becomes reachable.
        match profile {
            Profile::Linux | Profile::Linux55173 => {
                let f = linux_fixture::fixture_on(listener).await;
                f.state.lock().unwrap().profile = profile;
                let mut context = endpoint.open(&device, "0").await.unwrap();
                context.close().await;
                assert_eq!(f.state.lock().unwrap().phase, "Closed");
            }
            Profile::Mac => {
                let f = mac_fixture::fixture_on(listener).await;
                let mut context = endpoint.open(&device, "0").await.unwrap();
                context.close().await;
                assert!(f.state.lock().unwrap().closed);
            }
        }
        assert!(endpoint.owners.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn tls_handshake_rejection_does_not_leave_an_unresolved_owner() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = Endpoint::new_tong(
        &format!("https://{}", listener.local_addr().unwrap()),
        "fixture",
    )
    .unwrap();
    let device = crate::device::Device::generate_profile(Profile::Mac, "fixture").unwrap();
    let peer = tokio::spawn(async move {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut hello = [0; 4096];
            let n = stream.read(&mut hello).await.unwrap();
            assert!(n > 0);
            assert_eq!(hello[0], 22, "TLS ClientHello, not an HTTP mutation");
            // Fatal TLS handshake_failure alert, before any HTTP bytes.
            stream.write_all(&[21, 3, 3, 0, 2, 2, 40]).await.unwrap();
        }
    });
    for _ in 0..2 {
        assert_eq!(
            endpoint.open(&device, "0").await.err().unwrap().code,
            "SIGNING_SERVER_DISCONNECTED"
        );
        assert!(endpoint.owners.lock().unwrap().is_empty());
    }
    peer.await.unwrap();
}

async fn read_request(stream: &mut TcpStream) {
    let mut headers = Vec::new();
    while !headers.ends_with(b"\r\n\r\n") {
        headers.push(stream.read_u8().await.unwrap());
        assert!(headers.len() < 16384);
    }
    let headers = String::from_utf8(headers).unwrap();
    let length = headers
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
        .unwrap()
        .1
        .trim()
        .parse::<usize>()
        .unwrap();
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await.unwrap();
}

#[tokio::test]
async fn lost_creation_receipt_followed_by_connection_refusal_keeps_owner_fenced() {
    for profile in Profile::ALL {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = Endpoint::new_tong(
            &format!("http://{}", listener.local_addr().unwrap()),
            "fixture",
        )
        .unwrap();
        let device = crate::device::Device::generate_profile(profile, "fixture").unwrap();
        let peer = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            read_request(&mut stream).await;
            // The first request arrived; subsequent connect failures cannot
            // prove this first operation wasn't executed.
            drop(listener);
            drop(stream);
        });
        assert_eq!(
            endpoint.open(&device, "0").await.err().unwrap().code,
            "SIGNING_HTTP_OUTCOME_UNKNOWN"
        );
        peer.await.unwrap();
        assert_eq!(endpoint.owners.lock().unwrap().len(), 1);
        assert_eq!(
            endpoint.open(&device, "0").await.err().unwrap().code,
            "SIGNING_OWNER_UNRESOLVED"
        );
    }
}

#[derive(Clone, Default)]
struct LogBuffer(Arc<std::sync::Mutex<Vec<u8>>>);
impl std::io::Write for LogBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn received_requests_with_unusable_receipts_remain_unknown_and_log_only_safe_categories() {
    let logs = LogBuffer::default();
    let sink = logs.clone();
    let subscriber = tracing::Dispatch::new(
        tracing_subscriber::fmt()
            .json()
            .with_writer(move || sink.clone())
            .finish(),
    );
    for (response, stage) in [
        ("", "request"),
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 1024\r\nConnection: close\r\n\r\nprivate-response",
            "response-body",
        ),
        (
            "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 16\r\nConnection: close\r\n\r\nprivate-response",
            "response-json",
        ),
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n{\"code\":0}",
            "response-envelope",
        ),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = Endpoint::new_tong(
            &format!("http://{}", listener.local_addr().unwrap()),
            "private-bearer",
        )
        .unwrap();
        let peer = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            read_request(&mut stream).await;
            stream.write_all(response.as_bytes()).await.unwrap();
        });
        logs.0.lock().unwrap().clear();
        assert_eq!(
            send(
                &endpoint,
                reqwest::Method::POST,
                "/api/tong/macos/v1/contexts/private-context/actions",
                Some(("private-key", b"private-body")),
                1,
            )
            .with_subscriber(subscriber.clone())
            .await
            .unwrap_err()
            .code,
            "SIGNING_HTTP_OUTCOME_UNKNOWN"
        );
        peer.await.unwrap();
        let logs = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
        let entry: Value = serde_json::from_str(logs.trim()).unwrap();
        assert_eq!(entry["fields"]["stage"], stage);
        assert_eq!(entry["fields"]["route"], "context-action");
        assert_eq!(entry["fields"]["attempt"], 1);
        assert!(!logs.contains("private-"));
        assert!(!logs.contains(&endpoint.url));
    }
}

#[tokio::test]
async fn timeout_after_request_arrival_is_not_classified_as_connection_refusal() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut endpoint = Endpoint::new_tong(
        &format!("http://{}", listener.local_addr().unwrap()),
        "fixture",
    )
    .unwrap();
    endpoint.http = reqwest::Client::builder()
        .no_proxy()
        .read_timeout(Duration::from_millis(100))
        .build()
        .unwrap();
    let (arrived, received) = tokio::sync::oneshot::channel();
    let peer = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        read_request(&mut stream).await;
        arrived.send(()).unwrap();
        let mut eof = [0];
        let _ = stream.read(&mut eof).await;
    });
    let error = send(
        &endpoint,
        reqwest::Method::POST,
        "/api/tong/macos/v1/contexts",
        Some(("fixture", b"{}")),
        1,
    )
    .await
    .unwrap_err();
    received.await.unwrap();
    assert_eq!(error.code, "SIGNING_HTTP_OUTCOME_UNKNOWN");
    peer.await.unwrap();
}
