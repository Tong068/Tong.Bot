//! Separate process budgets for expanded messages and their queued wire data.
//! Excess wire data spills to private temporary files, removed on drop. Queue
//! depth, acknowledgement, full content and delivery ordering stay unchanged.
use super::*;
use std::{
    io::{Read, Write},
    path::Path,
    sync::LazyLock,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
mod estimate;
mod spool;

const BUDGET: usize = 8 * 1024 * 1024;
static DECODED: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(BUDGET)));
static QUEUED: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(BUDGET)));
static IO_JOBS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(4)));

#[cfg(test)]
pub(super) async fn hold_io() -> OwnedSemaphorePermit {
    IO_JOBS.clone().acquire_many_owned(4).await.unwrap()
}

pub(super) struct Raw {
    bytes: Vec<u8>,
    charge: u32,
}
impl Raw {
    pub fn new(bytes: Vec<u8>, message: &core::message::Message) -> Self {
        let charge = estimate::estimate(message, bytes.len()) as u32;
        Self { bytes, charge }
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    blocking_with(IO_JOBS.clone(), work).await
}
async fn blocking_with<T: Send + 'static>(
    slots: Arc<Semaphore>,
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let permit = slots.acquire_owned().await.map_err(|_| Error {
        code: "MESSAGE_BUFFER_CLOSED",
    })?;
    blocking_started(permit, work).await
}
async fn blocking_started<T: Send + 'static>(
    permit: OwnedSemaphorePermit,
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(move || {
        // Cancellation must not release this slot while blocking I/O still runs.
        let _permit = permit;
        work()
    })
    .await
    .map_err(|_| Error {
        code: "MESSAGE_BUFFER_IO",
    })?
}

enum Wire {
    Plain(Vec<u8>),
    Deflated {
        bytes: Vec<u8>,
        len: usize,
    },
    Spilled {
        slot: spool::Slot,
        decoded: Option<usize>,
    },
}
impl Wire {
    fn pack(raw: Vec<u8>) -> Self {
        if raw.len() >= 4096 && Self::compressible(&raw) {
            let mut encoder =
                flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
            if encoder.write_all(&raw).is_ok()
                && let Ok(mut bytes) = encoder.finish()
                && bytes.len() < raw.len() * 7 / 8
            {
                bytes.shrink_to_fit();
                return Self::Deflated {
                    bytes,
                    len: raw.len(),
                };
            }
        }
        Self::Plain(raw)
    }
    fn compressible(raw: &[u8]) -> bool {
        // A small trial avoids spending CPU compressing random/media payloads
        // while the transport queue waits. Skipping compression is lossless.
        let sample = &raw[..raw.len().min(2048)];
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(sample).is_ok()
            && encoder
                .finish()
                .is_ok_and(|packed| packed.len() < sample.len() / 2)
    }
    fn retained_bytes(&self) -> usize {
        match self {
            Self::Plain(bytes) | Self::Deflated { bytes, .. } => bytes.capacity(),
            Self::Spilled { .. } => 0,
        }
    }
    fn spill(&mut self, root: &Path, spool: &mut spool::Spool) -> std::io::Result<()> {
        let (bytes, decoded) = match self {
            Self::Plain(bytes) => (bytes.as_slice(), None),
            Self::Deflated { bytes, len } => (bytes.as_slice(), Some(*len)),
            Self::Spilled { .. } => return Ok(()),
        };
        // The account already owns this validated private directory. tempfile
        // uses anonymous/unlinked files when supported and closes on every drop.
        let slot = spool.write(root, bytes)?;
        *self = Self::Spilled { slot, decoded };
        Ok(())
    }
    fn unpack(self) -> Result<Vec<u8>> {
        match self {
            Self::Plain(raw) => Ok(raw),
            Self::Spilled { slot, decoded } => {
                let raw = slot.read().map_err(|_| Error {
                    code: "MESSAGE_BUFFER_IO",
                })?;
                drop(slot);
                match decoded {
                    Some(len) => Self::Deflated { bytes: raw, len }.unpack(),
                    None => Ok(raw),
                }
            }
            Self::Deflated { bytes, len } => {
                let mut raw = Vec::with_capacity(len);
                flate2::read::DeflateDecoder::new(bytes.as_slice())
                    .take(len as u64 + 1)
                    .read_to_end(&mut raw)
                    .map_err(|_| Error {
                        code: "MESSAGE_BUFFER_INVALID",
                    })?;
                check(raw.len() == len, "MESSAGE_BUFFER_INVALID")?;
                Ok(raw)
            }
        }
    }
}

pub(super) struct Pending {
    wire: Wire,
    charge: u32,
    _queued: Option<OwnedSemaphorePermit>,
}
#[derive(Default)]
pub(super) struct Buffer {
    spool: spool::Spool,
}
impl Buffer {
    pub async fn enqueue(
        mut self,
        raw: Raw,
        store: Store,
        cancel: &CancellationToken,
    ) -> Result<(Self, Pending)> {
        // A queued job has not touched the disk and can release its owner
        // immediately. Once started, await it even if the account is cancelled.
        let permit = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(Error { code: "ABORTED" }),
            permit = IO_JOBS.clone().acquire_owned() => {
                permit.map_err(|_| Error { code: "MESSAGE_BUFFER_CLOSED" })?
            },
        };
        blocking_started(permit, move || {
            // Keep the account directory owned until the disk operation finishes.
            let store_owner = store;
            let pending = self.pack(raw, &store_owner.root);
            Ok((self, pending))
        })
        .await
    }
    fn pack(&mut self, raw: Raw, root: &Path) -> Pending {
        let charge = raw.charge;
        let mut wire = Wire::pack(raw.bytes);
        let queued = QUEUED
            .clone()
            .try_acquire_many_owned(wire.retained_bytes().min(u32::MAX as usize) as u32)
            .ok();
        if queued.is_none() && wire.spill(root, &mut self.spool).is_err() {
            // Preserve delivery if the disk is full or unavailable. The existing
            // per-account queue length still bounds retention; don't drop data.
            tracing::warn!(
                code = "MESSAGE_BUFFER_SPILL_FAILED",
                operation = "message-buffer"
            );
        }
        Pending {
            wire,
            charge,
            _queued: queued,
        }
    }
}
impl Pending {
    pub async fn admit(self) -> Result<(core::message::Message, OwnedSemaphorePermit)> {
        self.admit_with(DECODED.clone()).await
    }
    async fn admit_with(
        self,
        budget: Arc<Semaphore>,
    ) -> Result<(core::message::Message, OwnedSemaphorePermit)> {
        let permit = budget
            .acquire_many_owned(self.charge)
            .await
            .map_err(|_| Error {
                code: "MESSAGE_BUFFER_CLOSED",
            })?;
        blocking(move || {
            let raw = self.wire.unpack()?;
            drop(self._queued);
            let message = core::message::decode(&raw)?;
            drop(raw);
            Ok((message, permit))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn cancelled_blocking_work_keeps_its_slot_until_it_exits() {
        let slots = Arc::new(Semaphore::new(1));
        let (started, wait_started) = tokio::sync::oneshot::channel();
        let (finish, wait_finish) = std::sync::mpsc::channel();
        let job_slots = slots.clone();
        let job = tokio::spawn(async move {
            blocking_with(job_slots, move || {
                started.send(()).unwrap();
                wait_finish.recv().unwrap();
                Ok(())
            })
            .await
        });
        wait_started.await.unwrap();
        job.abort();
        assert!(job.await.unwrap_err().is_cancelled());
        assert_eq!(slots.available_permits(), 0);
        finish.send(()).unwrap();
        let permit = tokio::time::timeout(Duration::from_secs(2), slots.clone().acquire_owned())
            .await
            .unwrap()
            .unwrap();
        drop(permit);
        assert_eq!(slots.available_permits(), 1);
    }
    #[tokio::test]
    async fn budget_wait_cancel_and_decode_failure_release_all_permits() {
        use crate::core::codec::{bytes as b, uint as u};
        let raw = [
            b(1, [u(1, 23456789), u(5, 12345678)].concat()),
            b(2, [u(1, 166), u(4, 1), u(5, 1), u(6, 100)].concat()),
            b(3, b(1, b(2, b(1, b(1, "x".repeat(65536)))))),
        ]
        .concat();
        let root = tempfile::tempdir().unwrap();
        let mut buffer = Buffer::default();
        let message = core::message::decode(&raw).unwrap();
        let pending = buffer.pack(Raw::new(raw.clone(), &message), root.path());
        let charge = pending.charge as usize;
        let budget = Arc::new(Semaphore::new(charge));
        let held = budget
            .clone()
            .acquire_many_owned(charge as u32)
            .await
            .unwrap();
        let mut wait = Box::pin(pending.admit_with(budget.clone()));
        assert!(futures_util::poll!(&mut wait).is_pending());
        drop(wait);
        drop(held);
        assert_eq!(budget.available_permits(), charge);
        let (message, held) = buffer
            .pack(Raw::new(raw, &message), root.path())
            .admit_with(budget.clone())
            .await
            .unwrap();
        assert_eq!(message.text, "x".repeat(65536));
        assert_eq!(budget.available_permits(), 0);
        drop(held);
        assert!(
            Pending {
                wire: Wire::Plain(vec![255]),
                charge: charge as u32,
                _queued: None
            }
            .admit_with(budget.clone())
            .await
            .is_err()
        );
        assert_eq!(budget.available_permits(), charge);
    }
    #[test]
    fn pressure_buffer_is_lossless_for_text_binary_and_small_packets() {
        let root = tempfile::tempdir().unwrap();
        let mut binary = Vec::new();
        let mut random = 123456789u32;
        for _ in 0..65536 {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            binary.push(random as u8);
        }
        for original in [
            vec![],
            vec![7; 37],
            "中文消息".repeat(10000).into_bytes(),
            binary,
        ] {
            let packed = Wire::pack(original.clone());
            assert_eq!(packed.unpack().unwrap(), original);
            let mut spilled = Wire::pack(original.clone());
            spilled
                .spill(root.path(), &mut spool::Spool::default())
                .unwrap();
            assert_eq!(spilled.retained_bytes(), 0);
            assert_eq!(spilled.unpack().unwrap(), original);
            assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
            let mut failed = Wire::pack(original.clone());
            assert!(
                failed
                    .spill(&root.path().join("missing"), &mut spool::Spool::default())
                    .is_err()
            );
            assert_eq!(failed.unpack().unwrap(), original);
        }
        let packed = Wire::pack(vec![b'x'; 65536]);
        assert!(matches!(&packed, Wire::Deflated { bytes, .. } if bytes.len() < 1024));
        assert_eq!(packed.unpack().unwrap(), vec![b'x'; 65536]);
    }
}
