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
    for profile in [Profile::Linux, Profile::Mac] {
        let linux;
        let mac;
        let url = if profile == Profile::Linux {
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
    for profile in [Profile::Linux, Profile::Mac] {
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
            Profile::Linux => {
                let f = linux_fixture::fixture_on(listener).await;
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

async fn read_request(stream: &mut TcpStream) -> (String, Vec<u8>) {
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
    (headers, body)
}

#[tokio::test]
async fn temporary_gateway_errors_keep_the_encoded_body_and_key() {
    for status in [429, 502, 503, 504] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = Endpoint::new_tong(
            &format!("http://{}", listener.local_addr().unwrap()),
            "fixture",
        )
        .unwrap();
        endpoint.shared.compact.store(true, Ordering::Release);
        let peer = tokio::spawn(async move {
            let mut first = None;
            for code in [status, 200] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let request = read_request(&mut stream).await;
                if let Some(previous) = first {
                    assert_eq!(previous, request);
                } else {
                    let value: Value = serde_json::from_slice(&request.1).unwrap();
                    assert!(value["body"].as_str().unwrap().starts_with('!'));
                }
                first = Some(request);
                let reply = if code == 200 {
                    r#"{"code":0,"value":{"sign":"~AAECAwQF"}}"#
                } else {
                    "gateway"
                };
                stream.write_all(format!("HTTP/1.1 {code} Result\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",reply.len()).as_bytes()).await.unwrap();
            }
        });
        let req = LogicalRequest::start(
            endpoint.clone(),
            "/api/sign/request".into(),
            json!({"body":"a5".repeat(8192)}),
        );
        assert_eq!(req.receipt().await.unwrap()["sign"], "000102030405");
        peer.await.unwrap();
        assert_eq!(endpoint.signing_traffic()["retries"], 1);
    }
}

#[tokio::test]
async fn clones_share_discovery_and_restart_invalidates_it() {
    let f = mac_fixture::fixture().await;
    let endpoint = Endpoint::new_tong(&f.url, "fixture").unwrap();
    let calls = (0..200).map(|_| super::super::capabilities(&endpoint));
    futures_util::future::try_join_all(calls).await.unwrap();
    assert_eq!(endpoint.signing_traffic()["capabilities"]["sent"], 1);
    endpoint.observe_boot("one");
    endpoint.observe_boot("two");
    super::super::capabilities(&endpoint).await.unwrap();
    assert_eq!(endpoint.signing_traffic()["capabilities"]["sent"], 2);
}

#[tokio::test]
async fn lost_creation_receipt_followed_by_connection_refusal_keeps_owner_fenced() {
    for profile in [Profile::Linux, Profile::Mac] {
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
                Some(("private-key", b"private-body", &Transport::default())),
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
        Some(("fixture", b"{}", &Transport::default())),
        1,
    )
    .await
    .unwrap_err();
    received.await.unwrap();
    assert_eq!(error.code, "SIGNING_HTTP_OUTCOME_UNKNOWN");
    peer.await.unwrap();
}

#[tokio::test]
async fn remote_rejections_keep_protocol_fields_and_never_echo_untrusted_text() {
    let trace = "ec42dd90-b6d3-4dbc-8786-2bb134409294";
    for (path, body, name, category, platform, op) in [
        (
            "/api/tong/v1/contexts/private-context/actions",
            json!({"action":{"op":"initialize_account"}}),
            "LOGIN_SUCCESS_REQUIRED",
            "SIGNING_LOGIN_REQUIRED",
            "linux",
            "initialize_account",
        ),
        (
            "/api/tong/macos/v1/contexts/private-context/actions",
            json!({"op":"next"}),
            "LOGIN_CHALLENGE_EXPIRED",
            "LOGIN_CHALLENGE_EXPIRED",
            "macos",
            "next",
        ),
        (
            "/api/sign/request",
            json!({"profile":Profile::Mac,"operation":"easy_login","body":"a5".repeat(8192)}),
            "SIGN_IDENTITY_MISMATCH",
            "SIGNING_IDENTITY_MISMATCH",
            "macos",
            "easy_login",
        ),
        (
            "/api/sign/request",
            json!({"profile":Profile::Linux,"operation":"private-operation"}),
            "private-message\nBearer private-token",
            "SIGNING_REMOTE_REJECTED",
            "linux",
            "",
        ),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let events = crate::Events::new().scoped("fixture");
        let endpoint = Endpoint::new_tong(
            &format!("http://{}", listener.local_addr().unwrap()),
            "private-bearer",
        )
        .unwrap()
        .with_events(events.clone());
        let id = uuid::Uuid::new_v4();
        endpoint.rejections.lock().unwrap().begin(id);
        let unknown = category == "SIGNING_REMOTE_REJECTED";
        let expected = if category == "LOGIN_CHALLENGE_EXPIRED" {
            category
        } else {
            "SIGNING_REMOTE_REJECTED"
        };
        let compact = op == "easy_login";
        endpoint.shared.compact.store(compact, Ordering::Release);
        let revision = "0123456789abcdef0123456789abcdef";
        let header = if unknown { "private-header" } else { trace };
        let peer = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (headers, bytes) = read_request(&mut stream).await;
            if compact {
                let headers = headers.to_ascii_lowercase();
                assert!(headers.contains("x-tong-wire: 1"));
                assert!(headers.contains(&format!("x-tong-commands: {revision}")));
                let encoded: Value = serde_json::from_slice(&bytes).unwrap();
                assert!(encoded["body"].as_str().unwrap().starts_with('!'));
            }
            let reply =
                json!({"code":2409,"message":name,"value":"private-value","hint":"private-hint"})
                    .to_string();
            let response = format!(
                "HTTP/1.1 409 Conflict\r\nX-Request-ID: {header}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        });
        let request = LogicalRequest::with_commands(
            endpoint.clone(),
            path.into(),
            body,
            compact.then_some(revision),
        );
        assert_eq!(request.receipt().await.unwrap_err().code, expected);
        peer.await.unwrap();
        let logs = events.recent_logs();
        assert_eq!(logs.len(), 1);
        let log = &logs[0];
        assert_eq!(log.code, expected);
        assert_eq!(
            log.details.get("diagnosticCode").and_then(Value::as_str),
            (category != expected).then_some(category)
        );
        assert_eq!(log.details["httpStatus"], 409);
        assert_eq!(log.details["remoteApiCode"], 2409);
        assert_eq!(log.details["platform"], platform);
        assert_eq!(log.details["attempt"], 1);
        if unknown {
            assert_eq!(log.details["remoteCode"], "UNRECOGNIZED_REMOTE_ERROR");
            assert!(log.summary.contains("签名核心"));
            assert!(!log.details.contains_key("remoteRequestId"));
            assert!(!log.details.contains_key("action"));
        } else {
            assert_eq!(log.details["remoteCode"], name);
            assert_eq!(log.details["remoteRequestId"], trace);
            assert_eq!(log.details["action"], op);
        }
        let mut tracker = endpoint.rejections.lock().unwrap();
        let rejection = tracker.finish(id, expected).unwrap();
        assert_eq!(rejection.reason, log.summary);
        assert!(!json!([log, rejection]).to_string().contains("private-"));
        let next = uuid::Uuid::new_v4();
        tracker.begin(next);
        tracker.record(Some(id), rejection.clone());
        let mut close = rejection.clone();
        close.action = Some("close");
        tracker.record(Some(next), close);
        assert!(tracker.finish(next, expected).is_none());
        tracker.begin(next);
        tracker.record(Some(next), rejection);
        assert!(tracker.finish(next, "OTHER_ERROR").is_none());
    }
}

#[tokio::test]
async fn storage_rejection_reaches_events_logs_and_login_without_wire_text() {
    let trace = "ec42dd90-b6d3-4dbc-8786-2bb134409294";
    let detail = "设置设备目录权限失败：权限不足，请检查签名服务运行用户是否为设备目录的所有者，以及挂载卷是否允许修改权限。";
    let long = "private-text\n".repeat(8192);
    for (status, api, message, code, reason) in [
        (
            503,
            1503,
            "STATE_IO",
            "SIGNING_HTTP_OUTCOME_UNKNOWN",
            detail,
        ),
        (
            409,
            2409,
            "SESSION_STORE_BUSY",
            "SIGNING_DEVICE_STORE_BUSY",
            "设备状态存储已被锁定",
        ),
        (
            503,
            1503,
            long.as_str(),
            "SIGNING_HTTP_OUTCOME_UNKNOWN",
            "签名服务或网关暂不可用，执行结果未知",
        ),
    ] {
        let (socket, endpoint) = offline_endpoint();
        let listener = socket.listen(1).unwrap();
        let events = crate::Events::new();
        let mut stream = events.subscribe();
        let endpoint = endpoint.with_events(events.clone());
        let id = uuid::Uuid::new_v4();
        let reply = json!({"code":api,"message":message,"value":null,"hint":long,
            "storage":{"operation":"set_directory_permissions","reason":"permission_denied",
                "path":"private-path"}})
        .to_string();
        let peer = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            read_request(&mut stream).await;
            let wire = format!(
                "HTTP/1.1 {status} Fixture\r\nX-Request-ID: {trace}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
            stream.write_all(wire.as_bytes()).await.unwrap();
        });
        let logs = LogBuffer::default();
        let sink = logs.clone();
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_writer(move || sink.clone())
            .finish();
        let path = "/api/tong/v1/contexts";
        let transport = Transport {
            platform: Some("linux"),
            ..Default::default()
        };
        let error = send(
            &endpoint,
            reqwest::Method::POST,
            path,
            Some(("fixture", b"{}", &transport)),
            1,
        )
        .with_subscriber(subscriber)
        .await
        .unwrap_err();
        peer.await.unwrap();
        assert_eq!(error.code, code);
        let remote = if message == long {
            "UNRECOGNIZED_REMOTE_ERROR"
        } else {
            message
        };
        let event = stream.try_recv().unwrap();
        assert_eq!(event.kind, "sign-http");
        let log = event.log.as_ref().unwrap();
        assert_eq!(log.summary, reason);
        assert_eq!(log.details["remoteCode"], remote);
        assert_eq!(log.details["remoteRequestId"], trace);
        let output = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
        let entry: Value = serde_json::from_str(output.trim()).unwrap();
        let fields = &entry["fields"];
        assert_eq!(fields["message"], reason);
        assert_eq!(fields["code"], code);
        assert_eq!(fields["remote_code"], remote);
        assert_eq!(fields["remote_api_code"], api);
        assert_eq!(fields["http_status"], status);
        assert_eq!(fields["remote_request_id"], trace);
        assert_eq!(fields["route"], "create-context");
        assert_eq!(fields["platform"], "linux");
        assert_eq!(fields["attempt"], 1);
        assert!(!output.contains("private-"));

        let rejection = error.diagnostic.unwrap();
        assert_eq!(rejection.reason, reason);
        let status = crate::account::Status {
            state: "stopped".into(),
            code: code.into(),
            login_attempt_id: Some(id),
            signing_rejection: Some(rejection),
            ..Default::default()
        };
        assert_eq!(status.failure_code(), Some(code));
        events.publish("account", json!(status));
        let stopped = stream.try_recv().unwrap();
        assert_eq!(stopped.data["signingRejection"]["reason"], reason);
        if message == "STATE_IO" {
            assert_eq!(fields["diagnostic_code"], "SIGNING_STORE_ERROR");
            assert_eq!(log.details["diagnosticCode"], "SIGNING_STORE_ERROR");
            assert!(log.hint.as_deref().unwrap().contains("尚未确认"));
            let advice = stopped.log.as_ref().unwrap().hint.as_deref().unwrap();
            assert!(advice.contains(detail) && advice.contains("尚未确认"));
        }
        assert!(
            !json!([event, stopped, events.recent_logs()])
                .to_string()
                .contains("private-")
        );
    }
}

#[tokio::test]
async fn shared_discovery_denial_is_logged_once_without_an_account() {
    let (socket, endpoint) = offline_endpoint();
    let listener = socket.listen(1).unwrap();
    let events = crate::Events::new();
    let one = endpoint.clone().with_events(events.scoped("one"));
    let two = endpoint.with_events(events.scoped("two"));
    let a = uuid::Uuid::new_v4();
    let b = uuid::Uuid::new_v4();
    one.rejections.lock().unwrap().begin(a);
    two.rejections.lock().unwrap().begin(b);
    let peer = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut headers = Vec::new();
        while !headers.ends_with(b"\r\n\r\n") {
            headers.push(stream.read_u8().await.unwrap());
        }
        assert!(headers.starts_with(b"GET /api/tong/v1/capabilities "));
        let reply = r#"{"code":1401,"message":"ACCESS_TOKEN_INVALID"}"#;
        stream
            .write_all(
                format!(
                    "HTTP/1.1 401 Denied\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
    });
    let (first, second) = tokio::join!(
        super::super::capabilities(&one),
        super::super::capabilities(&two)
    );
    peer.await.unwrap();
    for (result, endpoint, id) in [(first, one, a), (second, two, b)] {
        let code = result.unwrap_err().code;
        assert_eq!(code, "SIGNING_UNAUTHORIZED");
        assert!(
            endpoint
                .rejections
                .lock()
                .unwrap()
                .finish(id, code)
                .is_none()
        );
    }
    let logs = events.recent_logs();
    assert_eq!(logs.len(), 1);
    assert!(logs[0].instance_id.is_empty());
    assert_eq!(logs[0].details["route"], "capabilities");
}

#[tokio::test]
async fn only_unresolved_mutations_reach_the_current_login() {
    for statuses in [
        vec![429, 200],
        vec![503, 200],
        vec![503, 503, 503],
        vec![503, 429, 409],
    ] {
        let (socket, endpoint) = offline_endpoint();
        let listener = socket.listen(1).unwrap();
        let events = crate::Events::new();
        let endpoint = endpoint.with_events(events.scoped("one"));
        let id = uuid::Uuid::new_v4();
        endpoint.rejections.lock().unwrap().begin(id);
        let recovered = statuses.last() == Some(&200);
        let last_unknown = statuses.iter().rposition(|s| *s == 503);
        let attempts = statuses.len();
        let peer = tokio::spawn(async move {
            let mut original = None;
            for status in statuses {
                let (mut stream, _) = listener.accept().await.unwrap();
                let request = read_request(&mut stream).await;
                assert_eq!(original.get_or_insert_with(|| request.clone()), &request);
                let reply = match status {
                    200 => json!({"code":0,"value":{}}),
                    429 => json!({"code":1429,"message":"RESOURCE_LIMIT"}),
                    503 => json!({"code":1503,"message":"STATE_IO", "storage":{"operation":"open_lock","reason":"permission_denied"}}),
                    _ => json!({"code":1409,"message":"DEVICE_OWNER_BUSY"}),
                }.to_string();
                stream.write_all(format!("HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).as_bytes()).await.unwrap();
            }
        });
        let req =
            LogicalRequest::start(endpoint.clone(), "/api/tong/v1/contexts".into(), json!({}));
        let result = req.receipt().await;
        assert_eq!(endpoint.signing_traffic()["retries"], attempts - 1);
        peer.await.unwrap();
        let code = if last_unknown.is_some() {
            "SIGNING_HTTP_OUTCOME_UNKNOWN"
        } else {
            "SIGNING_RESOURCE_EXHAUSTED"
        };
        let diagnostic = endpoint.rejections.lock().unwrap().finish(id, code);
        if recovered {
            assert!(result.is_ok() && diagnostic.is_none());
        } else {
            assert_eq!(result.unwrap_err().code, code);
            let diagnostic = diagnostic.unwrap();
            assert_eq!(diagnostic.attempt as usize, last_unknown.unwrap() + 1);
            assert_eq!(diagnostic.diagnostic_code, Some("SIGNING_STORE_ERROR"));
            assert!(diagnostic.reason.contains("打开设备锁文件失败"));
        }
    }
}
