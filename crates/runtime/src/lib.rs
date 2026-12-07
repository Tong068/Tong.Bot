// Test modules instantiate independently owned protocol fixtures.
#![cfg_attr(test, allow(clippy::duplicate_mod))]
pub mod account;
pub mod business;
pub mod device;
pub mod event_stream;
pub mod http_transport;
pub mod logging;
pub mod login;
pub mod manager;
pub mod messages;
pub mod remote;
pub mod roster;
pub mod store;
pub mod transfer;
pub mod transport;
pub mod web;
use serde::Serialize;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;
pub use tong_core as core;

/// Bounded fan-out. Slow clients receive a gap and reconnect to a snapshot.
#[derive(Clone)]
pub struct Events {
    protocol: Arc<Feed>,
    web: Arc<Feed>,
    diagnostics: Arc<event_stream::DiagnosticFeed>,
    activity_all: JsonFeed,
    owners: Arc<Mutex<std::collections::BTreeMap<String, OwnerFeeds>>>,
    account_id: Option<String>,
    log_identity: Arc<Mutex<(String, String)>>,
    log_gate: Arc<Mutex<logging::LogGate>>,
    logs: Arc<Mutex<std::collections::VecDeque<logging::LogRecord>>>,
}
type JsonFeed = broadcast::Sender<Arc<serde_json::Value>>;
struct OwnerFeeds {
    activity: JsonFeed,
    events: JsonFeed,
}
impl Default for OwnerFeeds {
    fn default() -> Self {
        Self {
            activity: broadcast::channel(128).0,
            events: broadcast::channel(128).0,
        }
    }
}
struct Feed {
    tx: broadcast::Sender<Arc<Event>>,
    recent: Mutex<std::collections::VecDeque<Arc<Event>>>,
}
impl Feed {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            tx: broadcast::channel(128).0,
            recent: Mutex::new(std::collections::VecDeque::with_capacity(128)),
        })
    }
    fn publish(&self, event: Arc<Event>, retain: bool) {
        if retain {
            let mut q = self.recent.lock().unwrap();
            if q.len() == 128 {
                q.pop_front();
            }
            q.push_back(event.clone());
        }
        let _ = self.tx.send(event);
    }
    fn history(&self) -> Vec<Event> {
        let recent: Vec<_> = self.recent.lock().unwrap().iter().cloned().collect();
        recent.into_iter().map(|event| (*event).clone()).collect()
    }
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub id: String,
    pub at: u64,
    pub kind: String,
    pub data: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log: Option<logging::LogRecord>,
}
impl Default for Events {
    fn default() -> Self {
        Self::new()
    }
}
impl Events {
    pub fn new() -> Self {
        Self {
            protocol: Feed::new(),
            web: Feed::new(),
            diagnostics: Arc::new(event_stream::DiagnosticFeed::new()),
            activity_all: broadcast::channel(128).0,
            owners: Default::default(),
            account_id: None,
            log_identity: Default::default(),
            log_gate: Default::default(),
            logs: Default::default(),
        }
    }
    pub fn scoped(&self, id: &str) -> Self {
        let mut events = self.clone();
        events.account_id = Some(id.into());
        events.log_identity = Default::default();
        events
    }
    pub fn set_log_identity(&self, uin: &str, name: &str) {
        *self.log_identity.lock().unwrap() = (uin.into(), name.into());
    }
    pub fn set_log_uin(&self, uin: &str) {
        self.log_identity.lock().unwrap().0 = uin.into();
    }
    pub fn account_id(&self) -> &str {
        self.account_id.as_deref().unwrap_or("")
    }
    pub fn recent_logs(&self) -> Vec<logging::LogRecord> {
        self.logs.lock().unwrap().iter().cloned().collect()
    }
    pub fn activity(&self, uin: &str) -> broadcast::Sender<Arc<serde_json::Value>> {
        self.owners
            .lock()
            .unwrap()
            .entry(self.owner_key(uin))
            .or_default()
            .activity
            .clone()
    }
    /// Authenticated developer console: bounded live OneBot events and calls.
    pub fn subscribe_activity(&self) -> broadcast::Receiver<Arc<serde_json::Value>> {
        self.activity_all.subscribe()
    }
    fn owner_key(&self, uin: &str) -> String {
        match &self.account_id {
            Some(id) => format!("instance:{id}"),
            None => format!("uin:{uin}"),
        }
    }
    pub fn publish_activity(&self, uin: &str, mut value: serde_json::Value) {
        if let Some(id) = &self.account_id
            && let Some(obj) = value.as_object_mut()
        {
            obj.insert("accountId".into(), serde_json::json!(id));
        }
        let value = Arc::new(value);
        let _ = self.activity(uin).send(value.clone());
        let _ = self.activity_all.send(value);
    }
    pub fn onebot_events(&self, uin: &str) -> broadcast::Receiver<Arc<serde_json::Value>> {
        self.owners
            .lock()
            .unwrap()
            .entry(self.owner_key(uin))
            .or_default()
            .events
            .subscribe()
    }
    pub fn publish_onebot(&self, uin: &str, event: serde_json::Value) {
        self.publish_activity(
            uin,
            serde_json::json!({"kind":"event","uin":uin,"event":event}),
        );
        let mut owners = self.owners.lock().unwrap();
        let owner = owners.entry(self.owner_key(uin)).or_default();
        let _ = owner.events.send(Arc::new(event));
    }
    pub fn signature_result(&self, request_id: &str, error: Option<&'static str>) {
        self.publish(
            "signing",
            serde_json::json!({
                "requestId": request_id,
                "operation": "sign",
                "outcome": if error.is_some() { "failed" } else { "ok" },
                "code": error.unwrap_or("SIGN_OK"),
            }),
        );
    }
    pub fn publish(&self, kind: &str, mut data: serde_json::Value) {
        if let Some(id) = &self.account_id
            && let Some(obj) = data.as_object_mut()
        {
            obj.insert("accountId".into(), serde_json::json!(id));
        }
        if let Ok(id) = logging::REQUEST_ID.try_with(Clone::clone)
            && !id.is_empty()
            && let Some(obj) = data.as_object_mut()
        {
            obj.entry("requestId").or_insert(serde_json::json!(id));
        }
        if let Ok(id) = logging::PARENT_REQUEST_ID.try_with(Clone::clone)
            && !id.is_empty()
            && let Some(obj) = data.as_object_mut()
        {
            obj.entry("parentRequestId")
                .or_insert(serde_json::json!(id));
        }
        // Events are constructed from public status DTOs, never packet/credential objects.
        let mut e = Event {
            id: uuid::Uuid::new_v4().to_string(),
            at: core::clock_micros().unwrap_or(0) / 1000,
            kind: kind.into(),
            data,
            log: None,
        };
        if serde_json::to_vec(&e).is_ok_and(|b| b.len() > 32768) {
            tracing::warn!(code = "EVENT_TOO_LARGE", operation = "event-drop");
            return;
        }
        if let Some(mut log) = logging::LogRecord::from_event(&e) {
            let identity = self.log_identity.lock().unwrap();
            if log.account == 0 {
                log.account = identity.0.parse().unwrap_or(0);
            }
            if log.account_name.is_empty() {
                log.account_name = logging::single_line(&identity.1, 80);
            }
            drop(identity);
            if self.log_gate.lock().unwrap().admit(&mut log, e.at) {
                log.emit();
                if !matches!(log.level, "DEBUG" | "TRACE") {
                    e.log = Some(log);
                }
            }
        }
        self.diagnostics.publish(Arc::new(e), |event| {
            if let Some(log) = &event.log {
                let mut logs = self.logs.lock().unwrap();
                if logs.len() == logging::LOG_CAPACITY {
                    logs.pop_front();
                }
                logs.push_back(log.clone());
            }
            if kind == "request" {
                self.web.publish(event, true);
            } else {
                let retain = matches!(
                    kind,
                    "signing" | "account" | "login" | "message" | "message-status"
                );
                self.protocol.publish(event, retain);
            }
        });
    }
    pub fn stream_id(&self) -> &str {
        self.diagnostics.id()
    }
    pub fn subscribe_diagnostics(&self) -> event_stream::Subscription {
        self.diagnostics.subscribe()
    }
    pub fn subscribe(&self) -> broadcast::Receiver<Arc<Event>> {
        self.protocol.tx.subscribe()
    }
    pub fn subscribe_requests(&self) -> broadcast::Receiver<Arc<Event>> {
        self.web.tx.subscribe()
    }
    pub fn recent(&self) -> Vec<Event> {
        self.protocol.history()
    }
    pub fn recent_with_requests(&self) -> Vec<Event> {
        let mut rows = self.recent();
        rows.extend(self.web.history());
        rows.sort_by_key(|e| e.at);
        rows
    }
}

#[cfg(test)]
mod event_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn control_updates_reach_subscribers_without_evicting_protocol_history() {
        let events = Events::new();
        let account = events.scoped("local-test");
        let mut live = events.subscribe();
        account.signature_result("test-request", Some("SIGNATURE_UNSUPPORTED"));
        assert_eq!(live.try_recv().unwrap().kind, "signing");
        for kind in ["account-metrics", "accounts-changed", "future-status"]
            .into_iter()
            .cycle()
            .take(135)
        {
            account.publish(kind, json!({}));
            assert_eq!(live.try_recv().unwrap().kind, kind);
        }
        let history = events.recent();
        assert_eq!(history.len(), 1);
        assert_eq!(
            history[0].data,
            json!({"accountId":"local-test","requestId":"test-request","operation":"sign","outcome":"failed","code":"SIGNATURE_UNSUPPORTED"})
        );
    }
}
