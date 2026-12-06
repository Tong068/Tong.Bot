//! A single, process-local sequence for the admin live feed. No history replay.
use crate::Event;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

pub const CAPACITY: usize = 128;

#[derive(Clone)]
pub struct SequencedEvent {
    pub sequence: u64,
    pub event: Arc<Event>,
}

pub struct Subscription {
    pub stream_id: String,
    pub baseline: u64,
    pub receiver: broadcast::Receiver<SequencedEvent>,
}

pub(crate) struct DiagnosticFeed {
    id: String,
    state: Mutex<(u64, broadcast::Sender<SequencedEvent>)>,
}

impl DiagnosticFeed {
    pub fn new() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            state: Mutex::new((0, broadcast::channel(CAPACITY).0)),
        }
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn publish(&self, event: Arc<Event>, retain: impl FnOnce(Arc<Event>)) {
        // Serialize assignment, retention and delivery across all producers.
        // A subscriber cannot observe an event before it is snapshot-visible.
        let mut state = self.state.lock().unwrap();
        retain(event.clone());
        state.0 += 1;
        let _ = state.1.send(SequencedEvent {
            sequence: state.0,
            event,
        });
    }
    pub fn subscribe(&self) -> Subscription {
        // Subscribe and read the starting boundary atomically with publish.
        let state = self.state.lock().unwrap();
        Subscription {
            stream_id: self.id.clone(),
            baseline: state.0,
            receiver: state.1.subscribe(),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::Events;
    use serde_json::json;

    #[test]
    fn concurrent_sources_share_order_and_subscription_boundary() {
        let events = Events::new();
        events.publish("account", json!({}));
        let mut a = events.subscribe_diagnostics();
        let mut b = events.subscribe_diagnostics();
        assert_eq!(a.baseline, 1);
        std::thread::scope(|scope| {
            for kind in ["request", "message", "account", "account-metrics"] {
                let events = &events;
                scope.spawn(move || {
                    for _ in 0..20 {
                        events.publish(kind, json!({}));
                    }
                });
            }
        });
        for sequence in 2..=81 {
            let first = a.receiver.try_recv().unwrap();
            let second = b.receiver.try_recv().unwrap();
            assert_eq!(first.sequence, sequence);
            assert_eq!(second.sequence, sequence);
            assert_eq!(first.event.id, second.event.id);
        }
        assert_eq!(events.subscribe_diagnostics().baseline, 81);
        assert_ne!(events.stream_id(), Events::new().stream_id());
    }
}
