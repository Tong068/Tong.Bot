//! Mac SDK owner. Flat actions and opaque handles are deliberately separate from Linux.
use super::*;
use crate::core::profile::{MAC_SHORT, Profile};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tong::http::LogicalRequest;

pub(super) struct Owner {
    pub(super) tasks: Arc<presence::Tasks>,
    endpoint: Endpoint,
    pub(super) id: String,
    device: String,
    pub guid: String,
    pub(super) generation: u64,
    pub(super) connection: u64,
    attached: bool,
    pub uin: u32,
    logged_in: bool,
    pub(super) login_sms: bool,
    pub(super) login_sms_nt: bool,
    challenge: Option<PasswordChallenge>,
    pub failed: bool,
    pub recovery_error: Option<&'static str>,
    pending: Option<Pending>,
    journal: Option<(Arc<LogicalRequest>, Value)>,
    progress: Value,
    poll_at: Instant,
    idle_delay: Duration,
    report_next: bool,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum PasswordChallenge {
    NewDevice,
    AccountProtection,
}
struct Pending {
    callback: Value,
    generation: u64,
    kind: Option<TaskKind>,
    delivery: crate::transport::WriteState,
    dispatched: bool,
    prepared_at: Instant,
    packet_digest: Option<[u8; 32]>,
}
fn number(v: &Value, key: &str) -> Result<u64> {
    v[key].as_u64().ok_or(Error {
        code: "SIGNING_RESPONSE_INVALID",
    })
}
fn data(v: &Value, key: &str, empty: bool) -> Result<Vec<u8>> {
    let s = v[key].as_str().ok_or(Error {
        code: "SIGNING_RESPONSE_INVALID",
    })?;
    check(
        s.len() <= 1024 * 1024 && (empty || !s.is_empty()) && s.len().is_multiple_of(2),
        "SIGNING_RESPONSE_INVALID",
    )?;
    hex::decode(s).map_err(|_| Error {
        code: "SIGNING_RESPONSE_INVALID",
    })
}
impl Owner {
    pub async fn open(
        endpoint: Endpoint,
        device: &crate::device::Device,
        uin: u32,
    ) -> Result<Context> {
        Self::open_inner(endpoint, device, uin, false).await
    }
    pub async fn open_password(
        endpoint: Endpoint,
        device: &crate::device::Device,
        uin: u32,
    ) -> Result<Context> {
        Self::open_inner(endpoint, device, uin, true).await
    }
    async fn open_inner(
        endpoint: Endpoint,
        device: &crate::device::Device,
        uin: u32,
        password: bool,
    ) -> Result<Context> {
        device.validate()?;
        check(
            device.profile == Profile::Mac.id(),
            "DEVICE_PROFILE_MISMATCH",
        )?;
        let label = device.sdk_device_label.clone().ok_or(Error {
            code: "DEVICE_PROFILE_MISMATCH",
        })?;
        let request = {
            let mut owners = endpoint.owners.lock().unwrap();
            check(!owners.contains_key(&label), "SIGNING_OWNER_UNRESOLVED")?;
            let r = LogicalRequest::start(
                endpoint.clone(),
                "/api/tong/macos/v1/contexts".into(),
                json!({"device_id":label}),
            );
            owners.insert(label.clone(), r.clone());
            r
        };
        let expected_guid = device.device_id.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let result = async {
                let v = match request.receipt().await {
                    Ok(v) => v,
                    Err(e) => {
                        if e.code != "SIGNING_HTTP_OUTCOME_UNKNOWN" {
                            endpoint.owners.lock().unwrap().remove(&label);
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
                let guid = v["guid"].as_str().unwrap_or("").to_owned();
                let owner = Self {
                    tasks: Default::default(),
                    endpoint: endpoint.clone(),
                    id,
                    device: label,
                    guid: guid.clone(),
                    generation: 1,
                    connection: 1,
                    attached: false,
                    uin: 0,
                    logged_in: false,
                    login_sms: password && v["login_sms"] == 1,
                    login_sms_nt: password && v["login_sms_nt"] == 1,
                    challenge: None,
                    failed: false,
                    recovery_error: None,
                    pending: None,
                    journal: None,
                    progress: Value::Null,
                    poll_at: Instant::now(),
                    idle_delay: Duration::from_secs(5),
                    report_next: false,
                };
                let mut context = Context {
                    endpoint,
                    boot_id: v["boot_id"].as_str().unwrap_or("").to_owned(),
                    saved_unverified: false,
                    owner: None,
                    mac: Some(owner),
                    socket: None,
                };
                let valid = check(
                    v["profile"] == Profile::Mac.id()
                        && v["qua"] == Profile::Mac.qua()
                        && v["detection_policy"] == "macos-fixed-no-hit-v1"
                        && v["detection_policy_revision"] == 1
                        && v["boot_id"].as_str().is_some_and(|s| !s.is_empty())
                        && v["connection_generation"] == 1
                        && core::signing::valid_device(&guid),
                    "MAC_SERVICE_CONTRACT_MISMATCH",
                )
                .and_then(|_| {
                    check(
                        expected_guid.is_empty() || expected_guid == guid,
                        "MAC_DEVICE_GUID_MISMATCH",
                    )
                });
                if let Err(e) = valid {
                    context.close().await;
                    return Err(e);
                }
                context.mac.as_mut().unwrap().identity(uin).await?;
                Ok(context)
            }
            .await;
            if let Err(Ok(mut c)) = tx.send(result) {
                c.close().await;
            }
        });
        rx.await.map_err(|_| Error {
            code: "SIGNING_HTTP_OUTCOME_UNKNOWN",
        })?
    }
    fn available(&self) -> Result<()> {
        check(self.journal.is_none(), "SIGNING_HTTP_OUTCOME_UNKNOWN")?;
        check(!self.failed && !self.id.is_empty(), "CONTEXT_FAILED")
    }
    async fn mutate(&mut self, path: String, input: Value) -> Result<Value> {
        self.failed = true;
        let request = LogicalRequest::with_commands(
            self.endpoint.clone(),
            path,
            input.clone(),
            self.progress["commands_rev"].as_str(),
        );
        self.endpoint
            .owners
            .lock()
            .unwrap()
            .insert(self.device.clone(), request.clone());
        self.journal = Some((request, input));
        self.receive().await
    }
    async fn receive(&mut self) -> Result<Value> {
        let (r, _) = self.journal.as_ref().ok_or(Error {
            code: "SIGNING_NO_RECONCILIATION",
        })?;
        let result = r.receipt().await;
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
        let (_, input) = self.journal.take().unwrap();
        let mut v = result?;
        if v["progress"].get("configured_commands").is_none()
            && let Some(revision) = v["progress"]["commands_rev"].as_str()
        {
            check(
                self.progress["commands_rev"] == revision,
                "SIGNING_RESPONSE_INVALID",
            )?;
            v["progress"]["configured_commands"] = self.progress["configured_commands"].clone();
        }
        self.apply(&input, &v)?;
        self.failed = false;
        Ok(v)
    }
    fn apply(&mut self, input: &Value, v: &Value) -> Result<()> {
        let op = input["op"].as_str().unwrap_or("sign");
        if op == "close" {
            check(v["closed"] == true, "SIGNING_RESPONSE_INVALID")?;
            self.id.clear();
            self.pending = None;
            self.endpoint.owners.lock().unwrap().remove(&self.device);
            return Ok(());
        }
        let p = &v["progress"];
        let identity_change = matches!(op, "identity" | "login_state")
            && input["uin"]
                != if self.uin == 0 {
                    json!("")
                } else {
                    json!(self.uin.to_string())
                };
        let generation = self
            .generation
            .checked_add(u64::from(identity_change))
            .ok_or(Error {
                code: "SIGNING_GENERATION_MISMATCH",
            })?;
        let connection = self
            .connection
            .checked_add(u64::from(op == "connection_reset"))
            .ok_or(Error {
                code: "SIGNING_GENERATION_MISMATCH",
            })?;
        check(
            number(p, "generation")? == generation
                && number(p, "connection_generation")? == connection,
            "SIGNING_GENERATION_MISMATCH",
        )?;
        check(
            p["closed"] == false
                && p["token_ready"].is_boolean()
                && p["security_ready"].is_boolean()
                && p["report_ready"].is_boolean()
                && p["short_mode"].as_u64().is_some_and(|n| n <= 2)
                && p["configured_commands"].as_array().is_some_and(|a| {
                    a.len() <= 4096
                        && a.iter()
                            .all(|c| c.as_str().is_some_and(core::sso::valid_command))
                }),
            "SIGNING_RESPONSE_INVALID",
        )?;
        if matches!(op, "identity" | "login_state" | "connection_reset") {
            if matches!(op, "identity" | "login_state") {
                check(
                    v["updated"] == true && number(v, "generation")? == generation,
                    "SIGNING_GENERATION_MISMATCH",
                )?;
                self.uin = input["uin"].as_str().unwrap_or("").parse().unwrap_or(0);
                if identity_change {
                    self.logged_in = false;
                }
                if op == "login_state" {
                    self.logged_in = input["logged_in"].as_bool().ok_or(Error {
                        code: "SIGNING_RESPONSE_INVALID",
                    })?;
                }
            } else {
                check(
                    number(v, "connection_generation")? == connection,
                    "SIGNING_GENERATION_MISMATCH",
                )?;
            }
            if identity_change || op == "connection_reset" {
                self.pending = None;
            }
            if identity_change || matches!(op, "connection_reset" | "login_state") {
                self.challenge = None;
            }
        }
        self.generation = generation;
        self.connection = connection;
        self.progress = p.clone();
        match op {
            "sign" => {
                check(
                    number(v, "generation")? == generation
                        && number(v, "connection_generation")? == connection
                        && v["seq"] == input["seq"]
                        && v.get("callback") == Some(&Value::Null),
                    "SIGNING_CALLBACK_BINDING",
                )?;
                self.signature(v, input["command"].as_str().unwrap(), false)?;
            }
            "next" | "report_next" => {
                check(v.get("request").is_some(), "SIGNING_RESPONSE_INVALID")?;
                if !v["request"].is_null() {
                    let r = &v["request"];
                    let kind = if op == "next" {
                        TaskKind::Security
                    } else {
                        TaskKind::Report
                    };
                    let command = r["command"].as_str().ok_or(Error {
                        code: "SIGNING_RESPONSE_INVALID",
                    })?;
                    check(
                        r["seq"] == input["seq"]
                            && number(r, "connection_generation")? == connection
                            && r["kind"]
                                == if kind == TaskKind::Security {
                                    "security"
                                } else {
                                    "report"
                                }
                            && r["handle"]
                                .as_str()
                                .is_some_and(|s| uuid::Uuid::parse_str(s).is_ok())
                            && (core::security::mac_channel_command(command)
                                || (kind == TaskKind::Report && command == core::security::REPORT)),
                        "SIGNING_CALLBACK_BINDING",
                    )?;
                    let signature = self.signature(r, command, true)?;
                    let body = data(r, "body", false)?;
                    self.pending = Some(Pending {
                        callback: json!({"handle":r["handle"],"binding":{"connection_generation":connection,"seq":input["seq"],"transport_uin":self.uin,"command":command}}),
                        generation,
                        kind: Some(kind),
                        delivery: Default::default(),
                        dispatched: false,
                        prepared_at: Instant::now(),
                        packet_digest: Some(packet_digest(command, &body, &signature)),
                    });
                    self.idle_delay = Duration::from_secs(5);
                } else {
                    self.idle_delay = (self.idle_delay * 2).min(Duration::from_secs(60));
                }
                self.poll_at = Instant::now() + self.idle_delay;
            }
            "complete" => {
                check(
                    v["authenticated"] == true && v["token_installed"].is_boolean(),
                    "SIGNING_RESPONSE_INVALID",
                )?;
                self.pending = None;
            }
            "security_failed" => {
                check(
                    v["retired"] == true && v["authenticated"] == false,
                    "SIGNING_RESPONSE_INVALID",
                )?;
                self.pending = None;
            }
            "report_complete" => {
                check(
                    v.get("business_accepted") == Some(&Value::Null)
                        && v["local_submitted"] == true
                        && ["host_success", "receive_success", "callback_success"]
                            .iter()
                            .all(|key| v.get(*key).is_some_and(|v| v.is_boolean() || v.is_null()))
                        && v.get("sso_ret_code").is_some_and(|v| {
                            v.is_null() || v.as_i64().is_some_and(|v| i32::try_from(v).is_ok())
                        })
                        && v.get("sso_reserve_status").is_some_and(|v| {
                            v.is_null()
                                || serde_json::from_value::<SsoReserveStatus>(v.clone()).is_ok()
                        })
                        && v["unknown"].is_boolean()
                        && v["authenticated"].is_boolean(),
                    "SIGNING_RESPONSE_INVALID",
                )?;
                self.pending = None;
            }
            _ => {}
        }
        if matches!(
            op,
            "complete" | "report_complete" | "identity" | "login_state"
        ) && (self.progress["security_ready"] == true || self.progress["report_ready"] == true)
        {
            self.poll_at = Instant::now();
        }
        if matches!(op, "identity" | "next" | "report_next" | "complete") {
            tracing::info!(
                operation = "mac-sdk-progress",
                action = op,
                profile = Profile::Mac.id(),
                generation = self.generation,
                connection_generation = self.connection,
                anonymous = self.uin == 0,
                token_ready = self.progress["token_ready"] == true,
                security_ready = self.progress["security_ready"] == true,
                report_ready = self.progress["report_ready"] == true,
                request_present = v.get("request").is_some_and(|r| !r.is_null()),
                token_installed = v.get("token_installed").and_then(|value| value.as_bool()),
                code = "MAC_SDK_PROGRESS"
            );
        }
        Ok(())
    }
    fn signature(&self, v: &Value, command: &str, task: bool) -> Result<Signature> {
        let sign = data(v, "sign", true)?;
        let token = data(v, "token", task)?;
        let extra = data(v, "extra", false)?;
        let short = MAC_SHORT.lines().any(|s| s == command);
        let mode = number(&self.progress, "short_mode")?;
        // Feature2 is evaluated by the SDK before short-mode selection.
        if !sign.is_empty() {
            check(!short || mode != 0, "MAC_SIGNATURE_BYPASS_UNSUPPORTED")?;
            core::profile::mac_signature::validate(
                &sign,
                if short && mode == 1 { 28 } else { 96 },
            )?;
        }
        Ok(Signature {
            sign_hex: hex::encode(sign),
            token_hex: hex::encode(token),
            extra_hex: hex::encode(extra),
        })
    }
    async fn action(&mut self, input: Value) -> Result<Value> {
        self.available()?;
        self.action_unchecked(input).await
    }
    async fn action_unchecked(&mut self, input: Value) -> Result<Value> {
        self.mutate(
            format!("/api/tong/macos/v1/contexts/{}/actions", self.id),
            input,
        )
        .await
    }
    pub async fn identity(&mut self, uin: u32) -> Result<()> {
        check(self.pending.is_none(), "SIGNING_PENDING_REQUEST")?;
        self.action(
            json!({"op":"identity","uin":if uin==0 {String::new()} else {uin.to_string()}}),
        )
        .await?;
        self.poll_at = Instant::now();
        Ok(())
    }
    pub async fn connected(&mut self) -> Result<()> {
        self.available()?;
        check(self.pending.is_none(), "SIGNING_PENDING_REQUEST")?;
        if self.attached {
            self.action(json!({"op":"connection_reset"})).await?;
        }
        self.attached = true;
        self.poll_at = Instant::now();
        Ok(())
    }
    pub async fn login_state(&mut self, logged_in: bool) -> Result<()> {
        check(!logged_in || self.uin > 0, "LOGIN_ACCOUNT_MISMATCH")?;
        self.action(json!({"op":"login_state","logged_in":logged_in,"uin":if self.uin==0 {String::new()} else {self.uin.to_string()}})).await?;
        Ok(())
    }
    pub async fn login_verified(&mut self) -> Result<()> {
        self.available()?;
        if !self.logged_in {
            self.login_state(true).await?;
        }
        Ok(())
    }
    pub fn needs_signature(&self, mode: u8, command: &str) -> Result<bool> {
        Ok(Profile::Mac.needs_signature(mode, command)?
            || self.progress["configured_commands"]
                .as_array()
                .is_some_and(|a| a.iter().any(|c| c == command)))
    }
    fn track_login(&mut self, command: &str, seq: u32) {
        self.pending = Some(Pending {
            callback: json!({"binding":{"connection_generation":self.connection,"seq":seq,"transport_uin":self.uin,"command":command}}),
            generation: self.generation,
            kind: None,
            delivery: Default::default(),
            dispatched: false,
            prepared_at: Instant::now(),
            packet_digest: None,
        });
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
        check(
            self.attached && self.pending.is_none(),
            "SIGNING_PENDING_REQUEST",
        )?;
        check(
            uin == self.uin && seq <= i32::MAX as u32 && body.len() <= 512 * 1024,
            "SIGNING_CALLBACK_BINDING",
        )?;
        let mut input = json!({"profile":Profile::Mac,"context_id":self.id,"generation":self.generation,
            "connection_generation":self.connection,"command":command,"seq":seq,"body":hex::encode(body)});
        let new_device = self.challenge == Some(PasswordChallenge::NewDevice);
        if command.starts_with("trpc.o3.") {
            let desktop = new_device && self.login_sms_nt;
            let mobile = self.challenge.is_some() && self.login_sms;
            let allowed = match (operation, command) {
                (Some("query_verify_method"), core::security::ESTABLISH)
                | (Some("check_verify_type"), core::security::ACCESS) => desktop,
                (Some("query_verify_list"), core::security::ESTABLISH)
                | (Some("submit_verify_uin"), core::security::ACCESS) => mobile,
                (Some("get_security_sms" | "check_security_sms"), core::security::ACCESS) => {
                    desktop || mobile
                }
                _ => false,
            };
            check(
                allowed && !self.logged_in && uin > 0,
                "SSO_LIFECYCLE_COMMAND",
            )?;
            input["operation"] = json!(operation);
        } else if let Some(op) = operation {
            check(
                matches!(
                    (op, command),
                    ("qr_fetch" | "qr_poll", "wtlogin.trans_emp")
                        | ("a1", "wtlogin.login")
                        | ("key_exchange", core::login::easy::KEY_EXCHANGE)
                        | ("easy_login", core::login::easy::EASY_LOGIN)
                        | ("device_login", core::login::easy::UNUSUAL_LOGIN)
                        | (
                            "password" | "captcha_continue",
                            core::login::password::PASSWORD
                        )
                        | ("new_device", core::login::password::NEW_DEVICE)
                ) || (new_device
                    && self.login_sms
                    && matches!(
                        (op, command),
                        ("get_salt_list", core::login::password::SALT_LIST)
                            | ("auth_new_device", core::login::password::AUTH_NEW_DEVICE)
                    )),
                "MAC_LOGIN_ENTRY_UNSUPPORTED",
            )?;
        }
        let v = self.mutate("/api/sign/request".into(), input).await?;
        let signature = self.signature(&v, command, false)?;
        if operation.is_some() {
            self.track_login(command, seq);
        }
        Ok(signature)
    }
    pub fn login_write_state(&self) -> Result<crate::transport::WriteState> {
        let p = self.pending.as_ref().ok_or(Error {
            code: "SIGNING_PENDING_REQUEST",
        })?;
        check(p.kind.is_none(), "SIGNING_CALLBACK_BINDING")?;
        Ok(p.delivery.clone())
    }
    pub fn validate_login(&self, seq: u32, command: &str) -> Result<()> {
        self.available()?;
        let p = self.pending.as_ref().ok_or(Error {
            code: "SIGNING_PENDING_REQUEST",
        })?;
        check(
            p.kind.is_none()
                && !p.dispatched
                && p.generation == self.generation
                && p.callback["binding"]["seq"] == seq
                && p.callback["binding"]["command"] == command,
            "SIGNING_CALLBACK_BINDING",
        )
    }
    pub async fn login_dispatched(&mut self) -> Result<()> {
        let p = self.pending.as_mut().ok_or(Error {
            code: "SIGNING_PENDING_REQUEST",
        })?;
        check(p.delivery.written(), "SIGNING_NOT_DISPATCHED")?;
        p.dispatched = true;
        Ok(())
    }
    pub async fn login_completed(&mut self, outcome: Value) -> Result<()> {
        let p = self.pending.as_ref().ok_or(Error {
            code: "SIGNING_PENDING_REQUEST",
        })?;
        check(p.kind.is_none() && p.dispatched, "SIGNING_NOT_DISPATCHED")?;
        if p.callback["binding"]["command"] == core::login::password::PASSWORD
            && outcome["kind"] == "challenge"
        {
            self.challenge = match outcome["challenge"]["kind"].as_str() {
                Some("new_device") => Some(PasswordChallenge::NewDevice),
                Some("account_protection") => Some(PasswordChallenge::AccountProtection),
                _ => None,
            };
        } else if !matches!(
            outcome["kind"].as_str(),
            Some("verification_progress" | "salt_list")
        ) {
            self.challenge = None;
        }
        self.pending = None;
        if let Some(uin) = outcome["uin"].as_u64() {
            check(uin > 0 && uin <= u32::MAX as u64, "LOGIN_ACCOUNT_MISMATCH")?;
            self.identity(uin as u32).await?;
        }
        if outcome["kind"] == "succeeded" {
            self.login_state(true).await?;
        }
        Ok(())
    }
    pub fn task_ready(&self) -> bool {
        !self.failed
            && self.journal.is_none()
            && self.pending.is_none()
            && self.attached
            && self.tasks.ready(Instant::now() >= self.poll_at)
    }
    pub fn token_ready(&self) -> bool {
        self.available().is_ok() && self.attached && self.progress["token_ready"] == true
    }
    pub async fn next(&mut self, seq: u32) -> Result<Option<Packet>> {
        self.available()?;
        if !self.task_ready() {
            return Ok(None);
        }
        check(seq <= i32::MAX as u32, "SIGNING_REQUEST_LIMIT")?;
        // Alternate bounded pulls; progress is only a hint. Security retains priority when due.
        let fallback = if self.report_next && self.progress["security_ready"] != true {
            TaskKind::Report
        } else {
            TaskKind::Security
        };
        let Some(kind) = self.tasks.take(Instant::now() >= self.poll_at, fallback) else {
            return Ok(None);
        };
        let report = kind == TaskKind::Report;
        self.report_next = !report;
        let v = self
            .action(json!({"op":if report {"report_next"} else {"next"},"seq":seq}))
            .await?;
        if v["request"].is_null() {
            return Ok(None);
        }
        let r = &v["request"];
        let p = self.pending.as_ref().unwrap();
        Ok(Some(Packet {
            command: r["command"].as_str().unwrap().into(),
            body: data(r, "body", false)?,
            signature: self.signature(r, r["command"].as_str().unwrap(), true)?,
            callback: p.callback.clone(),
            kind: p.kind.unwrap(),
            generation: self.generation,
            delivery: p.delivery.clone(),
        }))
    }
    pub fn validate_packet(&self, p: &Packet) -> Result<()> {
        self.available()?;
        check(
            self.pending
                .as_ref()
                .is_none_or(|q| q.prepared_at.elapsed() < Duration::from_secs(60)),
            "SIGNING_HANDLE_EXPIRED",
        )?;
        check(
            self.pending.as_ref().is_some_and(|q| {
                q.callback == p.callback
                    && q.generation == p.generation
                    && q.generation == self.generation
                    && q.kind == Some(p.kind)
                    && p.callback["binding"]["command"] == p.command
                    && q.packet_digest == Some(packet_digest(&p.command, &p.body, &p.signature))
                    && p.callback["binding"]["connection_generation"] == self.connection
            }),
            "SIGNING_CALLBACK_BINDING",
        )
    }
    pub async fn dispatched(&mut self, p: &Packet) -> Result<()> {
        self.validate_packet(p)?;
        check(p.delivery.written(), "SIGNING_NOT_DISPATCHED")?;
        self.pending.as_mut().unwrap().dispatched = true;
        Ok(())
    }
    pub async fn submit(&mut self, p: &Packet, r: &core::sso::Response) -> Result<()> {
        self.validate_packet(p)?;
        check(
            self.pending.as_ref().unwrap().dispatched
                && r.sequence as u64 == number(&p.callback["binding"], "seq")?
                && r.command == p.command
                && r.uin == self.uin.to_string()
                && r.protocol == 12
                && matches!(r.encryption, 1 | 2),
            "SIGNING_CALLBACK_BINDING",
        )?;
        let reserve = reserve_status(r)?;
        let received = r.return_code == 0 && reserve.is_none_or(|s| s.field1 == 0 && s.field2 == 0);
        check(
            !received || (r.error_message.is_empty() && r.error_trailer.is_empty()),
            "SIGNING_RESPONSE_INVALID",
        )?;
        // A received TCP response has no host transport error. Keep SSO and
        // reserve status separate so Tong.sign can compute receive_success.
        let mut outcome = json!({"kind":"response","host_status":0,"host_reason":0,"sso_ret_code":r.return_code,"sso_reserve_status":reserve,"response":hex::encode(&r.body)});
        let action = match p.kind {
            TaskKind::Report => {
                json!({"op":"report_complete","handle":p.callback["handle"],"outcome":outcome})
            }
            TaskKind::Security if !received => {
                outcome["response"] = json!("");
                json!({"op":"security_failed","handle":p.callback["handle"],"outcome":outcome})
            }
            TaskKind::Security => {
                json!({"op":"complete","handle":p.callback["handle"],"response":hex::encode(&r.body)})
            }
        };
        self.action(action).await?;
        check(
            p.kind != TaskKind::Security || received,
            "SECURITY_HOST_REJECTED",
        )
    }
    pub async fn reconcile(&mut self) -> Result<()> {
        if self.journal.is_some() {
            self.receive().await?;
        }
        self.failed = true;
        Ok(())
    }
    pub async fn unresolved(&mut self) -> Result<()> {
        let http = self.journal.is_some();
        if http {
            self.receive().await?;
        }
        if let Some(p) = &self.pending {
            if let Some(kind) = p.kind {
                let action = json!({"op":if kind==TaskKind::Report {"report_complete"} else {"security_failed"},"handle":p.callback["handle"],"outcome":{"kind":"unknown"}});
                self.action_unchecked(action).await?;
            } else {
                self.failed = true;
            }
        }
        if http {
            self.failed = true;
        }
        Ok(())
    }
    pub async fn close(&mut self) -> Result<()> {
        if self.id.is_empty() {
            return Ok(());
        }
        if self.journal.is_some() {
            let result = self.receive().await;
            if self.journal.is_some() {
                result?;
            }
        }
        if self.id.is_empty() {
            return Ok(());
        }
        // close is the quota-independent exit; it fences any task the unknown receipt could not retire.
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
        if let Some((request, _)) = &self.journal {
            let _ = request.receipt().await;
        }
        self.journal = None;
        self.id.clear();
        self.pending = None;
        self.endpoint.owners.lock().unwrap().remove(&self.device);
    }
    pub async fn close_for_recovery(&mut self) -> Result<()> {
        if let Some((request, _)) = &self.journal {
            request.retry_receipt(&self.endpoint).await;
        }
        match self.close().await {
            Err(e) if e.code == "SIGNING_CONTEXT_EXPIRED" => self.forget_after_restart().await,
            result => result?,
        }
        Ok(())
    }
}
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SsoReserveStatus {
    field1: i32,
    field2: i32,
}
fn reserve_status(r: &core::sso::Response) -> Result<Option<SsoReserveStatus>> {
    let fields = core::codec::decode(&r.reserve, 1000)?;
    let status = core::codec::blob(&fields, 22)?
        .map(|b| core::codec::decode(b, 32))
        .transpose()?;
    status
        .map(|status| {
            let signed = |tag| -> Result<i32> {
                let raw = core::codec::scalar(&status, tag)?.unwrap_or(0);
                check(
                    raw <= u32::MAX as u64 || raw >= 0xffffffff80000000,
                    "SIGNING_RESPONSE_INVALID",
                )?;
                Ok(raw as u32 as i32)
            };
            Ok(SsoReserveStatus {
                field1: signed(1)?,
                field2: signed(2)?,
            })
        })
        .transpose()
}
fn packet_digest(command: &str, body: &[u8], signature: &Signature) -> [u8; 32] {
    Sha256::digest(
        serde_json::to_vec(&json!([command, hex::encode(body), signature])).expect("fixed tuple"),
    )
    .into()
}
#[cfg(test)]
#[path = "macos_tests.rs"]
mod tests;
