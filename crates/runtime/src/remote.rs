//! Signing transport only: no QQ tickets, D2 keys or TCP connection are sent here.
use crate::core::{self, Error, Result, check, signing::Signature};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;
mod macos;
mod presence;
mod rejection;
pub use rejection::SigningRejection;
mod tong;
mod traffic;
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

struct BootPoll {
    sequence: u64,
    result: Result<String>,
}

#[derive(Default)]
struct BootWatcher {
    // Starting a request and subscribing use the same lock. A new account
    // must never act on a reply from an earlier signing service instance.
    started: u64,
    receiver: Option<watch::Receiver<Option<BootPoll>>>,
}

struct Shared {
    caps: tokio::sync::Mutex<Option<(Instant, Result<Value>)>>,
    boot: tokio::sync::Mutex<Option<(Instant, Result<String>)>>,
    compact: std::sync::atomic::AtomicBool,
    known_boot: std::sync::Mutex<Option<String>>,
    requests: tokio::sync::Semaphore,
    admission: tong::http::Admission,
    recovery: tokio::sync::Semaphore,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            caps: Default::default(),
            boot: Default::default(),
            compact: Default::default(),
            known_boot: Default::default(),
            admission: Default::default(),
            requests: tokio::sync::Semaphore::new(24),
            recovery: tokio::sync::Semaphore::new(8),
        }
    }
}

pub(crate) fn jitter(limit_ms: u64) -> Duration {
    Duration::from_millis(uuid::Uuid::new_v4().as_u128() as u64 % limit_ms)
}

#[derive(Clone)]
pub struct Endpoint {
    shared: std::sync::Arc<Shared>,
    http: reqwest::Client,
    url: String,
    token: Zeroizing<String>,
    events: Option<crate::Events>,
    pub(crate) rejections: std::sync::Arc<std::sync::Mutex<rejection::Rejections>>,
    presence: std::sync::Arc<presence::Client>,
    boot_watcher: std::sync::Arc<std::sync::Mutex<BootWatcher>>,
    // Keep the last immutable request for each live/unresolved device across waiter/owner drops.
    owners: std::sync::Arc<
        std::sync::Mutex<
            std::collections::HashMap<String, std::sync::Arc<tong::http::LogicalRequest>>,
        >,
    >,
}
impl Endpoint {
    fn invalidate_capabilities(&self) {
        if let Ok(mut caps) = self.shared.caps.try_lock() {
            *caps = None;
        }
        self.shared
            .compact
            .store(false, std::sync::atomic::Ordering::Release);
        self.presence.observe_path(&Value::Null);
    }

    fn observe_boot(&self, boot: &str) {
        let mut known = self.shared.known_boot.lock().unwrap();
        if known.as_deref().is_some_and(|id| id != boot) {
            self.invalidate_capabilities();
        }
        if known.as_deref() != Some(boot) {
            *known = Some(boot.into());
        }
    }
    pub(crate) async fn recovery_slot(&self) -> tokio::sync::SemaphorePermit<'_> {
        self.shared
            .recovery
            .acquire()
            .await
            .expect("endpoint semaphore")
    }

    async fn recovery_boot(&self, expected: &str) -> Result<String> {
        if let Some(boot) = self.presence.boot.lock().unwrap().clone()
            && boot != expected
        {
            return Ok(boot);
        }
        let mut last = self.shared.boot.lock().await;
        if let Some((stamp, result)) = last.as_ref()
            && stamp.elapsed() < Duration::from_secs(1)
        {
            return result.clone();
        }
        let result = self.boot_id(1).await;
        *last = Some((Instant::now(), result.clone()));
        result
    }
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
    async fn boot_id(&self, attempt: u8) -> Result<String> {
        let value = tong::http::get(self, "/healthz", attempt).await?;
        value["boot_id"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 128)
            .map(str::to_owned)
            .ok_or(Error {
                code: "SIGNING_SERVER_DISCONNECTED",
            })
    }

    pub(crate) async fn watch_boot_id(&self, expected: &str) -> Result<()> {
        loop {
            let (after, mut updates) = self.subscribe_boot();
            while updates.changed().await.is_ok() {
                if let Some(poll) = &*updates.borrow_and_update()
                    && poll.sequence > after
                {
                    let current = poll.result.as_ref().map_err(Clone::clone)?;
                    check(current == expected, "SIGNING_CONTEXT_EXPIRED")?;
                }
            }
        }
    }

    fn subscribe_boot(&self) -> (u64, watch::Receiver<Option<BootPoll>>) {
        let mut watcher = self.boot_watcher.lock().unwrap();
        if let Some(receiver) = &watcher.receiver
            && receiver.has_changed().is_ok()
        {
            let mut receiver = receiver.clone();
            receiver.mark_unchanged();
            return (watcher.started, receiver);
        }

        let (sender, receiver) = watch::channel(None);
        watcher.receiver = Some(receiver.clone());
        let shared = std::sync::Arc::downgrade(&self.boot_watcher);
        // Keep the diagnostics feed without retaining the first account's
        // identity or keeping the shared watcher alive via the probe.
        let mut probe = self.clone();
        probe.events = self.events.as_ref().map(crate::Events::unscoped);
        probe.rejections = Default::default();
        probe.boot_watcher = Default::default();
        tokio::spawn(async move {
            let mut attempt = 1;
            loop {
                let delay = match attempt {
                    1 => 15,
                    2 => 1,
                    _ => 2,
                };
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(delay)) => {},
                    _ = probe.presence.boot_changed.notified() => {},
                }
                let sequence = {
                    let Some(shared) = shared.upgrade() else {
                        return;
                    };
                    let mut watcher = shared.lock().unwrap();
                    // Only the receiver in the slot is left. Clear it while
                    // holding the subscription lock so the next join restarts us.
                    if sender.receiver_count() == 1 {
                        watcher.receiver = None;
                        return;
                    }
                    watcher.started += 1;
                    watcher.started
                };
                let current = probe.presence.boot.lock().unwrap().clone();
                let result = match current {
                    Some(boot) => Ok(boot),
                    None => {
                        let result = probe.boot_id(attempt).await;
                        if result.is_ok() {
                            probe.presence.http_available();
                        }
                        probe
                            .presence
                            .boot
                            .lock()
                            .unwrap()
                            .clone()
                            .map_or(result, Ok)
                    }
                };
                if attempt < 3
                    && result.as_ref().is_err_and(|error| {
                        matches!(
                            error.code,
                            "SIGNING_SERVER_DISCONNECTED" | "SIGNING_HTTP_OUTCOME_UNKNOWN"
                        )
                    })
                {
                    attempt += 1;
                    continue;
                }
                // A proxy outage alone gives no evidence that a v2 context expired.
                if probe
                    .presence
                    .control
                    .load(std::sync::atomic::Ordering::Acquire)
                    && result.as_ref().is_err_and(|error| recoverable(error.code))
                {
                    attempt = 1;
                    continue;
                }
                sender.send_replace(Some(BootPoll { sequence, result }));
                attempt = 1;
            }
        });
        (watcher.started, receiver)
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
            .pool_max_idle_per_host(12)
            .pool_idle_timeout(Duration::from_secs(90))
            .build()
            .map_err(|_| Error {
                code: "HTTP_INIT_FAILED",
            })?;
        Ok(Self {
            shared: Default::default(),
            http,
            url: u.as_str().trim_end_matches('/').into(),
            token: Zeroizing::new(token.into()),
            rejections: Default::default(),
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
        // 不同账号可以共用 HTTP 连接池，但不能共用登录失败原因。
        self.rejections = Default::default();
        self.events = Some(events);
        self
    }
    /// Admin profile gates and readiness checks require a live observation.
    /// They may share a concurrent refresh with account startup.
    pub async fn capabilities(&self, _id: &str) -> Result<Value> {
        let value = tong::discover(self, Some(Instant::now())).await?;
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
            // Warm negotiation once for a restore wave. Older Mac servers may
            // lack discovery, so only an explicit denial blocks context creation.
            if let Err(error) = tong::capabilities(self).await
                && authorization_denied(error.code)
            {
                return Err(error);
            }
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
        let boot = self.endpoint.recovery_boot(&self.boot_id).await?;
        if boot != self.boot_id {
            self.endpoint.observe_boot(&boot);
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
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        time::timeout,
    };

    async fn fixture() -> (TcpListener, Endpoint) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        (listener, Endpoint::new_tong(&url, "fixture").unwrap())
    }

    async fn advance(seconds: u64) {
        tokio::task::yield_now().await;
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(seconds) + Duration::from_millis(1)).await;
        tokio::time::resume();
    }

    async fn request(listener: &TcpListener, seconds: u64) -> TcpStream {
        advance(seconds).await;
        timeout(Duration::from_secs(3), async {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut headers = Vec::new();
            while !headers.ends_with(b"\r\n\r\n") {
                headers.push(stream.read_u8().await.unwrap());
            }
            assert!(headers.starts_with(b"GET /healthz "));
            stream
        })
        .await
        .unwrap()
    }

    async fn reply(mut stream: TcpStream, status: u16, body: Value) {
        let body = body.to_string();
        let response = format!(
            "HTTP/1.1 {status} Result\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    }

    #[tokio::test]
    async fn subscribers_share_one_poller_and_its_errors() {
        let (listener, endpoint) = fixture().await;
        let events = crate::Events::new();
        let mut diagnostics = events.subscribe();
        let first = events.scoped("first");
        first.set_log_identity("12345678", "first account");
        let (_, original) = endpoint.clone().with_events(first).subscribe_boot();
        let mut subscribers: Vec<_> = (0..5)
            .map(|_| endpoint.clone().subscribe_boot().1)
            .collect();
        assert!(subscribers.iter().all(|rx| rx.same_channel(&original)));
        drop(original);

        for (delay, status, attempt) in [(15, 500, 1), (1, 429, 2), (2, 500, 3)] {
            reply(request(&listener, delay).await, status, json!({"code":1})).await;
            let event = timeout(Duration::from_secs(3), diagnostics.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(event.kind, "sign-http");
            assert_eq!(event.data["route"], "healthz");
            assert_eq!(event.data["attempt"], attempt);
            assert!(event.data.get("accountId").is_none());
            if attempt < 3 {
                assert!(!subscribers[0].has_changed().unwrap());
            }
        }
        let log = events.recent_logs().pop().unwrap();
        assert_eq!(log.account, 0);
        assert!(log.account_name.is_empty());
        for subscriber in &mut subscribers {
            timeout(Duration::from_secs(3), subscriber.changed())
                .await
                .unwrap()
                .unwrap();
            let poll = subscriber.borrow_and_update();
            let poll = poll.as_ref().unwrap();
            assert_eq!(poll.sequence, 3);
            assert_eq!(
                poll.result.as_ref().unwrap_err().code,
                "SIGNING_SERVER_DISCONNECTED"
            );
        }
        drop(subscribers);
        advance(15).await;
        timeout(Duration::from_secs(2), async {
            while endpoint.boot_watcher.lock().unwrap().receiver.is_some() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        let watching = endpoint.watch_boot_id("current");
        tokio::pin!(watching);
        assert!(futures_util::poll!(&mut watching).is_pending());
        reply(
            request(&listener, 15).await,
            401,
            json!({"code":1,"message":"UNAUTHORIZED"}),
        )
        .await;
        let error = timeout(Duration::from_secs(3), watching)
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(error.code, "SIGNING_UNAUTHORIZED");
    }

    #[tokio::test]
    async fn late_subscriber_ignores_in_flight_reply_but_detects_the_next_restart() {
        let (listener, endpoint) = fixture().await;
        let (_, mut first) = endpoint.subscribe_boot();
        let old = request(&listener, 15).await;
        let joined = endpoint.watch_boot_id("current");
        tokio::pin!(joined);
        assert!(futures_util::poll!(&mut joined).is_pending());
        reply(old, 200, json!({"code":0,"value":{"boot_id":"old"}})).await;
        timeout(Duration::from_secs(3), first.changed())
            .await
            .unwrap()
            .unwrap();
        assert!(futures_util::poll!(&mut joined).is_pending());

        for boot in ["current", "restarted"] {
            reply(
                request(&listener, 15).await,
                200,
                json!({"code":0,"value":{"boot_id":boot}}),
            )
            .await;
            timeout(Duration::from_secs(3), first.changed())
                .await
                .unwrap()
                .unwrap();
            if boot == "current" {
                assert!(futures_util::poll!(&mut joined).is_pending());
            }
        }
        let error = timeout(Duration::from_secs(3), joined)
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(error.code, "SIGNING_CONTEXT_EXPIRED");
    }
}
