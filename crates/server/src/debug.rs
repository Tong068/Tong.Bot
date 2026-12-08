use super::*;
use std::{
    collections::HashMap,
    io::{Read, Seek, Write},
};

pub(super) struct Upload {
    file: std::sync::Mutex<std::fs::File>,
    pub name: String,
    pub size: usize,
    created: Instant,
    retention_ms: u64,
}
pub(super) const MAX_FILE_BYTES: usize = 1536 * 1024 * 1024;
const MAX_CHUNK_BYTES: usize = 1024 * 1024;
#[derive(Default)]
pub(super) struct Uploads {
    partial: std::sync::Mutex<HashMap<(Uuid, String), PartialUpload>>,
    items: std::sync::Mutex<HashMap<(Uuid, String), Arc<Upload>>>,
}
struct PartialUpload {
    name: String,
    total: u32,
    file: std::fs::File,
    chunks: std::collections::BTreeMap<u32, (u64, usize, [u8; 32])>,
    size: usize,
    expected_size: Option<usize>,
    sha: Option<String>,
    touched: Instant,
    retention_ms: u64,
}
impl Uploads {
    pub(super) async fn chunk_async(
        self: Arc<Self>,
        owner: Uuid,
        root: std::path::PathBuf,
        params: Value,
    ) -> Result<Value, Value> {
        let cancel = CancellationToken::new();
        let _guard = cancel.clone().drop_guard();
        tokio::task::spawn_blocking(move || self.chunk_inner(owner, &root, &params, &cancel))
            .await
            .map_err(|_| onebot::failed(100, "UPLOAD_IO"))?
    }
    #[cfg(test)]
    pub(super) fn chunk(
        &self,
        owner: Uuid,
        root: &std::path::Path,
        p: &Value,
    ) -> Result<Value, Value> {
        self.chunk_inner(owner, root, p, &CancellationToken::new())
    }
    fn chunk_inner(
        &self,
        owner: Uuid,
        root: &std::path::Path,
        p: &Value,
        cancel: &CancellationToken,
    ) -> Result<Value, Value> {
        use base64::Engine;
        let fail = |msg| onebot::failed(100, msg);
        let invalid = || onebot::failed(1400, "INVALID_UPLOAD_PARAMS");
        let id = p["stream_id"]
            .as_str()
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 128
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            })
            .ok_or_else(invalid)?;
        let key = (owner, id.to_owned());
        let mut partial = self.partial.lock().unwrap();
        if cancel.is_cancelled() {
            return Err(fail("ABORTED"));
        }
        if onebot::boolean(p, "reset", false)? {
            partial.remove(&key);
            return Err(fail("Stream reset completed"));
        }
        let verify = onebot::boolean(p, "verify_only", false)?;
        let complete = onebot::boolean(p, "is_complete", false)?;
        let total = p
            .get("total_chunks")
            .map(|_| onebot::number(p, "total_chunks", None))
            .transpose()?;
        if total.is_some_and(|v| !(1..=16384).contains(&v)) {
            return Err(invalid());
        }
        let retention = p
            .get("file_retention")
            .map(|_| {
                u64::try_from(onebot::number(p, "file_retention", None)?).map_err(|_| invalid())
            })
            .transpose()?;
        if !partial.contains_key(&key) {
            if verify {
                return Err(fail("UPLOAD_NOT_FOUND"));
            }
            if partial.len() >= 32 {
                return Err(fail("UPLOAD_LIMIT"));
            }
            let name = p
                .get("filename")
                .map_or(Some(id), Value::as_str)
                .ok_or_else(invalid)?;
            if name.is_empty()
                || name.len() > 240
                || name.contains(['/', '\\'])
                || name.chars().any(char::is_control)
            {
                return Err(invalid());
            }
            partial.insert(
                key.clone(),
                PartialUpload {
                    name: name.to_owned(),
                    file: tempfile::tempfile_in(root).map_err(|_| fail("UPLOAD_IO"))?,
                    total: total.ok_or_else(invalid)? as u32,
                    chunks: Default::default(),
                    size: 0,
                    expected_size: None,
                    sha: None,
                    touched: Instant::now(),
                    retention_ms: retention.unwrap_or(300_000),
                },
            );
        }
        let u = partial.get_mut(&key).unwrap();
        if total.is_some_and(|n| n != u.total as i64) {
            return Err(invalid());
        }
        u.touched = Instant::now();
        let mut status = "file_created";
        if !verify {
            if let Some(v) = p.get("file_size") {
                u.expected_size = Some(
                    v.as_u64()
                        .filter(|&v| v <= MAX_FILE_BYTES as u64)
                        .ok_or_else(invalid)? as usize,
                );
            }
            if let Some(v) = p.get("expected_sha256") {
                u.sha = Some(
                    v.as_str()
                        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                        .ok_or_else(invalid)?
                        .to_ascii_lowercase(),
                );
            }
            match (p.get("chunk_index"), p.get("chunk_data")) {
                (None, None) if complete || u.chunks.len() == u.total as usize => {
                    if u.chunks.len() != u.total as usize {
                        return Err(fail("UPLOAD_INCOMPLETE"));
                    }
                    let mut output = tempfile::tempfile_in(root).map_err(|_| fail("UPLOAD_IO"))?;
                    let mut hash = Sha256::new();
                    let mut buffer = vec![0u8; 65536];
                    for (offset, length, _) in u.chunks.values() {
                        u.file
                            .seek(std::io::SeekFrom::Start(*offset))
                            .map_err(|_| fail("UPLOAD_IO"))?;
                        let mut remaining = *length;
                        while remaining > 0 {
                            if cancel.is_cancelled() {
                                partial.remove(&key);
                                return Err(fail("ABORTED"));
                            }
                            let n = remaining.min(buffer.len());
                            u.file
                                .read_exact(&mut buffer[..n])
                                .map_err(|_| fail("UPLOAD_IO"))?;
                            output
                                .write_all(&buffer[..n])
                                .map_err(|_| fail("UPLOAD_IO"))?;
                            hash.update(&buffer[..n]);
                            remaining -= n;
                        }
                    }
                    let digest = hex::encode(hash.finalize());
                    if u.expected_size.is_some_and(|n| n != u.size)
                        || u.sha.as_ref().is_some_and(|s| s != &digest)
                    {
                        partial.remove(&key);
                        return Err(fail("UPLOAD_INTEGRITY_FAILED"));
                    }
                    if cancel.is_cancelled() {
                        partial.remove(&key);
                        return Err(fail("ABORTED"));
                    }
                    let path = self
                        .store_file(owner, &u.name, output, u.size, u.retention_ms)
                        .map_err(|e| fail(e.0))?;
                    let out = json!({"type":"response","status":"file_complete","stream_id":id,"received_chunks":u.total,"total_chunks":u.total,"file_name":u.name,"file_path":path,"file_size":u.size,"sha256":digest});
                    partial.remove(&key);
                    return Ok(out);
                }
                (None, None) => {}
                (Some(_), Some(v)) => {
                    let index = onebot::number(p, "chunk_index", None)?;
                    if !(0..i64::from(u.total)).contains(&index) {
                        return Err(invalid());
                    }
                    let encoded = v
                        .as_str()
                        .filter(|s| s.len() <= MAX_CHUNK_BYTES * 4 / 3 + 4)
                        .ok_or_else(invalid)?;
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(encoded)
                        .map_err(|_| invalid())?;
                    if bytes.len() > MAX_CHUNK_BYTES {
                        return Err(fail("UPLOAD_CHUNK_LIMIT"));
                    }
                    let digest: [u8; 32] = Sha256::digest(&bytes).into();
                    match u.chunks.entry(index as u32) {
                        std::collections::btree_map::Entry::Occupied(e)
                            if e.get().1 != bytes.len() || e.get().2 != digest =>
                        {
                            return Err(fail("UPLOAD_CHUNK_CONFLICT"));
                        }
                        std::collections::btree_map::Entry::Occupied(_) => {}
                        std::collections::btree_map::Entry::Vacant(e) => {
                            if u.size + bytes.len() > MAX_FILE_BYTES {
                                return Err(fail("UPLOAD_LIMIT"));
                            }
                            let offset = u
                                .file
                                .seek(std::io::SeekFrom::End(0))
                                .map_err(|_| fail("UPLOAD_IO"))?;
                            u.file.write_all(&bytes).map_err(|_| fail("UPLOAD_IO"))?;
                            u.size += bytes.len();
                            e.insert((offset, bytes.len(), digest));
                        }
                    }
                    status = "chunk_received";
                }
                _ => return Err(invalid()),
            }
        }
        Ok(
            json!({"type":"stream","status":status,"stream_id":id,"received_chunks":u.chunks.len(),"total_chunks":u.total}),
        )
    }
    pub fn store(
        &self,
        owner: Uuid,
        root: &std::path::Path,
        name: &str,
        body: &[u8],
        retention_ms: u64,
    ) -> ApiResult<String> {
        if body.len() > MAX_FILE_BYTES {
            return Err(ApiError("UPLOAD_LIMIT", 413));
        }
        let mut file = tempfile::tempfile_in(root).map_err(|_| ApiError("UPLOAD_IO", 500))?;
        file.write_all(body)
            .map_err(|_| ApiError("UPLOAD_IO", 500))?;
        self.store_file(owner, name, file, body.len(), retention_ms)
    }
    pub fn store_file(
        &self,
        owner: Uuid,
        name: &str,
        file: std::fs::File,
        size: usize,
        retention_ms: u64,
    ) -> ApiResult<String> {
        if name.is_empty()
            || name.len() > 240
            || name.contains(['/', '\\'])
            || name.chars().any(char::is_control)
        {
            return Err(ApiError("UPLOAD_FILENAME_INVALID", 422));
        }
        if size > MAX_FILE_BYTES {
            return Err(ApiError("UPLOAD_LIMIT", 413));
        }
        let mut items = self.items.lock().unwrap();
        items.retain(|_, v| !v.expired() || Arc::strong_count(v) > 1);
        if items.len() >= 64 {
            return Err(ApiError("UPLOAD_LIMIT", 429));
        }
        let path = format!("upload:{}", Uuid::new_v4());
        items.insert(
            (owner, path.clone()),
            Arc::new(Upload {
                file: std::sync::Mutex::new(file),
                name: name.into(),
                size,
                created: Instant::now(),
                retention_ms,
            }),
        );
        Ok(path)
    }
    pub fn find(&self, id: Uuid, path: &str) -> Option<Arc<Upload>> {
        self.items
            .lock()
            .unwrap()
            .get(&(id, path.to_owned()))
            .filter(|v| !v.expired())
            .cloned()
    }
    pub fn clean(&self, id: Uuid) -> Value {
        let (mut removed, mut bytes, mut skipped) = (0, 0, 0);
        // Incomplete streams remain active until reset or idle expiry.
        // Report them instead of claiming every item has been cleaned.
        skipped += self
            .partial
            .lock()
            .unwrap()
            .keys()
            .filter(|(owner, _)| *owner == id)
            .count();
        self.items.lock().unwrap().retain(|(owner, _), v| {
            if *owner != id {
                return true;
            }
            if Arc::strong_count(v) > 1 {
                skipped += 1;
                return true;
            }
            removed += 1;
            bytes += v.size;
            false
        });
        json!({"message":"success","removed":removed,"freed_bytes":bytes,"skipped_active":skipped})
    }
    pub async fn clean_async(self: Arc<Self>, id: Uuid) -> Result<Value, Value> {
        tokio::task::spawn_blocking(move || self.clean(id))
            .await
            .map_err(|_| onebot::failed(100, "UPLOAD_IO"))
    }
    pub fn reap(&self) {
        if let Ok(mut partial) = self.partial.try_lock() {
            partial.retain(|_, v| v.touched.elapsed() < Duration::from_secs(300));
        }
        self.items
            .lock()
            .unwrap()
            .retain(|_, v| !v.expired() || Arc::strong_count(v) > 1);
    }
}
impl Upload {
    pub fn read_at(&self, offset: u64, bytes: &mut [u8]) -> std::io::Result<usize> {
        let mut file = self.file.lock().unwrap();
        file.seek(std::io::SeekFrom::Start(offset))?;
        file.read(bytes)
    }
    fn expired(&self) -> bool {
        self.retention_ms != 0 && self.created.elapsed() >= Duration::from_millis(self.retention_ms)
    }
    #[cfg(test)]
    pub fn bytes(&self) -> std::io::Result<Vec<u8>> {
        let mut file = self.file.lock().unwrap();
        file.rewind()?;
        let mut bytes = Vec::with_capacity(self.size);
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_uploads_and_cancelled_merge_keep_owner_and_cleanup_boundaries() {
        use base64::Engine;
        let temp = tempfile::tempdir().unwrap();
        let uploads = Arc::new(Uploads::default());
        let owners = [Uuid::new_v4(), Uuid::new_v4()];
        let mut jobs = Vec::new();
        for (owner_index, owner) in owners.into_iter().enumerate() {
            for index in [3, 1, 0, 2] {
                let data = vec![owner_index as u8 * 4 + index; 65536];
                let params = json!({"stream_id":"same","total_chunks":4,"chunk_index":index,"chunk_data":base64::engine::general_purpose::STANDARD.encode(data),"file_retention":0});
                jobs.push(tokio::spawn(uploads.clone().chunk_async(
                    owner,
                    temp.path().into(),
                    params,
                )));
            }
        }
        for job in jobs {
            job.await.unwrap().unwrap();
        }
        assert_eq!(
            uploads.clone().clean_async(owners[0]).await.unwrap()["skipped_active"],
            1
        );
        for (owner_index, owner) in owners.into_iter().enumerate() {
            let result = uploads
                .clone()
                .chunk_async(
                    owner,
                    temp.path().into(),
                    json!({"stream_id":"same","is_complete":true}),
                )
                .await
                .unwrap();
            let key = result["file_path"].as_str().unwrap();
            assert!(uploads.find(owners[1 - owner_index], key).is_none());
            assert_eq!(
                uploads.find(owner, key).unwrap().bytes().unwrap(),
                (0..4)
                    .flat_map(|n| vec![owner_index as u8 * 4 + n; 65536])
                    .collect::<Vec<_>>()
            );
        }
        let uploads = Uploads::default();
        uploads
            .chunk(
                owners[0],
                temp.path(),
                &json!({"stream_id":"cancel","total_chunks":1,"chunk_index":0,"chunk_data":"YQ=="}),
            )
            .unwrap();
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            uploads
                .chunk_inner(
                    owners[0],
                    temp.path(),
                    &json!({"stream_id":"cancel","is_complete":true}),
                    &cancel
                )
                .unwrap_err()["wording"],
            "ABORTED"
        );
        // Cancellation must not publish a completed handle. Its temporary file
        // either remains resumable or is removed by the cancelled worker.
        assert!(uploads.items.lock().unwrap().is_empty());
    }

    #[test]
    fn stream_retention_and_cleanup_respect_open_readers() {
        let temp = tempfile::tempdir().unwrap();
        let uploads = Uploads::default();
        let owner = Uuid::new_v4();
        let part = json!({"stream_id":"chunk","total_chunks":1,"chunk_index":0,"chunk_data":"YQ==","file_retention":-1});
        assert_eq!(
            uploads.chunk(owner, temp.path(), &part).unwrap_err()["retcode"],
            1400
        );
        for (id, retention) in [("keep", 0), ("expire", 1)] {
            let mut p = part.clone();
            p["stream_id"] = id.into();
            p["file_retention"] = retention.into();
            uploads.chunk(owner, temp.path(), &p).unwrap();
        }
        let finish = |id| {
            uploads
                .chunk(
                    owner,
                    temp.path(),
                    &json!({"stream_id":id,"is_complete":true}),
                )
                .unwrap()["file_path"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let keep = finish("keep");
        let expire = finish("expire");
        let reader = uploads.find(owner, &keep).unwrap();
        {
            let mut items = uploads.items.lock().unwrap();
            let file = Arc::get_mut(items.get_mut(&(owner, expire.clone())).unwrap()).unwrap();
            file.created -= Duration::from_secs(1);
        }
        uploads.reap();
        assert!(uploads.find(owner, &expire).is_none());
        assert_eq!(uploads.clean(owner)["skipped_active"], 1);
        assert_eq!(reader.bytes().unwrap(), b"a");
        drop(reader);
        assert_eq!(uploads.clean(owner)["removed"], 1);
        assert!(uploads.find(owner, &keep).is_none());
    }
}
