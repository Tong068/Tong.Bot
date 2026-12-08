//! Preserve Tokio's bounded broadcast/gap semantics without allocating a ring
//! for every account before its first subscriber exists.
use std::sync::Mutex;
use tokio::sync::broadcast;

pub(crate) struct LazyBroadcast<T> {
    capacity: usize,
    sender: Mutex<Option<broadcast::Sender<T>>>,
}

impl<T: Clone> LazyBroadcast<T> {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            sender: Mutex::new(None),
        }
    }
    pub fn subscribe(&self) -> broadcast::Receiver<T> {
        self.sender
            .lock()
            .unwrap()
            .get_or_insert_with(|| broadcast::channel(self.capacity).0)
            .subscribe()
    }
    pub fn send(&self, value: T) -> Result<usize, broadcast::error::SendError<T>> {
        let mut sender = self.sender.lock().unwrap();
        if sender.as_ref().is_some_and(|tx| tx.receiver_count() > 0) {
            sender.as_ref().unwrap().send(value)
        } else {
            sender.take();
            Err(broadcast::error::SendError(value))
        }
    }
    pub fn send_lazy(&self, build: impl FnOnce() -> T) {
        let mut sender = self.sender.lock().unwrap();
        if sender.as_ref().is_some_and(|tx| tx.receiver_count() > 0) {
            let _ = sender.as_ref().unwrap().send(build());
        } else {
            sender.take();
        }
    }
    pub fn reap_idle(&self) {
        let mut sender = self.sender.lock().unwrap();
        if sender.as_ref().is_some_and(|tx| tx.receiver_count() == 0) {
            sender.take();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lazy_ring_preserves_fanout_lag_and_resubscription() {
        let feed = LazyBroadcast::new(2);
        feed.send_lazy(|| panic!("no subscribers"));
        assert!(feed.sender.lock().unwrap().is_none());
        let mut a = feed.subscribe();
        let mut b = feed.subscribe();
        for n in 0..3 {
            assert_eq!(feed.send(n).unwrap(), 2);
        }
        assert!(matches!(
            a.try_recv(),
            Err(broadcast::error::TryRecvError::Lagged(1))
        ));
        drop(b);
        feed.reap_idle();
        assert_eq!(a.try_recv().unwrap(), 1);
        assert_eq!(a.try_recv().unwrap(), 2);
        drop(a);
        feed.reap_idle();
        assert!(feed.sender.lock().unwrap().is_none());
        b = feed.subscribe();
        assert!(matches!(
            b.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
        feed.send_lazy(|| 4);
        assert_eq!(b.try_recv().unwrap(), 4);
    }
}
