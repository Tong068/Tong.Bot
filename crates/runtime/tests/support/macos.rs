//! Strict synthetic Mac HTTP peer. It cannot authenticate against QQ.
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    task::JoinHandle,
};
#[path = "presence.rs"]
pub(crate) mod presence;
pub const PROFILE: &str = "macos-x64-7.0.3-54395";
pub const GUID: &str = "0123456789abcdef0123456789abcdef";
pub const UIN: u32 = 12345678;
pub const ESTABLISH: &str = "trpc.o3.ecdh_access.EcdhAccess.SsoEstablishShareKey";
pub const ACCESS: &str = "trpc.o3.ecdh_access.EcdhAccess.SsoSecureAccess";
pub const A2_ESTABLISH: &str = "trpc.o3.ecdh_access.EcdhAccess.SsoSecureA2Establish";
pub const REPORT: &str = "trpc.o3.report.Report.SsoReport";
pub fn signature() -> String {
    let mut plain = [0u8; 96];
    plain[87] = 1;
    plain[95] = 2;
    let mut encoded = [0; 96];
    let mut previous = 0;
    for left in (0..48).rev() {
        encoded[left] = plain[left] ^ previous;
        previous = encoded[left];
        let right = 95 - left;
        encoded[right] = plain[right] ^ previous;
        previous = encoded[right];
    }
    hex::encode(encoded)
}
fn fields(v: &Value, expected: &[&str]) {
    let o = v.as_object().expect("object");
    assert_eq!(o.len(), expected.len(), "unexpected Mac fields: {v}");
    for k in expected {
        assert!(o.contains_key(*k), "missing {k}");
    }
}
#[derive(Default)]
pub struct State {
    pub boot: u64,
    pub calls: Vec<(String, Value, String)>,
    cache: HashMap<String, (String, Vec<u8>, u16, Value)>,
    pub executions: usize,
    id: String,
    generation: u64,
    connection: u64,
    identity: String,
    initialized: bool,
    used: HashSet<(u64, u32)>,
    pending: Option<(String, String, u32)>,
    pub token: bool,
    pub logged_in: bool,
    pub login_sms: bool,
    pub login_sms_nt: bool,
    pub force_refresh: bool,
    pub empty_sign: bool,
    pub task_command: Option<String>,
    /// Model the service restoring an authenticated token for this identity.
    pub cached_uin: Option<String>,
    pub security: usize,
    pub reports: usize,
    pub closed: bool,
    pub lost: Option<String>,
    pub delay: Option<String>,
    pub drop_all: bool,
    pub quota: bool,
    pub reject: Option<(String, u16, String)>,
    pub corrupt: Option<(String, Value)>,
}
impl State {
    #[allow(dead_code)]
    pub fn restart(&mut self) {
        let boot = self.boot + 1;
        let calls = std::mem::take(&mut self.calls);
        *self = Self {
            boot,
            calls,
            ..Default::default()
        };
    }
    pub(crate) fn progress(&self) -> Value {
        json!({"generation":self.generation,"connection_generation":self.connection,"closed":self.closed,"token_ready":self.token,"short_mode":2,"security_ready":(self.security>0 || self.force_refresh) && self.pending.is_none(),"report_ready":self.reports>0 && self.pending.is_none(),"pending":self.pending.as_ref().map(|p|&p.0),"configured_commands":["Custom.MacSigned"],"reports":{}})
    }
    pub(crate) fn apply(&mut self, path: &str, v: &Value) -> Value {
        if path == "/api/tong/macos/v1/contexts" {
            fields(v, &["device_id"]);
            let label = v["device_id"].as_str().unwrap();
            assert!(
                !label.is_empty()
                    && label.len() <= 128
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            );
            assert!(self.id.is_empty() || self.closed);
            self.id = uuid::Uuid::new_v4().to_string();
            self.generation = 1;
            self.connection = 1;
            self.closed = false;
            self.identity.clear();
            self.logged_in = false;
            self.force_refresh = false;
            self.initialized = false;
            self.used.clear();
            self.pending = None;
            let mut receipt = json!({"context_id":self.id,"boot_id":format!("synthetic-{}",self.boot),"profile":PROFILE,"qua":"V1_MAC_NQ_7.0.3_54395_GW_B","guid":GUID,"connection_generation":1,"detection_policy":"macos-fixed-no-hit-v1","detection_policy_revision":1});
            if self.login_sms {
                receipt["login_sms"] = json!(1);
            }
            if self.login_sms_nt {
                receipt["login_sms_nt"] = json!(1);
            }
            return receipt;
        }
        assert!(!self.closed, "operation after close");
        if path == presence::PATH {
            assert!(!self.identity.is_empty());
            return presence::record(v, PROFILE, &self.id, self.generation, self.connection);
        }
        let mut result = if path == "/api/sign/request" {
            let mut expected = vec![
                "profile",
                "context_id",
                "generation",
                "connection_generation",
                "command",
                "seq",
                "body",
            ];
            let command = v["command"].as_str().unwrap();
            if command.starts_with("trpc.o3.") {
                expected.push("operation");
                assert!(!self.logged_in && self.identity == UIN.to_string());
                assert!(match (v["operation"].as_str().unwrap(), command) {
                    ("query_verify_method", ESTABLISH) | ("check_verify_type", ACCESS) => {
                        self.login_sms_nt
                    }
                    ("query_verify_list", ESTABLISH) | ("submit_verify_uin", ACCESS) => {
                        self.login_sms
                    }
                    ("get_security_sms" | "check_security_sms", ACCESS) => {
                        self.login_sms || self.login_sms_nt
                    }
                    _ => false,
                });
            }
            fields(v, &expected);
            assert_eq!(v["profile"], PROFILE);
            assert_eq!(v["context_id"], self.id);
            assert_eq!(v["generation"], self.generation);
            assert_eq!(v["connection_generation"], self.connection);
            assert!(
                self.initialized && self.token,
                "Mac sign requires owned authenticated token"
            );
            let seq = v["seq"].as_u64().unwrap();
            assert!(seq <= i32::MAX as u64);
            assert!(
                self.used.insert((self.connection, seq as u32)),
                "sequence reused"
            );
            hex::decode(v["body"].as_str().unwrap()).unwrap();
            json!({"sign":if self.empty_sign {String::new()} else {signature()},"token":"aabb","extra":"120166","callback":null,"generation":self.generation,"connection_generation":self.connection,"seq":seq})
        } else {
            assert_eq!(
                path,
                format!("/api/tong/macos/v1/contexts/{}/actions", self.id),
                "unknown/old route"
            );
            match v["op"].as_str().unwrap() {
                "identity" => {
                    fields(v, &["op", "uin"]);
                    let identity = v["uin"].as_str().unwrap();
                    assert!(identity.bytes().all(|b| b.is_ascii_digit()));
                    if self.identity != identity {
                        self.generation += 1;
                        self.identity = identity.into();
                        self.logged_in = false;
                        self.force_refresh = false;
                        self.token = self.cached_uin.as_deref() == Some(identity);
                        self.security = if self.token { 0 } else { 2 };
                        self.pending = None;
                    }
                    if !self.initialized {
                        self.security = if self.token { 0 } else { 2 };
                        self.initialized = true;
                    }
                    json!({"updated":true,"generation":self.generation})
                }
                "login_state" => {
                    fields(v, &["op", "uin", "logged_in"]);
                    assert_eq!(v["uin"], self.identity);
                    self.logged_in = v["logged_in"].as_bool().unwrap();
                    assert!(!self.logged_in || !self.identity.is_empty());
                    self.force_refresh = self.logged_in;
                    json!({"updated":true,"generation":self.generation})
                }
                op @ ("next" | "report_next") => {
                    fields(v, &["op", "seq"]);
                    assert!(self.initialized, "identity before polling");
                    let seq = v["seq"].as_u64().unwrap();
                    assert!(seq <= i32::MAX as u64);
                    assert!(!self.used.contains(&(self.connection, seq as u32)));
                    let report = op == "report_next";
                    if self.pending.is_some()
                        || if report {
                            self.reports == 0
                        } else {
                            self.security == 0 && !self.force_refresh
                        }
                    {
                        json!({"request":null})
                    } else {
                        if report {
                            self.reports -= 1;
                        } else if self.force_refresh && self.security == 0 {
                            self.force_refresh = false;
                            self.security = 1;
                        }
                        let command = self.task_command.as_deref().unwrap_or(if report {
                            REPORT
                        } else if self.logged_in {
                            A2_ESTABLISH
                        } else {
                            ESTABLISH
                        });
                        let handle = uuid::Uuid::new_v4().to_string();
                        self.pending = Some((handle.clone(), op.into(), seq as u32));
                        self.used.insert((self.connection, seq as u32));
                        json!({"request":{"handle":handle,"kind":if report {"report"} else {"security"},"command":command,"seq":seq,"body":"00ff","sign":if self.empty_sign {String::new()} else {signature()},"token":"","extra":"120166","connection_generation":self.connection}})
                    }
                }
                op @ ("complete" | "report_complete" | "security_failed") => {
                    fields(
                        v,
                        &[
                            "op",
                            "handle",
                            if op == "complete" {
                                "response"
                            } else {
                                "outcome"
                            },
                        ],
                    );
                    let (handle, kind, _) = self.pending.take().expect("known pending handle");
                    assert_eq!(v["handle"], handle);
                    assert_eq!(
                        op == "report_complete",
                        kind == "report_next",
                        "completion kinds cannot mix"
                    );
                    if op == "complete" {
                        assert_eq!(
                            v["response"], "010203",
                            "only the synthetic encrypted protocol fixture"
                        );
                        self.security -= 1;
                        if self.security == 0 {
                            self.token = true;
                        }
                        json!({"authenticated":true,"token_installed":self.token})
                    } else {
                        let o = &v["outcome"];
                        let unknown = o["kind"] == "unknown";
                        if unknown {
                            fields(o, &["kind"]);
                        } else {
                            fields(
                                o,
                                &[
                                    "kind",
                                    "host_status",
                                    "host_reason",
                                    "sso_ret_code",
                                    "sso_reserve_status",
                                    "response",
                                ],
                            );
                            assert_eq!(o["kind"], "response");
                            if op == "security_failed" {
                                assert!(
                                    o["host_status"] != 0
                                        || o["sso_ret_code"] != 0
                                        || (!o["sso_reserve_status"].is_null()
                                            && (o["sso_reserve_status"]["field1"] != 0
                                                || o["sso_reserve_status"]["field2"] != 0))
                                );
                                assert_eq!(o["response"], "");
                            }
                        }
                        if op == "security_failed" {
                            json!({"authenticated":false,"unknown":unknown,"retired":true})
                        } else {
                            let received = !unknown
                                && o["host_status"] == 0
                                && o["sso_ret_code"] == 0
                                && (o["sso_reserve_status"].is_null()
                                    || (o["sso_reserve_status"]["field1"] == 0
                                        && o["sso_reserve_status"]["field2"] == 0));
                            json!({"local_submitted":true,"host_success":if unknown {Value::Null} else {json!(o["host_status"]==0)},"sso_ret_code":o["sso_ret_code"],"sso_reserve_status":o["sso_reserve_status"],"receive_success":if unknown {Value::Null} else {json!(received)},"callback_success":if unknown {Value::Null} else {json!(received)},"authenticated":false,"business_accepted":null,"unknown":unknown,"reason":null})
                        }
                    }
                }
                "connection_reset" => {
                    fields(v, &["op"]);
                    self.connection += 1;
                    self.pending = None;
                    json!({"connection_generation":self.connection})
                }
                "close" => {
                    fields(v, &["op"]);
                    self.closed = true;
                    self.pending = None;
                    return json!({"closed":true});
                }
                other => panic!("Linux/unknown action in Mac fixture: {other}"),
            }
        };
        result["progress"] = self.progress();
        result
    }
}
pub struct Fixture {
    pub url: String,
    pub state: Arc<Mutex<State>>,
    task: JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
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
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut h = Vec::new();
            while !h.ends_with(b"\r\n\r\n") {
                h.push(stream.read_u8().await.unwrap());
                assert!(h.len() < 16384);
            }
            let h = String::from_utf8(h).unwrap();
            let mut lines = h.lines();
            let first = lines.next().unwrap().split_whitespace().collect::<Vec<_>>();
            let path = first[1].to_string();
            if path == presence::PATH {
                let shared = shared.clone();
                presence::serve(stream, &h, move |input| {
                    let mut state = shared.lock().unwrap();
                    state.calls.push((
                        presence::PATH.into(),
                        input.clone(),
                        input["seq"].to_string(),
                    ));
                    if input["context_id"] != state.id {
                        return Some(json!({"ok":false,"error":"CONTEXT_OR_HANDLE_NOT_FOUND"}));
                    }
                    Some(state.apply(presence::PATH, &input))
                });
                continue;
            }
            if first[0] == "GET" {
                let value = match path.as_str() {
                    "/healthz" => {
                        json!({"boot_id":format!("synthetic-{}",shared.lock().unwrap().boot)})
                    }
                    "/api/tong/v1/capabilities" => json!({"presence_ws":presence::PATH}),
                    _ => panic!("unexpected GET {path}"),
                };
                let body = json!({"code":0,"message":"OK","value":value}).to_string();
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
            assert_eq!(first[0], "POST");
            let headers = lines
                .filter_map(|s| s.split_once(':'))
                .map(|(k, v)| (k.to_lowercase(), v.trim().to_owned()))
                .collect::<HashMap<_, _>>();
            assert_eq!(headers["authorization"], "Bearer fixture");
            assert_eq!(headers["content-type"], "application/json");
            assert!(
                !headers.contains_key("x-tong-context") && !headers.contains_key("x-tong-request")
            );
            let key = headers["idempotency-key"].clone();
            assert!(uuid::Uuid::parse_str(&key).is_ok());
            let mut body = vec![0; headers["content-length"].parse::<usize>().unwrap()];
            stream.read_exact(&mut body).await.unwrap();
            let input: Value = serde_json::from_slice(&body).unwrap();
            let op = if path == "/api/sign/request" {
                "sign"
            } else if path == "/api/tong/macos/v1/contexts" {
                "create"
            } else {
                input["op"].as_str().unwrap()
            };
            let (status, output, lost, delay) = {
                let mut s = shared.lock().unwrap();
                s.calls.push((path.clone(), input.clone(), key.clone()));
                if let Some((p, b, status, out)) = s.cache.get(&key) {
                    assert_eq!(p, &path);
                    assert_eq!(b, &body, "exact-byte reconciliation");
                    (*status, out.clone(), s.drop_all, false)
                } else {
                    s.executions += 1;
                    let rejection = if s.quota && op != "close" {
                        Some((429, "RESOURCE_LIMIT".into()))
                    } else {
                        s.reject
                            .as_ref()
                            .filter(|v| v.0 == op)
                            .map(|v| (v.1, v.2.clone()))
                    };
                    let stale = (path == "/api/sign/request" && input["context_id"] != s.id)
                        || (path.ends_with("/actions")
                            && path != format!("/api/tong/macos/v1/contexts/{}/actions", s.id));
                    let (status, out) = if stale {
                        (
                            404,
                            json!({"code":1404,"message":"CONTEXT_OR_HANDLE_NOT_FOUND","value":null}),
                        )
                    } else if let Some((status, message)) = rejection {
                        (status, json!({"code":2409,"message":message,"value":null}))
                    } else {
                        let mut value = s.apply(&path, &input);
                        if let Some((pointer, v)) = s.corrupt.take() {
                            *value.pointer_mut(&pointer).unwrap() = v;
                        }
                        (200, json!({"code":0,"message":"OK","value":value}))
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
            let response = format!(
                "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes()).await;
        }
    });
    Fixture { url, state, task }
}
