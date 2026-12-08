//! Owner-scoped connection reuse. The registry is weak: removing the owner closes
//! idle handles (including on Windows), and synchronous callers need no global cache.
use super::*;
use std::{
    collections::HashMap,
    ops::{Deref, DerefMut},
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex, OnceLock, Weak},
    time::{Duration, Instant},
};

type Pools = Mutex<HashMap<PathBuf, Weak<Pool>>>;
static POOLS: OnceLock<Pools> = OnceLock::new();
static IDLE_SLOTS: LazyLock<Arc<tokio::sync::Semaphore>> =
    LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(16)));
struct Idle {
    at: Instant,
    connection: Connection,
    _slot: tokio::sync::OwnedSemaphorePermit,
}
struct Pool {
    idle: Mutex<Option<Idle>>,
}

#[derive(Clone)]
pub struct Database {
    pool: Arc<Pool>,
}
impl Database {
    pub fn new(root: &Path) -> Self {
        let key = std::path::absolute(root).unwrap_or_else(|_| root.to_owned());
        let mut pools = POOLS.get_or_init(Default::default).lock().unwrap();
        pools.retain(|_, pool| pool.strong_count() > 0);
        let pool = pools.get(&key).and_then(Weak::upgrade).unwrap_or_else(|| {
            let pool = Arc::new(Pool {
                idle: Mutex::new(None),
            });
            pools.insert(key, Arc::downgrade(&pool));
            pool
        });
        Self { pool }
    }
    pub fn close_idle(&self) {
        self.pool.idle.lock().unwrap().take();
    }
}

/// Called by the service's existing maintenance task. Busy handles are never
/// touched; active workloads retain their small hot page cache.
pub fn reap_idle() {
    let Some(pools) = POOLS.get() else { return };
    let pools: Vec<_> = pools
        .lock()
        .unwrap()
        .values()
        .filter_map(Weak::upgrade)
        .collect();
    let now = Instant::now();
    for pool in pools {
        let mut idle = pool.idle.lock().unwrap();
        if idle
            .as_ref()
            .is_some_and(|entry| now.saturating_duration_since(entry.at) >= Duration::from_secs(60))
        {
            idle.take();
        }
    }
}

pub(super) struct Lease {
    connection: Option<Connection>,
    pool: Arc<Pool>,
}
impl Deref for Lease {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.connection.as_ref().unwrap()
    }
}
impl DerefMut for Lease {
    fn deref_mut(&mut self) -> &mut Connection {
        self.connection.as_mut().unwrap()
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let connection = self.connection.take().unwrap();
        if !connection.is_autocommit() || std::thread::panicking() {
            return;
        }
        let mut idle = self.pool.idle.lock().unwrap();
        if idle.is_none()
            && let Ok(slot) = IDLE_SLOTS.clone().try_acquire_owned()
        {
            *idle = Some(Idle {
                at: Instant::now(),
                connection,
                _slot: slot,
            });
        }
    }
}
pub(super) fn open(root: &Path) -> Result<Lease> {
    // Retain all path checks on checkout, even when the connection is reused.
    let directory = store::private_directory(root)?;
    let path = store::target(&directory, "messages.sqlite")?;
    let database = Database::new(root);
    let cached = database.pool.idle.lock().unwrap().take();
    let connection = match cached {
        Some(entry) => entry.connection,
        None => {
            let connection = Connection::open(path).map_err(db_error)?;
            // SQLite's default lookaside reserves memory for every connection.
            // A small arena still serves common statements; larger allocations
            // fall back to SQLite's normal allocator without changing SQL limits.
            // SAFETY: a fresh, exclusively owned connection has no statements
            // or outstanding lookaside allocations. SQLite owns the null-buffer
            // allocation and frees it with the connection.
            let status = unsafe {
                rusqlite::ffi::sqlite3_db_config(
                    connection.handle(),
                    rusqlite::ffi::SQLITE_DBCONFIG_LOOKASIDE,
                    std::ptr::null_mut::<std::ffi::c_void>(),
                    128i32,
                    64i32,
                )
            };
            if status != rusqlite::ffi::SQLITE_OK {
                return Err(Error {
                    code: "MESSAGE_INDEX_IO",
                });
            }
            connection
                .busy_timeout(std::time::Duration::from_secs(5))
                .map_err(db_error)?;
            connection
                .execute_batch("PRAGMA cache_size=-256; PRAGMA mmap_size=0;")
                .map_err(db_error)?;
            super::initialize(&connection)?;
            connection
        }
    };
    Ok(Lease {
        connection: Some(connection),
        pool: database.pool,
    })
}

/// Bound queued/running blocking work, not just the number of SQLite handles.
/// The permit lives inside the job so caller cancellation cannot release it early.
pub async fn run<T: Send + 'static>(
    root: PathBuf,
    work: impl FnOnce(&Path) -> Result<T> + Send + 'static,
) -> Result<T> {
    static SLOTS: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
    let permit = SLOTS
        .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(8)))
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| Error {
            code: "MESSAGE_INDEX_IO",
        })?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let _database = Database::new(&root);
        work(&root)
    })
    .await
    .map_err(|_| Error {
        code: "MESSAGE_INDEX_IO",
    })?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_pool_is_small_and_expiry_preserves_committed_data() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(".private");
        let db = Database::new(&root);
        let first = open(&root).unwrap();
        let second = open(&root).unwrap();
        assert_eq!(
            first
                .pragma_query_value(None, "cache_size", |r| r.get::<_, i32>(0))
                .unwrap(),
            -256
        );
        first
            .execute("INSERT INTO identities VALUES('fixture',42)", [])
            .unwrap();
        drop(first);
        drop(second);
        {
            let mut idle = db.pool.idle.lock().unwrap();
            idle.as_mut().unwrap().at = Instant::now() - Duration::from_secs(61);
        }
        reap_idle();
        assert!(db.pool.idle.lock().unwrap().is_none());
        assert_eq!(
            open(&root)
                .unwrap()
                .query_row("SELECT uin FROM identities WHERE uid='fixture'", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap(),
            42
        );
    }
}
