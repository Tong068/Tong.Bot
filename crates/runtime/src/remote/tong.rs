//! Linux owner: HTTP receipts and QQ delivery are separate state machines.
use super::*;
use std::sync::Arc;
pub(super) mod http;
mod wire;
use http::LogicalRequest;

pub(super) async fn capabilities(endpoint: &Endpoint) -> Result<Value> {
    discover(endpoint, None).await
}

pub(super) async fn discover(endpoint: &Endpoint, fresh_since: Option<Instant>) -> Result<Value> {
    let mut cache = endpoint.shared.caps.lock().await;
    if let Some((at, result)) = cache.as_ref() {
        let ttl = if result.is_ok() { 60 } else { 1 };
        if fresh_since.map_or_else(
            || at.elapsed() < Duration::from_secs(ttl),
            |start| *at >= start,
        ) {
            return result.clone();
        }
    }
    let result = http::send(
        endpoint,
        reqwest::Method::GET,
        "/api/tong/v1/capabilities",
        None,
        1,
    )
    .await;
    *cache = Some((Instant::now(), result.clone()));
    let value = result?;
    let control = value["presence_control"] == 2;
    let previous = endpoint
        .presence
        .control
        .swap(control, std::sync::atomic::Ordering::AcqRel);
    endpoint.shared.compact.store(
        value["compact_http"] == 1,
        std::sync::atomic::Ordering::Release,
    );
    endpoint.presence.observe_path(&value["presence_ws"]);
    endpoint.presence.http_available();
    if control && !previous {
        endpoint.presence.changed.notify_one();
    }
    Ok(value)
}
fn signature(v: &Value, single: bool) -> Result<Signature> {
    let field = |key: &str, empty: bool| -> Result<String> {
        let s = v[key].as_str().ok_or(Error {
            code: "SIGNING_RESPONSE_INVALID",
        })?;
        check(
            (empty || !s.is_empty())
                && s.len() <= 262144
                && s.len().is_multiple_of(2)
                && s.bytes().all(|b| b.is_ascii_hexdigit()),
            "SIGNING_RESPONSE_INVALID",
        )?;
        Ok(s.to_owned())
    };
    let names = if single {
        ["sign", "token", "extra"]
    } else {
        ["sec_sign", "sec_token", "sec_extra"]
    };
    let sign_hex = field(names[0], false)?;
    check(sign_hex.len() == 96, "SIGNING_RESPONSE_INVALID")?;
    Ok(Signature {
        sign_hex,
        token_hex: field(names[1], true)?,
        extra_hex: field(names[2], false)?,
    })
}
fn number(v: &Value, field: &str) -> Result<u64> {
    v[field].as_u64().ok_or(Error {
        code: "SIGNING_RESPONSE_INVALID",
    })
}
fn callback(v: &Value, connection: u64, seq: u32, command: &str, uin: u32) -> Result<()> {
    check(
        v["request_id"]
            .as_str()
            .is_some_and(|s| uuid::Uuid::parse_str(s).is_ok())
            && v["binding"]
                == json!({"connection_generation":connection,"seq":seq,"command":command,"transport_uin":uin}),
        "SIGNING_CALLBACK_BINDING",
    )
}
struct Pending {
    callback: Value,
    generation: u64,
    kind: Option<TaskKind>,
    dispatched: bool,
    unknown: bool,
    delivery: crate::transport::WriteState,
}
struct Journal {
    request: Arc<LogicalRequest>,
    input: Value,
    signing_uin: u32,
}
pub(super) struct Owner {
    pub(super) tasks: Arc<presence::Tasks>,
    endpoint: Endpoint,
    pub(super) id: String,
    device: String,
    pub(super) generation: u64,
    sdk_generation: u64,
    pub(super) connection: u64,
    pub uin: u32,
    pub login_sms: bool,
    pub login_sms_nt: bool,
    pub failed: bool,
    pub recovery_error: Option<&'static str>,
    pub token_expiry: u64,
    pending: Option<Pending>,
    journal: Option<Journal>,
    poll_at: Instant,
    idle_delay: Duration,
}
impl Owner {
    pub async fn open(endpoint: Endpoint, device: &str, easy_uin: Option<u32>) -> Result<Context> {
        Self::open_inner(endpoint, device, easy_uin, "easy").await
    }
    pub async fn open_saved(endpoint: Endpoint, device: &str, uin: u32) -> Result<Context> {
        Self::open_inner(endpoint, device, Some(uin), "saved").await
    }
    pub async fn open_password(endpoint: Endpoint, device: &str, uin: u32) -> Result<Context> {
        Self::open_inner(endpoint, device, Some(uin), "password").await
    }
    async fn open_inner(
        endpoint: Endpoint,
        device: &str,
        easy_uin: Option<u32>,
        kind: &'static str,
    ) -> Result<Context> {
        let flow = match easy_uin {
            Some(uin) if uin > 0 => json!({"kind":kind,"uin":uin}),
            Some(_) => {
                return Err(Error {
                    code: "LOGIN_ACCOUNT_MISMATCH",
                });
            }
            None => json!({"kind":"qr","configured_uin":null,"account_push":false}),
        };
        let request = {
            let mut owners = endpoint.owners.lock().unwrap();
            check(!owners.contains_key(device), "SIGNING_OWNER_UNRESOLVED")?;
            let request = LogicalRequest::start(
                endpoint.clone(),
                "/api/tong/v1/contexts".into(),
                json!({"profile":core::PROFILE,"device_id":device,"flow":flow,"sdk":{"kind":"login_service"}}),
            );
            owners.insert(device.to_owned(), request.clone());
            request
        };
        let device = device.to_owned();
        // Creation survives cancellation; recover the ID and close an abandoned owner.
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let result = async {
                let v = match request.receipt().await {
                    Ok(v) => v,
                    Err(e) => {
                        if e.code != "SIGNING_HTTP_OUTCOME_UNKNOWN" {
                            endpoint.owners.lock().unwrap().remove(&device);
                        }
                        return Err(e);
                    }
                };
                let id = v["context_id"]
                    .as_str()
                    .filter(|s| uuid::Uuid::parse_str(s).is_ok())
                    .ok_or(Error {
                        code: "SIGNING_RESPONSE_INVALID",
                    })?
                    .to_owned();
                let generation = number(&v, "generation")?;
                let sdk_generation = number(&v, "sdk_generation")?;
                let connection = number(&v, "connection_generation")?;
                check(
                    generation > 0 && sdk_generation > 0 && connection == 0,
                    "SIGNING_RESPONSE_INVALID",
                )?;
                let owner = Self {
                    tasks: Default::default(),
                    endpoint: endpoint.clone(),
                    id,
                    device,
                    generation,
                    sdk_generation,
                    connection,
                    uin: easy_uin.unwrap_or(0),
                    login_sms: kind == "password" && v["login_sms"] == 1,
                    login_sms_nt: kind == "password" && v["login_sms_nt"] == 1,
                    failed: false,
                    recovery_error: None,
                    token_expiry: 0,
                    pending: None,
                    journal: None,
                    poll_at: Instant::now(),
                    idle_delay: Duration::from_secs(5),
                };
                // Context::drop covers cancellation after oneshot send but before its receipt.
                Ok(Context {
                    endpoint,
                    boot_id: v["boot_id"]
                        .as_str()
                        .filter(|id| !id.is_empty())
                        .ok_or(Error {
                            code: "SIGNING_RESPONSE_INVALID",
                        })?
                        .to_owned(),
                    saved_unverified: kind == "saved",
                    owner: Some(owner),
                    mac: None,
                    socket: None,
                })
            }
            .await;
            if let Err(Ok(mut context)) = tx.send(result) {
                context.close().await;
            }
        });
        rx.await.map_err(|_| Error {
            code: "SIGNING_HTTP_OUTCOME_UNKNOWN",
        })?
    }
    fn available(&self) -> Result<()> {
        check(self.journal.is_none(), "SIGNING_HTTP_OUTCOME_UNKNOWN")?;
        check(!self.failed, "CONTEXT_FAILED")
    }
    async fn mutate(&mut self, path: String, input: Value, signing_uin: u32) -> Result<Value> {
        self.failed = true;
        let request = LogicalRequest::start(self.endpoint.clone(), path, input.clone());
        self.endpoint
            .owners
            .lock()
            .unwrap()
            .insert(self.device.clone(), request.clone());
        self.journal = Some(Journal {
            request,
            input,
            signing_uin,
        });
        self.receive().await
    }
    // No await between receipt parsing and local state updates.
    async fn receive(&mut self) -> Result<Value> {
        let journal = self.journal.as_ref().ok_or(Error {
            code: "SIGNING_NO_RECONCILIATION",
        })?;
        let result = journal.request.receipt().await;
        if let Err(e) = &result
            && recoverable(e.code)
        {
            self.recovery_error = Some(e.code);
        }
        if result
            .as_ref()
            .is_err_and(|e| e.code == "SIGNING_HTTP_OUTCOME_UNKNOWN")
        {
            return result;
        }
        let journal = self.journal.take().unwrap();
        let v = result?;
        self.apply_receipt(&journal.input, journal.signing_uin, &v)?;
        self.failed = self.pending.as_ref().is_some_and(|p| p.unknown);
        Ok(v)
    }
    fn apply_receipt(&mut self, input: &Value, signing_uin: u32, v: &Value) -> Result<()> {
        let op = input["action"]["op"].as_str().unwrap_or("sign");
        let snapshot = !matches!(
            op,
            "next" | "complete_report" | "sign" | "begin_verification"
        );
        if snapshot || op == "sign" {
            let generation = number(v, "generation")?;
            let connection = number(v, "connection_generation")?;
            let changes = matches!(
                op,
                "initialize_account"
                    | "initialize_recovered_account"
                    | "cancel"
                    | "retry"
                    | "rebuild_same_sdk"
                    | "start_next"
            );
            check(
                generation
                    == if changes {
                        self.generation.saturating_add(1)
                    } else {
                        self.generation
                    },
                "SIGNING_GENERATION_MISMATCH",
            )?;
            let expected = if op == "connect" {
                number(&input["action"], "connection_generation")?
            } else {
                self.connection
            };
            check(connection == expected, "SIGNING_GENERATION_MISMATCH")?;
            if snapshot && op != "close" {
                let sdk = number(v, "sdk_generation")?;
                let replaces_sdk = matches!(
                    op,
                    "initialize_account"
                        | "initialize_recovered_account"
                        | "rebuild_same_sdk"
                        | "start_next"
                );
                check(
                    sdk == if replaces_sdk {
                        self.sdk_generation.saturating_add(1)
                    } else {
                        self.sdk_generation
                    },
                    "SIGNING_GENERATION_MISMATCH",
                )?;
                self.sdk_generation = sdk;
            }
            if generation != self.generation || op == "connect" {
                self.pending = None;
            }
            self.generation = generation;
            self.connection = connection;
        }
        if snapshot && v.get("token_valid_until").is_some() {
            self.token_expiry = v["token_valid_until"].as_u64().unwrap_or(0);
        } else if snapshot && let Some(token) = v["token"].as_str() {
            self.token_expiry = token
                .strip_prefix("Valid { expiry: ")
                .and_then(|s| {
                    s.split_once(',')
                        .map(|(expiry, _)| expiry)
                        .or_else(|| s.strip_suffix(" }"))
                })
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
        }
        match op {
            "sign" => {
                signature(v, true)?;
                if input.get("operation").is_some() {
                    callback(
                        &v["callback"],
                        self.connection,
                        number(input, "seq")? as u32,
                        input["command"].as_str().unwrap(),
                        signing_uin,
                    )?;
                    self.set_pending(v["callback"].clone(), None);
                } else {
                    check(
                        v.get("callback") == Some(&Value::Null),
                        "SIGNING_CALLBACK_BINDING",
                    )?;
                }
            }
            "next" => {
                check(v.get("request").is_some(), "SIGNING_RESPONSE_INVALID")?;
                if v["request"].is_null() {
                    self.idle_delay = (self.idle_delay * 2).min(Duration::from_secs(60));
                } else {
                    let kind = match v["kind"].as_str() {
                        Some("security") => TaskKind::Security,
                        Some("report") => TaskKind::Report,
                        _ => {
                            return Err(Error {
                                code: "SIGNING_RESPONSE_INVALID",
                            });
                        }
                    };
                    let r = &v["request"];
                    let command = r["command"].as_str().ok_or(Error {
                        code: "SIGNING_RESPONSE_INVALID",
                    })?;
                    check(
                        match kind {
                            TaskKind::Security => matches!(
                                command,
                                core::security::ESTABLISH | core::security::ACCESS
                            ),
                            TaskKind::Report => command == core::security::REPORT,
                        },
                        "SIGNING_CALLBACK_BINDING",
                    )?;
                    let cb = json!({"request_id":r["request_id"],"binding":r["binding"]});
                    callback(
                        &cb,
                        self.connection,
                        number(&input["action"], "seq")? as u32,
                        command,
                        self.uin,
                    )?;
                    signature(&r["signature"], false)?;
                    decode_body(r)?;
                    self.set_pending(cb, Some(kind));
                    self.idle_delay = Duration::from_secs(5);
                }
                self.poll_at = Instant::now() + self.idle_delay;
            }
            "dispatched" => {
                if let Some(p) = &mut self.pending {
                    p.dispatched = true;
                }
            }
            "timed_out" => {
                if let Some(p) = &mut self.pending {
                    p.unknown = true;
                }
            }
            "complete_login" => {
                if let Some(uin) = input["action"]["outcome"]["uin"].as_u64() {
                    check(
                        uin > 0 && uin <= u32::MAX as u64,
                        "SIGNING_RESPONSE_INVALID",
                    )?;
                    self.uin = uin as u32;
                }
                self.pending = None;
            }
            "initialize_account" | "initialize_recovered_account" => {
                self.poll_at = Instant::now();
                self.idle_delay = Duration::from_secs(5);
            }
            "complete_security"
            | "security_failed"
            | "cancel_security"
            | "complete_report"
            | "complete_verification" => {
                self.pending = None;
            }
            "close" => {
                self.id.clear();
                self.pending = None;
                self.endpoint.owners.lock().unwrap().remove(&self.device);
            }
            _ => {}
        }
        Ok(())
    }
    fn set_pending(&mut self, callback: Value, kind: Option<TaskKind>) {
        self.pending = Some(Pending {
            callback,
            generation: self.generation,
            kind,
            dispatched: false,
            unknown: false,
            delivery: crate::transport::WriteState::default(),
        });
    }
    async fn action_unchecked(&mut self, action: Value) -> Result<Value> {
        self.mutate(
            format!("/api/tong/v1/contexts/{}/actions", self.id),
            json!({"generation":self.generation,"action":action}),
            self.uin,
        )
        .await
    }
    async fn action(&mut self, action: Value) -> Result<Value> {
        self.available()?;
        self.action_unchecked(action).await
    }
    pub async fn reconcile(&mut self) -> Result<()> {
        if self.journal.is_some() {
            self.receive().await?;
        }
        // A cancelled consumer cannot send a recovered signature/task.
        self.failed = true;
        Ok(())
    }
    pub async fn connected(&mut self) -> Result<()> {
        self.available()?;
        check(self.pending.is_none(), "SIGNING_PENDING_REQUEST")?;
        let next = self.connection.checked_add(1).ok_or(Error {
            code: "SIGNING_GENERATION_MISMATCH",
        })?;
        self.action(json!({"op":"connect","connection_generation":next}))
            .await?;
        Ok(())
    }
    pub async fn begin_captcha(&mut self) -> Result<String> {
        let receipt = self
            .action(json!({"op":"begin_verification","operation":"captcha"}))
            .await?;
        check(
            receipt.get("signature") == Some(&Value::Null),
            "SIGNING_RESPONSE_INVALID",
        )?;
        Ok(verification_id(&receipt)?.to_owned())
    }
    pub async fn restart_password(&mut self) -> Result<()> {
        check(self.pending.is_none(), "SIGNING_PENDING_REQUEST")?;
        self.action(json!({"op":"cancel"})).await?;
        self.action(json!({"op":"retry"})).await?;
        Ok(())
    }
    pub async fn verification_action(
        &mut self,
        op: &str,
        id: &str,
        outcome: Option<&str>,
    ) -> Result<()> {
        let mut action = json!({"op":op,"verification_id":id});
        if let Some(kind) = outcome {
            action["outcome"] = json!({"kind":kind});
        }
        self.action(action).await?;
        Ok(())
    }
    pub async fn sign(
        &mut self,
        operation: Option<&str>,
        uin: u32,
        command: &str,
        body: &[u8],
        seq: u32,
    ) -> Result<Signature> {
        self.available()?;
        check(self.pending.is_none(), "SIGNING_PENDING_REQUEST")?;
        check(
            seq <= i32::MAX as u32 && self.connection > 0 && body.len() <= 512 * 1024,
            "SIGNING_REQUEST_LIMIT",
        )?;
        check(uin == self.uin, "SIGNING_CALLBACK_BINDING")?;
        let mut input = json!({"profile":core::PROFILE,"context_id":self.id,"generation":self.generation,
            "connection_generation":self.connection,"command":command,"seq":seq,"body":hex::encode(body)});
        if let Some(op) = operation {
            input["operation"] = op.into();
        }
        let v = self.mutate("/api/sign/request".into(), input, uin).await?;
        signature(&v, true)
    }
    pub fn login_write_state(&self) -> Result<crate::transport::WriteState> {
        let p = self.pending.as_ref().ok_or(Error {
            code: "SIGNING_PENDING_REQUEST",
        })?;
        check(
            p.kind.is_none() && p.generation == self.generation,
            "SIGNING_CALLBACK_BINDING",
        )?;
        Ok(p.delivery.clone())
    }
    pub(super) fn validate_login(&self, seq: u32, command: &str) -> Result<()> {
        self.available()?;
        let p = self.pending.as_ref().ok_or(Error {
            code: "SIGNING_PENDING_REQUEST",
        })?;
        check(
            p.kind.is_none() && p.generation == self.generation && !p.dispatched && !p.unknown,
            "SIGNING_CALLBACK_BINDING",
        )?;
        callback(&p.callback, self.connection, seq, command, self.uin)
    }
    pub async fn login_dispatched(&mut self) -> Result<()> {
        let p = self.pending.as_ref().ok_or(Error {
            code: "SIGNING_PENDING_REQUEST",
        })?;
        check(p.delivery.written(), "SIGNING_NOT_DISPATCHED")?;
        if !p.dispatched {
            self.action(json!({"op":"dispatched","callback":p.callback}))
                .await?;
        }
        Ok(())
    }
    pub async fn login_completed(&mut self, outcome: Value) -> Result<()> {
        let p = self.pending.as_ref().ok_or(Error {
            code: "SIGNING_PENDING_REQUEST",
        })?;
        check(
            p.kind.is_none() && p.dispatched && !p.unknown,
            "SIGNING_NOT_DISPATCHED",
        )?;
        let action = json!({"op":"complete_login","callback":p.callback,"outcome":outcome});
        self.action(action).await?;
        Ok(())
    }
    pub async fn initialize_account(&mut self) -> Result<()> {
        self.action(json!({"op":"initialize_account"})).await?;
        Ok(())
    }
    pub async fn begin_recovery(
        &mut self,
        uid: &str,
        registration_seq: u32,
        heartbeat_seq: u32,
    ) -> Result<Value> {
        let binding = json!({"connection_generation":self.connection,"uin":self.uin,"uid":uid,
            "device_id":self.device,"registration_seq":registration_seq,"heartbeat_seq":heartbeat_seq});
        let reply = self
            .action(json!({"op":"begin_recovery","binding":binding}))
            .await?;
        let attempt = reply["attempt_id"]
            .as_str()
            .filter(|s| uuid::Uuid::parse_str(s).is_ok())
            .ok_or(Error {
                code: "SIGNING_RESPONSE_INVALID",
            })?;
        Ok(json!({"op":"verify_recovery","attempt_id":attempt,"binding":binding}))
    }
    pub async fn verify_recovery(&mut self, proof: Value) -> Result<()> {
        self.action(proof).await?;
        self.action(json!({"op":"initialize_recovered_account"}))
            .await?;
        Ok(())
    }
    pub fn task_ready(&self) -> bool {
        !self.failed
            && self.journal.is_none()
            && self.pending.is_none()
            && self.connection > 0
            && self.tasks.ready(Instant::now() >= self.poll_at)
    }
    pub async fn next(&mut self, seq: u32) -> Result<Option<Packet>> {
        self.available()?;
        check(self.pending.is_none(), "SIGNING_PENDING_REQUEST")?;
        if self.connection == 0
            || self
                .tasks
                .take(Instant::now() >= self.poll_at, TaskKind::Security)
                .is_none()
        {
            return Ok(None);
        }
        let v = self
            .action(json!({"op":"next","connection_generation":self.connection,"seq":seq}))
            .await?;
        if v["request"].is_null() {
            return Ok(None);
        }
        let r = &v["request"];
        let p = self.pending.as_ref().unwrap();
        Ok(Some(Packet {
            command: r["command"].as_str().unwrap().into(),
            body: decode_body(r)?,
            signature: signature(&r["signature"], false)?,
            callback: p.callback.clone(),
            kind: p.kind.unwrap(),
            generation: self.generation,
            delivery: p.delivery.clone(),
        }))
    }
    pub(super) fn validate_packet(&self, packet: &Packet) -> Result<()> {
        self.available()?;
        check(
            self.pending.as_ref().is_some_and(|p| {
                p.callback == packet.callback
                    && p.kind == Some(packet.kind)
                    && p.generation == packet.generation
                    && p.generation == self.generation
                    && packet.callback["binding"]["connection_generation"] == self.connection
            }),
            "SIGNING_CALLBACK_BINDING",
        )
    }
    pub async fn dispatched(&mut self, packet: &Packet) -> Result<()> {
        self.validate_packet(packet)?;
        check(packet.delivery.written(), "SIGNING_NOT_DISPATCHED")?;
        if !self.pending.as_ref().unwrap().dispatched {
            self.action(json!({"op":"dispatched","callback":packet.callback}))
                .await?;
        }
        Ok(())
    }
    pub async fn submit(&mut self, packet: &Packet, response: &core::sso::Response) -> Result<()> {
        self.validate_packet(packet)?;
        check(
            self.pending.as_ref().unwrap().dispatched,
            "SIGNING_NOT_DISPATCHED",
        )?;
        check(
            response.sequence as u64 == number(&packet.callback["binding"], "seq")?
                && response.command == packet.command
                && response.uin == self.uin.to_string()
                && response.protocol == 12
                && matches!(response.encryption, 1 | 2),
            "SIGNING_CALLBACK_BINDING",
        )?;
        // A decoded matching response has no numeric transport error. Preserve its SSO retcode.
        check(
            response.return_code != 0
                || (response.error_message.is_empty() && response.error_trailer.is_empty()),
            "SIGNING_RESPONSE_INVALID",
        )?;
        let cb = &packet.callback;
        let action = match packet.kind {
            TaskKind::Report => {
                json!({"op":"complete_report","callback":cb,"outcome":{"kind":"response","transport_error":0,"sso_retcode":response.return_code,"body_bytes":response.body.len()}})
            }
            TaskKind::Security if response.return_code != 0 => {
                json!({"op":"security_failed","callback":cb,"transport_error":0,"sso_retcode":response.return_code})
            }
            TaskKind::Security => {
                json!({"op":"complete_security","callback":cb,"response":hex::encode(&response.body)})
            }
        };
        self.action(action).await?;
        if packet.kind == TaskKind::Security {
            check(response.return_code == 0, "SECURITY_HOST_REJECTED")?;
        }
        Ok(())
    }
    pub async fn unresolved(&mut self) -> Result<()> {
        let abandoned_http = self.journal.is_some();
        if abandoned_http {
            self.receive().await?;
            self.failed = true;
        }
        let Some(p) = self.pending.as_ref() else {
            return Ok(());
        };
        let cb = p.callback.clone();
        let kind = p.kind;
        let written = p.delivery.written();
        if written && !p.dispatched {
            self.action_unchecked(json!({"op":"dispatched","callback":cb}))
                .await?;
        }
        let action = match kind {
            Some(TaskKind::Report) => {
                json!({"op":"complete_report","callback":cb,"outcome":{"kind":"unknown"}})
            }
            _ if written => {
                if self.pending.as_ref().is_some_and(|p| p.unknown) {
                    return Ok(());
                }
                json!({"op":"timed_out","callback":cb})
            }
            Some(TaskKind::Security) => json!({"op":"cancel_security","callback":cb}),
            None => {
                self.failed = true;
                return Ok(());
            }
        };
        self.action_unchecked(action).await?;
        if abandoned_http || kind != Some(TaskKind::Report) {
            self.failed = true;
        }
        Ok(())
    }
    pub async fn close(&mut self) -> Result<()> {
        if self.id.is_empty() {
            return Ok(());
        }
        if self.journal.is_some() {
            // A recovered definite rejection does not consume the reserved close operation.
            let result = self.receive().await;
            if self.journal.is_some() {
                result?;
            }
        }
        if self.id.is_empty() {
            return Ok(());
        }
        let _ = self.unresolved().await;
        if self.journal.is_some() {
            return Err(Error {
                code: "SIGNING_HTTP_OUTCOME_UNKNOWN",
            });
        }
        match self.action_unchecked(json!({"op":"close"})).await {
            Err(e) if e.code == "SIGNING_CONTEXT_EXPIRED" => self.forget_after_restart().await,
            result => {
                result?;
            }
        }
        Ok(())
    }
    pub async fn forget_after_restart(&mut self) {
        // No outstanding HTTP worker may outlive the local lease removal.
        if let Some(journal) = &self.journal {
            let _ = journal.request.receipt().await;
        }
        self.journal = None;
        self.id.clear();
        self.pending = None;
        self.endpoint.owners.lock().unwrap().remove(&self.device);
    }
    pub async fn close_for_recovery(&mut self) -> Result<()> {
        if let Some(journal) = &self.journal {
            journal.request.retry_receipt(&self.endpoint).await;
        }
        match self.close().await {
            Err(e) if e.code == "SIGNING_CONTEXT_EXPIRED" => self.forget_after_restart().await,
            result => result?,
        }
        Ok(())
    }
}
fn verification_id(value: &Value) -> Result<&str> {
    value["verification_id"]
        .as_str()
        .filter(|id| uuid::Uuid::parse_str(id).is_ok())
        .ok_or(Error {
            code: "SIGNING_RESPONSE_INVALID",
        })
}
fn decode_body(v: &Value) -> Result<Vec<u8>> {
    let s = v["body"].as_str().ok_or(Error {
        code: "SIGNING_RESPONSE_INVALID",
    })?;
    check(s.len() <= 1024 * 1024, "SIGNING_RESPONSE_LIMIT")?;
    hex::decode(s).map_err(|_| Error {
        code: "SIGNING_RESPONSE_INVALID",
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    mod lifecycle;
    #[test]
    fn single_and_task_signature_fields_are_distinct() {
        let single = json!({"sign":"11".repeat(48),"token":"","extra":"120166"});
        let task = json!({"sec_sign":"11".repeat(48),"sec_token":"","sec_extra":"120166"});
        assert!(signature(&single, true).is_ok());
        assert!(signature(&task, false).is_ok());
        assert!(signature(&single, false).is_err());
        assert!(signature(&task, true).is_err());
        for value in ["", "aa", "zz", "abc"] {
            let mut invalid = single.clone();
            invalid["sign"] = value.into();
            assert!(signature(&invalid, true).is_err());
        }
    }
}
