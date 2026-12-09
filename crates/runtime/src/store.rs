use crate::core::{Error, Result, check};
use fs2::FileExt;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub fn private_directory(path: &Path) -> Result<PathBuf> {
    check(
        path.components().any(|c| c.as_os_str() == ".private"),
        "PRIVATE_PATH_REQUIRED",
    )?;
    // Inspect every existing ancestor before creation; symlinks/junctions cannot redirect state.
    let absolute = std::path::absolute(path).map_err(|_| Error { code: "STATE_IO" })?;
    check(
        !absolute
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir)),
        "PRIVATE_PATH_REQUIRED",
    )?;
    for ancestor in absolute.ancestors() {
        if let Ok(m) = fs::symlink_metadata(ancestor) {
            check(!m.file_type().is_symlink(), "STATE_SYMLINK")?;
        }
    }
    fs::create_dir_all(&absolute).map_err(|_| Error { code: "STATE_IO" })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&absolute, fs::Permissions::from_mode(0o700))
            .map_err(|_| Error { code: "STATE_IO" })?;
    }
    fs::canonicalize(absolute).map_err(|_| Error { code: "STATE_IO" })
}
fn file_options() -> OpenOptions {
    let mut o = OpenOptions::new();
    o.write(true).read(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o
}
/// A held OS lock and persistent owner identity; a stale marker is not silently removed.
#[derive(Clone)]
pub struct Store {
    pub root: PathBuf,
    _owner: std::sync::Arc<OwnerLock>,
}
struct OwnerLock {
    root: PathBuf,
    lock: std::sync::Mutex<Option<File>>,
    id: String,
}
impl Store {
    pub fn acquire(path: &Path) -> Result<Self> {
        let root = private_directory(path)?;
        let p = root.join("owner.lock");
        let mut lock = file_options().open(p).map_err(|_| Error {
            code: "SESSION_STORE_BUSY",
        })?;
        lock.try_lock_exclusive().map_err(|_| Error {
            code: "SESSION_STORE_BUSY",
        })?;
        let id = uuid::Uuid::new_v4().to_string();
        lock.write_all(
            serde_json::to_string(&serde_json::json!({"owner":id,"pid":std::process::id()}))
                .unwrap()
                .as_bytes(),
        )
        .map_err(|_| Error { code: "STATE_IO" })?;
        lock.sync_all().map_err(|_| Error { code: "STATE_IO" })?;
        let owner = OwnerLock {
            root: root.clone(),
            lock: std::sync::Mutex::new(Some(lock)),
            id,
        };
        Ok(Self {
            root,
            _owner: std::sync::Arc::new(owner),
        })
    }
    /// Release an application root lock before the owning Manager is dropped.
    /// This is used during terminal shutdown so a new application can open the
    /// same data directory immediately after `close` returns.
    pub fn release(&self) {
        self._owner.release();
    }
    pub fn read(&self, name: &str) -> Result<Option<Vec<u8>>> {
        read_private(&self.root, name)
    }
    pub fn write(&self, name: &str, data: &[u8]) -> Result<()> {
        write_private(&self.root, name, data)
    }
}
impl OwnerLock {
    fn release(&self) {
        let p = self.root.join("owner.lock");
        if let Some(lock) = self.lock.lock().unwrap().take() {
            let _ = FileExt::unlock(&lock);
            drop(lock);
        }
        if fs::read_to_string(&p).is_ok_and(|s| s.contains(&self.id)) {
            let _ = fs::remove_file(p);
        }
    }
}
impl Drop for OwnerLock {
    fn drop(&mut self) {
        self.release();
    }
}
pub(crate) fn target(root: &Path, name: &str) -> Result<PathBuf> {
    check(
        !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            && !name.starts_with('.'),
        "STATE_NAME_INVALID",
    )?;
    let p = root.join(name);
    if let Ok(m) = fs::symlink_metadata(&p) {
        check(m.is_file() && !m.file_type().is_symlink(), "STATE_SYMLINK")?;
    }
    Ok(p)
}
fn size_limit(name: &str) -> Option<usize> {
    match name {
        // Connection collections have no fixed count or aggregate file-size cap.
        "onebot-connections.json" | "onebot-defaults.json" | "onebot.json" => None,
        // 3000 account records, including JSON-escaped labels up to 128 bytes.
        "accounts.json" => Some(2 * 1024 * 1024),
        _ => Some(1024 * 1024),
    }
}
pub fn read_private(root: &Path, name: &str) -> Result<Option<Vec<u8>>> {
    let p = target(root, name)?;
    let f = match File::open(p) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Error { code: "STATE_IO" }),
    };
    let limit = size_limit(name);
    let file_size = f.metadata().map_err(|_| Error { code: "STATE_IO" })?.len();
    check(
        limit.is_none_or(|limit| file_size <= limit as u64),
        "STATE_SIZE_LIMIT",
    )?;
    let mut b = Vec::new();
    f.take(limit.map_or(u64::MAX, |limit| limit as u64 + 1))
        .read_to_end(&mut b)
        .map_err(|_| Error { code: "STATE_IO" })?;
    check(
        limit.is_none_or(|limit| b.len() <= limit),
        "STATE_SIZE_LIMIT",
    )?;
    Ok(Some(b))
}
pub fn write_private(root: &Path, name: &str, data: &[u8]) -> Result<()> {
    check(
        size_limit(name).is_none_or(|limit| data.len() <= limit),
        "STATE_SIZE_LIMIT",
    )?;
    let p = target(root, name)?;
    let tmp = root.join(format!("{}-{}.tmp", name, uuid::Uuid::new_v4()));
    let mut f = file_options()
        .open(&tmp)
        .map_err(|_| Error { code: "STATE_IO" })?;
    f.write_all(data)
        .and_then(|_| f.sync_all())
        .map_err(|_| Error { code: "STATE_IO" })?;
    drop(f);
    fs::rename(&tmp, p).map_err(|_| Error { code: "STATE_IO" })?;
    #[cfg(unix)]
    {
        File::open(root)
            .and_then(|f| f.sync_all())
            .map_err(|_| Error { code: "STATE_IO" })?;
    }
    Ok(())
}
pub fn remove_private(root: &Path, name: &str) -> Result<bool> {
    let path = target(root, name)?;
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(Error { code: "STATE_IO" }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn connection_collections_round_trip_above_the_default_file_limit() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::acquire(&temp.path().join(".private/connections")).unwrap();
        let data = vec![b' '; 3 * 1024 * 1024];
        for name in [
            "onebot-connections.json",
            "onebot-defaults.json",
            "onebot.json",
        ] {
            store.write(name, &data).unwrap();
            assert_eq!(store.read(name).unwrap().unwrap(), data);
        }
        assert_eq!(
            store.write("state.json", &data).unwrap_err().code,
            "STATE_SIZE_LIMIT"
        );
    }
    #[test]
    fn large_registry_has_a_separate_bounded_size_limit() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::acquire(&temp.path().join(".private/accounts")).unwrap();
        let data = vec![b' '; 2 * 1024 * 1024];
        store.write("accounts.json", &data).unwrap();
        assert_eq!(store.read("accounts.json").unwrap().unwrap(), data);
        assert_eq!(
            store.write("state.json", &data).unwrap_err().code,
            "STATE_SIZE_LIMIT"
        );
        let oversized = vec![b' '; data.len() + 1];
        assert_eq!(
            store.write("accounts.json", &oversized).unwrap_err().code,
            "STATE_SIZE_LIMIT"
        );
        for name in ["accounts.json", "state.json"] {
            std::fs::write(store.root.join(name), &oversized).unwrap();
            assert_eq!(store.read(name).unwrap_err().code, "STATE_SIZE_LIMIT");
        }
    }
    #[test]
    fn account_lock_write_replace_release() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join(".private/account");
        let first = Store::acquire(&root).unwrap();
        assert_eq!(
            Store::acquire(&root).err().unwrap().code,
            "SESSION_STORE_BUSY"
        );
        first.write("state.json", b"first").unwrap();
        first.write("state.json", b"second").unwrap();
        assert_eq!(first.read("state.json").unwrap().unwrap(), b"second");
        drop(first);
        let next = Store::acquire(&root).unwrap();
        assert_eq!(next.read("state.json").unwrap().unwrap(), b"second");
    }
    #[test]
    fn stale_owner_and_traversal_fail_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = private_directory(&tmp.path().join(".private/account")).unwrap();
        fs::write(root.join("owner.lock"), b"stale-owner").unwrap();
        assert_eq!(
            Store::acquire(&root).err().unwrap().code,
            "SESSION_STORE_BUSY"
        );
        assert!(write_private(&root, "../escape", b"x").is_err());
        assert!(private_directory(&tmp.path().join("public")).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn symlink_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let root = private_directory(&tmp.path().join(".private/account")).unwrap();
        std::os::unix::fs::symlink(tmp.path(), root.join("linked")).unwrap();
        assert!(private_directory(&root.join("linked/child")).is_err());
        std::os::unix::fs::symlink(tmp.path().join("target"), root.join("state.json")).unwrap();
        assert!(write_private(&root, "state.json", b"x").is_err());
    }
}
