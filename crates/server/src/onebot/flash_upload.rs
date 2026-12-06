//! Fileset creation: stage -> commit all entries -> register all main files ->
//! bounded slices -> actual PNG/JPEG covers -> final status acknowledgment.
use super::*;
use base64::Engine;
use sha2::Digest;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tong_runtime::core::{
    codec::{self, bytes as b, uint as u},
    message_actions::{nested, scalar, success, text},
};
struct Item {
    staged: file_upload::Staged,
    uuid: String,
    index: u64,
    format: u64,
    kind: u8,
    states: Vec<Vec<u8>>,
    key: Option<String>,
}
fn format(name: &str) -> u64 {
    match name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "heic" | "avif" | "tiff" | "tif"
        | "ico" | "dib" | "heif" => 26,
        "mp3" | "wav" | "aac" | "flac" => 1,
        "mp4" | "avi" | "mkv" | "mov" | "3gp" | "mpeg" | "rmvb" | "rm" | "wmv" | "flv" | "asf"
        | "webm" | "mpg" | "vob" | "m4v" | "f4v" => 2,
        "doc" | "docx" => 3,
        "zip" | "rar" | "tar" | "bz2" | "xz" | "tgz" | "gz" | "7z" => 4,
        "apk" => 5,
        "xls" | "xlsx" => 6,
        "ppt" | "pptx" => 7,
        "html" | "htm" => 8,
        "pdf" => 9,
        "txt" => 10,
        "psd" => 12,
        "pt" | "pth" | "onnx" | "model" | "mlmodel" => 15,
        "ttf" | "otf" => 16,
        "ipa" => 17,
        "key" => 18,
        "note" => 19,
        "numbers" => 20,
        "pages" => 21,
        "sketch" => 22,
        "dmg" => 23,
        "pkg" => 24,
        "exe" => 27,
        _ => 11,
    }
}
fn head(sub: u64, kind: u8) -> Result<Vec<u8>, Value> {
    Ok([
        b(
            1,
            [
                u(
                    1,
                    u32::from_le_bytes(core::random::<4>().map_err(from_error)?)
                        .max(1)
                        .into(),
                ),
                u(2, sub),
            ]
            .concat(),
        ),
        b(
            2,
            [
                u(101, 2),
                u(102, 4),
                u(103, 22 + u64::from(kind)),
                u(200, 5),
            ]
            .concat(),
        ),
        b(3, u(1, 1)),
    ]
    .concat())
}
fn wrap(set: &str, item: &Item, prepare: bool) -> Vec<u8> {
    [
        b(1, set),
        b(2, set),
        b(3, &item.uuid),
        u(4, item.index),
        u(5, u64::from(!prepare && item.kind == 1)),
        u(
            6,
            u64::from(if prepare {
                item.kind != 0
            } else {
                item.kind == 2
            }),
        ),
        u(7, item.format),
        b(8, []),
        u(9, 1),
        u(10, 0),
        u(11, 0),
        u(12, 0),
        u(13, 0),
        u(14, 0),
    ]
    .concat()
}
fn file_info(item: &Item, prepare: bool) -> Vec<u8> {
    let image = &item.staged.info;
    [
        u(1, image.size.into()),
        b(
            2,
            if prepare {
                String::new()
            } else {
                hex::encode(&image.md5)
            },
        ),
        b(3, hex::encode(&image.sha1)),
        b(4, &image.name),
        b(
            5,
            [u(1, u64::from(item.kind == 2)), u(2, 0), u(3, 0), u(4, 0)].concat(),
        ),
        u(6, image.width.into()),
        u(7, image.height.into()),
        u(8, 0),
        u(9, u64::from(item.kind != 2)),
    ]
    .concat()
}
async fn check(app: &App, r: &Record, generation: u64) -> Result<(), Value> {
    let a = app
        .manager
        .as_ref()
        .unwrap()
        .account(Some(r.id))
        .await
        .map_err(from_error)?;
    let status = a.status().await;
    if status.online && status.generation == generation {
        Ok(())
    } else {
        Err(failed(100, "FLASH_CONNECTION_CHANGED"))
    }
}
fn nt_ok(fields: &[codec::Field], sub: u64) -> Result<(), Value> {
    (|| -> core::Result<()> {
        let head = nested(fields, 1)?;
        success(&head, 2)?;
        let request = codec::blob(&head, 1)?
            .map(|b| codec::decode(b, 128))
            .transpose()?
            .unwrap_or_default();
        core::check(
            codec::scalar(&request, 2)?.is_none_or(|value| value == sub),
            "FLASH_SUBCOMMAND_MISMATCH",
        )?;
        Ok(())
    })()
    .map_err(operations::business_error)
}
async fn register(
    app: &App,
    r: &Record,
    set: &str,
    item: &mut Item,
    generation: u64,
) -> Result<(), Value> {
    check(app, r, generation).await?;
    let mut hash = core::media::VideoHash::default();
    let mut chunk = vec![0; 65536];
    loop {
        let n = item
            .staged
            .file
            .read(&mut chunk)
            .await
            .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
        if n == 0 {
            break;
        }
        hash.update(&chunk[..n]);
    }
    item.states = hash.finish_slices(&item.staged.info.sha1);
    item.staged
        .file
        .rewind()
        .await
        .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
    let payload = [
        b(1, [b(1, file_info(item, true)), u(2, 0)].concat()),
        u(2, 1),
        u(3, 0),
        u(4, 0),
        u(5, 0),
        b(
            6,
            [
                b(1, [u(1, 0), b(2, [])].concat()),
                b(2, b(3, [])),
                b(3, [b(11, []), b(12, [])].concat()),
                u(10, 0),
            ]
            .concat(),
        ),
        u(7, 0),
        u(8, 0),
        b(9, wrap(set, item, true)),
    ]
    .concat();
    let fields = operations::oidb_form(
        app,
        r,
        (0x12a9, 100),
        [b(1, head(100, item.kind)?), b(2, payload)].concat(),
        true,
        true,
    )
    .await?;
    nt_ok(&fields, 100)?;
    let prepared = nested(&fields, 2).map_err(operations::business_error)?;
    let key = text(&prepared, 1).map_err(operations::business_error)?;
    item.key = (!key.is_empty()).then_some(key);
    check(app, r, generation).await?;
    let file_id = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(
        [
            b(2, &item.staged.info.sha1),
            u(3, item.staged.info.size.into()),
            u(
                4,
                match item.kind {
                    1 => 14903,
                    2 => 14902,
                    _ => 14901,
                },
            ),
            u(5, core::clock_micros().map_err(from_error)?),
            b(6, "prod"),
            u(10, 1209600),
            b(11, core::random::<16>().map_err(from_error)?),
            b(15, core::random::<3>().map_err(from_error)?),
            b(16, "gz"),
        ]
        .concat(),
    );
    let payload = [
        b(
            1,
            [
                b(1, file_info(item, false)),
                b(2, file_id),
                u(3, 1),
                u(4, core::clock_micros().map_err(from_error)? / 1000000),
                u(5, 1209600),
                u(6, 0),
            ]
            .concat(),
        ),
        b(2, u(1, 2)),
        b(3, [u(1, 0), u(2, 0), u(3, 0), b(4, [])].concat()),
        b(10, wrap(set, item, false)),
    ]
    .concat();
    let fields = operations::oidb_form(
        app,
        r,
        (0x12a9, 103),
        [b(1, head(103, item.kind)?), b(12, payload)].concat(),
        true,
        true,
    )
    .await?;
    nt_ok(&fields, 103)?;
    let echo = nested(&nested(&fields, 12).map_err(operations::business_error)?, 1)
        .map_err(operations::business_error)?;
    if text(&echo, 1).map_err(operations::business_error)? != set
        || text(&echo, 3).map_err(operations::business_error)? != item.uuid
        || scalar(&echo, 4).map_err(operations::business_error)? != item.index
    {
        return Err(failed(100, "FLASH_REGISTRATION_MISMATCH"));
    }
    Ok(())
}
async fn upload(app: &App, r: &Record, item: &mut Item, generation: u64) -> Result<(), Value> {
    let Some(key) = &item.key else {
        return Ok(());
    };
    static HTTP: std::sync::OnceLock<Result<reqwest::Client, reqwest::Error>> =
        std::sync::OnceLock::new();
    let client = HTTP
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .connect_timeout(Duration::from_secs(5))
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .build()
        })
        .as_ref()
        .map_err(|_| failed(100, "FLASH_HTTP_IO"))?;
    let url = tong_runtime::http_transport::wire_url(
        &reqwest::Url::parse("https://multimedia.qfile.qq.com/sliceupload").unwrap(),
    )
    .map_err(from_error)?;
    let mut start = 0;
    let mut all = sha1::Sha1::new();
    while start < item.staged.info.size as usize {
        check(app, r, generation).await?;
        let mut chunk = vec![0; (item.staged.info.size as usize - start).min(1024 * 1024)];
        item.staged
            .file
            .read_exact(&mut chunk)
            .await
            .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
        all.update(&chunk);
        let states = item.states.iter().flat_map(|s| b(1, s)).collect::<Vec<_>>();
        let body = [
            u(1, 0),
            u(
                2,
                match item.kind {
                    1 => 14903,
                    2 => 14902,
                    _ => 14901,
                },
            ),
            u(3, 2),
            b(
                107,
                [
                    b(1, []),
                    b(2, key),
                    u(3, start as u64),
                    u(4, (start + chunk.len() - 1) as u64),
                    b(5, sha1::Sha1::digest(&chunk)),
                    b(6, states),
                    b(7, &chunk),
                ]
                .concat(),
            ),
        ]
        .concat();
        let response = client
            .post(url.clone())
            .header("Content-Type", "application/octet-stream")
            .header("Accept-Encoding", "identity")
            .body(body)
            .send()
            .await
            .map_err(|_| {
                let mut e = failed(100, "FLASH_HTTP_IO");
                e["delivery"] = "unknown".into();
                e
            })?;
        let ack = codec::decode(&media::bounded(response, 1024 * 1024).await?, 128)
            .map_err(operations::business_error)?;
        if text(&ack, 5).map_err(operations::business_error)? != "success" {
            let mut e = failed(100, "FLASH_SLICE_REJECTED");
            e["delivery"] = "server-rejected".into();
            return Err(e);
        }
        start += chunk.len();
    }
    if all.finalize()[..] != item.staged.info.sha1 {
        return Err(failed(100, "FLASH_SOURCE_CHANGED"));
    }
    Ok(())
}
async fn finish(
    app: &App,
    r: &Record,
    set: &str,
    items: &mut [Item],
    covers: [Vec<u8>; 2],
    generation: u64,
) -> Result<Value, Value> {
    let mut commit = [u(1, 1), b(2, set), b(3, set), u(5, 1), u(6, 1)].concat();
    for item in items.iter() {
        let info = &item.staged.info;
        commit.extend(b(
            4,
            [
                b(1, set),
                b(2, &item.uuid),
                u(3, 0),
                b(4, []),
                u(5, 1),
                u(6, item.index),
                u(7, item.format),
                b(8, &info.name),
                b(9, &info.name),
                u(10, 0),
                u(11, info.size.into()),
                u(12, 0),
                b(24, []),
            ]
            .concat(),
        ));
    }
    check(app, r, generation).await?;
    let fields = operations::oidb_form(app, r, (0x93d0, 1), commit, true, false).await?;
    if scalar(&fields, 1).map_err(operations::business_error)? != 1
        || text(&fields, 2).map_err(operations::business_error)? != set
        || text(&fields, 3).map_err(operations::business_error)? != set
    {
        return Err(failed(100, "FLASH_COMMIT_MISMATCH"));
    }
    check(app, r, generation).await?;
    operations::oidb_form(
        app,
        r,
        (0x93db, 1),
        [b(1, set), b(2, [])].concat(),
        false,
        false,
    )
    .await?;
    for item in items.iter_mut() {
        register(app, r, set, item, generation).await?;
    }
    for item in items.iter_mut() {
        upload(app, r, item, generation).await?;
    }
    for (i, bytes) in covers.into_iter().enumerate() {
        let mut staged = file_upload::stage(
            app,
            r,
            &format!(
                "base64://{}",
                base64::engine::general_purpose::STANDARD.encode(bytes)
            ),
            if i == 0 { "cover.png" } else { "cover.jpg" },
        )
        .await?;
        staged.info.width = 526;
        staged.info.height = 360;
        let mut item = Item {
            staged,
            uuid: if i == 0 {
                Uuid::new_v4().to_string()
            } else {
                items[0].uuid.clone()
            },
            index: (items.len() + i + 1) as u64,
            format: if i == 0 { 26 } else { 2 },
            kind: i as u8 + 1,
            states: vec![],
            key: None,
        };
        register(app, r, set, &mut item, generation).await?;
        upload(app, r, &mut item, generation).await?;
    }
    check(app, r, generation).await?;
    operations::oidb_form(
        app,
        r,
        (0x93d1, 1),
        [b(1, set), u(2, 6)].concat(),
        false,
        false,
    )
    .await?;
    Ok(json!({"fileset_id":set,"task_id":set}))
}
pub(super) async fn execute(app: &App, r: &Record, p: &Value) -> Result<Value, Value> {
    let files = p.get("files").ok_or_else(bad)?;
    let sources = files
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| std::slice::from_ref(files));
    if sources.is_empty() || sources.len() > 100 {
        return Err(bad());
    }
    let mut items = Vec::new();
    let mut total = 0u64;
    for source in sources {
        let (file, name) = if let Some(s) = source.as_str() {
            (s, "")
        } else {
            (
                web::param(source, "file")?,
                operations::string(source, "name", Some(""))?,
            )
        };
        let staged = file_upload::stage(app, r, file, name).await?;
        total += u64::from(staged.info.size);
        if total > crate::debug::MAX_FILE_BYTES as u64 {
            return Err(failed(100, "FLASH_TOTAL_SIZE_LIMIT"));
        }
        let code = format(&staged.info.name);
        items.push(Item {
            staged,
            uuid: Uuid::new_v4().to_string(),
            index: items.len() as u64 + 1,
            format: code,
            kind: 0,
            states: vec![],
            key: None,
        });
    }
    let root = app.manager.as_ref().unwrap().root_for(r);
    let custom = match p.get("thumb_path") {
        Some(value) => Some(file_upload::stage(app, r, web::nonempty(value)?, "cover").await?),
        None => None,
    };
    let source = custom
        .as_ref()
        .map(|v| v.path.as_ref())
        .or_else(|| matches!(items[0].format, 2 | 26).then(|| items[0].staged.path.as_ref()));
    let (png, jpg) = transcode::flash_thumbnails(&root, source).await?;
    let default = if items.len() == 1 {
        items[0].staged.info.name.clone()
    } else {
        format!("{}等{}个文件", items[0].staged.info.name, items.len())
    };
    let name = operations::string(p, "name", Some(&default))?;
    if name.trim().is_empty() || name.len() > 1024 {
        return Err(bad());
    }
    let login = Box::pin(super::execute(
        app,
        r,
        Handler::Login,
        &Value::Null,
        &Value::Null,
    ))
    .await?;
    let account = app
        .manager
        .as_ref()
        .unwrap()
        .account(Some(r.id))
        .await
        .map_err(from_error)?;
    let generation = account.status().await.generation;
    let uid = account.own_uid().map_err(from_error)?;
    let coarse = if items[0]
        .staged
        .info
        .name
        .to_ascii_lowercase()
        .ends_with(".zip")
    {
        6
    } else if items[0].format == 4 {
        2
    } else {
        7
    };
    let body = [
        u(1, 1),
        b(
            2,
            [
                b(2, name),
                b(3, name),
                u(4, 1),
                u(5, total),
                b(
                    10,
                    [
                        b(1, &r.uin),
                        b(2, web::nonempty(&login["nickname"])?),
                        b(3, uid),
                        b(4, []),
                    ]
                    .concat(),
                ),
                u(16, 1),
                u(20, 0),
                u(21, 0),
            ]
            .concat(),
        ),
        u(3, coarse),
        u(12, 1),
    ]
    .concat();
    let fields = operations::oidb_form(app, r, (0x93cf, 1), body, true, false).await?;
    let set = text(&fields, 1).map_err(operations::business_error)?;
    let key = text(&fields, 2).map_err(operations::business_error)?;
    if set.is_empty() || set != key {
        return Err(failed(100, "FLASH_CREATE_ID_MISSING"));
    }
    finish(app, r, &set, &mut items, [png, jpg], generation)
        .await
        .map_err(|mut error| {
            error["fileset_id"] = set.into();
            error["created"] = true.into();
            if error.get("delivery").is_none() {
                error["delivery"] = "unknown".into();
            }
            error
        })
}
