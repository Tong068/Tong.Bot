//! One anonymous file per active account buffer, with reusable ranges. Opening
//! one file per queued packet can exhaust descriptors and prevent SQLite opens.
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    sync::{Arc, Mutex, Weak},
};

#[derive(Default)]
pub(super) struct Spool(Weak<State>);
struct State {
    file: Mutex<File>,
    ranges: Mutex<Ranges>,
}
#[derive(Default)]
struct Ranges {
    end: u64,
    free: Vec<(u64, usize)>,
}
pub(super) struct Slot {
    owner: Arc<State>,
    offset: u64,
    len: usize,
}

impl Spool {
    pub fn write(&mut self, root: &Path, bytes: &[u8]) -> std::io::Result<Slot> {
        let owner = match self.0.upgrade() {
            Some(owner) => owner,
            None => {
                let owner = Arc::new(State {
                    file: Mutex::new(tempfile::tempfile_in(root)?),
                    ranges: Mutex::new(Ranges::default()),
                });
                self.0 = Arc::downgrade(&owner);
                owner
            }
        };
        let mut state = owner.ranges.lock().unwrap();
        let hole = state
            .free
            .iter()
            .enumerate()
            .filter(|(_, (_, len))| *len >= bytes.len())
            .min_by_key(|(_, (_, len))| *len)
            .map(|(index, _)| index);
        let offset = hole.map_or(state.end, |index| state.free[index].0);
        if let Some(index) = hole {
            state.free[index].0 += bytes.len() as u64;
            state.free[index].1 -= bytes.len();
            if state.free[index].1 == 0 {
                state.free.remove(index);
            }
        } else {
            state.end += bytes.len() as u64;
        }
        drop(state);
        let slot = Slot {
            owner,
            offset,
            len: bytes.len(),
        };
        {
            let mut file = slot.owner.file.lock().unwrap();
            file.seek(SeekFrom::Start(offset))?;
            file.write_all(bytes)?;
        }
        Ok(slot)
    }
}
impl Slot {
    pub fn read(&self) -> std::io::Result<Vec<u8>> {
        let mut file = self.owner.file.lock().unwrap();
        file.seek(SeekFrom::Start(self.offset))?;
        let mut bytes = vec![0; self.len];
        file.read_exact(&mut bytes)?;
        Ok(bytes)
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        if self.len == 0 {
            return;
        }
        // Drop can run on a network worker during cancellation. Only recycle
        // metadata here; never wait for disk I/O or truncate the file on drop.
        // Reused ranges bound growth; the file closes when its last slot drops.
        let mut state = self.owner.ranges.lock().unwrap();
        state.free.push((self.offset, self.len));
        state.free.sort_unstable_by_key(|range| range.0);
        let mut index = 0;
        while index + 1 < state.free.len() {
            let (start, len) = state.free[index];
            if start + len as u64 == state.free[index + 1].0 {
                let next = state.free.remove(index + 1);
                state.free[index].1 += next.1;
            } else {
                index += 1;
            }
        }
        if let Some(&(offset, len)) = state.free.last()
            && offset + len as u64 == state.end
        {
            state.end = offset;
            state.free.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_one_file_reuses_holes_and_releases_on_last_drop() {
        let root = tempfile::tempdir().unwrap();
        let mut spool = Spool::default();
        let mut slots = (0u32..2000)
            .map(|n| spool.write(root.path(), &n.to_le_bytes()).unwrap())
            .collect::<Vec<_>>();
        let first = slots.first().unwrap().owner.clone();
        for (n, slot) in slots.iter().enumerate() {
            assert!(Arc::ptr_eq(&first, &slot.owner));
            assert_eq!(slot.read().unwrap(), (n as u32).to_le_bytes());
        }
        let removed = slots.remove(10);
        let offset = removed.offset;
        drop(removed);
        let replacement = spool.write(root.path(), b"test").unwrap();
        assert_eq!(replacement.offset, offset);
        assert_eq!(replacement.read().unwrap(), b"test");
        assert_eq!(first.ranges.lock().unwrap().end, 8000);
        // Consume out of order, as cancellation of different queued tasks can.
        slots.reverse();
        drop(slots);
        drop(replacement);
        assert_eq!(first.ranges.lock().unwrap().end, 0);
        drop(first);
        assert!(spool.0.upgrade().is_none());
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn repeated_traffic_does_not_grow_the_spool_indefinitely() {
        let root = tempfile::tempdir().unwrap();
        let mut spool = Spool::default();
        let anchor = spool.write(root.path(), b"held").unwrap();
        for n in 1..500 {
            let a = spool.write(root.path(), &vec![1; n]).unwrap();
            let b = spool.write(root.path(), &vec![2; 2000 - n]).unwrap();
            drop(a);
            let c = spool.write(root.path(), &[3; 1000]).unwrap();
            assert_eq!(b.read().unwrap(), vec![2; 2000 - n]);
            assert_eq!(c.read().unwrap(), vec![3; 1000]);
            drop((b, c));
            assert_eq!(anchor.owner.ranges.lock().unwrap().end, 4);
            assert!(anchor.owner.file.lock().unwrap().metadata().unwrap().len() <= 3004);
        }
    }
}
