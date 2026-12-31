use super::{Context, Endpoint, TaskKind};
use crate::{
    account::Session,
    core::{profile::Profile, sso},
    store::Store,
    transport::{Connection, Delivery, RequestError},
};
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, OnceLock, Weak},
    time::Duration,
};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

mod socket;

#[derive(Default)]
pub(super) struct Client {
    pub(super) traffic: super::traffic::Traffic,
    id: OnceLock<Uuid>,
    path: Mutex<Option<String>>,
    sender: OnceLock<mpsc::Sender<Report>>,
    targets: Mutex<BTreeMap<Uuid, RevokeTarget>>,
    links: Mutex<BTreeMap<Uuid, Arc<Link>>>,
    pub(super) changed: Arc<Notify>,
    pub(super) boot_changed: Notify,
    http_recovered: Arc<Notify>,
    pub(super) boot: Mutex<Option<String>>,
    pub(super) control: AtomicBool,
}

struct Link {
    endpoint: Weak<Endpoint>,
    profile: Profile,
    generation: u64,
    connection: u64,
    boot: String,
    tasks: Arc<Tasks>,
}

#[derive(Default)]
pub(super) struct Tasks {
    mode: Mutex<Mode>,
    wake: Notify,
    flushing: AtomicBool,
}

#[derive(Clone, Copy, Default)]
enum Mode {
    #[default]
    Poll,
    Connecting(std::time::Instant),
    Probing,
    Waiting,
    Due(TaskKind),
    Expired,
}

impl Tasks {
    pub(super) fn ready(&self, poll: bool) -> bool {
        match *self.mode.lock().unwrap() {
            Mode::Poll => poll,
            Mode::Connecting(until) => poll && std::time::Instant::now() >= until,
            Mode::Due(_) => true,
            _ => false,
        }
    }

    pub(super) fn take(&self, poll: bool, fallback: TaskKind) -> Option<TaskKind> {
        let mut mode = self.mode.lock().unwrap();
        match *mode {
            Mode::Due(kind) => {
                *mode = Mode::Waiting;
                Some(kind)
            }
            Mode::Poll if poll => Some(fallback),
            Mode::Connecting(until) if poll && std::time::Instant::now() >= until => {
                *mode = Mode::Poll;
                Some(fallback)
            }
            _ => None,
        }
    }

    fn update(&self, mode: Mode) {
        *self.mode.lock().unwrap() = mode;
        if matches!(mode, Mode::Due(_) | Mode::Expired) {
            self.wake.notify_one();
        }
    }
}

struct RevokeTarget {
    uin: u32,
    revoked: CancellationToken,
}

impl Client {
    /// A broken WS can coincide with a complete network outage. Open the
    /// fallback only after one shared HTTP request has reached the endpoint.
    pub(super) fn http_available(&self) {
        let mut recovered = false;
        for link in self.links.lock().unwrap().values() {
            let mut mode = link.tasks.mode.lock().unwrap();
            if matches!(*mode, Mode::Probing) {
                recovered = true;
                *mode = Mode::Connecting(
                    std::time::Instant::now() + Duration::from_secs(3) + super::jitter(5000),
                );
            }
        }
        if recovered {
            // Give the shared socket a chance to rebind before fallback opens.
            // A successful discovery by the socket itself needs no later wakeup.
            self.http_recovered.notify_waiters();
        }
    }

    pub(super) fn instance(&self) -> Uuid {
        *self.id.get_or_init(Uuid::new_v4)
    }

    pub(super) fn use_store(&self, store: &Store) {
        self.id.get_or_init(|| {
            let name = "presence-client-id";
            match store.read(name) {
                Ok(Some(bytes)) => {
                    if let Ok(id) = Uuid::try_parse_ascii(&bytes) {
                        return id;
                    }
                }
                Ok(None) => {
                    let id = Uuid::new_v4();
                    if store.write(name, id.to_string().as_bytes()).is_ok() {
                        return id;
                    }
                }
                Err(_) => {}
            }
            tracing::warn!(
                operation = "presence",
                code = "PRESENCE_CLIENT_ID_TEMPORARY"
            );
            Uuid::new_v4()
        });
    }

    pub(super) fn observe_path(&self, value: &Value) {
        *self.path.lock().unwrap() = value
            .as_str()
            .filter(|path| {
                (2..=2048).contains(&path.len())
                    && path.starts_with('/')
                    && path[1..].split('/').all(|part| {
                        !matches!(part, "" | "." | "..")
                            && part
                                .bytes()
                                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
                    })
            })
            .map(str::to_owned);
    }

    fn sender(self: &Arc<Self>) -> &mpsc::Sender<Report> {
        self.sender.get_or_init(|| {
            let (sender, receiver) = mpsc::channel(socket::MAX_QUEUED);
            tokio::spawn(socket::run(
                receiver,
                Arc::downgrade(self),
                self.changed.clone(),
            ));
            sender
        })
    }

    fn submit(self: &Arc<Self>, report: Report) -> bool {
        self.sender().try_send(report).is_ok()
    }

    fn revoke(&self, uin: Option<u32>) {
        for target in self.targets.lock().unwrap().values() {
            if uin.is_none_or(|uin| uin == target.uin) {
                target.revoked.cancel();
            }
        }
    }
}

struct Binding {
    tasks: Arc<Tasks>,
    endpoint: Arc<Endpoint>,
    profile: Profile,
    context_id: Uuid,
    generation: u64,
    connection_generation: u64,
    disconnected: CancellationToken,
    seq: u64,
    last: Option<oneshot::Receiver<()>>,
}

struct Report {
    code: u8,
    binding: Weak<Endpoint>,
    context_id: Uuid,
    seq: u64,
    body: tokio_tungstenite::tungstenite::Utf8Bytes,
    done: oneshot::Sender<()>,
}

#[derive(Default)]
pub(crate) struct Presence(Option<Binding>);

impl Presence {
    pub(crate) fn bind(
        owner: Option<&Context>,
        conn: &Connection,
        session: &Session,
        revoked: &CancellationToken,
    ) -> Self {
        let Some(owner) = owner else {
            return Self::default();
        };
        let (profile, id, generation, connection, uin, tasks) = match (&owner.owner, &owner.mac) {
            (Some(linux), None) if !linux.failed => (
                Profile::Linux,
                &linux.id,
                linux.generation,
                linux.connection,
                linux.uin,
                linux.tasks.clone(),
            ),
            (None, Some(mac)) if !mac.failed => (
                Profile::Mac,
                &mac.id,
                mac.generation,
                mac.connection,
                mac.uin,
                mac.tasks.clone(),
            ),
            _ => return Self::default(),
        };
        let disconnected = conn.cancelled();
        if owner.socket != Some(conn.identity())
            || disconnected.is_cancelled()
            || connection == 0
            || id.is_empty()
            || uin == 0
            || session.uin != uin.to_string()
            || session.profile != profile.id()
        {
            return Self::default();
        }
        let Ok(context_id) = Uuid::parse_str(id) else {
            return Self::default();
        };
        let mut endpoint = owner.endpoint.clone();
        endpoint.observe_boot(&owner.boot_id);
        endpoint.presence.targets.lock().unwrap().insert(
            context_id,
            RevokeTarget {
                uin,
                revoked: revoked.clone(),
            },
        );
        endpoint.events = None;
        let endpoint = Arc::new(endpoint);
        let binding = Binding {
            tasks,
            endpoint,
            profile,
            context_id,
            generation,
            connection_generation: connection,
            disconnected,
            seq: 0,
            last: None,
        };
        binding.register(&owner.boot_id);
        Self(Some(binding))
    }

    pub(crate) fn record<T>(&mut self, command: &'static str, result: &Result<T, RequestError>) {
        let Some(binding) = &mut self.0 else { return };
        if !matches!(command, sso::REGISTER | sso::D2_HEARTBEAT | sso::ALIVE) {
            return;
        }
        let outcome = match result {
            Ok(_) if command == sso::ALIVE || binding.disconnected.is_cancelled() => return,
            Ok(_) => "success",
            Err(error)
                if error.delivery == Delivery::NotSent
                    || matches!(error.code, "ABORTED" | "SSO_AUTHENTICATION_MISMATCH") =>
            {
                return;
            }
            Err(_) => "failed",
        };
        binding.submit(command, outcome);
    }

    pub(crate) async fn notified(&self) -> crate::core::Result<()> {
        let Some(binding) = &self.0 else {
            return std::future::pending().await;
        };
        binding.tasks.wake.notified().await;
        crate::core::check(
            !matches!(*binding.tasks.mode.lock().unwrap(), Mode::Expired),
            "SIGNING_CONTEXT_EXPIRED",
        )
    }

    pub(crate) async fn finish(&mut self) {
        if let Some(mut binding) = self.0.take()
            && let Some(last) = binding.last.take()
        {
            binding
                .tasks
                .flushing
                .store(true, std::sync::atomic::Ordering::Release);
            binding.endpoint.presence.changed.notify_one();
            let _ = tokio::time::timeout(Duration::from_millis(500), last).await;
        }
    }
}

impl Binding {
    fn register(&self, boot: &str) {
        let client = &self.endpoint.presence;
        self.tasks
            .flushing
            .store(false, std::sync::atomic::Ordering::Release);
        if client.control.load(std::sync::atomic::Ordering::Acquire) {
            self.tasks.update(Mode::Connecting(
                std::time::Instant::now() + Duration::from_secs(3),
            ));
        }
        client.links.lock().unwrap().insert(
            self.context_id,
            Arc::new(Link {
                endpoint: Arc::downgrade(&self.endpoint),
                profile: self.profile,
                generation: self.generation,
                connection: self.connection_generation,
                tasks: self.tasks.clone(),
                boot: boot.to_owned(),
            }),
        );
        client.sender();
        client.changed.notify_one();
    }

    fn submit(&mut self, command: &'static str, outcome: &'static str) {
        let Some(seq) = self.seq.checked_add(1) else {
            return;
        };
        let body = json!({
            "seq": seq,
            "profile": self.profile.id(),
            "context_id": self.context_id,
            "generation": self.generation,
            "connection_generation": self.connection_generation,
            "cmd": command,
            "outcome": outcome,
        })
        .to_string();
        let (done, receipt) = oneshot::channel();
        let report = Report {
            code: match command {
                sso::REGISTER => 1,
                sso::D2_HEARTBEAT => 2,
                _ => 3,
            } | if outcome == "failed" { 16 } else { 0 },
            binding: Arc::downgrade(&self.endpoint),
            context_id: self.context_id,
            seq,
            body: body.into(),
            done,
        };
        if self.endpoint.presence.submit(report) {
            self.seq = seq;
            self.last = Some(receipt);
        } else {
            tracing::warn!(operation = "presence", code = "PRESENCE_QUEUE_UNAVAILABLE");
        }
    }
}

impl Drop for Binding {
    fn drop(&mut self) {
        let client = &self.endpoint.presence;
        client.links.lock().unwrap().remove(&self.context_id);
        self.tasks.update(Mode::Poll);
        client.changed.notify_one();
        self.endpoint
            .presence
            .targets
            .lock()
            .unwrap()
            .remove(&self.context_id);
    }
}
