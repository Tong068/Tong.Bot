//! Endpoint-local payload counters. No account, key, URL or message data.
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

#[derive(Default)]
pub(super) struct Counter {
    sent: AtomicU64,
    received: AtomicU64,
    up: AtomicU64,
    down: AtomicU64,
}
impl Counter {
    pub fn send(&self, len: usize) {
        self.sent.fetch_add(1, Relaxed);
        self.up.fetch_add(len as u64, Relaxed);
    }
    pub fn receive(&self, len: usize) {
        self.received.fetch_add(1, Relaxed);
        self.down.fetch_add(len as u64, Relaxed);
    }
    fn snapshot(&self) -> Value {
        json!({"sent":self.sent.load(Relaxed),"received":self.received.load(Relaxed),
            "up":self.up.load(Relaxed),"down":self.down.load(Relaxed)})
    }
}

#[derive(Default)]
pub(super) struct Traffic {
    pub health: Counter,
    pub capabilities: Counter,
    pub next: Counter,
    pub report_next: Counter,
    pub sign: Counter,
    pub actions: Counter,
    pub presence: Counter,
    pub control: Counter,
    pub retries: AtomicU64,
    pub reconnects: AtomicU64,
    pub empty: AtomicU64,
    pub claimed: AtomicU64,
    pub batches: AtomicU64,
}

impl super::Endpoint {
    /// HTTP entity and WebSocket payload sizes. Excludes framing, headers and TLS.
    pub fn signing_traffic(&self) -> Value {
        let t = &self.presence.traffic;
        json!({"healthz":t.health.snapshot(), "capabilities":t.capabilities.snapshot(),
            "next":t.next.snapshot(), "report_next":t.report_next.snapshot(),
            "sign/request":t.sign.snapshot(), "actions":t.actions.snapshot(),
            "presence":t.presence.snapshot(), "control":t.control.snapshot(),
            "retries":t.retries.load(Relaxed), "reconnects":t.reconnects.load(Relaxed),
            "empty":t.empty.load(Relaxed), "claimed":t.claimed.load(Relaxed),
            "batches":t.batches.load(Relaxed)})
    }
}
