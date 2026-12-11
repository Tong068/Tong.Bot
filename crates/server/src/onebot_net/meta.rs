use super::*;

pub(super) fn lifecycle(ep: &Endpoint, sub_type: &str) -> Value {
    json!({"time":core::clock_micros().unwrap_or(0) / 1_000_000,
        "self_id":ep.record.uin.parse::<u64>().unwrap(),"post_type":"meta_event",
        "meta_event_type":"lifecycle","sub_type":sub_type})
}

pub(super) fn heartbeat(ep: &Endpoint, status: Value) -> Value {
    json!({"time":core::clock_micros().unwrap_or(0) / 1_000_000,
        "self_id":ep.record.uin.parse::<u64>().unwrap(),"post_type":"meta_event",
        "meta_event_type":"heartbeat","interval":ep.settings.heartbeat_seconds * 1000,
        "status":status})
}

/// Account events are wakeups only; get_status remains the authoritative source.
/// Polling also detects missed notifications and receive-health changes. Ignore
/// uptime when comparing states, or a healthy account would emit every second.
pub(super) struct StatusFeed {
    events: tokio::sync::broadcast::Receiver<Arc<tong_runtime::Event>>,
    poll: tokio::time::Interval,
    last: Value,
}
impl StatusFeed {
    pub(super) fn new(ep: &Endpoint) -> Self {
        let events = ep.app.events.subscribe();
        let mut poll = tokio::time::interval(Duration::from_secs(1));
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        Self {
            events,
            poll,
            last: Value::Null,
        }
    }
    fn state(status: &Value) -> Value {
        json!({"online":status["online"],"good":status["good"]})
    }
    pub(super) fn observe(&mut self, status: &Value) {
        self.last = Self::state(status);
    }
    pub(super) async fn next(&mut self, ep: &Endpoint) -> Option<Value> {
        loop {
            tokio::select! {
                _ = self.poll.tick() => {},
                event = self.events.recv() => match event {
                    Ok(event) if matches!(event.kind.as_str(), "account" | "accounts-changed") => {},
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {},
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                    _ => continue,
                },
            }
            let status = ep.app.manager.as_ref()?.onebot_status(&ep.record).await;
            if self.last != Self::state(&status) {
                self.observe(&status);
                return Some(status);
            }
        }
    }
}

#[cfg(test)]
mod tests;
