//! Signing transport only: no QQ tickets, D2 keys or TCP connection are sent here.
use crate::core::{self, Error, Result, check, signing::Signature};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;
mod macos;
mod presence;
mod tong;
pub(crate) use presence::Presence;

pub(crate) fn recoverable(code: &str) -> bool {
    matches!(
        code,
        "SIGNING_CONTEXT_EXPIRED" | "SIGNING_SERVER_DISCONNECTED" | "SIGNING_HTTP_OUTCOME_UNKNOWN"
    )
}

pub(crate) fn authorization_denied(code: &str) -> bool {
    matches!(
        code,
        "SIGNING_UNAUTHORIZED"
            | "SIGNING_ACCOUNT_REVOKED"
            | "SIGNING_QUOTA_REQUIRED"
            | "SIGNING_QUOTA_EXCEEDED"
            | "SIGNING_IDENTITY_REQUIRED"
    )
}

/// Shared `/healthz` poller: one background task per `Endpoint` family,
/// however many accounts subscribe. The latest poll result (or its error)
/// is broadcast over a watch channel; `None` means no poll has completed
/// since the task started.
#[derive(Default)]
struct BootWatcher {
    // The slot keeps one receiver so late subscribers can clone it; the
    // task exits once that is the only receiver left.
    slot: std::sync::Mutex<Option<(u64, tokio::sync::watch::Receiver<Option<Result<String>>>)>>,
    next_id: std::sync::atomic::AtomicU64,
}

#[derive(Clone)]
pub struct Endpoint {
    http: reqwest::Client,
    url: String,
    token: Zeroizing<String>,
    events: Option<crate::Events>,
    presence: std::sync::Arc<presence::Client>,
    boot_watcher: std::sync::Arc<BootWatcher>,
    // Keep the last immutable request for each live/unresolved device across waiter/owner drops.
    owners: std::sync::Arc<
        std::sync::Mutex<
            std::collections::HashMap<String, std::sync::Arc<tong::http::LogicalRequest>>,
        >,
    >,
}
impl Endpoint {
    /// Settle a creation whose HTTP response was lost before an owner existed.
    /// Never remove a live owner's lease or issue another creation blindly.
    pub(crate) async fn settle_creation(&self, device: &crate::device::Device) -> Result<()> {
        let label = device
            .sdk_device_label
            .as_deref()
            .unwrap_or(&device.device_id);
        let request = self.owners.lock().unwrap().get(label).cloned();
        let Some(request) = request else {
            return Ok(());
        };
        if request.is_close() {
            request.retry_receipt(self).await;
            match request.receipt().await {
                Ok(_) => {}
                Err(e) if e.code == "SIGNING_CONTEXT_EXPIRED" => {}
                Err(e) => return Err(e),
            }
            self.owners.lock().unwrap().remove(label);
            return Ok(());
        }
        let path = request.path.as_str();
        check(
            matches!(
                path,
                "/api/tong/v1/contexts" | "/api/tong/macos/v1/contexts"
            ),
            "SIGNING_OWNER_UNRESOLVED",
        )?;
        request.retry_receipt(self).await;
        let created = request.receipt().await?;
        let id = created["context_id"]
            .as_str()
            .filter(|id| uuid::Uuid::parse_str(id).is_ok())
            .ok_or(Error {
                code: "SIGNING_RESPONSE_INVALID",
            })?;
        let body = if path == "/api/tong/v1/contexts" {
            json!({"generation":created["generation"],"action":{"op":"close"}})
        } else {
            json!({"op":"close"})
        };
        // Keep this close receipt in the ledger too, including across cancellation.
        let close =
            tong::http::LogicalRequest::start(self.clone(), format!("{path}/{id}/actions"), body);
        self.owners
            .lock()
            .unwrap()
            .insert(label.to_owned(), close.clone());
        match close.receipt().await {
            Ok(_) => {}
            Err(e) if e.code == "SIGNING_CONTEXT_EXPIRED" => {}
            Err(e) => return Err(e),
        }
        self.owners.lock().unwrap().remove(label);
        Ok(())
    }
    pub(crate) async fn boot_id(&self) -> Result<String> {
        let value = tong::http::send(self, reqwest::Method::GET, "/healthz", None, 1).await?;
        value["boot_id"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 128)
            .map(str::to_owned)
            .ok_or(Error {
                code: "SIGNING_RESPONSE_INVALID",
            })
    }
    /// Subscribe to the shared `/healthz` poller, starting it on first use.
    /// One task polls every 15 seconds for all clones of this endpoint and
    /// broadcasts each result, errors included, so subscribers fail exactly
    /// as they did polling on their own. The returned receiver starts with
    /// the current value marked seen: subscribers react to polls that
    /// complete after they subscribe, first one within 15 seconds.
    /// If `changed()` reports the sender dropped (poller exited because
    /// the last other subscriber left), call again to restart it.
    pub(crate) fn watch_boot_id(&self) -> tokio::sync::watch::Receiver<Option<Result<String>>> {
        self.watch_boot_id_every(Duration::from_secs(15))
    }
    fn watch_boot_id_every(
        &self,
        interval: Duration,
    ) -> tokio::sync::watch::Receiver<Option<Result<String>>> {
        let mut slot = self.boot_watcher.slot.lock().unwrap();
        if let Some((_, receiver)) = slot.as_ref() {
            // `has_changed` errs once the polling task has exited.
            if receiver.has_changed().is_ok() {
                let mut receiver = receiver.clone();
                receiver.borrow_and_update();
                return receiver;
            }
        }
        let (sender, receiver) = tokio::sync::watch::channel(None);
        let id = self
            .boot_watcher
            .next_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        *slot = Some((id, receiver.clone()));
        drop(slot);
        // The task must not keep this endpoint family alive: it holds a
        // weak watcher reference plus a probe endpoint with its own empty
        // watcher, so once every real clone is dropped the next tick sees
        // the weak reference dead and exits instead of polling forever.
        let watcher = std::sync::Arc::downgrade(&self.boot_watcher);
        let mut probe = self.clone();
        probe.boot_watcher = Default::default();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(interval).await;
                let Some(watcher) = watcher.upgrade() else {
                    return;
                };
                // Only the slot's receiver remains: nobody is watching.
                // Clear the slot so the next subscriber starts a fresh
                // poller; a subscriber racing this exit sees the sender
                // drop and re-subscribes.
                if sender.receiver_count() <= 1 {
                    let mut slot = watcher.slot.lock().unwrap();
                    if slot.as_ref().is_some_and(|(slot_id, _)| *slot_id == id) {
                        *slot = None;
                    }
                    return;
                }
                drop(watcher);
                // Send unconditionally, even when unchanged, so every
                // subscriber re-checks against its own boot_id each poll.
                let _ = sender.send(Some(probe.boot_id().await));
            }
        });
        let mut receiver = receiver;
        receiver.borrow_and_update();
        receiver
    }
    pub fn new_tong(url: &str, token: &str) -> Result<Self> {
        let u = reqwest::Url::parse(url).map_err(|_| Error {
            code: "CONNECTION_URL_INVALID",
        })?;
        check(
            matches!(u.scheme(), "http" | "https")
                && u.host_str().is_some()
                && u.username().is_empty()
                && u.password().is_none()
                && u.query().is_none()
                && u.fragment().is_none()
                && u.path() == "/",
            "CONNECTION_URL_INVALID",
        )?;
        check(
            (4..=256).contains(&token.len()) && token.bytes().all(|b| (33..=126).contains(&b)),
            "CREDENTIAL_INVALID",
        )?;
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(20))
            .pool_max_idle_per_host(4)
            .pool_idle_timeout(Duration::from_secs(15))
            .build()
            .map_err(|_| Error {
                code: "HTTP_INIT_FAILED",
            })?;
        Ok(Self {
            http,
            url: u.as_str().trim_end_matches('/').into(),
            token: Zeroizing::new(token.into()),
            events: None,
            presence: Default::default(),
            boot_watcher: Default::default(),
            owners: Default::default(),
        })
    }
    pub(crate) fn use_presence_store(&self, store: &crate::store::Store) {
        self.presence.use_store(store);
    }
    pub(crate) fn with_events(mut self, events: crate::Events) -> Self {
        self.events = Some(events);
        self
    }
    pub async fn capabilities(&self, _id: &str) -> Result<Value> {
        let value = tong::capabilities(self).await?;
        tong_capabilities(&value)
    }
    pub async fn capabilities_for(&self, profile: core::profile::Profile) -> Result<Value> {
        let mut caps = self.capabilities("").await?;
        let selected = caps["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["profile"] == profile.id())
            .unwrap()
            .clone();
        check(selected["available"] == true, "SIGN_PROFILE_UNAVAILABLE")?;
        caps["profile"] = json!(profile);
        caps["transport"] = selected["transport"].clone();
        if profile == core::profile::Profile::Mac {
            caps["deviceTemplate"] = json!({"protocolOs":"Mac","osVersion":"22.6.0"});
        }
        Ok(caps)
    }
    pub fn transport_path(&self) -> &'static str {
        "/api/tong/v1/contexts"
    }
    pub async fn open(&self, device: &crate::device::Device, uin: &str) -> Result<Context> {
        device.validate()?;
        check(uin == "0", "TONG_SIGN_FRESH_QR_REQUIRED")?;
        if device.profile == core::profile::Profile::Mac.id() {
            return macos::Owner::open(self.clone(), device, 0).await;
        }
        tong::Owner::open(self.clone(), &device.device_id, None).await
    }
    pub(crate) async fn open_easy(
        &self,
        device: &crate::device::Device,
        uin: u32,
    ) -> Result<Context> {
        device.validate()?;
        if device.profile == core::profile::Profile::Mac.id() {
            return macos::Owner::open(self.clone(), device, uin).await;
        }
        tong::Owner::open(self.clone(), &device.device_id, Some(uin)).await
    }
    pub(crate) async fn open_password(
        &self,
        device: &crate::device::Device,
        uin: u32,
    ) -> Result<Context> {
        device.validate()?;
        check(uin > 0, "LOGIN_ACCOUNT_MISMATCH")?;
        if device.profile == core::profile::Profile::Mac.id() {
            return macos::Owner::open_password(self.clone(), device, uin).await;
        }
        tong::Owner::open_password(self.clone(), &device.device_id, uin).await
    }
    pub(crate) async fn open_mac_qr_renewal(
        &self,
        device: &crate::device::Device,
        uin: u32,
    ) -> Result<Context> {
        device.validate()?;
        check(
            device.profile == core::profile::Profile::Mac.id() && uin > 0,
            "SESSION_BINDING_MISMATCH",
        )?;
        macos::Owner::open(self.clone(), device, uin).await
    }
    /// Open an unverified saved-ticket owner. The Linux SDK remains anonymous
    /// until the host attests matching registration and D2 heartbeat replies.
    pub(crate) async fn open_saved(
        &self,
        device: &crate::device::Device,
        uin: u32,
    ) -> Result<Context> {
        device.validate()?;
        check(uin > 0, "SESSION_BINDING_MISMATCH")?;
        if device.profile == core::profile::Profile::Mac.id() {
            return macos::Owner::open(self.clone(), device, uin).await;
        }
        let caps = tong::capabilities(self).await?;
        check(
            caps["profiles"].as_array().is_some_and(|profiles| {
                profiles.iter().any(|p| {
                    p["profile"] == core::PROFILE
                        && p["full_lifecycle"] == true
                        && p["session_recovery"]["revision"] == 1
                        && p["session_recovery"]["verification"] == "host-d2-register-heartbeat"
                })
            }),
            "SIGN_RECOVERY_UNSUPPORTED",
        )?;
        tong::Owner::open_saved(self.clone(), &device.device_id, uin).await
    }
}

fn tong_capabilities(value: &Value) -> Result<Value> {
    let mut profiles = Vec::new();
    for p in [core::profile::Profile::Linux, core::profile::Profile::Mac] {
        let path = if p == core::profile::Profile::Linux {
            "/api/tong/v1/contexts"
        } else {
            "/api/tong/macos/v1/contexts"
        };
        let remote = value["profiles"]
            .as_array()
            .and_then(|a| a.iter().find(|v| v["profile"] == p.id()));
        let available = remote.is_some_and(|v| {
            v["cold_signing"] == true
                && v["full_lifecycle"] == true
                && v["transport"] == path
                && (p == core::profile::Profile::Linux || v["policy"] == "macos-fixed-no-hit-v1")
        });
        profiles.push(json!({"profile":p,"version":p.version(),"available":available,"transport":path,"clientImplemented":true,"reason":if available {Value::Null} else {json!("SIGN_PROFILE_UNAVAILABLE")}}));
    }
    check(
        profiles.iter().any(|p| p["available"] == true),
        "SIGN_PROFILE_UNAVAILABLE",
    )?;
    let os = std::env::var("TONG_BOT_DEVICE_OS_VERSION")
        .ok()
        .or_else(|| {
            std::fs::read_to_string("/proc/sys/kernel/osrelease")
                .ok()
                .map(|s| s.trim().to_owned())
        })
        .unwrap_or_else(|| "6.8.0".into());
    Ok(
        json!({"role":"signing-service","profile":core::PROFILE,"profiles":profiles,"transport":"/api/tong/v1/contexts","deviceTemplate":{"protocolOs":"Linux","osVersion":os},"source":value}),
    )
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskKind {
    Security,
    Report,
}
pub struct Packet {
    pub command: String,
    pub body: Vec<u8>,
    pub signature: Signature,
    callback: Value,
    pub kind: TaskKind,
    generation: u64,
    pub(crate) delivery: crate::transport::WriteState,
}
pub struct Context {
    endpoint: Endpoint,
    pub(crate) boot_id: String,
    saved_unverified: bool,
    socket: Option<uuid::Uuid>,
    // None means closed; there is no alternate signing transport.
    owner: Option<tong::Owner>,
    mac: Option<macos::Owner>,
}
impl Context {
    pub(crate) fn supports_login_sms(&self) -> bool {
        self.owner.as_ref().is_some_and(|owner| owner.login_sms)
            || self.mac.as_ref().is_some_and(|owner| owner.login_sms)
    }
    pub(crate) fn supports_nt_sms(&self) -> bool {
        self.owner.as_ref().is_some_and(|owner| owner.login_sms_nt)
            || self.mac.as_ref().is_some_and(|owner| owner.login_sms_nt)
    }
    pub(crate) fn needs_recovery(&self) -> bool {
        self.saved_unverified && self.owner.is_some()
    }
    pub(crate) fn recovery_error(&self) -> Option<&'static str> {
        self.owner
            .as_ref()
            .and_then(|o| o.recovery_error)
            .or_else(|| self.mac.as_ref().and_then(|o| o.recovery_error))
    }
    /// Called only after the QQ connection and all its consumers have stopped.
    /// A new boot fences old callbacks; otherwise close the old owner first.
    pub(crate) async fn retire_for_recovery(&mut self) -> Result<()> {
        let boot = self.endpoint.boot_id().await?;
        if boot != self.boot_id {
            if let Some(owner) = &mut self.owner {
                owner.forget_after_restart().await;
            }
            if let Some(owner) = &mut self.mac {
                owner.forget_after_restart().await;
            }
        } else {
            if let Some(owner) = &mut self.owner {
                owner.close_for_recovery().await?;
            }
            if let Some(owner) = &mut self.mac {
                owner.close_for_recovery().await?;
            }
        }
        self.owner = None;
        self.mac = None;
        Ok(())
    }
    pub(crate) async fn begin_recovery(
        &mut self,
        conn: &crate::transport::Connection,
        uid: &str,
        registration: u32,
        heartbeat: u32,
    ) -> Result<Value> {
        check(
            self.socket == Some(conn.identity()) && !conn.cancelled().is_cancelled(),
            "SIGNING_CONNECTION_MISMATCH",
        )?;
        self.owner()?
            .begin_recovery(uid, registration, heartbeat)
            .await
    }
    pub(crate) async fn verify_recovery(
        &mut self,
        conn: &crate::transport::Connection,
        proof: Value,
    ) -> Result<()> {
        check(
            self.socket == Some(conn.identity()) && !conn.cancelled().is_cancelled(),
            "SIGNING_CONNECTION_MISMATCH",
        )?;
        self.owner()?.verify_recovery(proof).await?;
        self.saved_unverified = false;
        Ok(())
    }
    /// Writes each prepared QQ packet once; dispatch is driven by actual TCP writes.
    #[allow(clippy::too_many_arguments)]
    pub async fn exchange_signed(
        &mut self,
        conn: &crate::transport::Connection,
        packet: Option<&Packet>,
        seq: u32,
        command: &str,
        frame: Vec<u8>,
        deadline: Duration,
        cancel: &CancellationToken,
    ) -> std::result::Result<core::sso::Response, crate::transport::RequestError> {
        use crate::transport::{Delivery, RequestError};
        let fail = |e: Error| RequestError {
            code: e.code,
            delivery: Delivery::NotSent,
        };
        check(
            self.socket == Some(conn.identity()),
            "SIGNING_CONNECTION_MISMATCH",
        )
        .map_err(fail)?;
        let delivery = if let Some(p) = packet {
            if let Some(mac) = &self.mac {
                mac.validate_packet(p).map_err(fail)?;
            } else {
                self.owner()
                    .map_err(fail)?
                    .validate_packet(p)
                    .map_err(fail)?;
            }
            check(
                p.callback["binding"]["seq"] == seq && p.command == command,
                "SIGNING_CALLBACK_BINDING",
            )
            .map_err(fail)?;
            p.delivery.clone()
        } else {
            if let Some(mac) = &self.mac {
                mac.validate_login(seq, command).map_err(fail)?;
            } else {
                self.owner()
                    .map_err(fail)?
                    .validate_login(seq, command)
                    .map_err(fail)?;
            }
            self.login_write_state().map_err(fail)?
        };
        let exchange = conn.exchange_tracked(seq, command, frame, deadline, cancel, &delivery);
        tokio::pin!(exchange);
        let result = tokio::select! {
            biased;
            _ = delivery.wait() => {
                let receipt = async {
                    match packet { Some(p) => self.dispatched(p).await, None => self.login_dispatched().await }
                };
                let (receipt, result) = tokio::join!(receipt, &mut exchange);
                receipt.map_err(|e| RequestError { code: e.code, delivery: Delivery::Unknown })?;
                result
            }
            result = &mut exchange => {
                if delivery.written() {
                    match packet { Some(p) => self.dispatched(p).await, None => self.login_dispatched().await }
                        .map_err(|e| RequestError { code: e.code, delivery: Delivery::Unknown })?;
                }
                result
            }
        };
        if result.is_err() {
            self.unresolved().await.map_err(|e| RequestError {
                code: e.code,
                delivery: if delivery.written() {
                    Delivery::Unknown
                } else {
                    Delivery::NotSent
                },
            })?;
        }
        result
    }
    fn owner(&mut self) -> Result<&mut tong::Owner> {
        self.owner.as_mut().ok_or(Error {
            code: "CONTEXT_CLOSED",
        })
    }
    pub async fn connected(&mut self, conn: &crate::transport::Connection) -> Result<()> {
        check(
            self.socket != Some(conn.identity()) && !conn.cancelled().is_cancelled(),
            "SIGNING_CONNECTION_MISMATCH",
        )?;
        if let Some(mac) = &mut self.mac {
            mac.connected().await?;
        } else {
            self.owner()?.connected().await?;
        }
        self.socket = Some(conn.identity());
        Ok(())
    }
    pub(crate) fn transport_uin(&mut self) -> Result<u32> {
        if let Some(mac) = &self.mac {
            return Ok(mac.uin);
        }
        Ok(self.owner()?.uin)
    }
    pub async fn sign_login(
        &mut self,
        operation: &str,
        uin: u32,
        command: &str,
        body: &[u8],
        sequence: u32,
        id: &str,
    ) -> Result<Signature> {
        let result = if let Some(mac) = &mut self.mac {
            mac.sign(Some(operation), uin, command, body, sequence)
                .await
        } else {
            self.owner()?
                .sign(Some(operation), uin, command, body, sequence)
                .await
        };
        if let Some(events) = &self.endpoint.events {
            events.signature_result(id, result.as_ref().err().map(|e| e.code));
        }
        result
    }
    pub async fn login_dispatched(&mut self) -> Result<()> {
        if let Some(mac) = &mut self.mac {
            return mac.login_dispatched().await;
        }
        self.owner()?.login_dispatched().await
    }
    pub(crate) async fn begin_captcha(&mut self) -> Result<Option<String>> {
        if self.is_mac() {
            return Ok(None);
        }
        self.owner()?.begin_captcha().await.map(Some)
    }
    pub(crate) async fn restart_password(&mut self) -> Result<()> {
        if self.is_mac() {
            return Ok(());
        }
        self.owner()?.restart_password().await
    }
    pub(crate) async fn verification_action(
        &mut self,
        op: &str,
        id: &str,
        outcome: Option<&str>,
    ) -> Result<()> {
        self.owner()?.verification_action(op, id, outcome).await
    }
    pub(crate) fn login_write_state(&mut self) -> Result<crate::transport::WriteState> {
        if let Some(mac) = &self.mac {
            return mac.login_write_state();
        }
        self.owner()?.login_write_state()
    }
    /// Reconcile an abandoned HTTP operation without granting QQ dispatch permission.
    pub async fn reconcile(&mut self) -> Result<()> {
        if let Some(mac) = &mut self.mac {
            return mac.reconcile().await;
        }
        self.owner()?.reconcile().await
    }
    pub async fn unresolved(&mut self) -> Result<()> {
        if let Some(mac) = &mut self.mac {
            return mac.unresolved().await;
        }
        self.owner()?.unresolved().await
    }
    pub async fn login_completed(&mut self, outcome: Value) -> Result<()> {
        if let Some(mac) = &mut self.mac {
            return mac.login_completed(outcome).await;
        }
        self.owner()?.login_completed(outcome).await
    }
    pub async fn initialize_account(&mut self) -> Result<()> {
        if self.mac.is_some() {
            return Ok(());
        }
        self.owner()?.initialize_account().await
    }
    /// Saved tickets count as a Mac login observation only after D2 verification.
    pub(crate) async fn mac_login_verified(&mut self) -> Result<()> {
        if let Some(mac) = &mut self.mac {
            mac.login_verified().await?;
        }
        Ok(())
    }
    pub async fn sign(
        &mut self,
        command: &str,
        body: &[u8],
        sequence: u32,
        id: &str,
    ) -> Result<Signature> {
        let result = if let Some(mac) = &mut self.mac {
            mac.sign(None, mac.uin, command, body, sequence).await
        } else {
            let owner = self.owner()?;
            owner.sign(None, owner.uin, command, body, sequence).await
        };
        if let Some(events) = &self.endpoint.events {
            events.signature_result(id, result.as_ref().err().map(|e| e.code));
        }
        result
    }
    pub async fn next(&mut self, sequence: u32) -> Result<Option<Packet>> {
        if let Some(mac) = &mut self.mac {
            return mac.next(sequence).await;
        }
        self.owner()?.next(sequence).await
    }
    pub async fn dispatched(&mut self, p: &Packet) -> Result<()> {
        if let Some(mac) = &mut self.mac {
            return mac.dispatched(p).await;
        }
        self.owner()?.dispatched(p).await
    }
    pub async fn submit(&mut self, p: &Packet, response: &core::sso::Response) -> Result<()> {
        if let Some(mac) = &mut self.mac {
            return mac.submit(p, response).await;
        }
        self.owner()?.submit(p, response).await
    }
    pub fn task_ready(&self) -> bool {
        self.mac.as_ref().is_some_and(|owner| owner.task_ready())
            || self.owner.as_ref().is_some_and(|owner| owner.task_ready())
    }
    pub fn mac_guid(&self) -> Option<&str> {
        self.mac.as_ref().map(|m| m.guid.as_str())
    }
    pub fn is_mac(&self) -> bool {
        self.mac.is_some()
    }
    pub fn token_ready(&self) -> bool {
        self.mac.as_ref().is_some_and(|m| m.token_ready())
            || self.owner.as_ref().is_some_and(|o| {
                !o.failed && core::clock_micros().is_ok_and(|n| o.token_expiry > n / 1_000_000)
            })
    }
    pub fn needs_signature(&self, mode: u8, command: &str) -> Result<bool> {
        if let Some(mac) = &self.mac {
            mac.needs_signature(mode, command)
        } else {
            core::sso::needs_signature(mode, command)
        }
    }
    pub fn fail(&mut self) {
        if let Some(mac) = &mut self.mac {
            mac.failed = true;
        }
        if let Some(owner) = self.owner.as_mut() {
            owner.failed = true;
        }
    }
    pub async fn close(&mut self) {
        if let Some(mac) = &mut self.mac {
            match mac.close().await {
                Ok(()) => self.mac = None,
                Err(e) => tracing::warn!(operation = "sign-close", code = e.code),
            }
        }
        if let Some(owner) = self.owner.as_mut() {
            match owner.close().await {
                Ok(()) => {
                    self.owner = None;
                }
                Err(e) => tracing::warn!(operation = "sign-close", code = e.code),
            }
        }
    }
}
impl Drop for Context {
    fn drop(&mut self) {
        if let Some(mut mac) = self.mac.take()
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            rt.spawn(async move {
                if let Err(e) = mac.close().await {
                    tracing::warn!(operation = "sign-close", code = e.code);
                }
            });
        }
        if let Some(mut owner) = self.owner.take()
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            rt.spawn(async move {
                if let Err(e) = owner.close().await {
                    tracing::warn!(operation = "sign-close", code = e.code);
                }
            });
        }
    }
}
pub async fn cancellable<T>(
    cancel: &CancellationToken,
    future: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    tokio::select! {biased;_=cancel.cancelled()=>Err(Error{code:"ABORTED"}),value=future=>value}
}

#[cfg(test)]
mod capability_tests {
    use super::*;

    #[test]
    fn tong_capabilities_require_the_supported_full_lifecycle_profile() {
        let profile = json!({"profile":core::PROFILE,"cold_signing":true,
            "full_lifecycle":true,"transport":"/api/tong/v1/contexts"});
        assert!(tong_capabilities(&json!({"profiles":[profile.clone()]})).is_ok());
        for (key, value) in [
            ("profile", json!("unsupported")),
            ("cold_signing", json!(false)),
            ("full_lifecycle", json!(false)),
            ("full_lifecycle", json!("true")),
            ("transport", json!("/v1/contexts")),
        ] {
            let mut invalid = profile.clone();
            invalid[key] = value;
            assert_eq!(
                tong_capabilities(&json!({"profiles":[invalid]}))
                    .unwrap_err()
                    .code,
                "SIGN_PROFILE_UNAVAILABLE"
            );
        }
        assert!(tong_capabilities(&json!({"profiles":[]})).is_err());
    }
}

#[cfg(test)]
mod boot_watcher_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn subscribers_share_one_poller_and_its_errors() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = std::sync::Arc::new(AtomicUsize::new(0));
        let failing = std::sync::Arc::new(AtomicBool::new(false));
        let server = tokio::spawn({
            let requests = requests.clone();
            let failing = failing.clone();
            async move {
                loop {
                    let Ok((mut stream, _)) = listener.accept().await else {
                        return;
                    };
                    let requests = requests.clone();
                    let failing = failing.clone();
                    tokio::spawn(async move {
                        let mut request = [0u8; 4096];
                        let _ = stream.read(&mut request).await;
                        requests.fetch_add(1, Ordering::Relaxed);
                        let (status, body) = if failing.load(Ordering::Relaxed) {
                            ("500 Internal Server Error", "{\"code\":1}".to_owned())
                        } else {
                            (
                                "200 OK",
                                json!({"code":0,"message":"OK","value":{"boot_id":"boot-1"}})
                                    .to_string(),
                            )
                        };
                        let _ = stream
                            .write_all(
                                format!(
                                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                    body.len()
                                )
                                .as_bytes(),
                            )
                            .await;
                    });
                }
            }
        });
        let endpoint = Endpoint::new_tong(&url, "fixture").unwrap();
        let mut subscribers: Vec<_> = (0..5)
            .map(|_| {
                endpoint
                    .clone()
                    .watch_boot_id_every(Duration::from_millis(40))
            })
            .collect();
        for subscriber in &mut subscribers {
            tokio::time::timeout(Duration::from_secs(2), subscriber.changed())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                subscriber.borrow_and_update().as_ref().unwrap().as_deref(),
                Ok("boot-1")
            );
        }
        tokio::time::sleep(Duration::from_millis(160)).await;
        let shared = requests.load(Ordering::Relaxed);
        // One poller at 40ms for ~200ms is a handful of requests; five
        // independent pollers would be roughly five times that.
        assert!((2..10).contains(&shared), "requests: {shared}");
        failing.store(true, Ordering::Relaxed);
        for subscriber in &mut subscribers {
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    subscriber.changed().await.unwrap();
                    if matches!(&*subscriber.borrow_and_update(), Some(Err(_))) {
                        return;
                    }
                }
            })
            .await
            .unwrap();
        }
        drop(subscribers);
        // Poller notices the last subscriber left and stops requesting.
        tokio::time::sleep(Duration::from_millis(120)).await;
        let stopped = requests.load(Ordering::Relaxed);
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(requests.load(Ordering::Relaxed), stopped);
        server.abort();
    }
}
