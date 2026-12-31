use crate::{
    Events,
    core::{self, Error, Result, check, codec, sso},
    remote::Presence,
    store::Store,
    transport::{Connection, Delivery, RequestError},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    sync::Mutex,
    task::JoinHandle,
    time::{Instant, timeout},
};
use tokio_util::sync::CancellationToken;
mod group_join;
#[cfg(test)]
mod group_sender_tests;
mod incoming;
mod incoming_memory;
#[cfg(test)]
mod incoming_tests;
#[cfg(test)]
mod linux_saved_tests;
pub(crate) mod login_success;
#[cfg(test)]
#[path = "account/mac_tests.rs"]
mod mac_tests;
mod online_devices;
mod recent;
mod recent_ids;
use recent_ids::RecentIds;
mod saved;
#[cfg(all(test, not(feature = "synthetic-peer")))]
mod sms_tests;
#[cfg(test)]
mod web_tests;
#[cfg(test)]
use crate::core as test_core;
#[cfg(test)]
#[allow(dead_code)]
#[path = "../tests/support/tong.rs"]
mod signing_fixture;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Session {
    pub schema: u32,
    pub format: String,
    pub profile: String,
    pub phase: String,
    pub device_id: String,
    pub device_name: String,
    pub sso_app_id: u32,
    pub uin: String,
    pub authenticated: bool,
    pub registered: bool,
    pub d2: String,
    pub d2_key: String,
    pub tgt: String,
    pub ticket_tlvs: HashMap<String, String>,
    pub outer_tlvs: HashMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signing_mode: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issued_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verified_at: Option<String>,
}
impl Session {
    pub fn parse(b: &[u8]) -> Result<Self> {
        check(b.len() <= 1024 * 1024, "SESSION_STATE_FORMAT")?;
        let value: serde_json::Value = serde_json::from_slice(b).map_err(|_| Error {
            code: "SESSION_STATE_FORMAT",
        })?;
        for key in ["issuedAt", "verifiedAt", "signingMode"] {
            check(
                value.get(key).is_none_or(|v| !v.is_null()),
                "SESSION_STATE_FORMAT",
            )?;
        }
        let s: Self = serde_json::from_value(value).map_err(|_| Error {
            code: "SESSION_STATE_FORMAT",
        })?;
        check(
            s.schema == 1
                && s.format == "Tong/session/v1"
                && core::profile::Profile::parse(&s.profile).is_ok()
                && s.phase == "tickets-issued"
                && core::signing::valid_device(&s.device_id)
                && core::profile::Profile::parse(&s.profile)
                    .is_ok_and(|p| s.sso_app_id == p.sub_app_id())
                && !s.authenticated
                && !s.registered,
            "SESSION_STATE_FORMAT",
        )?;
        check(
            s.uin
                .parse::<u32>()
                .ok()
                .is_some_and(|v| v > 0 && v.to_string() == s.uin)
                && !s.device_name.is_empty()
                && s.device_name.len() <= 255
                && !s.device_name.contains('\0'),
            "SESSION_STATE_FORMAT",
        )?;
        for v in [&s.d2, &s.tgt, &s.d2_key] {
            check(
                !v.is_empty()
                    && v.len().is_multiple_of(2)
                    && v.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                "SESSION_STATE_FORMAT",
            )?;
        }
        check(
            s.d2_key.len() == 32
                && s.ticket_tlvs.get("323") == Some(&s.d2)
                && s.ticket_tlvs.get("773") == Some(&s.d2_key)
                && s.ticket_tlvs.get("266") == Some(&s.tgt)
                && s.signing_mode.is_none_or(|m| m <= 2),
            "SESSION_STATE_FORMAT",
        )?;
        for map in [&s.ticket_tlvs, &s.outer_tlvs] {
            for (tag, bytes) in map {
                check(
                    tag.parse::<u16>().is_ok_and(|v| v.to_string() == *tag)
                        && bytes.len().is_multiple_of(2)
                        && bytes
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                    "SESSION_STATE_FORMAT",
                )?;
            }
        }
        for timestamp in [&s.issued_at, &s.verified_at].into_iter().flatten() {
            check(
                time::OffsetDateTime::parse(
                    timestamp,
                    &time::format_description::well_known::Rfc3339,
                )
                .is_ok(),
                "SESSION_STATE_FORMAT",
            )?;
        }
        s.uid()?;
        Ok(s)
    }
    fn login_nickname(&self) -> Option<String> {
        let raw = self.ticket_tlvs.get("282")?;
        if raw.len() > 2 * (5 + 255) {
            return None;
        }
        let bytes = hex::decode(raw).ok()?;
        let (&len, name) = bytes.get(4..)?.split_first()?;
        if len == 0 || usize::from(len) != name.len() {
            return None;
        }
        std::str::from_utf8(name).ok().map(str::to_owned)
    }
    pub fn uid(&self) -> Result<String> {
        let mut b = hex::decode(self.ticket_tlvs.get("1347").ok_or(Error {
            code: "SESSION_UID_MISSING",
        })?)
        .map_err(|_| Error {
            code: "SESSION_UID_INVALID",
        })?;
        for n in [9, 11, 1] {
            b = codec::blob(&codec::decode(&b, 1000)?, n)?
                .ok_or(Error {
                    code: "SESSION_UID_MISSING",
                })?
                .to_vec();
        }
        let uid = String::from_utf8(b).map_err(|_| Error {
            code: "SESSION_UID_INVALID",
        })?;
        check(
            !uid.is_empty()
                && uid.len() <= 128
                && uid
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
            "SESSION_UID_INVALID",
        )?;
        Ok(uid)
    }
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub running: bool,
    pub online: bool,
    pub state: String,
    pub code: String,
    pub generation: u64,
    /// 每次主动登录一个编号；同一任务内的断线重连不改变编号。
    pub login_attempt_id: Option<uuid::Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signing_rejection: Option<Box<crate::remote::SigningRejection>>,
    pub registered: bool,
    pub token_ready: bool,
    pub heartbeat_count: u64,
    pub transport_heartbeat_count: u64,
    pub heartbeat_interval_seconds: u64,
    pub verified_at: Option<u64>,
    pub received_messages: u64,
    #[serde(skip)]
    pub received_this_generation: bool,
    #[serde(skip)]
    pub online_devices: Option<Vec<core::message::OnlineDevice>>,
    #[serde(skip)]
    pub login_nickname: Option<String>,
}
impl Default for Status {
    fn default() -> Self {
        Self {
            running: false,
            online: false,
            state: "stopped".into(),
            code: "ACCOUNT_STOPPED".into(),
            generation: 0,
            login_attempt_id: None,
            signing_rejection: None,
            registered: false,
            token_ready: false,
            heartbeat_count: 0,
            transport_heartbeat_count: 0,
            heartbeat_interval_seconds: 120,
            verified_at: None,
            received_messages: 0,
            received_this_generation: false,
            online_devices: None,
            login_nickname: None,
        }
    }
}
impl Status {
    fn online_now(&self) -> bool {
        self.running
            && self.state == "online-verified"
            && self.registered
            && self.verified_at.is_some_and(|t| {
                let now = core::clock_micros().unwrap_or(0) / 1000;
                now.saturating_sub(t) <= (self.heartbeat_interval_seconds + 15) * 1000
            })
    }
    pub fn failure_code(&self) -> Option<&str> {
        (!self.running && !matches!(self.code.as_str(), "ACCOUNT_STOPPED" | "ABORTED"))
            .then_some(self.code.as_str())
    }
}
pub(crate) enum StartMode {
    Restore,
    Qr,
    RenewQr(Option<String>),
    ConfirmDevice,
    Password(crate::login::Credentials),
}
impl StartMode {
    fn requested_uin(&self) -> Option<String> {
        match self {
            Self::Password(credentials) => Some(credentials.uin.to_string()),
            Self::RenewQr(uin) => uin.clone(),
            _ => None,
        }
    }
}
pub struct Account {
    _database: crate::messages::Database,
    storage_owner: std::sync::Mutex<Option<Store>>,
    profile: core::profile::Profile,
    owner_pushes: crate::lazy_broadcast::LazyBroadcast<(u64, OwnerPush)>,
    traffic: std::sync::Mutex<Option<Arc<crate::transport::Traffic>>>,
    created: Instant,
    address: String,
    // Status guards never cross an await. Tokio's fair async mutex can reserve
    // this lock before yielding on an exhausted cooperative budget inside a
    // worker, then deadlock when its polling loop requests the same lock.
    status: Arc<std::sync::Mutex<Status>>,
    events: Events,
    task: Mutex<Option<JoinHandle<()>>>,
    cancel: Mutex<CancellationToken>,
    root: PathBuf,
    packet_debug: Arc<crate::packet_debug::Recorder>,
    log_messages: bool,
    roster_cache: std::sync::atomic::AtomicBool,
    endpoint: Option<crate::remote::Endpoint>,
    expected_uin: std::sync::RwLock<Option<String>>,
    manager: Option<(std::sync::Weak<crate::manager::Manager>, uuid::Uuid)>,
    qr: Arc<Mutex<Option<crate::login::QrImage>>>,
    verification: crate::login::Verification,
    sender: Mutex<Option<tokio::sync::mpsc::Sender<crate::business::Job>>>,
    roster_queries: Mutex<Option<tokio::sync::mpsc::Sender<crate::roster::Query>>>,
    packets: Mutex<Option<tokio::sync::mpsc::Sender<crate::business::RawJob>>>,
    cache_epoch: Arc<std::sync::atomic::AtomicU64>,
    history_next: Mutex<Instant>,
    recent_generation: Mutex<Option<u64>>,
    online_devices_refresh: Mutex<()>,
}
#[derive(Clone)]
pub enum OwnerPush {
    Message(serde_json::Value),
    Transcription(core::interactions::PttResult),
    InfoSync(Arc<Vec<u8>>),
    OnlineDevices(Option<u32>, Result<()>),
}
impl Account {
    pub fn set_log_identity(&self, uin: &str, name: &str) {
        self.events.set_log_identity(uin, name);
    }
    pub fn receive_healthy(&self, status: &Status) -> bool {
        status.online && self.generation_healthy(status.generation)
    }
    pub(crate) fn online_generation(&self) -> Option<u64> {
        let status = self.status.lock().unwrap();
        status.online_now().then_some(status.generation)
    }
    pub(crate) fn generation_healthy(&self, generation: u64) -> bool {
        self.traffic
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|traffic| traffic.receive_healthy(generation))
    }
    pub fn owner_pushes(&self) -> tokio::sync::broadcast::Receiver<(u64, OwnerPush)> {
        self.owner_pushes.subscribe()
    }
    pub fn new(root: PathBuf, events: Events, log_messages: bool) -> Arc<Self> {
        let packet_debug = crate::packet_debug::Recorder::new(root.clone());
        Arc::new(Self {
            _database: crate::messages::Database::new(&root),
            storage_owner: Default::default(),
            profile: core::profile::Profile::Linux,
            owner_pushes: crate::lazy_broadcast::LazyBroadcast::new(128),
            traffic: Default::default(),
            created: Instant::now(),
            #[cfg(feature = "synthetic-peer")]
            address: format!(
                "127.0.0.1:{}",
                std::env::var("TONG_SYNTHETIC_PORT")
                    .ok()
                    .and_then(|v| v.parse::<u16>().ok())
                    .unwrap_or(0)
            ),
            #[cfg(not(feature = "synthetic-peer"))]
            address: "msfwifi.3g.qq.com:8080".into(),
            root,
            packet_debug,
            status: Arc::new(std::sync::Mutex::new(Status::default())),
            events,
            task: Mutex::new(None),
            cancel: Mutex::new(CancellationToken::new()),
            log_messages,
            roster_cache: std::sync::atomic::AtomicBool::new(true),
            endpoint: None,
            expected_uin: std::sync::RwLock::new(None),
            manager: None,
            qr: Arc::new(Mutex::new(None)),
            verification: Default::default(),
            sender: Mutex::new(None),
            roster_queries: Mutex::new(None),
            packets: Mutex::new(None),
            cache_epoch: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            history_next: Mutex::new(Instant::now()),
            recent_generation: Mutex::new(None),
            online_devices_refresh: Mutex::new(()),
        })
    }
    pub fn with_remote(
        root: PathBuf,
        events: Events,
        log_messages: bool,
        endpoint: crate::remote::Endpoint,
        uin: String,
    ) -> Arc<Self> {
        let mut a = Self::new(root, events, log_messages);
        let v = Arc::get_mut(&mut a).unwrap();
        v.endpoint = Some(endpoint.with_events(v.events.clone()));
        *v.expected_uin.write().unwrap() = Some(uin);
        a
    }
    pub fn with_remote_pending(
        root: PathBuf,
        events: Events,
        log_messages: bool,
        endpoint: crate::remote::Endpoint,
    ) -> Arc<Self> {
        let mut account = Self::new(root, events, log_messages);
        let value = Arc::get_mut(&mut account).unwrap();
        value.endpoint = Some(endpoint.with_events(value.events.clone()));
        account
    }
    pub fn for_profile(mut account: Arc<Self>, profile: core::profile::Profile) -> Arc<Self> {
        Arc::get_mut(&mut account).expect("new account").profile = profile;
        account
    }
    pub(crate) fn with_manager(
        mut account: Arc<Self>,
        manager: std::sync::Weak<crate::manager::Manager>,
        id: uuid::Uuid,
    ) -> Arc<Self> {
        Arc::get_mut(&mut account).expect("new account").manager = Some((manager, id));
        account
    }
    #[cfg(test)]
    pub(crate) fn with_test_peer(
        mut account: Arc<Self>,
        address: std::net::SocketAddr,
    ) -> Arc<Self> {
        assert!(address.ip().is_loopback());
        Arc::get_mut(&mut account).unwrap().address = address.to_string();
        account
    }
    pub fn uptime(&self) -> u64 {
        self.created.elapsed().as_secs()
    }
    pub fn packet_debug(&self) -> Arc<crate::packet_debug::Recorder> {
        self.packet_debug.clone()
    }
    /// Enabled accounts reuse a valid roster and fetch on misses. Disabled
    /// accounts request a fresh roster when enriching a group sender.
    pub fn roster_cache(&self) -> bool {
        self.roster_cache.load(std::sync::atomic::Ordering::Relaxed)
    }
    pub fn set_roster_cache(&self, enabled: bool) {
        self.roster_cache
            .store(enabled, std::sync::atomic::Ordering::Relaxed);
    }
    pub fn own_uid(&self) -> Result<String> {
        let raw = crate::store::read_private(&self.root, "session-state.json")?.ok_or(Error {
            code: "SESSION_UID_MISSING",
        })?;
        let session = Session::parse(&raw)?;
        check(
            session.profile == self.profile.id()
                && self
                    .expected_uin
                    .read()
                    .unwrap()
                    .as_ref()
                    .is_none_or(|uin| *uin == session.uin),
            "SESSION_OWNER_MISMATCH",
        )?;
        session.uid()
    }
    pub async fn status(&self) -> Status {
        let mut s = self.status.lock().unwrap().clone();
        s.token_ready &= s.running && s.registered;
        s.online = s.online_now();
        s
    }
    async fn state(&self, state: &str, code: &str) {
        self.publish_state(&mut self.status.lock().unwrap(), state, code);
    }
    fn publish_state(&self, s: &mut Status, state: &str, code: &str) {
        s.state = state.into();
        s.code = code.into();
        if state != "online-verified" {
            s.online = false;
        }
        let mut data = json!(*s);
        data["uin"] = json!(self.expected_uin.read().unwrap().clone());
        self.events.publish("account", data);
    }
    pub async fn start(self: &Arc<Self>) -> Result<()> {
        self.start_mode(StartMode::Restore).await
    }
    pub async fn send(
        &self,
        request: core::message::SendText,
        request_id: String,
    ) -> crate::business::Outcome {
        self.send_segments(
            request.target,
            vec![core::message::OutgoingSegment::Text(request.text)],
            request_id,
        )
        .await
    }
    pub async fn send_segments(
        &self,
        target: core::message::Target,
        segments: Vec<core::message::OutgoingSegment>,
        request_id: String,
    ) -> crate::business::Outcome {
        let started = Instant::now();
        let mut data = match &target {
            core::message::Target::Group { group_uin } => {
                json!({"chatType":"group","chatId":group_uin})
            }
            core::message::Target::Private { uin, .. } => {
                json!({"chatType":"private","chatId":uin})
            }
            core::message::Target::Temporary { uin, .. } => {
                json!({"chatType":"temporary","chatId":uin})
            }
        };
        data["requestId"] = json!(request_id);
        data["parentRequestId"] = json!(
            crate::logging::REQUEST_ID
                .try_with(Clone::clone)
                .unwrap_or_default()
        );
        data["uin"] = json!(self.expected_uin.read().unwrap().clone());
        if self.log_messages {
            let content: String = segments
                .iter()
                .map(core::message::OutgoingSegment::log_summary)
                .take(64)
                .collect();
            data["text"] = json!(crate::logging::single_line(&content, 1000));
        }
        let result = self.send_segments_inner(target, segments, request_id).await;
        data["durationMs"] = json!(started.elapsed().as_millis() as u64);
        match &result {
            Ok(r) => {
                data["delivery"] = json!(r.delivery);
                data["code"] = json!(r.reason);
                data["messageSequence"] = json!(r.message_sequence);
            }
            Err(e) => {
                data["delivery"] = json!(e.delivery);
                data["code"] = json!(e.code);
            }
        }
        self.events.publish("message-send", data);
        result
    }
    async fn send_segments_inner(
        &self,
        target: core::message::Target,
        segments: Vec<core::message::OutgoingSegment>,
        request_id: String,
    ) -> crate::business::Outcome {
        core::message::encode_message(&target, &segments, 1, 1).map_err(|e| RequestError {
            code: e.code,
            delivery: Delivery::NotSent,
        })?;
        if !self.status().await.online {
            return Err(RequestError {
                code: "ONLINE_STATE",
                delivery: Delivery::NotSent,
            });
        }
        let cancel = CancellationToken::new();
        let _guard = cancel.clone().drop_guard();
        let (reply, receive) = tokio::sync::oneshot::channel();
        let sender = self.sender.lock().await.clone().ok_or(RequestError {
            code: "ONLINE_STATE",
            delivery: Delivery::NotSent,
        })?;
        sender
            .try_send(crate::business::Job {
                parent_request_id: crate::logging::REQUEST_ID
                    .try_with(Clone::clone)
                    .unwrap_or_default(),
                target,
                segments,
                request_id,
                reply,
                cancel,
            })
            .map_err(|_| RequestError {
                code: "MESSAGE_SEND_IN_PROGRESS",
                delivery: Delivery::NotSent,
            })?;
        receive.await.unwrap_or(Err(RequestError {
            code: "CONNECTION_CLOSED",
            delivery: Delivery::Unknown,
        }))
    }
    pub async fn packet_status(&self) -> serde_json::Value {
        let mut value = self
            .traffic
            .lock()
            .unwrap()
            .as_ref()
            .map_or_else(|| serde_json::json!({"available":false}), |s| s.snapshot());
        value["online"] = self.status().await.online.into();
        value
    }
    pub async fn request(
        &self,
        command: String,
        body: Vec<u8>,
    ) -> std::result::Result<sso::Response, RequestError> {
        self.request_inner(command, body, false).await
    }
    async fn request_inner(
        &self,
        command: String,
        body: Vec<u8>,
        owner_sync: bool,
    ) -> std::result::Result<sso::Response, RequestError> {
        let fail = |code| RequestError {
            code,
            delivery: Delivery::NotSent,
        };
        if !owner_sync || command != sso::sync::REQUEST {
            sso::ordinary_command(&command).map_err(|e| fail(e.code))?;
        }
        if !self.status().await.online {
            return Err(fail("ACCOUNT_OFFLINE"));
        }
        let sender = self
            .packets
            .lock()
            .await
            .clone()
            .ok_or_else(|| fail("ACCOUNT_OFFLINE"))?;
        let cancel = CancellationToken::new();
        let _guard = cancel.clone().drop_guard();
        let (reply, response) = tokio::sync::oneshot::channel();
        sender
            .try_send(crate::business::RawJob {
                request_id: crate::logging::request_id(),
                command,
                body,
                cancel,
                reply,
                owner_sync,
            })
            .map_err(|_| fail("SSO_QUEUE_FULL"))?;
        response.await.unwrap_or(Err(RequestError {
            code: "CONNECTION_CLOSED",
            delivery: Delivery::Unknown,
        }))
    }
    /// One gate for all history callers of this account. Dropping the caller
    /// cancels its wait; no reservation or queued request survives reconnect.
    pub async fn history_slot(&self) {
        let mut next = self.history_next.lock().await;
        tokio::time::sleep_until(*next).await;
        *next = Instant::now() + Duration::from_millis(300);
    }
    pub async fn roster(
        &self,
        kind: crate::roster::Kind,
        refresh: bool,
        lookup: Option<u32>,
    ) -> Result<Arc<crate::roster::Snapshot>> {
        self.query_roster(kind, refresh, lookup, false).await
    }
    async fn query_roster(
        &self,
        kind: crate::roster::Kind,
        refresh: bool,
        lookup: Option<u32>,
        recheck_sender: bool,
    ) -> Result<Arc<crate::roster::Snapshot>> {
        let queries = self.roster_queries.lock().await.clone().ok_or(Error {
            code: "ACCOUNT_OFFLINE",
        })?;
        check(self.status().await.online, "ACCOUNT_OFFLINE")?;
        let (reply, response) = tokio::sync::oneshot::channel();
        queries
            .try_send(crate::roster::Query {
                kind,
                refresh,
                cache_only: false,
                lookup,
                recheck_sender,
                reply,
            })
            .map_err(|e| Error {
                code: match e {
                    tokio::sync::mpsc::error::TrySendError::Full(_) => "ROSTER_BUSY",
                    tokio::sync::mpsc::error::TrySendError::Closed(_) => "CONNECTION_CLOSED",
                },
            })?;
        response.await.map_err(|_| Error {
            code: "CONNECTION_CLOSED",
        })?
    }
    /// Resolve a roster snapshot without issuing a QQ request. For callers
    /// that explicitly accept a cache miss; sender roles use member_roster.
    pub async fn cached_roster(
        &self,
        kind: crate::roster::Kind,
        lookup: Option<u32>,
    ) -> Option<Arc<crate::roster::Snapshot>> {
        let queries = self.roster_queries.lock().await.clone()?;
        let (reply, response) = tokio::sync::oneshot::channel();
        queries
            .try_send(crate::roster::Query {
                kind,
                refresh: false,
                cache_only: true,
                lookup,
                recheck_sender: false,
                reply,
            })
            .ok()?;
        response.await.ok()?.ok()
    }
    pub async fn start_qr(self: &Arc<Self>) -> Result<()> {
        self.start_mode(StartMode::Qr).await
    }
    /// Explicitly renew tickets for this owner; old state remains until A1 succeeds.
    pub async fn renew_qr(self: &Arc<Self>) -> Result<()> {
        self.start_mode(StartMode::RenewQr(None)).await
    }
    /// Explicit same-attempt Mac EasyLogin device confirmation. Never falls
    /// back to fresh QR/A1 login or discards the saved owner.
    pub async fn confirm_device(self: &Arc<Self>) -> Result<()> {
        check(
            self.profile == core::profile::Profile::Mac,
            "LOGIN_PROFILE_UNSUPPORTED",
        )?;
        self.start_mode(StartMode::ConfirmDevice).await
    }
    pub fn verification(&self) -> Result<Option<crate::login::Challenge>> {
        self.verification.current()
    }
    pub fn verify(&self, id: uuid::Uuid, answer: crate::login::Answer) -> Result<()> {
        self.verification.submit(id, answer)
    }
    // 与 start_locked 共用实例任务锁，编号检查与读取/提交之间不能切换任务。
    async fn attempt_status(&self, attempt: Option<uuid::Uuid>) -> Result<Status> {
        let status = self.status().await;
        check(
            attempt.is_none() || attempt == status.login_attempt_id,
            "LOGIN_ATTEMPT_CHANGED",
        )?;
        Ok(status)
    }
    pub async fn verification_for(
        &self,
        attempt: Option<uuid::Uuid>,
    ) -> Result<Option<crate::login::Challenge>> {
        let _task = self.task.lock().await;
        self.attempt_status(attempt).await?;
        self.verification()
    }
    pub async fn verify_for(
        &self,
        attempt: Option<uuid::Uuid>,
        id: uuid::Uuid,
        answer: crate::login::Answer,
    ) -> Result<()> {
        let _task = self.task.lock().await;
        self.attempt_status(attempt).await?;
        self.verify(id, answer)
    }
    pub async fn qr_for(
        &self,
        attempt: Option<uuid::Uuid>,
    ) -> Result<(Status, Option<crate::login::QrImage>)> {
        let _task = self.task.lock().await;
        let status = self.attempt_status(attempt).await?;
        let image = match self.qr().await {
            Ok(qr) => Some(qr),
            Err(error) if error.code == "QR_UNAVAILABLE" => None,
            Err(error) => return Err(error),
        };
        Ok((status, image))
    }
    pub async fn qr(&self) -> Result<crate::login::QrImage> {
        self.qr
            .lock()
            .await
            .as_ref()
            .filter(|q| q.expires_at > core::clock_micros().unwrap_or(0) / 1000)
            .cloned()
            .ok_or(Error {
                code: "QR_UNAVAILABLE",
            })
    }
    pub(crate) async fn start_mode(self: &Arc<Self>, mode: StartMode) -> Result<()> {
        if let Some((manager, id)) = &self.manager {
            let manager = manager.upgrade().ok_or(Error {
                code: "SERVICE_STOPPING",
            })?;
            return manager.start_mode(Some(*id), mode).await.map(drop);
        }
        self.start_locked(mode, false).await.map(drop)
    }

    fn start_session(&self, store: &Store, mode: &StartMode) -> Result<Option<Session>> {
        let saved = store.read("session-state.json")?;
        if matches!(mode, StartMode::Qr) {
            check(saved.is_none(), "QR_EXISTING_OWNER_STATE")?;
        }
        let session = saved.as_ref().map(|b| Session::parse(b)).transpose()?;
        let device = crate::device::Device::load(store)?;
        check(
            device.profile == self.profile.id(),
            "DEVICE_PROFILE_MISMATCH",
        )?;
        if let Some(s) = &session {
            check(
                self.expected_uin
                    .read()
                    .unwrap()
                    .as_ref()
                    .is_none_or(|uin| *uin == s.uin)
                    && s.profile == device.profile
                    && s.device_id == device.device_id
                    && s.device_name == device.device_name,
                "SESSION_BINDING_MISMATCH",
            )?;
        }

        check(
            session.as_ref().is_none_or(|s| s.signing_mode.is_some()),
            "SIGNING_POLICY_MISSING",
        )?;
        let restore = matches!(mode, StartMode::Restore | StartMode::ConfirmDevice);
        check(session.is_some() || !restore, "LOGIN_QR_REQUIRED")?;
        if let Some(uin) = mode.requested_uin() {
            check(
                self.expected_uin
                    .read()
                    .unwrap()
                    .as_ref()
                    .is_none_or(|owner| *owner == uin)
                    && session.as_ref().is_none_or(|saved| saved.uin == uin),
                "LOGIN_ACCOUNT_MISMATCH",
            )?;
        }
        Ok(session)
    }

    /// 受管实例由 Manager 在操作锁内启动；同一实例的退出与启动不能交错。
    pub(crate) async fn start_locked(
        self: &Arc<Self>,
        mode: StartMode,
        automatic: bool,
    ) -> Result<uuid::Uuid> {
        let attempt_id = uuid::Uuid::new_v4();
        let mut task = self.task.lock().await;
        check(self.endpoint.is_some(), "CONNECTION_NOT_CONFIGURED")?;
        if task.is_some() {
            check(self.online_generation().is_none(), "ACCOUNT_ALREADY_ONLINE")?;
            // 先拒绝无效请求，再取消旧登录。退出后重新读取最终落盘的票据。
            if let Some(store) = self.storage_owner.lock().unwrap().as_ref() {
                self.start_session(store, &mode)?;
            }
            self.stop_locked(&mut task, true).await?;
        }
        let store = Store::acquire(&self.root)?;
        let session = self.start_session(&store, &mode)?;
        // 目标仅属于本次任务；扫码前不写回实例，也不借用其他协议的设备或票据。
        let owner = mode
            .requested_uin()
            .or_else(|| session.as_ref().map(|s| s.uin.clone()))
            .or_else(|| self.expected_uin.read().unwrap().clone());
        let mut identity = if let Some((manager, id)) = &self.manager {
            let manager = manager.upgrade().ok_or(Error {
                code: "SERVICE_STOPPING",
            })?;
            Some(
                manager
                    .begin_login_locked(*id, owner.as_deref(), automatic)
                    .await?,
            )
        } else {
            None
        };
        let recorder = self.packet_debug.clone();
        let _ = tokio::task::spawn_blocking(move || recorder.resume()).await;
        let cancel = CancellationToken::new();
        *self.cancel.lock().await = cancel.clone();
        let this = self.clone();
        *self.qr.lock().await = None;
        let endpoint = self.endpoint.as_ref().unwrap();
        endpoint.rejections.lock().unwrap().begin(attempt_id);
        {
            let mut status = self.status.lock().unwrap();
            status.running = true;
            status.login_attempt_id = Some(attempt_id);
            status.signing_rejection = None;
            status.online = false;
            status.registered = false;
            let (state, code) = match mode {
                StartMode::Password(_) => ("authenticating", "LOGIN_PASSWORD_STARTED"),
                StartMode::Restore | StartMode::ConfirmDevice => {
                    ("restoring", "LOGIN_RESTORE_STARTED")
                }
                StartMode::Qr | StartMode::RenewQr(_) => ("fetching-qr", "QR_FETCH_STARTED"),
            };
            status.state = state.into();
            status.code = code.into();
            this.events.publish("account", json!(*status));
        }
        *self.storage_owner.lock().unwrap() = Some(store.clone());
        use tracing::Instrument;
        let span = tracing::info_span!("account", account_id = self.events.account_id(), uin = %self.expected_uin.read().unwrap().as_deref().unwrap_or(""), profile = self.profile.id());
        *task = Some(tokio::spawn(crate::packet_debug::scope(
            this.packet_debug.clone(),
            async move {
                let result = async {
                    let ui = || crate::login::DeviceUi {
                        qr: this.qr.clone(),
                        events: this.events.clone(),
                        status: this.status.clone(),
                    };
                    let (session, signer, connection) = match mode {
                        StartMode::Restore => {
                            return this.run_saved(session.unwrap(), &store, &cancel).await;
                        }
                        StartMode::Password(credentials) => {
                            let generation = this.status.lock().unwrap().generation + 1;
                            let result = Box::pin(crate::login::perform_password(
                                &store,
                                this.endpoint.as_ref().unwrap(),
                                credentials,
                                &cancel,
                                ui(),
                                &this.verification,
                                session.as_ref().map(Session::uid).transpose()?,
                                generation,
                                &this.address,
                            ))
                            .await?;
                            if result.1.is_none() {
                                return this.run_saved(result.0, &store, &cancel).await;
                            }
                            result
                        }
                        StartMode::ConfirmDevice => {
                            let generation = this.status.lock().unwrap().generation + 1;
                            let (session, signer, connection) =
                                Box::pin(crate::login::resume_device(
                                    &store,
                                    this.endpoint.as_ref().unwrap(),
                                    session.unwrap(),
                                    &cancel,
                                    ui(),
                                    generation,
                                ))
                                .await?;
                            (session, signer, Some(connection))
                        }
                        StartMode::Qr | StartMode::RenewQr(_) => {
                            this.state("fetching-qr", "QR_FETCH_STARTED").await;
                            let expected_uin = owner.as_deref().unwrap_or("0");
                            // Large QR/crypto futures should be freed once
                            // login finishes instead of sizing every live task.
                            let (session, signer, permit) =
                                Box::pin(crate::login::perform_with_identity(
                                    &store,
                                    this.endpoint.as_ref().unwrap(),
                                    expected_uin,
                                    &cancel,
                                    this.qr.clone(),
                                    this.events.clone(),
                                    this.status.clone(),
                                    identity.take(),
                                ))
                                .await?;
                            identity = permit;
                            (session, signer, None)
                        }
                    };
                    *this.expected_uin.write().unwrap() = Some(session.uin.clone());
                    this.events.set_log_uin(&session.uin);
                    tracing::Span::current().record("uin", &session.uin);
                    this.run(session, &store, &cancel, signer, connection).await
                }
                .await;
                if result
                    .as_ref()
                    .is_err_and(|error| crate::remote::authorization_denied(error.code))
                    && let Some((manager, id)) = &this.manager
                    && let Some(manager) = manager.upgrade()
                {
                    manager.clear_denied_startup(*id, tokio::task::id());
                }
                {
                    *this.sender.lock().await = None;
                    let mut s = this.status.lock().unwrap();
                    s.running = false;
                    s.online = false;
                    s.token_ready = false;
                    s.registered = false;
                }
                *this.qr.lock().await = None;
                if let Err(error) = crate::store::remove_private(&store.root, "qrcode.png") {
                    tracing::warn!(operation = "qr-cleanup", code = error.code);
                }
                let code = result.as_ref().err().map_or("ACCOUNT_STOPPED", |e| e.code);
                let rejection = this
                    .endpoint
                    .as_ref()
                    .unwrap()
                    .rejections
                    .lock()
                    .unwrap()
                    .finish(attempt_id, code);
                {
                    let mut status = this.status.lock().unwrap();
                    status.signing_rejection = rejection.map(Box::new);
                    this.publish_state(&mut status, "stopped", code);
                }
                this.storage_owner.lock().unwrap().take();
                drop(store);
                drop(identity);
                tracing::debug!(operation = "owner-release", code = "OWNER_RELEASED");
            }
            .instrument(span),
        )));
        Ok(attempt_id)
    }
    pub(crate) async fn owns_task(&self, id: tokio::task::Id) -> bool {
        self.task
            .lock()
            .await
            .as_ref()
            .is_some_and(|task| task.id() == id)
    }
    pub async fn stop(&self) -> Result<()> {
        self.stop_locked(&mut *self.task.lock().await, false).await
    }
    pub(crate) async fn stop_if_offline(&self) -> Result<()> {
        self.stop_locked(&mut *self.task.lock().await, true).await
    }
    async fn stop_locked(
        &self,
        task: &mut Option<JoinHandle<()>>,
        only_offline: bool,
    ) -> Result<()> {
        {
            let cancel = self.cancel.lock().await;
            // 与心跳验证共用状态锁，保证“保护在线”和“取消未上线”只有一个能生效。
            let status = self.status.lock().unwrap();
            check(
                !only_offline || !status.online_now(),
                "ACCOUNT_ALREADY_ONLINE",
            )?;
            cancel.cancel();
        }
        // 等待期间保留句柄，即使调用方中断，下次启动也能等到旧任务释放目录锁。
        if let Some(t) = task.as_mut() {
            let outcome = timeout(Duration::from_secs(20), &mut *t).await;
            if outcome.is_err() {
                t.abort();
                let _ = t.await;
            }
            task.take();
            self.storage_owner.lock().unwrap().take();
            if !matches!(outcome, Ok(Ok(()))) {
                let recorder = self.packet_debug.clone();
                let _ = tokio::task::spawn_blocking(move || recorder.close()).await;
                let code = if outcome.is_err() {
                    "ACCOUNT_SHUTDOWN_TIMEOUT"
                } else {
                    "ACCOUNT_TASK_FAILED"
                };
                {
                    let mut s = self.status.lock().unwrap();
                    s.running = false;
                    s.online = false;
                    s.registered = false;
                }
                *self.sender.lock().await = None;
                *self.qr.lock().await = None;
                self.state("stopped", code).await;
                return Err(Error { code });
            }
        }
        let recorder = self.packet_debug.clone();
        let _ = tokio::task::spawn_blocking(move || recorder.close()).await;
        Ok(())
    }
    async fn run(
        &self,
        session: Session,
        store: &Store,
        cancel: &CancellationToken,
        mut initial_signer: Option<crate::remote::Context>,
        mut initial_connection: Option<crate::login::ReadyConnection>,
    ) -> Result<()> {
        let mut saved_unverified = false;
        let result = self
            .run_connections(
                &session,
                store,
                cancel,
                &mut initial_signer,
                &mut initial_connection,
                &mut saved_unverified,
            )
            .await;
        // Complete normal teardown before releasing the local account owner.
        // Context::drop remains a fallback for forced cancellation only.
        if let Some(mut signer) = initial_signer {
            signer.close().await;
        }
        result
    }
    async fn run_connections(
        &self,
        session: &Session,
        store: &Store,
        cancel: &CancellationToken,
        initial_signer: &mut Option<crate::remote::Context>,
        initial_connection: &mut Option<crate::login::ReadyConnection>,
        saved_unverified: &mut bool,
    ) -> Result<()> {
        let mut seen = RecentIds::default();
        let mut attempt = 0;
        loop {
            if cancel.is_cancelled() {
                return Ok(());
            }
            {
                let mut s = self.status.lock().unwrap();
                s.generation += 1;
                s.received_this_generation = false;
                s.online_devices = None;
                s.login_nickname = session.login_nickname();
                s.registered = false;
                s.verified_at = None;
                s.heartbeat_count = 0;
                s.transport_heartbeat_count = 0;
            }
            self.state("connecting", "ACCOUNT_CONNECTING").await;
            let result = self
                .connected(
                    session,
                    store,
                    cancel,
                    &mut seen,
                    initial_signer,
                    initial_connection.take(),
                    saved_unverified,
                )
                .await;
            // A completed connection cannot authorize HTTP operations while the
            // owner waits to reconnect. The last heartbeat belongs to that socket.
            {
                let mut s = self.status.lock().unwrap();
                s.online = false;
                s.token_ready = false;
                s.registered = false;
                s.verified_at = None;
            }
            if cancel.is_cancelled() {
                return Ok(());
            }
            match result {
                Ok(()) => return Ok(()),
                Err(e) if crate::remote::recoverable(e.code) => {
                    // Re-verifying a new signer must not re-enable login fallback.
                    *saved_unverified = false;
                    self.recover_signer(session, store, cancel, initial_signer, e.code)
                        .await?;
                    attempt = 0;
                }
                Err(e)
                    if attempt < 3
                        && matches!(
                            e.code,
                            "CONNECTION_CLOSED"
                                | "CONNECT_FAILED"
                                | "CONNECT_TIMEOUT"
                                | "REQUEST_TIMEOUT"
                        ) =>
                {
                    {
                        let mut status = self.status.lock().unwrap();
                        status.state = "reconnecting".into();
                        status.code = e.code.into();
                        let mut data = json!(*status);
                        data["attempt"] = json!(attempt + 1);
                        data["maxAttempts"] = json!(3);
                        data["retryAfterSeconds"] = json!(1u64 << attempt);
                        self.events.publish("account", data);
                    }
                    tokio::select! {_=cancel.cancelled()=>return Ok(()),_=tokio::time::sleep(Duration::from_secs(1<<attempt))=>{}}
                    attempt += 1;
                }
                Err(e) => return Err(Error { code: e.code }),
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    async fn connected(
        &self,
        s: &Session,
        store: &Store,
        cancel: &CancellationToken,
        seen: &mut RecentIds,
        initial_signer: &mut Option<crate::remote::Context>,
        initial_connection: Option<crate::login::ReadyConnection>,
        saved_unverified: &mut bool,
    ) -> std::result::Result<(), RequestError> {
        let connecting_at = Instant::now();
        let convert = |e: Error| RequestError {
            code: e.code,
            delivery: Delivery::NotSent,
        };
        let key: [u8; 16] = hex::decode(&s.d2_key).unwrap().try_into().unwrap();
        let d2 = hex::decode(&s.d2).unwrap();
        let tgt = hex::decode(&s.tgt).unwrap();
        let uid = s.uid().map_err(convert)?;
        let device = crate::device::Device::load(store).map_err(convert)?;
        let generation = self.status.lock().unwrap().generation;
        let reused = initial_connection.is_some();
        let (conn, started, family) = match initial_connection {
            Some(ready) => {
                check(
                    ready.conn.generation() == generation,
                    "SIGNING_CONNECTION_MISMATCH",
                )
                .map_err(convert)?;
                (ready.conn, ready.started, ready.family)
            }
            None => (
                Connection::connect(&self.address, generation, Some(key), cancel).await?,
                core::clock_micros().map_err(convert)? / 1_000_000,
                crate::login::family().await.map_err(convert)?,
            ),
        };
        *self.traffic.lock().unwrap() = Some(conn.traffic());
        let (send_tx, mut sends) = tokio::sync::mpsc::channel(1);
        *self.sender.lock().await = Some(send_tx);
        let metadata = Arc::new(std::sync::Mutex::new(
            crate::business::Metadata::new_profile(s.signing_mode.unwrap(), self.profile),
        ));
        if !reused
            && let Some(signer) = initial_signer.as_mut()
            && let Err(error) = crate::remote::cancellable(cancel, signer.connected(&conn)).await
        {
            *self.sender.lock().await = None;
            conn.close().await;
            return Err(convert(error));
        }
        let revoked = CancellationToken::new();
        let mut presence = Presence::bind(initial_signer.as_ref(), &conn, s, &revoked);
        let signer = Arc::new(Mutex::new(initial_signer.take()));
        let boot = signer.lock().await.as_ref().map(|s| s.boot_id.clone());
        let health = async {
            match (&self.endpoint, &boot) {
                (Some(endpoint), Some(boot)) => endpoint.watch_boot_id(boot).await,
                _ => std::future::pending().await,
            }
        };
        tokio::pin!(health);
        let response_metadata = metadata.clone();
        let response_uin = s.uin.clone();
        conn.observe(move |r| {
            if r.protocol == 12 && r.encryption == 1 && r.uin == response_uin {
                // Also consume authenticated late responses in wire order.
                let _ = response_metadata
                    .lock()
                    .unwrap()
                    .observe(r, r.command != sso::PUSH);
            }
        });
        let channel = || crate::business::Channel {
            cache_epoch: self.cache_epoch.clone(),
            signer: signer.clone(),
            conn: &conn,
            session: s,
            key: &key,
            d2: &d2,
            tgt: &tgt,
            uid: &uid,
            metadata: metadata.clone(),
            started,
            family,
            status: self.status.clone(),
            stop: cancel,
            endpoint: self.endpoint.as_ref(),
            device: &device,
        };
        let (roster_tx, roster_rx) = tokio::sync::mpsc::channel(16);
        *self.roster_queries.lock().await = Some(roster_tx);
        let (packet_tx, packet_rx) = tokio::sync::mpsc::channel(16);
        *self.packets.lock().await = Some(packet_tx);
        let mut storing: Option<
            futures_util::future::BoxFuture<
                '_,
                (
                    Arc<core::message::Message>,
                    Result<Option<serde_json::Value>>,
                    Arc<tokio::sync::OwnedSemaphorePermit>,
                ),
            >,
        > = None;
        let mut packing: Option<
            futures_util::future::BoxFuture<
                '_,
                Result<(incoming_memory::Buffer, incoming_memory::Pending)>,
            >,
        > = None;
        let result=async {
            if reused {self.status.lock().unwrap().transport_heartbeat_count=1;conn.resume_after_reply();}
            else {
                exchange_alive(&conn, s, started, None, cancel, &mut presence).await?;
                self.status.lock().unwrap().transport_heartbeat_count+=1;
            }
            self.state("registering","REGISTER_STARTED").await;
            let mac=s.profile==core::profile::Profile::Mac.id();
            if mac {let mut owner=signer.lock().await;let owner=owner.as_mut().ok_or(Error{code:"TONG_SIGN_FRESH_QR_REQUIRED"}).map_err(convert)?;crate::login::ensure_mac_security(core::profile::Profile::Mac,&conn,owner,&s.device_id,started,family,cancel).await.map_err(convert)?;}
            let registration=if mac {sso::mac::registration(&s.device_id,&s.device_name,1).map_err(convert)?} else {registration(s,store).map_err(convert)?};
            let register_command=if mac {sso::sync::REQUEST} else {sso::REGISTER};
            let registration_seq = conn.sequence()?;
            let mut recovery = if signer.lock().await.as_ref().is_some_and(crate::remote::Context::needs_recovery) && !mac {
                let heartbeat_seq = conn.sequence()?;
                let mut guard = signer.lock().await;
                let owner = guard.as_mut().ok_or(Error { code:"CONTEXT_CLOSED" }).map_err(convert)?;
                let proof = crate::remote::cancellable(cancel, owner.begin_recovery(&conn, &uid, registration_seq, heartbeat_seq)).await.map_err(convert)?;
                Some((heartbeat_seq, proof))
            } else { None };
            let registration_at = Instant::now();
            let (session_id,mode)=metadata.lock().unwrap().snapshot();
            let registration_result = exchange_at(&conn,s,&key,&d2,&tgt,&uid,&session_id,started,family,mode,register_command,&registration,cancel,registration_seq).await.and_then(|response| {
                saved::require_d2(&response, s, *saved_unverified)?;
                metadata.lock().unwrap().observe(&response, true).map_err(convert)?;
                if mac {
                    sso::mac::registration_response(&response.body).map(|_| 120)
                } else {
                    sso::registration_interval(&response.body)
                }.map_err(|error| saved::rejection(error, *saved_unverified && mac))
            });
            presence.record(register_command, &registration_result);
            self.status.lock().unwrap().heartbeat_interval_seconds=registration_result?;
            tracing::debug!(operation="login-timing",profile=self.profile.id(),phase="registration",elapsed_ms=registration_at.elapsed().as_millis() as u64,requests=1,code="OK");
            let token_ready=signer.lock().await.as_ref().is_some_and(|o|o.token_ready());self.status.lock().unwrap().token_ready=token_ready;
            self.status.lock().unwrap().registered=true;self.state("registered-awaiting-heartbeat","REGISTER_OK").await;
            let mut next_d2=Instant::now();let mut trigger=started;let mut tick=tokio::time::interval(Duration::from_secs(5));tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut last_metrics = None;
            let disconnected=conn.cancelled();
            let mut acks: futures_util::stream::FuturesUnordered<futures_util::future::BoxFuture<'_,(u32,std::result::Result<(),RequestError>)>>=futures_util::stream::FuturesUnordered::new();
            let mut joins = group_join::Pending::new(self, store, &s.uin, &uid);
            let mut queued=std::collections::VecDeque::<incoming_memory::Pending>::new();
            let mut raw_queue=std::collections::VecDeque::<incoming_memory::Raw>::new();
            let mut buffer=Some(incoming_memory::Buffer::default());
            let mut admitting: Option<futures_util::future::BoxFuture<'_,Result<(core::message::Message,tokio::sync::OwnedSemaphorePermit)>>> = None;
            let mut incoming: futures_util::stream::FuturesOrdered<futures_util::future::BoxFuture<'_,(core::message::Message,tokio::sync::OwnedSemaphorePermit)>>=futures_util::stream::FuturesOrdered::new();
            let mut work:Option<futures_util::future::BoxFuture<'_,crate::business::Completion>>=None;
            let (changed_groups, group_changes) = tokio::sync::mpsc::channel(64);
            let roster = crate::roster::serve(channel(), roster_rx, group_changes);
            tokio::pin!(roster);
            let packets = crate::business::serve(channel(), packet_rx);
            tokio::pin!(packets);
            loop {
                // Slow disk work must not stop draining control pushes. The
                // raw and packed FIFOs share the original 64-message limit.
                if packing.is_none() && let Some(raw)=raw_queue.pop_front() {
                    packing=Some(Box::pin(buffer.take().unwrap().enqueue(raw,store.clone(),cancel)));
                }
                // Admit the head of each owner's queue only. Later messages
                // must not hold the shared budget ahead of an earlier waiter.
                if admitting.is_none() && let Some(message)=queued.pop_front() {
                    admitting=Some(Box::pin(message.admit()));
                }
                // work/packets/roster are polled by this loop and may hold the
                // signer while awaiting HTTP or a security response. Awaiting
                // that lock here would stop polling its owner after a push or
                // timer wins select, permanently stalling sends and heartbeats.
                // Readiness is a UI snapshot, never the authorization check.
                let token_ready=if let Ok(owner)=signer.try_lock() {
                    if let Some(code)=owner.as_ref().and_then(crate::remote::Context::recovery_error) {return Err(convert(Error{code}));}
                    Some(owner.as_ref().is_some_and(|o|o.token_ready()))
                } else {None};
                if let Some(token_ready)=token_ready {self.status.lock().unwrap().token_ready=token_ready;}
                if Instant::now()>=next_d2 {
                let (session_id,mode)=metadata.lock().unwrap().snapshot();
            let heartbeat_at=Instant::now();
            let heartbeat_seq=if let Some((seq,_))=&recovery {*seq} else {conn.sequence()?};
                let heartbeat = if mac {sso::mac::heartbeat()} else {sso::heartbeat(trigger)};
                let heartbeat_result = exchange_at(&conn,s,&key,&d2,&tgt,&uid,&session_id,started,family,mode,sso::D2_HEARTBEAT,&heartbeat,cancel,heartbeat_seq).await.and_then(|response| {
                    saved::require_d2(&response, s, *saved_unverified)?;
                    metadata.lock().unwrap().observe(&response, true).map_err(convert)?;
                    let invalid = |error| saved::rejection(error, false);
                    if recovery.is_some() {
                        let fields = codec::decode(&response.body, 1000).map_err(invalid)?;
                        check(codec::scalar(&fields, 3).map_err(invalid)?.is_some(), "SAVED_HEARTBEAT_INCOMPLETE").map_err(invalid)?;
                    }
                    sso::heartbeat_interval(&response.body, 3).map_err(invalid)
                });
                presence.record(sso::D2_HEARTBEAT, &heartbeat_result);
                let interval=heartbeat_result?;let now=core::clock_micros().map_err(convert)?/1000;
                if self.status.lock().unwrap().heartbeat_count == 0 {tracing::debug!(operation="login-timing",profile=self.profile.id(),phase="first_d2_heartbeat",elapsed_ms=heartbeat_at.elapsed().as_millis() as u64,requests=1,code="OK");}
                if *saved_unverified {tracing::debug!(operation="login-timing",profile=self.profile.id(),phase="saved_ticket_online",code="D2_AUTHENTICATED");*saved_unverified=false;}
                if mac && self.status.lock().unwrap().heartbeat_count == 0 {
                    let mut guard=signer.lock().await;
                    let owner=guard.as_mut().ok_or(Error{code:"CONTEXT_CLOSED"}).map_err(convert)?;
                    crate::remote::cancellable(cancel,owner.mac_login_verified()).await.map_err(convert)?;
                }
                if let Some((_,proof))=recovery.take() {
                    // The QQ session is verified; subsequent security/business
                    // failures must never cause a login fallback.
                    self.status.lock().unwrap().verified_at=Some(now);
                    self.state("restoring-signature","SAVED_SESSION_VERIFIED").await;
                    presence.finish().await;
                    {let mut guard=signer.lock().await;let owner=guard.as_mut().ok_or(Error{code:"CONTEXT_CLOSED"}).map_err(convert)?;
                    crate::remote::cancellable(cancel,owner.verify_recovery(&conn,proof)).await.map_err(convert)?;
                    presence = Presence::bind(Some(owner), &conn, s, &revoked);}
                    channel().verify_signing_ready().await?;
                }
                {
                    let mut st = self.status.lock().unwrap();
                    if cancel.is_cancelled() { return Ok(()); }
                    if st.heartbeat_count == 0 {
                        login_success::record(store, s).map_err(convert)?;
                    }
                    st.heartbeat_count += 1;
                    st.heartbeat_interval_seconds = interval;
                    st.verified_at = Some(now);
                    st.online = true;
                    self.publish_state(&mut st, "online-verified", "D2_AUTHENTICATED");
                }
                if self.status.lock().unwrap().heartbeat_count == 1 {
                    tracing::debug!(operation="login-timing",profile=self.profile.id(),phase="connect_to_online",reused_login_connection=reused,elapsed_ms=connecting_at.elapsed().as_millis() as u64,code="D2_AUTHENTICATED");
                }
                trigger=now/1000;next_d2=Instant::now()+Duration::from_secs(interval);
            }
            tokio::select!{_=cancel.cancelled()=>return Ok(()),_=disconnected.cancelled()=>return Err(RequestError{code:"CONNECTION_CLOSED",delivery:Delivery::Unknown}),
                _=revoked.cancelled()=>return Err(convert(Error{code:"SIGNING_ACCOUNT_REVOKED"})),
                result=&mut health=>{result.map_err(convert)?;return Ok(())},
                result=presence.notified(),if work.is_none()=>{
                    result.map_err(convert)?;
                    work=Some(Box::pin(crate::business::work(channel(),None)));
                },
                _=&mut roster=>return Ok(()),
                _=&mut packets=>return Ok(()),
                Some(())=joins.finish_next()=>{},
                packed=async { packing.as_mut().unwrap().await },if packing.is_some()=>{
                    packing=None;
                    let (ready,message)=packed.map_err(convert)?;
                    buffer=Some(ready);
                    queued.push_back(message);
                },
                message=async { admitting.as_mut().unwrap().await },if admitting.is_some()=>{
                    admitting=None;
                    let (message,permit)=message.map_err(convert)?;
                    let owner=&s.uin;
                    incoming.push_back(Box::pin(async move {(self.resolve_message_sender(message,owner).await,permit)}));
                },
                Some((message,permit))=futures_util::StreamExt::next(&mut incoming),if !incoming.is_empty() && storing.is_none()=>{
                    if seen.contains(&message.event_id, Instant::now()) { continue; }
                    let held_store = store.clone();
                    let root = held_store.root.clone();
                    let owner = s.uin.clone();
                    storing = Some(Box::pin(async move {
                        let permit = Arc::new(permit);
                        let held_permit = permit.clone();
                        let message = Arc::new(message);
                        let copy = message.clone();
                        let stored = crate::messages::run(root, move |root| {
                            let _held_store = held_store;
                            let _held_permit = held_permit;
                            crate::messages::receive(root, &owner, &copy)
                        }).await;
                        (message, stored, permit)
                    }));
                },
                (message, stored, _permit)=async { storing.as_mut().unwrap().await }, if storing.is_some()=>{
                    storing = None;
                    self.publish_received(&s.uin,generation,&message,stored,seen).await;
                },
                complete=async{work.as_mut().unwrap().await},if work.is_some()=>{
                    work=None;let (reply,result)=complete;
                    let recovery_error=result.as_ref().err().filter(|error|crate::remote::recoverable(error.code) || crate::remote::authorization_denied(error.code)).cloned();
                    if let Some(reply)=reply{let _=reply.send(result);} else if let Err(e)=result {
                        tracing::warn!(operation="sign-task",code=e.code);
                        return Err(e);
                    }
                    if let Some(e)=recovery_error{return Err(e)}
                },
                Some(job)=sends.recv(),if work.is_none()=>{
                    if job.cancel.is_cancelled(){let _=job.reply.send(Err(RequestError{code:"ABORTED",delivery:Delivery::NotSent}));continue}
                    work=Some(Box::pin(crate::business::work(channel(),Some(job))));
                },
                _=tick.tick()=>{if conn.idle().await>Duration::from_secs(10){
                    exchange_alive(&conn, s, started, Some(&uid), cancel, &mut presence).await?;
                    self.status.lock().unwrap().transport_heartbeat_count+=1;tracing::debug!(operation="alive",code="ALIVE_OK",generation);}
                    self.owner_pushes.reap_idle();
                    seen.expire(Instant::now());
                    let status = self.status().await;
                    let metrics = (status.transport_heartbeat_count, status.received_messages, status.online);
                    if last_metrics != Some(metrics) {
                        self.events.publish("account-metrics", json!({
                            "generation": generation,
                            "transportHeartbeatCount": status.transport_heartbeat_count,
                            "receivedMessages": status.received_messages,
                            "online": status.online,
                        }));
                        last_metrics = Some(metrics);
                    }
                    if work.is_none()&&signer.try_lock().is_ok_and(|s|s.as_ref().is_some_and(crate::remote::Context::task_ready)){work=Some(Box::pin(crate::business::work(channel(),None)));}
                },
                Some((sequence,ack))=futures_util::StreamExt::next(&mut acks),if !acks.is_empty()=>{
                    match ack {Ok(())=>self.events.publish("message-status",json!({"state":"push-ack-written","sequence":sequence,"generation":generation})),Err(e)=>return Err(e)}
                },
                push=conn.next_push(),if raw_queue.len()+queued.len()+incoming.len()+usize::from(admitting.is_some())+usize::from(packing.is_some())<64=>{let p=push.ok_or(RequestError{code:"CONNECTION_CLOSED",delivery:Delivery::Unknown})?;sso::require_d2(&p,&s.uin).map_err(convert)?;metadata.lock().unwrap().observe(&p,false).map_err(convert)?;
                    if p.command=="ConfigPushSvc.PushReq"{
                        match sso::config_push::parse(&p.body) {
                            Ok(config)=>{
                                if acks.len()>=32{return Err(RequestError{code:"MESSAGE_ACK_LIMIT",delivery:Delivery::NotSent})}
                                let c=&conn;let k=&key;let d=&d2;let t=&tgt;let u=&uid;let (sid,mode)=metadata.lock().unwrap().snapshot();let push_sequence=p.sequence;
                                let body=config.acknowledgement(push_sequence);let push_reserve=p.reserve.clone();
                                acks.push(Box::pin(async move {(push_sequence,write_push_response(c,s,k,d,t,u,&sid,started,family,mode,"ConfigPushSvc.PushResp",&body,&push_reserve,cancel).await)}));
                                self.events.publish("message-status",json!({"state":"config-push-received","configType":config.kind,"generation":generation}));
                            },
                            Err(error)=>self.events.publish("message-status",json!({"state":"config-push-unapplied","code":error.code,"generation":generation})),
                        }
                        continue
                    }
                    if p.command==sso::sync::PUSH{let _=self.owner_pushes.send((generation,OwnerPush::InfoSync(Arc::new(p.body))));continue}
                    if p.command==sso::sync::PARAMS {
                        match sso::sync::params_nonce(&p.body) {
                            Ok(nonce)=>{
                                let result=match sso::sync::online_devices(&p.body) {
                                    Ok(devices)=>{self.status.lock().unwrap().online_devices=Some(devices);Ok(())},
                                    Err(error)=>{self.events.publish("message-status",json!({"state":"online-devices-unavailable","code":error.code}));Err(error)},
                                };
                                let _=self.owner_pushes.send((generation,OwnerPush::OnlineDevices(nonce,result)));
                            },
                            Err(error)=>self.events.publish("message-status",json!({"state":"online-devices-unavailable","code":error.code})),
                        }
                        continue
                    }
                    if p.command!=sso::PUSH{return Err(RequestError{code:"ACCOUNT_KICKED",delivery:Delivery::Unknown})}
                    let (cookie,raw)=core::message::envelope(&p.body).map_err(convert)?;
                    if let Some(cookie)=cookie {
                        if acks.len()>=32{return Err(RequestError{code:"MESSAGE_ACK_LIMIT",delivery:Delivery::NotSent})}
                        let c=&conn;let k=&key;let d=&d2;let t=&tgt;let u=&uid;let (sid,mode)=metadata.lock().unwrap().snapshot();let push_sequence=p.sequence;
                        let push_reserve=p.reserve.clone();let body=codec::bytes(1,cookie);
                        acks.push(Box::pin(async move {(push_sequence,write_push_response(c,s,k,d,t,u,&sid,started,family,mode,sso::ACK,&body,&push_reserve,cancel).await)}));
                    }
                    if let Some(raw)=raw {match core::message::decode(&raw){Ok(m)=>{
                        // Poll lookups alongside the roster service; awaiting one
                        // in this branch would stop the service answering it.
                        let raw=incoming_memory::Raw::new(raw,&m);
                        drop(m);
                        raw_queue.push_back(raw);
                    },Err(e)=>{
                        let converted=if e.code=="MESSAGE_TYPE_UNSUPPORTED" {
                            use crate::core::message::PushNotification;
                            match core::interactions::decode(&raw,s.uin.parse().expect("validated owner")) {
                                Ok(Some(core::interactions::Notice::Ptt(result)))=>{let _=self.owner_pushes.send((generation,OwnerPush::Transcription(result)));Ok(None)},
                                Ok(Some(core::interactions::Notice::Poke(p)))=>crate::messages::poke(&store.root,s.uin.parse().unwrap(),&uid,p),
                                Ok(Some(core::interactions::Notice::Reaction(r)))=>crate::messages::reaction(&store.root,s.uin.parse().unwrap(),&uid,r),
                                Err(error)=>Err(error),
                                Ok(None)=>match core::message::notification(&raw) {
                                Ok(Some(PushNotification::OnlineDevices(devices))) => {
                                    self.status.lock().unwrap().online_devices = Some(devices);
                                    Ok(None)
                                }
                                Ok(Some(PushNotification::FriendRequest(request))) =>
                                    crate::messages::friend_request(&store.root, s.uin.parse().expect("validated account UIN"), &uid, request),
                                Ok(Some(PushNotification::Group(n))) => {
                                    if matches!(n.kind, "group_admin" | "group_increase" | "group_decrease")
                                        && changed_groups.try_send(n.group).is_err() {
                                        // 突发通知超出队列时，宁可清空所有名单也不能漏掉撤权。
                                        self.cache_epoch.fetch_add(1,std::sync::atomic::Ordering::SeqCst);
                                    }
                                    joins.handle(n)
                                },
                                Ok(Some(PushNotification::RosterChanged(operations))) => {
                                    self.cache_epoch.fetch_add(1,std::sync::atomic::Ordering::SeqCst);
                                    self.events.publish("message-status",json!({"state":"roster-cache-invalidated","operations":operations}));
                                    Ok(None)
                                },
                                Ok(Some(PushNotification::GroupAppUpdate))=>{
                                    self.events.publish("message-status",json!({"state":"group-app-update"}));Ok(None)
                                },
                                Ok(Some(PushNotification::Recall(notices))) => {
                                    let mut failure=None;
                                    for notice in notices {
                                        match crate::messages::recall(&store.root,s.uin.parse().unwrap(),&uid,notice) {
                                            Ok(Some(event))=>self.events.publish_onebot(&s.uin,event),
                                            Ok(None)=>{},Err(e)=>failure=Some(e),
                                        }
                                    }
                                    failure.map_or(Ok(None),Err)
                                },
                                Ok(None) => Err(e),
                                Err(error) => Err(error),
                                }
                            }
                        }else{Err(e)};
                        match converted{
                            Ok(Some(event))=>{self.events.publish_onebot(&s.uin,event);},
                            Ok(None)=>{},
                            Err(e)=>{
                                let mut detail=core::message::push_diagnostics(&raw);
                                detail["state"]="message-unsupported".into();detail["code"]=e.code.into();
                                self.events.publish("message-status",detail);
                            },
                        }
                    }}}
                }
            }}
        }.await;
        // A started spool write owns the store until its blocking job finishes.
        // A job still waiting for an I/O slot returns ABORTED immediately when
        // cancelled; it has no disk work to drain or owner lock to retain.
        if let Some(packing) = packing.take() {
            let _ = packing.await;
        }
        // A started blocking commit cannot be cancelled. Drain it before the
        // owner releases its store lock or another generation can start.
        if let Some(storing) = storing.take() {
            let (message, stored, _permit) = storing.await;
            self.publish_received(&s.uin, generation, &message, stored, seen)
                .await;
        }
        *self.roster_queries.lock().await = None;
        *self.packets.lock().await = None;
        *self.sender.lock().await = None;
        conn.close().await;
        presence.finish().await;
        let result = if revoked.is_cancelled() {
            Err(convert(Error {
                code: "SIGNING_ACCOUNT_REVOKED",
            }))
        } else {
            result
        };
        // A TCP reconnect retains this owner's authenticated signing SDK.
        // The next connection advances its generation; run awaits final close.
        *initial_signer = signer.lock().await.take();
        if let Some(owner) = initial_signer.as_mut()
            && !result.as_ref().is_err_and(|error| {
                crate::remote::recoverable(error.code)
                    || crate::remote::authorization_denied(error.code)
            })
        {
            owner.unresolved().await.map_err(convert)?;
        }
        result
    }
}
async fn exchange_alive(
    conn: &Connection,
    session: &Session,
    started: u64,
    uid: Option<&str>,
    cancel: &CancellationToken,
    presence: &mut Presence,
) -> std::result::Result<(), RequestError> {
    let sequence = conn.sequence()?;
    let mac = session.profile == core::profile::Profile::Mac.id();
    let uin = session.uin.parse().expect("validated session");
    let wire = if mac {
        sso::alive_mac(sequence, &session.device_id, started, uid, uin)
    } else {
        sso::alive(sequence, &session.device_id, started, uid)
    }
    .map_err(|error| RequestError {
        code: error.code,
        delivery: Delivery::NotSent,
    })?;
    let result = conn
        .exchange(sequence, sso::ALIVE, wire, Duration::from_secs(3), cancel)
        .await
        .and_then(|response| {
            if mac {
                sso::check_alive_mac(&response, uin)
            } else {
                sso::check_alive(&response)
            }
            .map_err(|error| saved::rejection(error, false))
        });
    presence.record(sso::ALIVE, &result);
    result
}

#[allow(clippy::too_many_arguments)]
async fn write_push_response(
    c: &Connection,
    s: &Session,
    key: &[u8; 16],
    d2: &[u8],
    tgt: &[u8],
    uid: &str,
    sid: &[u8],
    started: u64,
    family: u8,
    mode: u8,
    command: &str,
    body: &[u8],
    push_reserve: &[u8],
    cancel: &CancellationToken,
) -> std::result::Result<(), RequestError> {
    let convert = |e: Error| RequestError {
        code: e.code,
        delivery: Delivery::NotSent,
    };
    let seq = c.sequence()?;
    let reserve = sso::reserve_for(
        core::profile::Profile::parse(&s.profile).map_err(convert)?,
        &s.device_id,
        started,
        Some(uid),
        true,
    )
    .map_err(convert)?;
    let reserve = sso::push_ack_reserve(&reserve, push_reserve).map_err(convert)?;
    let frame = sso::encode_authenticated(
        &sso::Request {
            command,
            sequence: seq,
            body,
            app_id: s.sso_app_id,
            device: &s.device_id,
            reserve: &reserve,
            family,
        },
        &sso::Tickets {
            uin: &s.uin,
            d2,
            key,
            tgt,
            session_id: sid,
        },
        mode,
        None,
    )
    .map_err(convert)?;
    c.write_oneway(seq, command, frame, Duration::from_secs(15), cancel)
        .await
}
#[allow(clippy::too_many_arguments)]
async fn exchange_at(
    c: &Connection,
    s: &Session,
    key: &[u8; 16],
    d2: &[u8],
    tgt: &[u8],
    uid: &str,
    sid: &[u8],
    started: u64,
    family: u8,
    mode: u8,
    command: &str,
    body: &[u8],
    cancel: &CancellationToken,
    seq: u32,
) -> std::result::Result<sso::Response, RequestError> {
    let convert = |e: Error| RequestError {
        code: e.code,
        delivery: Delivery::NotSent,
    };
    let reserve = sso::reserve_for(
        core::profile::Profile::parse(&s.profile).map_err(convert)?,
        &s.device_id,
        started,
        Some(uid),
        true,
    )
    .map_err(convert)?;
    let frame = sso::encode_authenticated(
        &sso::Request {
            command,
            sequence: seq,
            body,
            app_id: s.sso_app_id,
            device: &s.device_id,
            reserve: &reserve,
            family,
        },
        &sso::Tickets {
            uin: &s.uin,
            d2,
            key,
            tgt,
            session_id: sid,
        },
        mode,
        None,
    )
    .map_err(convert)?;
    let response = c
        .exchange(seq, command, frame, Duration::from_secs(15), cancel)
        .await?;
    check(response.protocol == 12, "SSO_AUTHENTICATION_MISMATCH").map_err(convert)?;
    Ok(response)
}
fn registration(s: &Session, store: &Store) -> Result<Vec<u8>> {
    let device = crate::device::Device::load(store)?;
    check(
        device.profile == s.profile
            && device.device_id == s.device_id
            && device.device_name == s.device_name,
        "SESSION_BINDING_MISMATCH",
    )?;
    let os = device.os_version;
    Ok([
        codec::bytes(1, &s.device_id),
        codec::uint(2, 0),
        codec::bytes(3, core::profile::Profile::parse(&s.profile)?.version()),
        codec::uint(4, 0),
        codec::uint(5, 2052),
        codec::bytes(
            6,
            [
                codec::bytes(1, &s.device_name),
                codec::bytes(2, core::profile::Profile::parse(&s.profile)?.os()),
                codec::bytes(3, os.trim()),
                codec::bytes(4, []),
                codec::bytes(5, []),
            ]
            .concat(),
        ),
        codec::uint(7, 0),
        codec::uint(8, 0),
        codec::uint(9, 1),
        codec::bytes(10, [codec::uint(1, 0), codec::uint(2, 0)].concat()),
        codec::uint(11, 0),
        codec::uint(12, 1),
        codec::bytes(14, [codec::uint(1, 0), codec::uint(2, 0)].concat()),
        codec::uint(16, 9),
        codec::uint(17, 0),
        codec::uint(18, 0),
    ]
    .concat())
}

#[cfg(test)]
mod session_tests {
    use super::*;
    pub(super) fn session_fixture() -> serde_json::Value {
        let uid = hex::encode(codec::bytes(
            9,
            codec::bytes(11, codec::bytes(1, "u_synthetic")),
        ));
        json!({"schema":1,"format":"Tong/session/v1","profile":core::PROFILE,"phase":"tickets-issued","deviceId":"1234567890abcdef1234567890abcdef","deviceName":"synthetic","ssoAppId":537403759,"uin":"12345678","authenticated":false,"registered":false,"d2":"01","d2Key":"07070707070707070707070707070707","tgt":"02","ticketTlvs":{"323":"01","773":"07070707070707070707070707070707","266":"02","1347":uid},"outerTlvs":{},"signingMode":2})
    }
    #[test]
    fn ticket_file_is_bounded_canonical_and_never_saved_authentication() {
        let good = session_fixture();
        let s = Session::parse(&serde_json::to_vec(&good).unwrap()).unwrap();
        let saved = serde_json::to_value(s).unwrap();
        assert!(saved.get("issuedAt").is_none());
        assert!(saved.get("verifiedAt").is_none());
        for (key, value) in [
            ("authenticated", json!(true)),
            ("registered", json!(true)),
            ("issuedAt", json!(null)),
            ("verifiedAt", json!("invalid")),
            ("signingMode", json!(null)),
            ("uin", json!("012345678")),
        ] {
            let mut invalid = good.clone();
            invalid[key] = value;
            assert!(Session::parse(&serde_json::to_vec(&invalid).unwrap()).is_err());
        }
        for (tag, value) in [("01", "aa"), ("65536", "aa"), ("4", "A0"), ("4", "1")] {
            let mut invalid = good.clone();
            invalid["ticketTlvs"][tag] = value.into();
            assert!(Session::parse(&serde_json::to_vec(&invalid).unwrap()).is_err());
        }
        assert!(Session::parse(&vec![b' '; 1024 * 1024 + 1]).is_err());
    }
    #[tokio::test]
    async fn account_exposes_only_the_current_signing_rejection() {
        let f = signing_fixture::fixture().await;
        let endpoint = crate::remote::Endpoint::new_tong(&f.url, "fixture").unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join(".private/account");
        let device = crate::device::Device::generate("fixture").unwrap();
        Store::acquire(&root)
            .unwrap()
            .write("device.json", &serde_json::to_vec(&device).unwrap())
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut account = Account::with_remote_pending(root, Events::new(), false, endpoint);
        Arc::get_mut(&mut account).unwrap().address = listener.local_addr().unwrap().to_string();
        for (message, code, remote) in [
            (
                "DEVICE_SIGNING_BUSY",
                "SIGNING_DEVICE_BUSY",
                "DEVICE_SIGNING_BUSY",
            ),
            (
                "private-response",
                "SIGNING_REMOTE_REJECTED",
                "UNRECOGNIZED_REMOTE_ERROR",
            ),
        ] {
            f.state.lock().unwrap().reject = Some(("create".into(), 409, message));
            let mode = StartMode::Password(crate::login::Credentials {
                uin: signing_fixture::UIN,
                password: zeroize::Zeroizing::new("fixture-password".to_owned()),
            });
            let attempt = account.start_locked(mode, false).await.unwrap();
            let task = account.task.lock().await.take().unwrap();
            timeout(Duration::from_secs(5), task)
                .await
                .unwrap()
                .unwrap();
            let status = account.status().await;
            assert_eq!(status.login_attempt_id, Some(attempt));
            assert_eq!(status.failure_code(), Some(code));
            let data = json!(status);
            let rejection = &data["signingRejection"];
            assert_eq!(rejection["code"], code);
            assert_eq!(rejection["remoteCode"], remote);
            assert_eq!(rejection["route"], "create-context");
            assert_eq!(rejection["httpStatus"], 409);
            assert_eq!(rejection["remoteApiCode"], 1409);
            assert!(!data.to_string().contains("private-response"));
        }
    }

    #[tokio::test]
    async fn terminal_run_waits_for_signing_release_before_immediate_restart() {
        for cancelled in [false, true] {
            let f = signing_fixture::fixture().await;
            let endpoint = crate::remote::Endpoint::new_tong(&f.url, "fixture").unwrap();
            let device = crate::device::Device::generate("fixture").unwrap();
            let signer = endpoint.open(&device, "0").await.unwrap();
            f.state.lock().unwrap().delay = Some("close".into());
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join(".private/account");
            let store = Store::acquire(&root).unwrap();
            let account = Account::new(root, Events::new(), false);
            let cancel = CancellationToken::new();
            if cancelled {
                cancel.cancel();
            }
            let mut session =
                Session::parse(&serde_json::to_vec(&session_fixture()).unwrap()).unwrap();
            session.device_id = device.device_id.clone();
            let result = account
                .run(session, &store, &cancel, Some(signer), None)
                .await;
            if cancelled {
                result.unwrap();
            } else {
                // Failure before TCP connection must also release the signer.
                assert_eq!(result.unwrap_err().code, "ACCOUNT_DEVICE_MISSING");
            }
            assert_eq!(f.state.lock().unwrap().phase, "Closed");
            f.state.lock().unwrap().generation = 0;
            let mut restarted = endpoint.open(&device, "0").await.unwrap();
            restarted.close().await;
        }
    }
}
#[cfg(test)]
mod synthetic_peer {
    use super::*;
    use crate::core::codec::{Reader, sized32};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    const UIN: &str = "12345678";
    const KEY: [u8; 16] = [9; 16];
    pub(super) fn response(command: &str, seq: u32, body: Vec<u8>, uin: &str) -> Vec<u8> {
        let alive = command == sso::ALIVE;
        let h = [
            seq.to_be_bytes().to_vec(),
            vec![0; 4],
            sized32([]),
            sized32(command),
            sized32([]),
            vec![0; 4],
            sized32([]),
        ]
        .concat();
        let b = [sized32(h), sized32(body)].concat();
        let b = if alive {
            b
        } else {
            core::crypto::tea_encrypt(&b, &KEY).unwrap()
        };
        sized32(
            [
                if alive { 13u32 } else { 12u32 }.to_be_bytes().to_vec(),
                vec![if alive { 0 } else { 1 }, 0],
                sized32(if alive { "" } else { uin }),
                b,
            ]
            .concat(),
        )
    }
    pub(super) async fn request(peer: &mut tokio::net::TcpStream) -> (u32, String) {
        let n = peer.read_u32().await.unwrap() as usize;
        let mut b = vec![0; n - 4];
        peer.read_exact(&mut b).await.unwrap();
        let mut r = Reader::new(&b);
        let version = r.u32().unwrap();
        r.u8().unwrap();
        if version == 13 {
            let seq = r.u32().unwrap();
            r.u8().unwrap();
            r.sized32().unwrap();
            let mut h = Reader::new(r.sized32().unwrap());
            return (
                seq,
                String::from_utf8(h.sized32().unwrap().to_vec()).unwrap(),
            );
        }
        r.sized32().unwrap();
        r.u8().unwrap();
        r.sized32().unwrap();
        let plain = core::crypto::tea_decrypt(r.bytes(r.remaining()).unwrap(), &KEY).unwrap();
        let mut p = Reader::new(&plain);
        let mut h = Reader::new(p.sized32().unwrap());
        let seq = h.u32().unwrap();
        h.bytes(20).unwrap();
        h.sized32().unwrap();
        (
            seq,
            String::from_utf8(h.sized32().unwrap().to_vec()).unwrap(),
        )
    }
    async fn roster_reply(peer: &mut tokio::net::TcpStream, seq: u32, command: &str) -> bool {
        let body = match command {
            core::contacts::MEMBERS => codec::bytes(
                4,
                [
                    codec::uint(1, 123456),
                    codec::bytes(
                        2,
                        [
                            codec::bytes(
                                1,
                                [codec::uint(4, 12345679), codec::bytes(2, "u_sender")].concat(),
                            ),
                            codec::uint(107, 2),
                        ]
                        .concat(),
                    ),
                ]
                .concat(),
            ),
            core::contacts::ROBOT_RANGES => codec::bytes(
                4,
                codec::bytes(
                    5,
                    [
                        codec::uint(1, 1),
                        codec::bytes(2, [codec::uint(1, 10000), codec::uint(2, 10001)].concat()),
                    ]
                    .concat(),
                ),
            ),
            _ => return false,
        };
        peer.write_all(&response(command, seq, body, UIN))
            .await
            .unwrap();
        true
    }

    fn message() -> Vec<u8> {
        let raw = [
            codec::bytes(
                1,
                [
                    codec::uint(1, 12345679),
                    codec::bytes(8, codec::uint(1, 123456)),
                ]
                .concat(),
            ),
            codec::bytes(
                2,
                [
                    codec::uint(1, 82),
                    codec::uint(4, 42),
                    codec::uint(5, 99),
                    codec::uint(6, 1795943500),
                ]
                .concat(),
            ),
            codec::bytes(
                3,
                codec::bytes(
                    1,
                    [
                        codec::bytes(
                            2,
                            codec::bytes(1, codec::bytes(1, "synthetic partial text")),
                        ),
                        codec::bytes(2, codec::bytes(2, [1, 2])),
                    ]
                    .concat(),
                ),
            ),
        ]
        .concat();
        [
            codec::bytes(1, raw),
            codec::uint(3, 1),
            codec::bytes(4, b"synthetic-cookie"),
        ]
        .concat()
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn register_d2_duplicate_push_oneway_ack_and_auth_failure() {
        register_and_push(false).await;
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn linux_reused_login_socket_preserves_d2_verification_and_pushes() {
        register_and_push(true).await;
    }
    fn session_fixture(root: &std::path::Path) -> Session {
        let store = Store::acquire(root).unwrap();
        let tickets = HashMap::from([
            ("323".into(), "01".into()),
            ("773".into(), hex::encode(KEY)),
            ("266".into(), "02".into()),
            (
                "1347".into(),
                hex::encode(codec::bytes(
                    9,
                    codec::bytes(11, codec::bytes(1, "u_synthetic")),
                )),
            ),
        ]);
        let session = Session {
            schema: 1,
            format: "Tong/session/v1".into(),
            profile: core::PROFILE.into(),
            phase: "tickets-issued".into(),
            device_id: "1234567890abcdef1234567890abcdef".into(),
            device_name: "SyntheticPeer".into(),
            sso_app_id: 537403759,
            uin: UIN.into(),
            authenticated: false,
            registered: false,
            d2: "01".into(),
            d2_key: hex::encode(KEY),
            tgt: "02".into(),
            ticket_tlvs: tickets,
            outer_tlvs: HashMap::new(),
            signing_mode: Some(2),
            issued_at: None,
            verified_at: None,
        };
        store
            .write("session-state.json", &serde_json::to_vec(&session).unwrap())
            .unwrap();
        let mut device = crate::device::Device::generate("synthetic-kernel").unwrap();
        device.device_id = session.device_id.clone();
        device.device_name = session.device_name.clone();
        store
            .write("device.json", &serde_json::to_vec(&device).unwrap())
            .unwrap();
        session
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slow_buffer_io_preserves_push_intake_control_and_commit_order() {
        slow_buffer_io(false).await;
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancelling_queued_buffer_io_releases_store_without_an_io_slot() {
        slow_buffer_io(true).await;
    }
    async fn slow_buffer_io(cancel_while_waiting: bool) {
        const COUNT: u32 = 40;
        const CONTROL: &[u8] = b"control-during-slow-buffer-io";
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join(".private/account");
        let session = session_fixture(&root);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let events = Events::new();
        let mut messages = events.onebot_events(UIN);
        let mut account = Account::with_remote(
            root.clone(),
            events,
            false,
            crate::remote::Endpoint::new_tong("http://127.0.0.1:1", &"s".repeat(40)).unwrap(),
            UIN.into(),
        );
        Arc::get_mut(&mut account).unwrap().address = listener.local_addr().unwrap().to_string();
        let mut owner = account.owner_pushes();
        let (start, started) = tokio::sync::oneshot::channel();
        let cancel = CancellationToken::new();
        let peer_stop = cancel.clone();
        let peer = tokio::spawn(async move {
            let (mut p, _) = listener.accept().await.unwrap();
            for command in [sso::ALIVE, sso::REGISTER, sso::D2_HEARTBEAT] {
                let (seq, actual) = request(&mut p).await;
                assert_eq!(actual, command);
                let body = if command == sso::ALIVE {
                    4u32.to_be_bytes().to_vec()
                } else if command == sso::REGISTER {
                    [codec::uint(1, 0), codec::uint(4, 120)].concat()
                } else {
                    codec::uint(3, 120)
                };
                p.write_all(&response(command, seq, body, UIN))
                    .await
                    .unwrap();
            }
            started.await.unwrap();
            for sequence in 1..=COUNT {
                let raw = [
                    codec::bytes(
                        1,
                        [
                            codec::uint(1, 12345679),
                            codec::bytes(8, codec::uint(1, 123456)),
                        ]
                        .concat(),
                    ),
                    codec::bytes(
                        2,
                        [
                            codec::uint(1, 82),
                            codec::uint(4, sequence.into()),
                            codec::uint(5, sequence.into()),
                            codec::uint(6, 1795943500),
                        ]
                        .concat(),
                    ),
                    codec::bytes(
                        3,
                        codec::bytes(
                            1,
                            codec::bytes(
                                2,
                                codec::bytes(
                                    1,
                                    codec::bytes(1, format!("buffer-message-{sequence}")),
                                ),
                            ),
                        ),
                    ),
                ]
                .concat();
                p.write_all(&response(
                    sso::PUSH,
                    100 + sequence,
                    codec::bytes(1, raw),
                    UIN,
                ))
                .await
                .unwrap();
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            p.write_all(&response(sso::sync::PUSH, 200, CONTROL.to_vec(), UIN))
                .await
                .unwrap();
            loop {
                let (seq, command) = tokio::select! { biased;
                    _ = peer_stop.cancelled() => break,
                    request = request(&mut p) => request,
                };
                if !roster_reply(&mut p, seq, &command).await {
                    assert_eq!(command, sso::ACK);
                }
            }
        });
        let stop = cancel.clone();
        let this = account.clone();
        let running = tokio::spawn(async move {
            let store = Store::acquire(&this.root).unwrap();
            this.status.lock().unwrap().running = true;
            let result = this.run(session, &store, &stop, None, None).await;
            this.status.lock().unwrap().running = false;
            result
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            while !account.status().await.online {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        // Block every compression/spool worker. Forty paced pushes exceed the
        // transport's 32-push queue, but fit the account's 64-message budget.
        let hold = tokio::time::timeout(Duration::from_secs(3), incoming_memory::hold_io())
            .await
            .unwrap();
        start.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let OwnerPush::InfoSync(body) = owner.recv().await.unwrap().1 {
                    assert_eq!(body.as_slice(), CONTROL);
                    break;
                }
            }
        })
        .await
        .expect("control push must be delivered while buffer I/O is blocked");
        assert!(account.status().await.online);
        assert!(!running.is_finished());
        assert_eq!(account.status().await.received_messages, 0);
        assert!(matches!(
            messages.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
        if cancel_while_waiting {
            // The control marker follows all forty messages in wire order, so
            // intake has already reached packing while every I/O slot is held.
            // Stop and reacquire the owner before making any slot available.
            cancel.cancel();
            tokio::time::timeout(Duration::from_secs(2), running)
                .await
                .expect("waiting for unrelated I/O must not delay cancellation")
                .unwrap()
                .unwrap();
            assert!(!account.status().await.online);
            assert_eq!(account.status().await.received_messages, 0);
            let store = Store::acquire(&root).expect("cancelled packing must release its Store");
            tokio::time::timeout(Duration::from_secs(2), peer)
                .await
                .unwrap()
                .unwrap();
            drop(store);
            drop(hold);
            return;
        }
        drop(hold);
        tokio::time::timeout(Duration::from_secs(10), async {
            let mut previous_id = 0;
            for sequence in 1..=COUNT {
                let event = messages.recv().await.unwrap();
                assert_eq!(event["post_type"], "message");
                assert_eq!(event["message_seq"], sequence);
                assert_eq!(
                    event["message"][0]["data"]["text"],
                    format!("buffer-message-{sequence}")
                );
                let id = event["message_id"].as_i64().unwrap();
                assert!(id > previous_id);
                previous_id = id;
                // Delivery must follow the SQLite commit, even after a backlog.
                let stored = crate::messages::get(&root, id).unwrap();
                assert_eq!(stored["message_seq"], sequence);
                assert_eq!(stored["message"], event["message"]);
            }
            while account.status().await.received_messages != u64::from(COUNT) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(account.status().await.online);
        cancel.cancel();
        tokio::time::timeout(Duration::from_secs(3), running)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(3), peer)
            .await
            .unwrap()
            .unwrap();
        Store::acquire(&root).unwrap();
    }
    async fn register_and_push(reuse: bool) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join(".private/account");
        let session = session_fixture(&root);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let events = Events::new();
        let mut account = Account::with_remote(
            root.clone(),
            events.clone(),
            false,
            crate::remote::Endpoint::new_tong("http://127.0.0.1:1", &"s".repeat(40)).unwrap(),
            UIN.into(),
        );
        Arc::get_mut(&mut account).unwrap().address = listener.local_addr().unwrap().to_string();
        let (bad_tx, bad_rx) = tokio::sync::oneshot::channel();
        let peer = tokio::spawn(async move {
            let (mut p, _) = listener.accept().await.unwrap();
            for command in [sso::ALIVE, sso::REGISTER, sso::D2_HEARTBEAT] {
                let (seq, actual) = request(&mut p).await;
                assert_eq!(actual, command);
                let b = if command == sso::ALIVE {
                    4u32.to_be_bytes().to_vec()
                } else if command == sso::REGISTER {
                    [codec::uint(1, 0), codec::uint(4, 120)].concat()
                } else {
                    codec::uint(3, 120)
                };
                p.write_all(&response(command, seq, b, UIN)).await.unwrap();
            }
            let push = response(sso::PUSH, 100, message(), UIN);
            p.write_all(&[push.clone(), push].concat()).await.unwrap();
            let mut acks = 0;
            let mut members = false;
            let mut ranges = false;
            while acks < 2 || !members || !ranges {
                let (seq, command) = request(&mut p).await;
                if command == sso::ACK {
                    acks += 1;
                } else {
                    assert!(roster_reply(&mut p, seq, &command).await, "{command}");
                    members |= command == core::contacts::MEMBERS;
                    ranges |= command == core::contacts::ROBOT_RANGES;
                }
            }
            let _ = bad_rx.await;
            p.write_all(&response(sso::PUSH, 101, message(), "12345677"))
                .await
                .unwrap();
            let mut b = [0];
            let _ = p.read(&mut b).await;
        });
        // This test exercises the authenticated TCP loop only. Login and signing
        // have separate Tong.sign lifecycle tests; do not bypass them through an
        // obsolete signing protocol when constructing the synthetic session.
        let ready = if reuse {
            let conn = Connection::connect(&account.address, 1, None, &CancellationToken::new())
                .await
                .unwrap();
            let started = core::clock_micros().unwrap() / 1_000_000;
            let seq = conn.sequence().unwrap();
            conn.pause_after(seq);
            let wire = sso::alive_for(
                core::profile::Profile::Linux,
                seq,
                &session.device_id,
                started,
                None,
            )
            .unwrap();
            let response = conn
                .exchange(
                    seq,
                    sso::ALIVE,
                    wire,
                    Duration::from_secs(2),
                    &CancellationToken::new(),
                )
                .await
                .unwrap();
            sso::check_alive(&response).unwrap();
            conn.install_login_key(KEY).unwrap();
            Some(crate::login::ReadyConnection {
                conn,
                started,
                family: 1,
            })
        } else {
            None
        };
        let this = account.clone();
        let running = tokio::spawn(async move {
            let store = Store::acquire(&this.root).unwrap();
            this.status.lock().unwrap().running = true;
            let result = this
                .run(session, &store, &CancellationToken::new(), None, ready)
                .await;
            this.status.lock().unwrap().running = false;
            result
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if events
                    .recent()
                    .iter()
                    .filter(|e| e.data["state"] == "push-ack-written")
                    .count()
                    == 2
                    && account.status().await.received_messages == 1
                    && events.recent().iter().any(|e| e.kind == "message")
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await
            }
        })
        .await
        .unwrap();
        let status = account.status().await;
        assert!(status.online);
        assert_eq!(status.heartbeat_count, 1);
        assert_eq!(status.received_messages, 1);
        let recent = events.recent();
        assert_eq!(
            recent
                .iter()
                .filter(|e| e.data["code"] == "D2_AUTHENTICATED")
                .count(),
            1,
            "the peer confirmed exactly one D2, including the immediate maintenance tick"
        );
        assert!(!recent.iter().any(|e| e.kind == "account-metrics"));
        let messages = events
            .recent()
            .into_iter()
            .filter(|e| e.kind == "message")
            .collect::<Vec<_>>();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].data["completeText"], false);
        bad_tx.send(()).unwrap();
        let failure = tokio::time::timeout(Duration::from_secs(3), running)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert_eq!(failure.code, "SSO_AUTHENTICATION_MISMATCH");
        assert!(!account.status().await.online);
        peer.await.unwrap();
        Store::acquire(&root).unwrap();
    }
}

#[cfg(test)]
#[tokio::test]
async fn login_attempt_reads_and_submission_wait_for_the_same_task_lock() {
    let temp = tempfile::tempdir().unwrap();
    let account = Account::new(temp.path().join(".private"), Events::new(), false);
    let first = Some(uuid::Uuid::new_v4());
    let next = Some(uuid::Uuid::new_v4());
    account.status.lock().unwrap().login_attempt_id = first;
    let task = account.task.lock().await;
    let mut qr = std::pin::pin!(account.qr_for(first));
    let mut get = std::pin::pin!(account.verification_for(first));
    let mut post = std::pin::pin!(account.verify_for(
        first,
        uuid::Uuid::new_v4(),
        crate::login::Answer::Device
    ));
    // 三个请求已到达但必须等切换完成，不能提前通过旧编号校验。
    tokio::select! {
        biased;
        _ = &mut qr => panic!("二维码读取绕过任务锁"),
        _ = &mut get => panic!("验证查询绕过任务锁"),
        _ = &mut post => panic!("验证提交绕过任务锁"),
        _ = tokio::task::yield_now() => {}
    }
    account.status.lock().unwrap().login_attempt_id = next;
    *account.qr.lock().await = Some(crate::login::QrImage {
        image: vec![42],
        expires_at: u64::MAX,
    });
    drop(task);
    for error in [qr.await.err(), get.await.err(), post.await.err()] {
        assert_eq!(error.unwrap().code, "LOGIN_ATTEMPT_CHANGED");
    }
    assert_eq!(
        account.qr_for(next).await.unwrap().1.unwrap().image,
        vec![42]
    );
}
