//! Exercise the real web Session with an owned SSO queue and local login gateway.
use super::*;
use crate::web::{Session as WebSession, bkn};
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Clone, Copy, Default)]
struct Scenario {
    ticket_error: u64,
    no_shared: bool,
    wrong_owner: bool,
    rotate_on_ticket: bool,
    missing_ticket: bool,
}
struct Fixture {
    _root: tempfile::TempDir,
    account: Arc<Account>,
    origin: reqwest::Url,
    key_requests: Arc<AtomicUsize>,
    ticket_requests: Arc<AtomicUsize>,
    tasks: Vec<JoinHandle<()>>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}
impl Fixture {
    async fn new(scenario: Scenario) -> Self {
        let root = tempfile::tempdir().unwrap();
        let account = Account::new(root.path().join(".private"), Events::new(), false);
        {
            let mut status = account.status.lock().unwrap();
            status.running = true;
            status.registered = true;
            status.state = "online-verified".into();
            status.generation = 1;
            status.verified_at = Some(core::clock_micros().unwrap() / 1000);
        }
        let (tx, mut rx) = tokio::sync::mpsc::channel::<crate::business::RawJob>(8);
        *account.packets.lock().await = Some(tx);
        let key_requests = Arc::new(AtomicUsize::new(0));
        let ticket_requests = Arc::new(AtomicUsize::new(0));
        let keys = key_requests.clone();
        let tickets = ticket_requests.clone();
        let owner = account.clone();
        let sso = tokio::spawn(async move {
            while let Some(job) = rx.recv().await {
                let env = codec::decode(&job.body, 128).unwrap();
                assert_eq!(codec::scalar(&env, 1).unwrap(), Some(0x102a));
                let method = codec::scalar(&env, 2).unwrap().unwrap();
                assert_eq!(job.command, format!("OidbSvcTrpcTcp.0x102a_{method}"));
                let body = if method == 1 {
                    keys.fetch_add(1, Ordering::SeqCst);
                    assert!(codec::blob(&env, 4).unwrap().unwrap().is_empty());
                    [codec::uint(2, 19), codec::bytes(3, "synthetic-client-key")].concat()
                } else {
                    assert_eq!(method, 0);
                    tickets.fetch_add(1, Ordering::SeqCst);
                    let request = codec::decode(codec::blob(&env, 4).unwrap().unwrap(), 8).unwrap();
                    let domain = codec::blob(&request, 1).unwrap().unwrap();
                    if scenario.rotate_on_ticket {
                        owner.status.lock().unwrap().generation += 1;
                    }
                    if scenario.missing_ticket || scenario.ticket_error != 0 {
                        vec![]
                    } else {
                        codec::bytes(
                            1,
                            [codec::bytes(1, domain), codec::bytes(2, "domain-ticket")].concat(),
                        )
                    }
                };
                let code = if method == 0 {
                    scenario.ticket_error
                } else {
                    0
                };
                let body = [
                    codec::uint(1, 0x102a),
                    codec::uint(2, method),
                    codec::uint(3, code),
                    codec::bytes(4, body),
                    codec::bytes(
                        5,
                        if code == 1003 {
                            "domain no permission"
                        } else {
                            ""
                        },
                    ),
                ]
                .concat();
                assert!(
                    job.reply
                        .send(Ok(core::sso::Response {
                            received_order: 1,
                            protocol: 12,
                            encryption: 1,
                            packet_type: 0,
                            sequence: 1,
                            command: job.command,
                            return_code: 0,
                            uin: "12345678".into(),
                            error_message: vec![],
                            session_id: vec![],
                            reserve: vec![],
                            body,
                            error_trailer: vec![],
                        }))
                        .is_ok()
                );
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin =
            reqwest::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let http = tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).await.unwrap();
                    request.push(byte[0]);
                    assert!(request.len() < 16384);
                }
                let request = String::from_utf8(request).unwrap();
                assert!(!request.to_ascii_lowercase().contains("\r\ncookie:"));
                let path = request.split_whitespace().nth(1).unwrap();
                let url = reqwest::Url::parse(&format!("http://fixture{path}")).unwrap();
                let mut headers = String::new();
                let status = if url.path() == "/ssl.ptlogin2.qq.com/jump" {
                    let params: HashMap<_, _> = url.query_pairs().collect();
                    assert_eq!(params["clientuin"], "12345678");
                    assert_eq!(params["clientkey"], "synthetic-client-key");
                    let landing = reqwest::Url::parse(&params["u1"]).unwrap();
                    if landing.host_str() != Some("docs.qq.com") && !scenario.no_shared {
                        let uin = if scenario.wrong_owner {
                            "o87654321"
                        } else {
                            "o12345678"
                        };
                        headers.push_str(&format!("Set-Cookie: skey=shared-key; Domain=qq.com; Path=/\r\nSet-Cookie: uin={uin}; Domain=qq.com; Path=/\r\n"));
                    }
                    // A cookie for a different domain must never fill the target's p_skey.
                    headers.push_str(
                        "Set-Cookie: p_skey=foreign-ticket; Domain=qun.qq.com; Path=/\r\n",
                    );
                    headers.push_str(&format!("Location: {landing}\r\n"));
                    "302 Found"
                } else {
                    assert!(url.query().is_none());
                    "404 Not Found"
                };
                stream.write_all(format!("HTTP/1.1 {status}\r\n{headers}Content-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
            }
        });
        Self {
            _root: root,
            account,
            origin,
            key_requests,
            ticket_requests,
            tasks: vec![sso, http],
        }
    }
    async fn session(&self, domain: &str) -> WebSession {
        let mut session = WebSession::new(self.account.clone(), "12345678", domain)
            .await
            .unwrap();
        session.http_origin = Some(self.origin.clone());
        session
    }
}

#[tokio::test]
async fn cookie_exports_return_shared_credentials_for_all_eight_denied_domains() {
    let fixture = Fixture::new(Scenario {
        ticket_error: 1003,
        ..Default::default()
    })
    .await;
    for domain in [
        "aq.qq.com",
        "game.qq.com",
        "haoma.qq.com",
        "office.qq.com",
        "openmobile.qq.com",
        "qqweb.qq.com",
        "v.qq.com",
        "y.qq.com",
    ] {
        let mut session = fixture.session(domain).await;
        session.login_cookies().await.unwrap();
        assert_eq!(session.cookie("skey"), Some("shared-key"));
        assert_eq!(session.cookie("uin"), Some("o12345678"));
        assert!(session.cookie("p_skey").is_none());
        assert!(!session.cookie_header().contains("foreign-ticket"));
        assert_eq!(session.token(false).unwrap(), bkn("shared-key"));
    }
    assert_eq!(fixture.key_requests.load(Ordering::SeqCst), 8);
    assert_eq!(fixture.ticket_requests.load(Ordering::SeqCst), 8);
    let mut business = fixture.session("aq.qq.com").await;
    assert_eq!(
        business.login().await.unwrap_err().code,
        "WEB_DOMAIN_DENIED"
    );
}

#[tokio::test]
async fn docs_cookie_export_combines_its_ticket_with_shared_login_cookies() {
    let fixture = Fixture::new(Scenario::default()).await;
    let mut session = fixture.session("docs.qq.com").await;
    session.login_cookies().await.unwrap();
    assert_eq!(session.cookie("p_skey"), Some("domain-ticket"));
    assert_eq!(session.cookie("skey"), Some("shared-key"));
    assert_eq!(session.token(false).unwrap(), bkn("domain-ticket"));
    assert_eq!(fixture.key_requests.load(Ordering::SeqCst), 2);
    assert_eq!(fixture.ticket_requests.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cookie_export_handles_absent_optional_ticket_but_preserves_real_failures() {
    let fixture = Fixture::new(Scenario {
        missing_ticket: true,
        ..Default::default()
    })
    .await;
    fixture
        .session("aq.qq.com")
        .await
        .login_cookies()
        .await
        .unwrap();
    for (scenario, code) in [
        (
            Scenario {
                ticket_error: 1004,
                ..Default::default()
            },
            "OIDB_REJECTED",
        ),
        (
            Scenario {
                ticket_error: 1003,
                no_shared: true,
                ..Default::default()
            },
            "WEB_COOKIE_MISSING",
        ),
        (
            Scenario {
                ticket_error: 1003,
                wrong_owner: true,
                ..Default::default()
            },
            "WEB_OWNER_MISMATCH",
        ),
        (
            Scenario {
                ticket_error: 1003,
                rotate_on_ticket: true,
                ..Default::default()
            },
            "WEB_CONNECTION_CHANGED",
        ),
    ] {
        let fixture = Fixture::new(scenario).await;
        let mut session = fixture.session("aq.qq.com").await;
        assert_eq!(session.login_cookies().await.unwrap_err().code, code);
    }
    fixture.account.status.lock().unwrap().running = false;
    assert!(matches!(
        WebSession::new(fixture.account.clone(), "12345678", "aq.qq.com").await,
        Err(RequestError {
            code: "ACCOUNT_OFFLINE",
            ..
        })
    ));
}
