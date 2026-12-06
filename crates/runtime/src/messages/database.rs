//! Owner-scoped connection reuse. The registry is weak: removing the owner closes
//! idle handles (including on Windows), and synchronous callers need no global cache.
use super::*;
use std::{
    collections::HashMap,
    ops::{Deref, DerefMut},
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, Weak},
};

type Pools = Mutex<HashMap<PathBuf, Weak<Pool>>>;
static POOLS: OnceLock<Pools> = OnceLock::new();
struct Pool {
    idle: Mutex<Vec<Connection>>,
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
                idle: Mutex::new(Vec::new()),
            });
            pools.insert(key, Arc::downgrade(&pool));
            pool
        });
        Self { pool }
    }
    pub fn close_idle(&self) {
        self.pool.idle.lock().unwrap().clear();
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
        if idle.len() < 2 {
            idle.push(connection);
        }
    }
}
pub(super) fn open(root: &Path) -> Result<Lease> {
    // Retain all path checks on checkout, even when the connection is reused.
    let directory = store::private_directory(root)?;
    let path = store::target(&directory, "messages.sqlite")?;
    let database = Database::new(root);
    let cached = database.pool.idle.lock().unwrap().pop();
    let connection = match cached {
        Some(connection) => connection,
        None => {
            let connection = Connection::open(path).map_err(db_error)?;
            connection
                .busy_timeout(std::time::Duration::from_secs(5))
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
