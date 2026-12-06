//! Owner-scoped media references and bounded downloads. No QQ cookies enter arbitrary URLs.
use super::*;
use base64::Engine;
use sha2::Digest;
use tong_runtime::core::media::Resource;
mod http;
mod refresh;
fn expected_sha256(p: &Value) -> Result<Option<Vec<u8>>, Value> {
    p.get("expected_sha256")
        .map(|v| {
            let s = v.as_str().filter(|s| s.len() == 64).ok_or_else(bad)?;
            hex::decode(s).map_err(|_| bad())
        })
        .transpose()
}

pub(super) async fn info(
    app: &App,
    r: &Record,
    key: &str,
    kind: Option<&str>,
) -> Result<Resource, Value> {
    let manager = app.manager.as_ref().unwrap();
    let root = manager.root_for(r);
    let mut resource = messages::resource(&root, key, kind).map_err(from_error)?;
    if let Some(file) = &resource.file {
        use tong_runtime::core::{
            codec::{bytes as b, uint as u},
            message_actions::{nested, scalar, text},
        };
        resource.url = if let Some(group) = resource.group {
            group_file::execute(
                app,
                r,
                "get_group_file_url",
                &json!({"group_id":group,"file_id":resource.id,"busid":file.bus}),
            )
            .await?["url"]
                .as_str()
                .ok_or_else(|| failed(100, "FILE_URL_MISSING"))?
                .into()
        } else {
            if file.bus > 0 {
                return Err(failed(100, "FILE_GROUP_CONTEXT_MISSING"));
            }
            let account = manager.account(Some(r.id)).await.map_err(from_error)?;
            let body = [
                u(1, 1200),
                u(2, 1),
                b(
                    14,
                    [
                        b(10, account.own_uid().map_err(from_error)?),
                        b(20, &resource.id),
                        u(30, 2),
                        b(60, &file.hash),
                        u(601, 0),
                    ]
                    .concat(),
                ),
                u(101, 3),
                u(102, 103),
                u(200, 1),
                b(99999, [0xc0, 0x85, 0x2c, 1]),
            ]
            .concat();
            let f = operations::oidb_form(app, r, (0xe37, 1200), body, true, false).await?;
            let f = nested(&nested(&f, 14).map_err(operations::business_error)?, 30)
                .map_err(operations::business_error)?;
            let host = text(&f, 20).map_err(operations::business_error)?;
            let port = scalar(&f, 40).map_err(operations::business_error)?;
            let path = text(&f, 50).map_err(operations::business_error)?;
            if host.is_empty()
                || !host
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c))
                || port == 0
                || port > 65535
                || !path.starts_with('/')
                || path.contains(['\r', '\n'])
            {
                return Err(failed(100, "FILE_URL_INVALID"));
            }
            format!("http://{host}:{port}{path}&isthumb=0")
        };
        messages::save_resource(&root, &resource).map_err(from_error)?;
    }
    if resource.index.is_empty() && resource.kind == "record" {
        if r.profile == core::profile::Profile::Mac {
            return Err(failed(100, "MAC_LEGACY_PTT_UNVERIFIED"));
        }
        let account = manager.account(Some(r.id)).await.map_err(from_error)?;
        let (command, body) =
            core::media::legacy_ptt::download_request(&resource, r.uin.parse().unwrap())
                .map_err(from_error)?;
        let response = account
            .request(command.into(), body)
            .await
            .map_err(request_error)?;
        resource.url = core::media::legacy_ptt::download_response(&response.body, &resource)
            .map_err(operations::business_error)?;
        messages::save_resource(&root, &resource).map_err(from_error)?;
    }
    if resource.index.is_empty() && resource.kind == "video" {
        let account = manager.account(Some(r.id)).await.map_err(from_error)?;
        let (command, body) =
            core::media::legacy_video::download_request(&resource, r.uin.parse().unwrap())
                .map_err(from_error)?;
        let response = account
            .request(command.into(), body)
            .await
            .map_err(request_error)?;
        resource.url = core::media::legacy_video::download_response(&response.body, &resource)
            .map_err(operations::business_error)?;
        messages::save_resource(&root, &resource).map_err(from_error)?;
    }
    if !resource.index.is_empty() {
        let account = manager.account(Some(r.id)).await.map_err(from_error)?;
        let (command, body) =
            core::media::download_request(&resource, &account.own_uid().map_err(from_error)?)
                .map_err(from_error)?;
        let f = operations::oidb_form(app, r, (command, 200), body, true, true).await?;
        resource.url = core::media::download_response(&f).map_err(operations::business_error)?;
        messages::save_resource(&root, &resource).map_err(from_error)?;
    }
    if resource.url.is_empty() {
        return Err(failed(100, "MEDIA_URL_MISSING"));
    }
    Ok(resource)
}
pub(super) async fn refresh_message(app: &App, r: &Record, message: &mut Value) {
    refresh_with(app, r, message, |_| {}).await;
}
pub(super) async fn refresh_query_message(app: &App, r: &Record, message: &mut Value) {
    refresh_with(app, r, message, |message| {
        progress::checkpoint(json!({"data":message,"partial":true,"read_stage":"media_refresh"}));
    })
    .await;
}
pub(super) async fn refresh_forward(app: &App, r: &Record, value: &mut Value) {
    refresh::tree(
        value,
        |key, kind| async move {
            info(app, r, &key, Some(&kind))
                .await
                .map(|resource| (resource.url, resource.size))
        },
        |value| {
            progress::checkpoint(
                json!({"data":value,"partial":true,"read_stage":"forward_media_refresh"}),
            )
        },
    )
    .await;
}
async fn refresh_with(app: &App, r: &Record, message: &mut Value, save: impl FnMut(&Value)) {
    refresh::run(
        message,
        |key, kind| async move {
            info(app, r, &key, Some(&kind))
                .await
                .map(|resource| (resource.url, resource.size))
        },
        save,
    )
    .await;
}
pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    if name == "download_file" {
        let url = operations::string(p, "url", Some(""))?;
        let encoded = match p.get("base64") {
            None => "",
            Some(v) => v
                .as_str()
                .filter(|s| s.len() <= ACTION_BODY_BYTES)
                .ok_or_else(bad)?,
        };
        if url.is_empty() == encoded.is_empty() {
            return Err(bad());
        }
        let manager = app.manager.as_ref().unwrap();
        let root = manager.root_for(r);
        if !encoded.is_empty() {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .map_err(|_| bad())?;
            if expected_sha256(p)?.is_some_and(|hash| sha2::Sha256::digest(&bytes).to_vec() != hash)
            {
                return Err(failed(100, "MEDIA_INTEGRITY_FAILED"));
            }
            let name = operations::string(p, "name", Some("download.bin"))?;
            let handle = app
                .uploads
                .store(
                    r.id,
                    &root,
                    if name.is_empty() {
                        "download.bin"
                    } else {
                        name
                    },
                    &bytes,
                    300_000,
                )
                .map_err(|e| failed(100, e.0))?;
            return Ok(json!({"file":handle}));
        }
        let mut reader = Reader::remote(url, p.get("headers"), None, expected_sha256(p)?).await?;
        let name = operations::string(p, "name", Some(""))?;
        if !name.is_empty() {
            reader.name = name.into();
        }
        let mut file = tokio::fs::File::from_std(
            tempfile::tempfile_in(&root).map_err(|_| failed(100, "MEDIA_FILE_IO"))?,
        );
        use tokio::io::AsyncWriteExt;
        while let Some(chunk) = reader.read(65536).await? {
            file.write_all(&chunk)
                .await
                .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
        }
        file.flush()
            .await
            .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
        let handle = app
            .uploads
            .store_file(
                r.id,
                &reader.name,
                file.into_std().await,
                reader.received,
                300_000,
            )
            .map_err(|e| failed(100, e.0))?;
        return Ok(json!({"file":handle}));
    }
    let key = p["file"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| p["file_id"].as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(bad)?;
    let resource = info(
        app,
        r,
        key,
        match name {
            "get_image" => Some("image"),
            "get_record" => Some("record"),
            _ => None,
        },
    )
    .await?;
    let mut value = json!({"file":resource.url,"url":resource.url,"file_size":resource.size.to_string(),"file_name":resource.name});
    if let Some(format) = p.get("out_format") {
        if name != "get_record" {
            return Err(bad());
        }
        let format = format.as_str().filter(|s| !s.is_empty()).ok_or_else(bad)?;
        let mut reader =
            Reader::remote(&resource.url, None, Some(resource.size as usize), None).await?;
        if resource.size > 64 * 1024 * 1024 {
            return Err(failed(100, "MEDIA_SIZE_LIMIT"));
        }
        let mut source = Vec::new();
        while let Some(chunk) = reader.read(65536).await? {
            source.extend_from_slice(&chunk);
        }
        use md5::Md5;
        if (!resource.md5.is_empty()
            && hex::encode(Md5::digest(&source)) != resource.md5.to_lowercase())
            || (!resource.sha1.is_empty()
                && hex::encode(sha1::Sha1::digest(&source)) != resource.sha1.to_lowercase())
        {
            return Err(failed(100, "MEDIA_INTEGRITY_FAILED"));
        }
        let root = app.manager.as_ref().unwrap().root_for(r);
        let output = transcode::convert(&root, &source, format).await?;
        let filename = format!("record.{format}");
        value["converted_file"] = app
            .uploads
            .store(r.id, &root, &filename, &output, 300_000)
            .map_err(|e| failed(100, e.0))?
            .into();
        value["converted_file_name"] = filename.into();
        value["out_format"] = format.into();
        value["base64"] = base64::engine::general_purpose::STANDARD
            .encode(&output)
            .into();
        value["converted_file_size"] = output.len().to_string().into();
    }
    Ok(value)
}

enum Input {
    Upload(Arc<debug::Upload>),
    Http(Box<http::Download>),
    Local(tokio::fs::File),
    Memory(std::io::Cursor<Vec<u8>>),
}
pub(super) struct Reader {
    input: Input,
    pub name: String,
    pub size: Option<usize>,
    pub received: usize,
    pending: Vec<u8>,
    offset: usize,
    ended: bool,
    expected: Option<Vec<u8>>,
    hash: sha2::Sha256,
    fingerprint: Option<(String, String)>,
    md5: md5::Md5,
    sha1: sha1::Sha1,
}
impl Reader {
    pub(super) async fn source(app: &App, r: &Record, source: &str) -> Result<Self, Value> {
        if source.starts_with("upload:")
            || source.starts_with("http://")
            || source.starts_with("https://")
            || messages::resource(&app.manager.as_ref().unwrap().root_for(r), source, None).is_ok()
        {
            return Self::open(app, r, "download_file_stream", &json!({"file":source})).await;
        }
        let (input, name, size) = if source.starts_with("base64://") || source.starts_with("data:")
        {
            let bytes = media::load(app, r, source).await?;
            let size = bytes.len();
            (
                Input::Memory(std::io::Cursor::new(bytes)),
                "file.bin".to_string(),
                size,
            )
        } else {
            let path = if source.starts_with("file:") {
                reqwest::Url::parse(source)
                    .ok()
                    .and_then(|u| u.to_file_path().ok())
                    .ok_or_else(bad)?
            } else {
                std::path::PathBuf::from(source)
            };
            let file = tokio::fs::File::open(&path)
                .await
                .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
            let metadata = file
                .metadata()
                .await
                .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
            if !metadata.is_file() || metadata.len() > debug::MAX_FILE_BYTES as u64 {
                return Err(failed(100, "MEDIA_SIZE_LIMIT"));
            }
            (
                Input::Local(file),
                path.file_name()
                    .and_then(|v| v.to_str())
                    .unwrap_or("file.bin")
                    .to_string(),
                metadata.len() as usize,
            )
        };
        Ok(Self {
            input,
            name,
            size: Some(size),
            received: 0,
            pending: Vec::new(),
            offset: 0,
            ended: false,
            expected: None,
            hash: Default::default(),
            fingerprint: None,
            md5: Default::default(),
            sha1: Default::default(),
        })
    }
    async fn remote(
        url: &str,
        headers: Option<&Value>,
        expected_size: Option<usize>,
        expected: Option<Vec<u8>>,
    ) -> Result<Self, Value> {
        let url = reqwest::Url::parse(url).map_err(|_| bad())?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(bad());
        }
        let name = url
            .path_segments()
            .and_then(|mut s| s.next_back())
            .filter(|s| !s.is_empty())
            .unwrap_or("download.bin")
            .chars()
            .take(200)
            .collect();
        static HTTP: std::sync::OnceLock<Result<reqwest::Client, reqwest::Error>> =
            std::sync::OnceLock::new();
        let client = HTTP
            .get_or_init(|| {
                reqwest::Client::builder()
                    .connect_timeout(Duration::from_secs(5))
                    .read_timeout(Duration::from_secs(20))
                    .redirect(reqwest::redirect::Policy::limited(5))
                    .build()
            })
            .as_ref()
            .map_err(|_| failed(100, "MEDIA_HTTP_IO"))?;
        let mut request = client
            .get(tong_runtime::http_transport::wire_url(&url).map_err(from_error)?)
            .header("Accept-Encoding", "identity");
        if let Some(headers) = headers.filter(|v| !v.is_null()) {
            let values: Vec<(String, String)> = match headers {
                Value::Object(map) => map
                    .iter()
                    .map(|(k, v)| {
                        v.as_str()
                            .map(|v| (k.clone(), v.to_owned()))
                            .ok_or_else(bad)
                    })
                    .collect::<Result<_, _>>()?,
                Value::Array(a) => a
                    .iter()
                    .map(|v| {
                        let (k, v) = v.as_str().and_then(|s| s.split_once('=')).ok_or_else(bad)?;
                        Ok((k.to_owned(), v.to_owned()))
                    })
                    .collect::<Result<_, Value>>()?,
                Value::String(s) => s
                    .lines()
                    .filter(|s| !s.is_empty())
                    .map(|s| {
                        let (k, v) = s.split_once('=').ok_or_else(bad)?;
                        Ok((k.to_owned(), v.to_owned()))
                    })
                    .collect::<Result<_, Value>>()?,
                _ => return Err(bad()),
            };
            if values.len() > 32 {
                return Err(bad());
            }
            for (key, value) in values {
                if value.len() > 8192
                    || matches!(
                        key.to_ascii_lowercase().as_str(),
                        "host"
                            | "content-length"
                            | "transfer-encoding"
                            | "connection"
                            | "range"
                            | "if-range"
                            | "accept-encoding"
                    )
                {
                    return Err(bad());
                }
                let key =
                    reqwest::header::HeaderName::from_bytes(key.as_bytes()).map_err(|_| bad())?;
                let value = reqwest::header::HeaderValue::from_str(&value).map_err(|_| bad())?;
                request = request.header(key, value);
            }
        }
        let download = http::Download::open(request, expected_size).await?;
        let size = download.size;
        Ok(Self {
            input: Input::Http(Box::new(download)),
            name,
            size,
            received: 0,
            pending: Vec::new(),
            offset: 0,
            ended: false,
            expected,
            hash: Default::default(),
            fingerprint: None,
            md5: Default::default(),
            sha1: Default::default(),
        })
    }
    pub(super) async fn open(
        app: &App,
        r: &Record,
        action: &str,
        p: &Value,
    ) -> Result<Self, Value> {
        let expected = expected_sha256(p)?;
        if let (Some(file), Some(id)) = (p.get("file"), p.get("file_id")) {
            if file != id {
                return Err(bad());
            }
        }
        let key = p["file"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| p["file_id"].as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(bad)?;
        if let Some(file) = app.uploads.find(r.id, key) {
            return Ok(Self {
                name: file.name.clone(),
                size: Some(file.size),
                input: Input::Upload(file),
                received: 0,
                pending: Vec::new(),
                offset: 0,
                ended: false,
                expected,
                hash: Default::default(),
                fingerprint: None,
                md5: Default::default(),
                sha1: Default::default(),
            });
        }
        if key.starts_with("http://") || key.starts_with("https://") {
            return Self::remote(key, None, None, expected).await;
        }
        if key.starts_with("upload:") {
            return Err(failed(100, "OWNER_UPLOAD_NOT_FOUND"));
        }
        let resource = info(
            app,
            r,
            key,
            match action {
                "download_file_image_stream" => Some("image"),
                "download_file_record_stream" => Some("record"),
                _ => None,
            },
        )
        .await?;
        Self::from_resource(resource, expected).await
    }
    pub(super) async fn from_resource(
        resource: Resource,
        expected: Option<Vec<u8>>,
    ) -> Result<Self, Value> {
        let mut reader = Self::remote(
            &resource.url,
            None,
            (resource.size > 0).then_some(resource.size as usize),
            expected,
        )
        .await?;
        reader.name = resource.name;
        reader.fingerprint = Some((resource.md5, resource.sha1));
        Ok(reader)
    }
    pub(super) async fn read(&mut self, count: usize) -> Result<Option<Vec<u8>>, Value> {
        if self.ended {
            return Ok(None);
        }
        let chunk = match &mut self.input {
            Input::Local(file) => {
                use tokio::io::AsyncReadExt;
                let mut bytes = vec![0; count];
                let n = file
                    .read(&mut bytes)
                    .await
                    .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
                bytes.truncate(n);
                bytes
            }
            Input::Memory(file) => {
                use std::io::Read;
                let mut bytes = vec![0; count];
                let n = file
                    .read(&mut bytes)
                    .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
                bytes.truncate(n);
                bytes
            }
            Input::Upload(file) => {
                let mut chunk = vec![0u8; count.min(file.size.saturating_sub(self.received))];
                let n = file
                    .read_at(self.received as u64, &mut chunk)
                    .map_err(|_| failed(100, "UPLOAD_IO"))?;
                chunk.truncate(n);
                chunk
            }
            Input::Http(download) => {
                if self.offset == self.pending.len() {
                    self.pending = download.chunk(self.received).await?;
                    self.size = download.size;
                    self.offset = 0;
                }
                let end = (self.offset + count).min(self.pending.len());
                let chunk = self.pending[self.offset..end].to_vec();
                self.offset = end;
                chunk
            }
        };
        if chunk.is_empty() {
            self.ended = true;
            if self.size.is_some_and(|n| n != self.received)
                || self
                    .expected
                    .as_ref()
                    .is_some_and(|h| h.as_slice() != &self.hash.clone().finalize()[..])
                || self.fingerprint.as_ref().is_some_and(|(md5, sha1)| {
                    (!md5.is_empty()
                        && !md5.eq_ignore_ascii_case(&hex::encode(self.md5.clone().finalize())))
                        || (!sha1.is_empty()
                            && !sha1
                                .eq_ignore_ascii_case(&hex::encode(self.sha1.clone().finalize())))
                })
            {
                return Err(failed(100, "MEDIA_INTEGRITY_FAILED"));
            }
            return Ok(None);
        }
        self.received += chunk.len();
        if self.received > debug::MAX_FILE_BYTES || self.size.is_some_and(|n| self.received > n) {
            return Err(failed(100, "MEDIA_SIZE_LIMIT"));
        }
        self.hash.update(&chunk);
        self.md5.update(&chunk);
        self.sha1.update(&chunk);
        Ok(Some(chunk))
    }
}
