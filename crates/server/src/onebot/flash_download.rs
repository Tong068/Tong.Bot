//! Main-file download uses 0x93d4 metadata and structured NT 0x12a9_200.
//! The thumbnails in 0x93d3/0x93d4 are never returned as the main file.
use super::*;
use tong_runtime::core::{
    codec::{self, bytes as b, uint as u},
    message_actions::{rows, scalar, text},
};
fn code(input: &str) -> Result<reqwest::Url, Value> {
    let mut url = if input.contains("://") {
        let mut url = reqwest::Url::parse(input).map_err(|_| bad())?;
        if url.scheme() != "https"
            || url.host_str() != Some("qfile.qq.com")
            || url.port_or_known_default() != Some(443)
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(bad());
        }
        url.set_query(None);
        url.set_fragment(None);
        url
    } else {
        let mut url = reqwest::Url::parse("https://qfile.qq.com/q/").unwrap();
        url.path_segments_mut().unwrap().pop_if_empty().push(input);
        url
    };
    let path = url
        .path()
        .strip_prefix("/q/")
        .ok_or_else(bad)?
        .trim_end_matches('/');
    if path.is_empty() || path.len() > 768 || path.contains('/') {
        return Err(bad());
    }
    let decoded = percent_decode(path)?;
    if decoded.len() > 256
        || decoded
            .chars()
            .any(|c| c <= ' ' || c == '\u{7f}' || "/\\?#".contains(c))
    {
        return Err(bad());
    }
    url.set_path("/q/");
    url.path_segments_mut()
        .unwrap()
        .pop_if_empty()
        .push(&decoded);
    Ok(url)
}
fn percent_decode(input: &str) -> Result<String, Value> {
    let mut out = Vec::new();
    let data = input.as_bytes();
    let mut i = 0;
    while i < data.len() {
        if data[i] == b'%' {
            let end = i + 3;
            let hex = input.get(i + 1..end).ok_or_else(bad)?;
            out.push(u8::from_str_radix(hex, 16).map_err(|_| bad())?);
            i = end;
        } else {
            out.push(data[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| bad())
}
fn scan(
    v: &Value,
    ids: &mut std::collections::BTreeSet<String>,
    depth: usize,
) -> Result<(), Value> {
    if depth > 32 {
        return Err(failed(100, "FLASH_SHARE_FORMAT"));
    }
    match v {
        Value::Object(obj) => {
            for (key, value) in obj {
                if key == "fileset_id" {
                    let id = web::string(value)?;
                    let uuid =
                        Uuid::parse_str(id).map_err(|_| failed(100, "FLASH_SHARE_FORMAT"))?;
                    ids.insert(uuid.to_string());
                } else {
                    scan(value, ids, depth + 1)?;
                }
            }
        }
        Value::Array(a) => {
            for value in a {
                scan(value, ids, depth + 1)?;
            }
        }
        Value::String(s) if s.trim_start().starts_with('{') => {
            if let Ok(value) = serde_json::from_str::<Value>(s) {
                scan(&value, ids, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}
fn share_id(html: &str) -> Result<String, Value> {
    let mut ids = std::collections::BTreeSet::new();
    // A JSON object/string must parse at its own boundary. Arbitrary UUID text,
    // JavaScript execution and redirects cannot manufacture an answer.
    let mut skip = 0;
    let mut attempts = 0;
    for (at, ch) in html.char_indices() {
        if at < skip || !matches!(ch, '{' | '"') {
            continue;
        }
        attempts += 1;
        if attempts > 4096 {
            return Err(failed(100, "FLASH_SHARE_FORMAT"));
        }
        let mut stream = serde_json::Deserializer::from_str(&html[at..]).into_iter::<Value>();
        if let Some(Ok(value)) = stream.next() {
            skip = at + stream.byte_offset();
            scan(&value, &mut ids, 0)?;
        }
    }
    if ids.len() != 1 {
        return Err(failed(100, "FLASH_SHARE_ID_UNAVAILABLE"));
    }
    Ok(ids.into_iter().next().unwrap())
}
async fn download(app: &App, r: &Record, p: &Value) -> Result<Value, Value> {
    let set = web::param(p, "fileset_id")?;
    let index = number(p, "file_index", Some(1))?;
    // Actual reference execution uses one-based indices although its examples say zero.
    // Accept zero as a compatibility alias for the first file, retain 1-based >0.
    if !(0..=10000).contains(&index) {
        return Err(bad());
    }
    let index = index.max(1) as u64;
    let wanted = p.get("file_name").map(web::nonempty).transpose()?;
    let account = app
        .manager
        .as_ref()
        .unwrap()
        .account(Some(r.id))
        .await
        .map_err(from_error)?;
    let generation = account.status().await.generation;
    let mut selected = None;
    for attempt in 0..4 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(250 * (1 << attempt))).await;
        }
        if account.status().await.generation != generation {
            return Err(failed(100, "FLASH_CONNECTION_CHANGED"));
        }
        let fields = operations::oidb_form(
            app,
            r,
            (0x93d4, 1),
            [
                b(1, set),
                b(
                    2,
                    [
                        b(1, ""),
                        u(2, 1),
                        u(3, 18),
                        b(4, []),
                        b(5, [u(1, 0), u(3, 1)].concat()),
                        b(6, [u(1, 0), u(2, 0)].concat()),
                    ]
                    .concat(),
                ),
                u(3, 7),
                u(4, 1),
            ]
            .concat(),
            true,
            false,
        )
        .await?;
        let parse = || -> core::Result<Option<(String, String, u64, String)>> {
            let mut found = None;
            for entry in rows(&fields, 1)? {
                let parent = text(&entry, 1)?;
                core::check(
                    parent.is_empty() || parent == set,
                    "FLASH_IDENTITY_MISMATCH",
                )?;
                for row in rows(&entry, 3)? {
                    let current = scalar(&row, 6)?;
                    let name = text(&row, 8)?;
                    if wanted.map_or(current == index, |want| want == name) {
                        core::check(found.is_none(), "FLASH_FILE_AMBIGUOUS")?;
                        let own = text(&row, 1)?;
                        core::check(own == set, "FLASH_IDENTITY_MISMATCH")?;
                        let uuid = text(&row, 2)?;
                        let size = scalar(&row, 11)?;
                        core::check(
                            !uuid.is_empty() && !name.is_empty() && size <= 9007199254740991,
                            "FLASH_FILE_METADATA",
                        )?;
                        let main = codec::blob(&row, 14)?
                            .map(|bytes| codec::decode(bytes, 128))
                            .transpose()?
                            .unwrap_or_default();
                        found = Some((uuid, name, size, text(&main, 1)?));
                    }
                }
            }
            Ok(found)
        };
        selected = parse().map_err(operations::business_error)?;
        if selected.as_ref().is_some_and(|v| !v.3.is_empty()) {
            break;
        }
    }
    let (uuid, name, size, file_id) = selected
        .filter(|v| !v.3.is_empty())
        .ok_or_else(|| failed(100, "FLASH_MAIN_FILE_PENDING"))?;
    if account.status().await.generation != generation {
        return Err(failed(100, "FLASH_CONNECTION_CHANGED"));
    }
    let sub = u32::from_le_bytes(core::random::<4>().map_err(from_error)?).max(1);
    let head = [
        b(1, [u(1, sub.into()), u(2, 200)].concat()),
        b(2, [u(101, 2), u(102, 4), u(103, 22), u(200, 5)].concat()),
        b(3, u(1, 1)),
    ]
    .concat();
    let file = [
        u(1, 0),
        b(4, &name),
        b(5, [u(1, 0), u(2, 0), u(3, 0), u(4, 0)].concat()),
        u(6, 0),
        u(7, 0),
        u(8, 0),
        u(9, 0),
    ]
    .concat();
    let body = [
        b(
            1,
            [
                b(1, file),
                b(2, &file_id),
                u(3, 0),
                u(4, 0),
                u(5, 0),
                u(6, 0),
            ]
            .concat(),
        ),
        b(
            2,
            [
                b(
                    2,
                    [
                        u(1, 4294967294),
                        u(3, 4294967295),
                        u(5, 111),
                        b(6, u(1, 3403722988)),
                    ]
                    .concat(),
                ),
                b(4, u(1, 0)),
                b(10, [b(1, set), b(2, &uuid), u(3, 26), b(4, &uuid)].concat()),
            ]
            .concat(),
        ),
        u(3, 0),
    ]
    .concat();
    let fields = operations::oidb_form(
        app,
        r,
        (0x12a9, 200),
        [b(1, head), b(3, body)].concat(),
        true,
        true,
    )
    .await?;
    let url = core::media::download_response(&fields).map_err(operations::business_error)?;
    let parsed = reqwest::Url::parse(&url).map_err(|_| failed(100, "FLASH_MAIN_URL_INVALID"))?;
    let query = parsed.query_pairs().collect::<HashMap<_, _>>();
    if parsed.host_str() != Some("multimedia.qfile.qq.com")
        || parsed.path() != "/download"
        || query.get("appid").map(|s| s.as_ref()) != Some("14901")
        || query.get("fileid").map(|s| s.as_ref()) != Some(file_id.as_str())
    {
        return Err(failed(100, "FLASH_MAIN_URL_INVALID"));
    }
    Ok(json!({"url":url,"file_name":name,"file_size":size}))
}
pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    if name == "get_fileset_id" {
        let url = code(web::param(p, "share_code")?)?;
        static HTTP: std::sync::OnceLock<Result<reqwest::Client, reqwest::Error>> =
            std::sync::OnceLock::new();
        let client = HTTP
            .get_or_init(|| {
                reqwest::Client::builder()
                    .timeout(Duration::from_secs(10))
                    .redirect(reqwest::redirect::Policy::none())
                    .no_proxy()
                    .build()
            })
            .as_ref()
            .map_err(|_| failed(100, "FLASH_SHARE_HTTP"))?;
        let response = client
            .get(tong_runtime::http_transport::wire_url(&url).map_err(from_error)?)
            .send()
            .await
            .map_err(|_| failed(100, "FLASH_SHARE_HTTP"))?;
        let data = media::bounded(response, 2 * 1024 * 1024).await?;
        let html = std::str::from_utf8(&data).map_err(|_| failed(100, "FLASH_SHARE_FORMAT"))?;
        return Ok(json!({"fileset_id":share_id(html)?}));
    }
    let result = download(app, r, p).await?;
    Ok(if name == "get_flash_file_url" {
        json!({"url":result["url"]})
    } else {
        result
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shares_are_structured_and_origin_bound() {
        let id = "8e40afa1-829d-498b-852f-092394ddb31f";
        assert_eq!(
            share_id(&format!(
                "<script>window.x={{\"fileset_id\":\"{id}\"}}</script>"
            ))
            .unwrap(),
            id
        );
        assert!(share_id(id).is_err());
        for value in [
            "http://qfile.qq.com/q/a",
            "https://qfile.qq.com.evil/q/a",
            "https://user@qfile.qq.com/q/a",
            "https://qfile.qq.com/q/%2fprivate",
            "//127.0.0.1/x",
        ] {
            assert!(code(value).is_err(), "{value}");
        }
        assert_eq!(
            code("HTTPS://QFILE.QQ.COM:443/q/code?x=1#hash")
                .unwrap()
                .as_str(),
            "https://qfile.qq.com/q/code"
        );
    }
}
