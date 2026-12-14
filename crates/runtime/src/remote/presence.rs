use super::{Context, Endpoint};
use crate::{
    account::Session,
    core::{profile::Profile, sso},
    store::Store,
    transport::{Connection, Delivery, RequestError},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, OnceLock, Weak},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

mod socket;

#[derive(Default)]
pub(super) struct Client {
    id: OnceLock<Uuid>,
    path: Mutex<Option<String>>,
    sender: OnceLock<mpsc::Sender<Report>>,
    targets: Mutex<BTreeMap<Uuid, RevokeTarget>>,
}

struct RevokeTarget {
    uin: u32,
    revoked: CancellationToken,
}

impl Client {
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

    fn submit(&self, report: Report) -> bool {
        self.sender
            .get_or_init(|| {
                let (sender, receiver) = mpsc::channel(crate::manager::MAX_ACCOUNTS * 2);
                tokio::spawn(socket::run(receiver));
                sender
            })
            .try_send(report)
            .is_ok()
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
        let (profile, id, generation, connection, uin) = match (&owner.owner, &owner.mac) {
            (Some(linux), None) if !linux.failed => (
                Profile::Linux,
                &linux.id,
                linux.generation,
                linux.connection,
                linux.uin,
            ),
            (None, Some(mac)) if !mac.failed => (
                Profile::Mac,
                &mac.id,
                mac.generation,
                mac.connection,
                mac.uin,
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
        endpoint.presence.targets.lock().unwrap().insert(
            context_id,
            RevokeTarget {
                uin,
                revoked: revoked.clone(),
            },
        );
        endpoint.events = None;
        Self(Some(Binding {
            endpoint: Arc::new(endpoint),
            profile,
            context_id,
            generation,
            connection_generation: connection,
            disconnected,
            seq: 0,
            last: None,
        }))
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

    pub(crate) async fn finish(&mut self) {
        if let Some(mut binding) = self.0.take()
            && let Some(last) = binding.last.take()
        {
            let _ = tokio::time::timeout(Duration::from_millis(500), last).await;
        }
    }
}

impl Binding {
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
        self.endpoint
            .presence
            .targets
            .lock()
            .unwrap()
            .remove(&self.context_id);
    }
}
