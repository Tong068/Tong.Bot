//! Full SHA-256 IDs stored as 32 bytes instead of an allocated 64-byte hex
//! string. Noncanonical IDs retain exact comparison semantics.
use std::collections::VecDeque;
use tokio::time::{Duration, Instant};

enum Id {
    Digest([u8; 32]),
    Text(Box<str>),
}
impl Id {
    fn digest(value: &str) -> Option<[u8; 32]> {
        if value.len() != 64
            || !value
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            return None;
        }
        let mut bytes = [0; 32];
        hex::decode_to_slice(value, &mut bytes).ok()?;
        Some(bytes)
    }
}
#[derive(Default)]
pub(super) struct RecentIds(VecDeque<(Id, Instant)>);
impl RecentIds {
    pub fn contains(&self, value: &str, now: Instant) -> bool {
        let digest = Id::digest(value);
        self.0.iter().any(|(id, at)| {
            now.saturating_duration_since(*at) < Duration::from_secs(600)
                && match id {
                    Id::Digest(id) => digest.as_ref() == Some(id),
                    Id::Text(id) => id.as_ref() == value,
                }
        })
    }
    pub fn insert(&mut self, value: &str, now: Instant) {
        self.expire(now);
        if self.0.len() == 4096 {
            self.0.pop_front();
        }
        let id = Id::digest(value).map_or_else(|| Id::Text(value.into()), Id::Digest);
        self.0.push_back((id, now));
    }
    pub fn expire(&mut self, now: Instant) {
        while self
            .0
            .front()
            .is_some_and(|(_, at)| now.saturating_duration_since(*at) >= Duration::from_secs(600))
        {
            self.0.pop_front();
        }
        if self.0.capacity() > self.0.len().max(16) * 2 {
            self.0.shrink_to_fit();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retains_full_digest_capacity_and_expiry_without_hex_aliases() {
        let mut recent = RecentIds::default();
        let at = Instant::now();
        let id = "abcdef01".repeat(8);
        recent.insert(&id, at);
        recent.insert("custom ID", at);
        assert!(recent.contains(&id, at));
        assert!(!recent.contains(&id.to_uppercase(), at));
        assert!(recent.contains("custom ID", at));
        assert!(!recent.contains("Custom ID", at));
        for n in 0..4096 {
            recent.insert(&format!("{n:064x}"), at);
        }
        assert_eq!(recent.0.len(), 4096);
        assert!(!recent.contains(&id, at));
        assert!(recent.contains(&format!("{:064x}", 4095), at + Duration::from_secs(599)));
        assert!(!recent.contains(&format!("{:064x}", 4095), at + Duration::from_secs(600)));
        recent.expire(at + Duration::from_secs(601));
        assert_eq!(recent.0.capacity(), 0);
    }
}
