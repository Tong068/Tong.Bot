// Strict synthetic Tong.sign HTTP peer; shared by runtime and server integration tests.
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
pub const ID: &str = "11111111-1111-4111-8111-111111111111";
pub const REPORT: &str = "trpc.o3.report.Report.SsoReport";
pub const SECURITY: &str = "trpc.o3.ecdh_access.EcdhAccess.SsoEstablishShareKey";
pub const ACCESS: &str = "trpc.o3.ecdh_access.EcdhAccess.SsoSecureAccess";
pub const KEY: &str = "trpc.login.ecdh.EcdhService.SsoKeyExchange";
pub const EASY: &str = "trpc.login.ecdh.EcdhService.SsoNTLoginEasyLogin";
pub const UIN: u32 = 12345678;
pub struct Fixture {
    pub url: String,
    pub state: Arc<Mutex<State>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}
#[derive(Default)]
pub struct State {
    pub profile: super::test_core::profile::Profile,
    pub legacy_receipt: bool,
    pub wrong_profile_receipt: bool,
    pub boot: u64,
    pub unavailable: bool,
    pub cached_token: bool,
    recovery: Option<Value>,
    pub calls: Vec<(String, Value, String)>,
    pub executions: usize,
    pub generation: u64,
    pub sdk: u64,
    pub connection: u64,
    pub uin: u32,
    pub token: bool,
    pub phase: String,
    pub reports: usize,
    pub idle: bool,
    pub refresh: bool,
    pub lost: Option<String>,
    pub delay: Option<String>,
    pub drop_all: bool,
    pub reject: Option<(String, u16, &'static str)>,
    pub corrupt: Option<(String, Value)>,
    pub quota: bool,
    pending: Option<(Value, String, bool)>,
    used: HashSet<(u64, u64)>,
    cache: HashMap<String, (String, Vec<u8>, u16, Value)>,
}
impl State {
    #[allow(dead_code)]
    pub fn restart(&mut self) {
        let boot = self.boot + 1;
        let calls = std::mem::take(&mut self.calls);
        *self = Self {
            boot,
            profile: self.profile,
            calls,
            ..Default::default()
        };
    }
    fn context_id(&self) -> String {
        if self.boot == 0 {
            ID.to_owned()
        } else {
            format!("11111111-1111-4111-8111-{:012}", self.boot)
        }
    }
    fn status(&self) -> Value {
        json!({"generation":self.generation,"sdk_generation":self.sdk,"connection_generation":self.connection,
            "phase":self.phase,"token":if self.token {"Valid { expiry: 9999999999, refresh_due: false }"} else {"Missing"},
            "security":if self.token {"Ready"} else {"RequestDue"}})
    }
    fn handle(&mut self, command: &str, seq: u64, kind: &str) -> Value {
        assert!(self.pending.is_none());
        assert!(self.used.insert((self.connection, seq)), "sequence reused");
        let cb = json!({"request_id":uuid::Uuid::new_v4().to_string(),"binding":{
            "connection_generation":self.connection,"seq":seq,"command":command,"transport_uin":self.uin}});
        self.pending = Some((cb.clone(), kind.into(), false));
        cb
    }
    fn apply(&mut self, path: &str, v: &Value) -> Value {
        match path {
            "/api/tong/v1/contexts" => {
                fields(v, &["profile", "device_id", "flow", "sdk"]);
                assert_eq!(v["profile"], self.profile.id());
                assert_eq!(v["sdk"], json!({"kind":"login_service"}));
                assert!(self.generation == 0 || self.phase == "Closed");
                self.generation = 1;
                self.sdk = 1;
                self.connection = 0;
                self.used.clear();
                self.token = false;
                match v["flow"]["kind"].as_str().unwrap() {
                    "qr" => {
                        assert_eq!(
                            v["flow"],
                            json!({"kind":"qr","configured_uin":null,"account_push":false})
                        );
                        self.phase = "qr_fetch".into();
                    }
                    "easy" => {
                        assert_eq!(v["flow"]["uin"], UIN);
                        self.uin = UIN;
                        self.phase = "key_exchange".into();
                    }
                    "saved" => {
                        assert_eq!(v["flow"]["uin"], UIN);
                        self.uin = UIN;
                        self.phase = "saved_tickets".into();
                    }
                    _ => panic!("unsupported fixture flow"),
                }
                let mut reply = json!({"profile":self.profile,"qua":self.profile.qua(),"context_id":self.context_id(),"boot_id":format!("synthetic-{}",self.boot),"generation":1,"sdk_generation":1,"connection_generation":0});
                if self.legacy_receipt {
                    reply.as_object_mut().unwrap().remove("profile");
                    reply.as_object_mut().unwrap().remove("qua");
                } else if self.wrong_profile_receipt {
                    reply["qua"] = "V1_LNX_NQ_3.2.99_00000_GW_B".into();
                }
                reply
            }
            "/api/sign/request" => {
                let mut names = vec![
                    "profile",
                    "context_id",
                    "generation",
                    "connection_generation",
                    "command",
                    "seq",
                    "body",
                ];
                if v.get("operation").is_some() {
                    names.push("operation");
                }
                fields(v, &names);
                assert_eq!(v["profile"], self.profile.id());
                assert_eq!(v["context_id"], self.context_id());
                assert_eq!(v["generation"], self.generation);
                assert_eq!(v["connection_generation"], self.connection);
                hex::decode(v["body"].as_str().unwrap()).unwrap();
                let command = v["command"].as_str().unwrap();
                let seq = v["seq"].as_u64().unwrap();
                let cb = if let Some(op) = v.get("operation") {
                    assert_eq!(op, self.phase.as_str());
                    assert_eq!(
                        command,
                        match op.as_str().unwrap() {
                            "qr_fetch" | "qr_poll" => "wtlogin.trans_emp",
                            "a1" => "wtlogin.login",
                            "key_exchange" => KEY,
                            "easy_login" => EASY,
                            _ => panic!("operation"),
                        }
                    );
                    self.handle(command, seq, op.as_str().unwrap())
                } else {
                    assert_eq!(self.phase, "account");
                    assert!(self.token, "idle does not authenticate");
                    assert!(self.used.insert((self.connection, seq)));
                    Value::Null
                };
                let mut result = json!({"sign":"11".repeat(48),"token":if self.token {"aabb"}else{""},"extra":hex::encode(super::test_core::codec::bytes(2,self.profile.qua())),
                    "callback":cb,"generation":self.generation,"connection_generation":self.connection});
                if let Some((pointer, value)) = self.corrupt.take() {
                    *result.pointer_mut(&pointer).unwrap() = value;
                }
                result
            }
            p if p == format!("/api/tong/v1/contexts/{}/actions", self.context_id()) => {
                fields(v, &["generation", "action"]);
                assert_eq!(v["generation"], self.generation);
                let a = &v["action"];
                let op = a["op"].as_str().unwrap();
                match op {
                    "begin_recovery" => {
                        assert_eq!(self.phase, "saved_tickets");
                        assert_eq!(a["binding"]["connection_generation"], self.connection);
                        self.recovery = Some(a["binding"].clone());
                        let mut result = self.status();
                        result["attempt_id"] = ID.into();
                        return result;
                    }
                    "verify_recovery" => {
                        assert_eq!(self.phase, "saved_tickets");
                        assert_eq!(a["binding"], *self.recovery.as_ref().unwrap());
                        assert_eq!(a["attempt_id"], ID);
                        self.phase = "session_verified".into();
                    }
                    "initialize_recovered_account" => {
                        assert_eq!(self.phase, "session_verified");
                        self.generation += 1;
                        self.sdk += 1;
                        self.phase = "account".into();
                        self.token = self.cached_token;
                    }
                    "connect" => {
                        fields(a, &["op", "connection_generation"]);
                        assert!(self.pending.is_none());
                        assert_eq!(a["connection_generation"], self.connection + 1);
                        self.connection += 1;
                    }
                    "dispatched" => {
                        fields(a, &["op", "callback"]);
                        let p = self.pending.as_mut().expect("pending");
                        assert_eq!(a["callback"], p.0);
                        assert!(!p.2);
                        p.2 = true;
                    }
                    "complete_login" => {
                        fields(a, &["op", "callback", "outcome"]);
                        let (cb, kind, sent) = self.pending.take().unwrap();
                        assert_eq!(a["callback"], cb);
                        assert!(sent);
                        let out = a["outcome"]["kind"].as_str().unwrap();
                        self.phase = match (kind.as_str(), out) {
                            ("qr_fetch", "qr_available") => "qr_poll",
                            ("qr_poll", "qr_waiting") => "qr_poll",
                            ("qr_poll", "qr_confirmed") => {
                                assert_eq!(a["outcome"]["uin"], UIN);
                                self.uin = UIN;
                                "a1"
                            }
                            ("key_exchange", "key_exchange_ready") => "easy_login",
                            ("a1" | "easy_login", "succeeded") => {
                                assert_eq!(a["outcome"]["uin"], UIN);
                                "await_account"
                            }
                            (_, "rejected" | "qr_expired") => "rejected",
                            _ => panic!("invalid login completion"),
                        }
                        .into();
                    }
                    "initialize_account" => {
                        fields(a, &["op"]);
                        assert_eq!(self.phase, "await_account");
                        assert!(self.pending.is_none());
                        self.generation += 1;
                        self.sdk += 1;
                        self.phase = "account".into();
                        self.token = false;
                    }
                    "next" => {
                        fields(a, &["op", "connection_generation", "seq"]);
                        assert_eq!(a["connection_generation"], self.connection);
                        assert!(self.pending.is_none());
                        if self.idle {
                            return json!({"request":null});
                        }
                        let (kind, cmd) =
                            if self.phase == "account" && (!self.token || self.refresh) {
                                ("security", if self.refresh { ACCESS } else { SECURITY })
                            } else if self.reports > 0 {
                                self.reports -= 1;
                                ("report", REPORT)
                            } else {
                                return json!({"request":null});
                            };
                        let cb = self.handle(cmd, a["seq"].as_u64().unwrap(), kind);
                        return json!({"kind":kind,"request":{"request_id":cb["request_id"],"binding":cb["binding"],
                            "command":cmd,"body":"010203","signature":{"sec_sign":"22".repeat(48),"sec_token":"","sec_extra":hex::encode(super::test_core::codec::bytes(2,self.profile.qua()))}}});
                    }
                    "complete_security" | "security_failed" | "cancel_security" => {
                        let expected = match op {
                            "complete_security" => vec!["op", "callback", "response"],
                            "security_failed" => {
                                vec!["op", "callback", "transport_error", "sso_retcode"]
                            }
                            _ => vec!["op", "callback"],
                        };
                        fields(a, &expected);
                        let (cb, kind, sent) = self.pending.take().unwrap();
                        assert_eq!(a["callback"], cb);
                        assert_eq!(kind, "security");
                        if op == "complete_security" {
                            assert!(sent);
                            assert_eq!(a["response"], "010203");
                            self.token = true;
                            self.refresh = false;
                        }
                        if op == "security_failed" {
                            assert!(sent);
                            assert!(a["transport_error"] != 0 || a["sso_retcode"] != 0);
                        }
                    }
                    "complete_report" => {
                        fields(a, &["op", "callback", "outcome"]);
                        let (cb, kind, sent) = self.pending.take().unwrap();
                        assert_eq!(a["callback"], cb);
                        assert_eq!(kind, "report");
                        if a["outcome"]["kind"] == "response" {
                            assert!(sent);
                            fields(
                                &a["outcome"],
                                &["kind", "transport_error", "sso_retcode", "body_bytes"],
                            );
                        } else {
                            assert_eq!(a["outcome"], json!({"kind":"unknown"}));
                        }
                        return json!({"unknown":a["outcome"]["kind"]=="unknown","business_accepted":null});
                    }
                    "timed_out" => {
                        fields(a, &["op", "callback"]);
                        let p = self.pending.as_ref().unwrap();
                        assert_eq!(a["callback"], p.0);
                        assert!(p.2);
                    }
                    "cancel" => {
                        fields(a, &["op"]);
                        self.generation += 1;
                        self.pending = None;
                        self.phase = "cancelled".into();
                    }
                    "retry" => {
                        fields(a, &["op"]);
                        assert_eq!(self.phase, "cancelled");
                        self.generation += 1;
                        self.uin = 0;
                        self.phase = "qr_fetch".into();
                    }
                    "rebuild_same_sdk" => {
                        fields(a, &["op"]);
                        assert!(self.pending.is_none());
                        self.generation += 1;
                        self.sdk += 1;
                    }
                    "close" => {
                        fields(a, &["op"]);
                        self.pending = None;
                        self.phase = "Closed".into();
                    }
                    _ => panic!("unexpected/old action: {op}"),
                }
                self.status()
            }
            _ => panic!("unexpected/old route: {path}"),
        }
    }
}
fn fields(v: &Value, names: &[&str]) {
    let actual = v
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect::<HashSet<_>>();
    assert_eq!(actual, names.iter().copied().collect());
}
pub async fn fixture() -> Fixture {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    fixture_on(listener).await
}
pub async fn fixture_on(listener: tokio::net::TcpListener) -> Fixture {
    let url = format!("http://{}", listener.local_addr().unwrap());
    let state = Arc::new(Mutex::new(State::default()));
    let shared = state.clone();
    let task = tokio::spawn(async move {
        'connections: loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut h = Vec::new();
            while !h.ends_with(b"\r\n\r\n") {
                match stream.read_u8().await {
                    Ok(byte) => h.push(byte),
                    Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                        continue 'connections;
                    }
                    Err(e) => panic!("fixture HTTP read: {e}"),
                }
                assert!(h.len() < 16384);
            }
            let h = String::from_utf8(h).unwrap();
            let mut lines = h.lines();
            let first = lines.next().unwrap().split_whitespace().collect::<Vec<_>>();
            if shared.lock().unwrap().unavailable {
                continue;
            }
            if first[0] == "GET" && first[1] == "/healthz" {
                let body=json!({"code":0,"message":"OK","value":{"boot_id":format!("synthetic-{}",shared.lock().unwrap().boot)}}).to_string();
                let _ = stream
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        )
                        .as_bytes(),
                    )
                    .await;
                continue;
            }
            if first[0] == "GET" && first[1] == "/api/tong/v1/capabilities" {
                let body=json!({"code":0,"message":"OK","value":{"profiles":[{"profile":shared.lock().unwrap().profile,"full_lifecycle":true,"session_recovery":{"revision":1,"verification":"host-d2-register-heartbeat"}}]}}).to_string();
                stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).as_bytes()).await.unwrap();
                continue;
            }
            assert_eq!(first[0], "POST");
            let path = first[1].to_string();
            let headers = lines
                .filter_map(|s| s.split_once(':'))
                .map(|(k, v)| (k.to_lowercase(), v.trim().to_owned()))
                .collect::<HashMap<_, _>>();
            assert_eq!(headers["authorization"], "Bearer fixture");
            assert_eq!(headers["content-type"], "application/json");
            assert!(!headers.contains_key("x-tong-context"));
            assert!(!headers.contains_key("x-tong-request"));
            let key = headers["idempotency-key"].clone();
            assert!(uuid::Uuid::parse_str(&key).is_ok());
            let mut body = vec![0; headers["content-length"].parse::<usize>().unwrap()];
            stream.read_exact(&mut body).await.unwrap();
            let input: Value = serde_json::from_slice(&body).unwrap();
            let op = if path == "/api/sign/request" {
                "sign"
            } else if path == "/api/tong/v1/contexts" {
                "create"
            } else {
                input["action"]["op"].as_str().unwrap_or("invalid")
            };
            let (status, output, lost, delay) = {
                let mut s = shared.lock().unwrap();
                s.calls.push((path.clone(), input.clone(), key.clone()));
                if let Some((p, b, status, out)) = s.cache.get(&key) {
                    assert_eq!(&path, p);
                    assert_eq!(&body, b, "reconciliation body must be byte-identical");
                    (*status, out.clone(), s.drop_all, false)
                } else {
                    s.executions += 1;
                    let reject = s.reject.as_ref().filter(|v| v.0 == op).cloned();
                    let stale = (path == "/api/sign/request"
                        && input["context_id"] != s.context_id())
                        || (path.ends_with("/actions")
                            && path != format!("/api/tong/v1/contexts/{}/actions", s.context_id()));
                    let (status, out) = if stale {
                        (
                            404,
                            json!({"code":1404,"message":"CONTEXT_OR_HANDLE_NOT_FOUND","value":null}),
                        )
                    } else if s.quota && op != "close" {
                        (
                            429,
                            json!({"code":1429,"message":"RESOURCE_LIMIT","value":null}),
                        )
                    } else if let Some((_, status, message)) = reject {
                        (status, json!({"code":1409,"message":message,"value":null}))
                    } else {
                        (
                            200,
                            json!({"code":0,"message":"OK","value":s.apply(&path,&input)}),
                        )
                    };
                    s.cache.insert(key, (path, body, status, out.clone()));
                    let lost = s.drop_all || s.lost.as_deref() == Some(op);
                    if lost {
                        s.lost = None;
                    }
                    let delay = s.delay.as_deref() == Some(op);
                    if delay {
                        s.delay = None;
                    }
                    (status, out, lost, delay)
                }
            };
            if lost {
                continue;
            }
            if delay {
                tokio::time::sleep(Duration::from_millis(120)).await;
            }
            let body = output.to_string();
            let wire = format!(
                "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(wire.as_bytes()).await;
        }
    });
    Fixture { url, state, task }
}

/// Real loopback TCP writes, synthetic QQ responses. No production QQ connection.
pub fn qq_reply(seq: u32, command: &str, uin: u32, retcode: i32) -> Vec<u8> {
    fn size(b: impl AsRef<[u8]>) -> Vec<u8> {
        let b = b.as_ref();
        [(b.len() as u32 + 4).to_be_bytes().to_vec(), b.to_vec()].concat()
    }
    let head = [
        seq.to_be_bytes().to_vec(),
        retcode.to_be_bytes().to_vec(),
        size([]),
        size(command),
        size([]),
        vec![0; 4],
        size([]),
    ]
    .concat();
    let encrypted =
        super::test_core::crypto::tea_encrypt(&[size(head), size([1, 2, 3])].concat(), &[0; 16])
            .unwrap();
    size(
        [
            12u32.to_be_bytes().to_vec(),
            vec![2, 0],
            size(uin.to_string()),
            encrypted,
        ]
        .concat(),
    )
}
