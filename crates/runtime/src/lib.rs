// Test modules instantiate independently owned protocol fixtures.
#![cfg_attr(test, allow(clippy::duplicate_mod))]
pub mod account;
pub mod business;
pub mod device;
pub mod event_stream;
pub mod executor;
pub mod http_transport;
mod lazy_broadcast;
pub mod logging;
pub mod login;
pub mod manager;
mod memory;
mod memory_maintenance;
pub mod messages;
pub mod packet_debug;
pub mod remote;
pub mod roster;
pub mod store;
pub mod transfer;
pub mod transport;
pub mod web;
use serde::Serialize;
use std::sync::{Arc, Mutex};
use tokio::sync::{broadcast, watch};
pub use tong_core as core;

/// Bounded fan-out. Slow clients receive a gap and reconnect to a snapshot.
#[derive(Clone)]
pub struct Events {
    protocol: Arc<Feed>,
    web: Arc<Feed>,
    diagnostics: Arc<event_stream::DiagnosticFeed>,
    activity_all: JsonFeed,
    account_changes: watch::Sender<()>,
    owners: Arc<Mutex<std::collections::BTreeMap<String, OwnerFeeds>>>,
    account_id: Option<String>,
    log_identity: Arc<Mutex<(String, String)>>,
    log_gate: Arc<Mutex<logging::LogGate>>,
    logs: Arc<Mutex<std::collections::VecDeque<Arc<logging::LogRecord>>>>,
}
type JsonFeed = broadcast::Sender<Arc<serde_json::Value>>;
#[derive(Default)]
struct OwnerFeeds {
    activity: Option<JsonFeed>,
    events: Option<JsonFeed>,
    changes: Option<watch::Sender<()>>,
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
    pub log: Option<Arc<logging::LogRecord>>,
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
            account_changes: watch::channel(()).0,
            account_id: None,
            log_identity: Default::default(),
            log_gate: Default::default(),
            logs: Default::default(),
        }
    }
    pub fn scoped(&self, id: &str) -> Self {
        let mut events = self.unscoped();
        events.account_id = Some(id.into());
        events
    }
    pub(crate) fn unscoped(&self) -> Self {
        Self {
            account_id: None,
            log_identity: Default::default(),
            ..self.clone()
        }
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
        self.log_snapshot()
            .iter()
            .map(|log| (**log).clone())
            .collect()
    }
    /// Keep snapshot serialization outside the lock without copying log bodies.
    pub fn log_snapshot(&self) -> Vec<Arc<logging::LogRecord>> {
        self.logs.lock().unwrap().iter().cloned().collect()
    }
    pub fn activity(&self, uin: &str) -> broadcast::Sender<Arc<serde_json::Value>> {
        self.owners
            .lock()
            .unwrap()
            .entry(self.owner_key(uin))
            .or_default()
            .activity
            .get_or_insert_with(|| broadcast::channel(128).0)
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
        if let Some(feed) = self
            .owners
            .lock()
            .unwrap()
            .get(&self.owner_key(uin))
            .and_then(|owner| owner.activity.as_ref())
        {
            let _ = feed.send(value.clone());
        }
        let _ = self.activity_all.send(value);
    }
    /// Developer diagnostics have no replay; don't build large JSON copies when
    /// nobody is watching. Subscription races have the same live-only semantics.
    pub fn publish_activity_lazy(&self, uin: &str, build: impl FnOnce() -> serde_json::Value) {
        let watching = self.activity_all.receiver_count() > 0
            || self
                .owners
                .lock()
                .unwrap()
                .get(&self.owner_key(uin))
                .and_then(|owner| owner.activity.as_ref())
                .is_some_and(|feed| feed.receiver_count() > 0);
        if watching {
            self.publish_activity(uin, build());
        }
    }
    /// Wake a single account's health checks, or the global adapter reconciler.
    /// Consumers read authoritative state; a burst needs only one wakeup.
    pub fn subscribe_account_changes(&self, id: Option<&str>) -> watch::Receiver<()> {
        let Some(id) = id else {
            return self.account_changes.subscribe();
        };
        self.owners
            .lock()
            .unwrap()
            .entry(format!("instance:{id}"))
            .or_default()
            .changes
            .get_or_insert_with(|| watch::channel(()).0)
            .subscribe()
    }
    pub fn onebot_events(&self, uin: &str) -> broadcast::Receiver<Arc<serde_json::Value>> {
        self.owners
            .lock()
            .unwrap()
            .entry(self.owner_key(uin))
            .or_default()
            .events
            .get_or_insert_with(|| broadcast::channel(128).0)
            .subscribe()
    }
    pub fn publish_onebot(&self, uin: &str, event: serde_json::Value) {
        self.publish_activity_lazy(
            uin,
            || serde_json::json!({"kind":"event","uin":uin,"event":event}),
        );
        if let Some(feed) = self
            .owners
            .lock()
            .unwrap()
            .get(&self.owner_key(uin))
            .and_then(|owner| owner.events.as_ref())
        {
            let _ = feed.send(Arc::new(event));
        }
    }
    /// Remove unused owner rings, including deleted accounts. A caller holding
    /// an activity sender can still subscribe later, so retain those senders.
    pub fn reap_idle(&self) {
        self.owners.lock().unwrap().retain(|_, owner| {
            for feed in [&mut owner.activity, &mut owner.events] {
                if feed
                    .as_ref()
                    .is_some_and(|tx| tx.receiver_count() == 0 && tx.strong_count() == 1)
                {
                    *feed = None;
                }
            }
            if owner
                .changes
                .as_ref()
                .is_some_and(|tx| tx.receiver_count() == 0)
            {
                owner.changes = None;
            }
            owner.activity.is_some() || owner.events.is_some() || owner.changes.is_some()
        });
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
        if !memory::json_fits(&e, 32768) {
            tracing::warn!(code = "EVENT_TOO_LARGE", operation = "event-drop");
            return;
        }
        if matches!(kind, "account" | "accounts-changed") {
            let _ = self.account_changes.send(());
            if let Some(id) = e.data["accountId"].as_str()
                && let Some(tx) = self
                    .owners
                    .lock()
                    .unwrap()
                    .get(&format!("instance:{id}"))
                    .and_then(|owner| owner.changes.as_ref())
            {
                let _ = tx.send(());
            }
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
                    e.log = Some(Arc::new(log));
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
    fn status_notifications_are_scoped_coalesced_and_reclaimed() {
        let events = Events::new();
        let mut global = events.subscribe_account_changes(None);
        let mut local = events.subscribe_account_changes(Some("one"));
        events.reap_idle();
        events.scoped("one").publish("message", json!({}));
        assert!(!global.has_changed().unwrap());
        assert!(!local.has_changed().unwrap());
        events.scoped("two").publish("account", json!({}));
        assert!(global.has_changed().unwrap());
        global.mark_unchanged();
        assert!(!local.has_changed().unwrap());
        events.scoped("one").publish("account", json!({}));
        events.publish("accounts-changed", json!({"accountId":"one"}));
        assert!(global.has_changed().unwrap());
        assert!(local.has_changed().unwrap());
        local.mark_unchanged();
        assert!(!local.has_changed().unwrap());
        drop(local);
        events.reap_idle();
        assert!(events.owners.lock().unwrap().is_empty());
    }

    #[test]
    fn reclaim_owner_feeds_preserves_live_receivers_and_held_senders() {
        let events = Events::new();
        for n in 0..100 {
            drop(events.scoped(&n.to_string()).onebot_events("123"));
        }
        let active = events.scoped("active");
        let mut receiver = active.onebot_events("123");
        let held = events.scoped("held");
        let sender = held.activity("123");
        events.reap_idle();
        assert_eq!(events.owners.lock().unwrap().len(), 2);
        active.publish_onebot("123", json!({"number":1}));
        assert_eq!(receiver.try_recv().unwrap()["number"], 1);
        let mut later = sender.subscribe();
        held.publish_activity("123", json!({"number":2}));
        assert_eq!(later.try_recv().unwrap()["number"], 2);
        drop((sender, later, receiver));
        events.reap_idle();
        assert!(events.owners.lock().unwrap().is_empty());
        let mut again = active.onebot_events("123");
        assert!(again.try_recv().is_err());
        active.publish_onebot("123", json!({"number":3}));
        assert_eq!(again.try_recv().unwrap()["number"], 3);
    }

    #[test]
    fn activity_is_lazy_and_onebot_delivery_remains_owner_scoped() {
        let events = Events::new();
        events.publish_activity_lazy("123", || panic!("no diagnostic subscribers"));
        events.publish_onebot("123", json!({"message":"unused"}));
        assert!(events.owners.lock().unwrap().is_empty());
        let owner = events.scoped("one");
        let other = events.scoped("two");
        let mut onebot = owner.onebot_events("123");
        let mut unrelated = other.onebot_events("123");
        owner.publish_activity_lazy("123", || panic!("OneBot is not a diagnostic subscriber"));
        let mut activity = events.subscribe_activity();
        owner.publish_onebot("123", json!({"message":"delivered"}));
        assert_eq!(onebot.try_recv().unwrap()["message"], "delivered");
        assert!(unrelated.try_recv().is_err());
        let diagnostic = activity.try_recv().unwrap();
        assert_eq!(diagnostic["accountId"], "one");
        assert_eq!(diagnostic["event"]["message"], "delivered");
        drop(activity);
        let mut owner_activity = owner.activity("123").subscribe();
        owner.publish_activity_lazy("123", || json!({"kind":"action"}));
        assert_eq!(owner_activity.try_recv().unwrap()["kind"], "action");
    }

    #[test]
    fn history_and_log_snapshots_share_bodies_without_changing_wire_json() {
        let events = Events::new();
        events.publish(
            "message",
            json!({"direction":"receive","summary":"hello","uin":"123"}),
        );
        let history = events.recent();
        let logs = events.log_snapshot();
        assert_eq!(logs.len(), 1);
        assert!(Arc::ptr_eq(history[0].log.as_ref().unwrap(), &logs[0]));
        assert_eq!(
            serde_json::to_value(&logs).unwrap(),
            serde_json::to_value(events.recent_logs()).unwrap()
        );
    }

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
