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
    changes: tokio::sync::watch::Receiver<()>,
    poll: tokio::time::Interval,
    next_due: tokio::time::Instant,
    last: Option<(bool, bool)>,
    dirty: bool,
}
impl StatusFeed {
    pub(super) fn new(ep: &Endpoint) -> Self {
        let now = tokio::time::Instant::now();
        let mut poll = tokio::time::interval_at(now, Duration::from_secs(1));
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        Self {
            changes: ep
                .app
                .events
                .subscribe_account_changes(Some(&ep.record.id.to_string())),
            poll,
            next_due: now + Duration::from_secs(ep.settings.heartbeat_seconds),
            last: None,
            dirty: false,
        }
    }
    pub(super) async fn next(&mut self, ep: &Endpoint) -> Option<Value> {
        loop {
            if !self.dirty {
                tokio::select! {
                    _ = self.poll.tick() => {},
                    change = self.changes.changed() => change.ok()?,
                }
                // A competing reply may cancel next() during the lookup. Keep
                // the wakeup, but never hold a lock reservation across a write.
                self.dirty = true;
            }
            let status = ep.app.manager.as_ref()?.onebot_health(&ep.record).await;
            self.dirty = false;
            let state = (status.online, status.good);
            let now = tokio::time::Instant::now();
            if now >= self.next_due {
                let period = Duration::from_secs(ep.settings.heartbeat_seconds);
                self.next_due += period;
                if self.next_due <= now {
                    self.next_due = now + period;
                }
            } else if self.last == Some(state) {
                continue;
            }
            self.last = Some(state);
            return Some(json!(status));
        }
    }
}

#[cfg(test)]
mod tests;
