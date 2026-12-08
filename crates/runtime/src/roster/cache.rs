use super::{Kind, Snapshot};
use crate::memory::{json_heap, json_map_heap};
use std::{
    collections::HashMap,
    mem::size_of,
    sync::{Arc, LazyLock},
    time::Duration,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

const TTL: Duration = Duration::from_secs(60);
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 16;
static PROCESS_BUDGET: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(32 * 1024 * 1024)));

impl Snapshot {
    fn retained_bytes(&self) -> usize {
        size_of::<Self>()
            + match self {
                Self::Groups(rows) => {
                    rows.capacity() * size_of::<crate::core::contacts::JoinedGroup>()
                        + rows
                            .iter()
                            .map(|r| {
                                r.group_name.capacity()
                                    + r.group_remark.capacity()
                                    + r.group_memo.capacity()
                                    + r.group_description.capacity()
                            })
                            .sum::<usize>()
                }
                Self::Friends(roster) => {
                    roster.friends.capacity() * size_of::<crate::core::contacts::Friend>()
                        + roster.categories.capacity()
                            * size_of::<crate::core::contacts::FriendCategory>()
                        + roster
                            .friends
                            .iter()
                            .map(|f| {
                                f.uid.capacity()
                                    + f.nickname.capacity()
                                    + f.remark.capacity()
                                    + json_map_heap(&f.profile)
                            })
                            .sum::<usize>()
                        + roster
                            .categories
                            .iter()
                            .map(|c| c.name.capacity())
                            .sum::<usize>()
                }
                Self::Members {
                    members,
                    robot_ranges,
                } => {
                    members.capacity() * size_of::<crate::core::contacts::Member>()
                        + members
                            .iter()
                            .map(|m| {
                                m.uid.capacity()
                                    + m.nickname.capacity()
                                    + m.card.capacity()
                                    + m.title.capacity()
                            })
                            .sum::<usize>()
                        + std::mem::size_of_val(robot_ranges.as_ref())
                }
                Self::Detail(value) => json_heap(value),
            }
    }
}

struct Entry {
    expires: Instant,
    bytes: usize,
    snapshot: Arc<Snapshot>,
    _budget: OwnedSemaphorePermit,
}
pub(super) struct Cache {
    entries: HashMap<Kind, Entry>,
    bytes: usize,
    budget: Arc<Semaphore>,
}
impl Default for Cache {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            bytes: 0,
            budget: PROCESS_BUDGET.clone(),
        }
    }
}
impl Cache {
    pub fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.entries.values().map(|entry| entry.expires).min()
    }
    pub fn expire(&mut self, now: Instant) {
        self.entries.retain(|_, entry| {
            if entry.expires <= now {
                self.bytes -= entry.bytes;
                false
            } else {
                true
            }
        });
    }
    pub fn get(&mut self, kind: &Kind, now: Instant) -> Option<&Arc<Snapshot>> {
        self.expire(now);
        self.entries.get(kind).map(|entry| &entry.snapshot)
    }
    pub fn insert(&mut self, kind: Kind, (now, snapshot): (Instant, Arc<Snapshot>)) {
        self.expire(now);
        if let Some(old) = self.entries.remove(&kind) {
            self.bytes -= old.bytes;
        }
        let bytes = snapshot.retained_bytes();
        // Still return oversized results to all waiting readers; only skip retention.
        if bytes > MAX_BYTES {
            return;
        }
        while self.entries.len() >= MAX_ENTRIES || self.bytes + bytes > MAX_BYTES {
            let oldest = *self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.expires)
                .unwrap()
                .0;
            self.bytes -= self.entries.remove(&oldest).unwrap().bytes;
        }
        let Ok(budget) = self.budget.clone().try_acquire_many_owned(bytes as u32) else {
            return;
        };
        self.bytes += bytes;
        self.entries.insert(
            kind,
            Entry {
                expires: now + TTL,
                bytes,
                snapshot,
                _budget: budget,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn detail(bytes: usize) -> Arc<Snapshot> {
        Arc::new(Snapshot::Detail(serde_json::Value::String(
            "x".repeat(bytes),
        )))
    }
    #[test]
    fn process_budget_is_shared_and_returned_on_eviction_and_drop() {
        let budget = Arc::new(Semaphore::new(8192));
        let mut first = Cache {
            budget: budget.clone(),
            ..Cache::default()
        };
        let mut second = Cache {
            budget: budget.clone(),
            ..Cache::default()
        };
        let now = Instant::now();
        first.insert(Kind::Profile(1), (now, detail(4096)));
        second.insert(Kind::Profile(2), (now, detail(4096)));
        assert!(second.entries.is_empty());
        first.clear();
        assert_eq!(budget.available_permits(), 8192);
        second.insert(Kind::Profile(2), (now, detail(4096)));
        assert_eq!(second.entries.len(), 1);
        drop(second);
        assert_eq!(budget.available_permits(), 8192);
    }
    #[test]
    fn expiry_releases_the_last_snapshot_without_another_query() {
        let mut cache = Cache::default();
        let now = Instant::now();
        let snapshot = detail(4096);
        let weak = Arc::downgrade(&snapshot);
        cache.insert(Kind::Profile(1), (now, snapshot));
        assert_eq!(cache.deadline(), Some(now + TTL));
        cache.expire(now + TTL);
        assert!(weak.upgrade().is_none());
        assert_eq!(cache.bytes, 0);
        assert_eq!(cache.deadline(), None);
    }
    #[test]
    fn budget_evicts_oldest_and_oversize_results_are_not_retained() {
        let now = Instant::now();
        let mut cache = Cache::default();
        for id in 0..6 {
            cache.insert(
                Kind::Profile(id),
                (now + Duration::from_millis(id.into()), detail(1024 * 1024)),
            );
        }
        assert!(cache.bytes <= MAX_BYTES);
        assert!(cache.get(&Kind::Profile(0), now).is_none());
        assert!(cache.get(&Kind::Profile(5), now).is_some());
        let large = detail(MAX_BYTES);
        cache.insert(Kind::Profile(5), (now, large.clone()));
        assert!(cache.get(&Kind::Profile(5), now).is_none());
        assert_eq!(Arc::strong_count(&large), 1);
        cache.clear();
        assert_eq!(cache.bytes, 0);
    }
    #[test]
    fn entry_limit_and_replacement_accounting_stay_bounded() {
        let now = Instant::now();
        let mut cache = Cache::default();
        for id in 0..100 {
            cache.insert(
                Kind::Profile(id),
                (now + Duration::from_millis(id.into()), detail(10)),
            );
        }
        assert_eq!(cache.entries.len(), MAX_ENTRIES);
        cache.insert(Kind::Profile(99), (now, detail(20)));
        assert_eq!(
            cache.bytes,
            cache.entries.values().map(|e| e.bytes).sum::<usize>()
        );
    }
}
