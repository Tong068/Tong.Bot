use super::*;
use base64::Engine;
use tong_runtime::core::media as wire;
const LIMIT: usize = 8 * 1024 * 1024;
pub(super) fn source<'a>(p: &'a Value, key: &str) -> Result<&'a str, Value> {
    p[key]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= ACTION_BODY_BYTES)
        .ok_or_else(bad)
}
pub(super) async fn bounded(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, Value> {
    if !response.status().is_success() {
        return Err(failed(100, "MEDIA_HTTP_REJECTED"));
    }
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(failed(100, "MEDIA_SIZE_LIMIT"));
    }
    let mut out = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| failed(100, "MEDIA_HTTP_IO"))?
    {
        if out.len() + chunk.len() > limit {
            return Err(failed(100, "MEDIA_SIZE_LIMIT"));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}
pub(super) async fn highway(
    app: &App,
    r: &Record,
    command: u32,
    image: &wire::Image,
    data: &[u8],
    extend: &[u8],
) -> Result<(), Value> {
    let account = app
        .manager
        .as_ref()
        .unwrap()
        .account(Some(r.id))
        .await
        .map_err(from_error)?;
    let generation = account.status().await.generation;
    let response = account
        .request("HttpConn.0x6ff_501".into(), wire::session_request())
        .await
        .map_err(request_error)?;
    let session = wire::session_response(&response.body).map_err(operations::business_error)?;
    let mut server = 0;
    static HTTP: std::sync::OnceLock<Result<reqwest::Client, reqwest::Error>> =
        std::sync::OnceLock::new();
    let client = HTTP
        .get_or_init(|| {
            reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(3))
                .timeout(Duration::from_secs(20))
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .build()
        })
        .as_ref()
        .map_err(|_| failed(100, "HIGHWAY_HTTP_IO"))?;
    for (index, chunk) in data.chunks(1024 * 1024).enumerate() {
        let status = account.status().await;
        if !status.online || status.generation != generation {
            return Err(failed(100, "MEDIA_CONNECTION_CHANGED"));
        }
        let sequence = index as u32 + 1;
        let offset = index * 1024 * 1024;
        let frame = wire::frame(
            &wire::FrameContext {
                uin: &r.uin,
                command,
                image,
                ticket: &session.ticket,
                extend,
            },
            sequence,
            offset,
            chunk,
        );
        let response = highway::post(client, &session.servers, &mut server, &r.uin, frame).await?;
        wire::acknowledgment(
            &bounded(response, 1024 * 1024)
                .await
                .map_err(upload_unknown)?,
            image.size,
            offset,
            chunk.len(),
            sequence,
        )
        .map_err(operations::business_error)?;
    }
    Ok(())
}
fn upload_unknown(mut error: Value) -> Value {
    if error.get("delivery").is_none() {
        error["delivery"] = "unknown".into();
    }
    error
}
pub(super) fn upload_started() {
    progress::checkpoint(
        json!({"delivery":"not-sent","upload_delivery":"unknown","read_stage":"media_upload"}),
    );
}
pub(super) async fn load(app: &App, r: &Record, source: &str) -> Result<Vec<u8>, Value> {
    let root = app.manager.as_ref().unwrap().root_for(r);
    let indexed = !source.contains("://")
        && !source.starts_with("upload:")
        && !source.starts_with("data:")
        && messages::resource(&root, source, None).is_ok();
    let data = if let Some(s) = source.strip_prefix("base64://").or_else(|| {
        source
            .strip_prefix("data:")
            .and_then(|s| s.split_once(";base64,").map(|(_, s)| s))
    }) {
        if s.len() > LIMIT * 4 / 3 + 4 {
            return Err(failed(100, "MEDIA_SIZE_LIMIT"));
        }
        base64::engine::general_purpose::STANDARD
            .decode(s)
            .map_err(|_| bad())?
    } else if indexed
        || source.starts_with("upload:")
        || source.starts_with("https://")
        || source.starts_with("http://")
    {
        // Keep the owner's resource identity through download so forwarding
        // verifies the original size/hash before negotiating a new upload.
        let mut reader =
            resources::Reader::open(app, r, "download_file_stream", &json!({"file":source}))
                .await?;
        if reader.size.is_some_and(|n| n > LIMIT) {
            return Err(failed(100, "MEDIA_SIZE_LIMIT"));
        }
        let mut data = Vec::new();
        while let Some(chunk) = reader.read(65536).await? {
            if data.len() + chunk.len() > LIMIT {
                return Err(failed(100, "MEDIA_SIZE_LIMIT"));
            }
            data.extend_from_slice(&chunk);
        }
        data
    } else {
        let path = if source.starts_with("file:") {
            reqwest::Url::parse(source)
                .ok()
                .and_then(|u| u.to_file_path().ok())
                .ok_or_else(bad)?
        } else {
            std::path::PathBuf::from(source)
        };
        let mut file = tokio::fs::File::open(path)
            .await
            .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
        if file
            .metadata()
            .await
            .map_err(|_| failed(100, "MEDIA_FILE_IO"))?
            .len()
            > LIMIT as u64
        {
            return Err(failed(100, "MEDIA_SIZE_LIMIT"));
        }
        use tokio::io::AsyncReadExt;
        let mut data = Vec::new();
        (&mut file)
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut data)
            .await
            .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
        data
    };
    if data.is_empty() || data.len() > LIMIT {
        return Err(failed(100, "MEDIA_SIZE_LIMIT"));
    }
    Ok(data)
}
pub(super) async fn load_image(app: &App, r: &Record, source: &str) -> Result<Vec<u8>, Value> {
    let bytes = load(app, r, source).await?;
    transcode::image(&app.manager.as_ref().unwrap().root_for(r), bytes).await
}
pub(super) async fn prepare(
    app: &App,
    r: &Record,
    group: Option<u32>,
    peer: u32,
    parts: &mut [Value],
    temporary: Option<u32>,
) -> Result<Vec<core::message::OutgoingSegment>, Value> {
    prepare_inner(app, r, group, peer, parts, temporary, None).await
}
pub(super) async fn prepare_forward(
    app: &App,
    r: &Record,
    group: Option<u32>,
    peer: u32,
    parts: &mut [Value],
    sender: u32,
    time: u32,
    temporary: Option<u32>,
) -> Result<Vec<core::message::OutgoingSegment>, Value> {
    prepare_inner(app, r, group, peer, parts, temporary, Some((sender, time))).await
}
/// Validate the complete batch before any resource negotiation or upload.
/// Each ordinary message/forward node has one shared four-media budget.
pub(super) fn validate_parts(parts: &[Value]) -> Result<(), Value> {
    let mut count = 0;
    for part in parts {
        let kind = part["type"].as_str().unwrap_or("");
        if kind == "music" {
            music::payload(&part["data"])?;
        }
        if !matches!(kind, "image" | "record" | "video") {
            continue;
        }
        count += 1;
        if count > 4 {
            return Err(failed(100, "MEDIA_COUNT_LIMIT"));
        }
        let data = &part["data"];
        data["file"]
            .as_str()
            .or_else(|| data["url"].as_str())
            .filter(|s| !s.trim().is_empty() && s.len() <= ACTION_BODY_BYTES)
            .ok_or_else(bad)?;
        if kind == "image" {
            if group_admin::word(data, "sub_type", Some(0))? > 1
                || operations::string(data, "summary", Some(""))?.len() > 1024
            {
                return Err(bad());
            }
        }
        if kind == "video" {
            for key in ["cover", "thumb"] {
                if let Some(value) = data.get(key) {
                    value
                        .as_str()
                        .filter(|s| !s.trim().is_empty() && s.len() <= ACTION_BODY_BYTES)
                        .ok_or_else(bad)?;
                }
            }
            if let (Some(cover), Some(thumb)) = (data.get("cover"), data.get("thumb")) {
                if cover != thumb {
                    return Err(bad());
                }
            }
        }
    }
    Ok(())
}
async fn prepare_inner(
    app: &App,
    r: &Record,
    group: Option<u32>,
    peer: u32,
    parts: &mut [Value],
    temporary: Option<u32>,
    quote: Option<(u32, u32)>,
) -> Result<Vec<core::message::OutgoingSegment>, Value> {
    validate_parts(parts)?;
    music::prepare(app, parts).await?;
    let manager = app.manager.as_ref().unwrap();
    let root = manager.root_for(r);
    let account = manager.account(Some(r.id)).await.map_err(from_error)?;
    let generation = account.status().await.generation;
    let uid = if group.is_none()
        && parts
            .iter()
            .any(|p| matches!(p["type"].as_str(), Some("image" | "record" | "video")))
    {
        if let Some(group) = temporary {
            operations::group_uid(app, r, peer, group.into()).await?
        } else {
            operations::uid(app, r, peer).await?
        }
    } else {
        String::new()
    };
    let mut result = Vec::new();
    let mut uploaded = 0;
    for part in parts {
        if let Some((sender, time)) = quote
            && let Some(quoted) = forward::custom_quote(part, sender, time)?
        {
            result.push(quoted);
            continue;
        }
        if part["type"] == "file" {
            if temporary.is_some() {
                return Err(failed(100, "FORWARD_TEMP_FILE_UNSUPPORTED"));
            }
            result.push(file_upload::prepare_segment(app, r, group, peer, part).await?);
            continue;
        }
        if part["type"] == "video" {
            uploaded += 1;
            if uploaded > 4 {
                return Err(failed(100, "MEDIA_COUNT_LIMIT"));
            }
            result.push(video::prepare(app, r, group, &uid, part, temporary).await?);
            continue;
        }
        if part["type"] == "record" {
            uploaded += 1;
            if uploaded > 4 {
                return Err(failed(100, "MEDIA_COUNT_LIMIT"));
            }
            let source = part["data"]["file"]
                .as_str()
                .or_else(|| part["data"]["url"].as_str())
                .filter(|s| !s.is_empty())
                .ok_or_else(bad)?;
            let source = load(app, r, source).await?;
            let (data, duration) = transcode::voice(&root, &source).await?;
            let img = wire::voice(&data, duration).map_err(from_error)?;
            let body = wire::voice_request(&img, duration, group, &uid).map_err(from_error)?;
            let body = if let Some(g) = temporary {
                wire::temporary_request(&body, g, &uid).map_err(from_error)?
            } else {
                body
            };
            if account.status().await.generation != generation {
                return Err(failed(100, "MEDIA_CONNECTION_CHANGED"));
            }
            upload_started();
            let f = operations::oidb_form(
                app,
                r,
                (if group.is_some() { 0x126e } else { 0x126d }, 100),
                body,
                true,
                true,
            )
            .await?;
            let upload = wire::image_response(&f, &img, &[], group.is_some())
                .map_err(operations::business_error)?;
            if !upload.key.is_empty() {
                highway(
                    app,
                    r,
                    if group.is_some() { 1008 } else { 1007 },
                    &img,
                    &data,
                    &upload.extend,
                )
                .await?;
            }
            let business = if group.is_some() { 22 } else { 12 };
            let resource = wire::resource(&upload.info, business, group).map_err(from_error)?;
            progress::uploaded(&resource.id, "complete");
            if account.status().await.generation != generation {
                return Err(failed(100, "MEDIA_CONNECTION_CHANGED"));
            }
            messages::save_resource(&root, &resource).map_err(from_error)?;
            result.push(core::message::OutgoingSegment::Media {
                info: upload.info,
                business,
                compatibility: upload.compatibility,
            });
            *part = json!({"type":"record","data":{"file":resource.id,"file_size":img.size,"duration":duration}});
            continue;
        }
        if part["type"] != "image" {
            result.extend(outgoing(
                &root,
                peer.into(),
                std::slice::from_ref(part),
                group.is_none(),
            )?);
            continue;
        }
        uploaded += 1;
        if uploaded > 4 {
            return Err(failed(100, "MEDIA_COUNT_LIMIT"));
        }
        let d = &part["data"];
        let source = d["file"]
            .as_str()
            .or_else(|| d["url"].as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(bad)?;
        let data = load_image(app, r, source).await?;
        let img = wire::image(&data).map_err(from_error)?;
        let subtype = group_admin::word(d, "sub_type", Some(0))? as u32;
        if subtype > 1 {
            return Err(bad());
        }
        let summary = operations::string(
            d,
            "summary",
            Some(if subtype == 1 {
                "[动画表情]"
            } else {
                "[图片]"
            }),
        )?;
        if summary.len() > 1024 {
            return Err(bad());
        }
        let pic = wire::picture(group.is_some(), subtype, summary);
        let body = wire::image_request(&img, group, &uid, &pic).map_err(from_error)?;
        let body = if let Some(g) = temporary {
            wire::temporary_request(&body, g, &uid).map_err(from_error)?
        } else {
            body
        };
        if account.status().await.generation != generation {
            return Err(failed(100, "MEDIA_CONNECTION_CHANGED"));
        }
        upload_started();
        let f = operations::oidb_form(
            app,
            r,
            (if group.is_some() { 0x11c4 } else { 0x11c5 }, 100),
            body,
            true,
            true,
        )
        .await?;
        let upload = wire::image_response(&f, &img, &pic, group.is_some())
            .map_err(operations::business_error)?;
        if !upload.key.is_empty() {
            highway(
                app,
                r,
                if group.is_some() { 1004 } else { 1003 },
                &img,
                &data,
                &upload.extend,
            )
            .await?;
        }
        let summary = summary.to_owned();
        let mut resource =
            wire::resource(&upload.info, if group.is_some() { 20 } else { 10 }, group)
                .map_err(from_error)?;
        resource.url = upload.url.clone();
        progress::uploaded(&resource.id, "complete");
        if account.status().await.generation != generation {
            return Err(failed(100, "MEDIA_CONNECTION_CHANGED"));
        }
        messages::save_resource(&root, &resource).map_err(from_error)?;
        result.push(core::message::OutgoingSegment::Media {
            info: upload.info,
            business: if group.is_some() { 20 } else { 10 },
            compatibility: Vec::new(),
        });
        *part = json!({"type":"image","data":{"file":img.name,"url":upload.url,"file_size":img.size,"summary":summary,"sub_type":subtype}});
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn uploaded_images_are_size_checked_before_reading_and_small_uploads_still_load() {
        let temp = tempfile::tempdir().unwrap();
        let app = crate::open_client(crate::Config {
            private_dir: temp.path().join(".private"),
            ui_dir: temp.path().join("web"),
            log_messages: false,
            max_requests: 8,
        })
        .unwrap();
        let manager = app.manager.as_ref().unwrap();
        let id = manager
            .add("12345678".into(), "memory-test".into(), "6.8.0")
            .await
            .unwrap();
        let record = manager
            .records()
            .await
            .into_iter()
            .find(|r| r.id == id)
            .unwrap();
        let root = manager.root_for(&record);
        let file = tempfile::tempfile_in(&root).unwrap();
        file.set_len(LIMIT as u64 + 1).unwrap();
        let large = app
            .uploads
            .store_file(id, "large.bin", file, LIMIT + 1, 300_000)
            .unwrap();
        assert_eq!(
            load(&app, &record, &large).await.unwrap_err()["message"],
            "MEDIA_SIZE_LIMIT"
        );
        let small = app
            .uploads
            .store(id, &root, "small.bin", b"fixture", 300_000)
            .unwrap();
        assert_eq!(load(&app, &record, &small).await.unwrap(), b"fixture");
        app.close().await.unwrap();
    }
    #[tokio::test]
    async fn interrupted_upload_preserves_chat_unsent_and_unknown_upload_with_previous_receipts() {
        let error = progress::run(
            Duration::from_millis(10),
            progress::before_send(async {
                progress::uploaded("previous", "complete");
                upload_started();
                std::future::pending().await
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(error["delivery"], "not-sent");
        assert_eq!(error["upload_delivery"], "unknown");
        assert_eq!(error["uploaded_resources"], json!(["previous"]));
        assert_eq!(
            upload_unknown(failed(100, "MEDIA_HTTP_IO"))["delivery"],
            "unknown"
        );
    }
    #[test]
    fn batch_preflight_shares_media_budget_and_validates_late_options_before_uploads() {
        let media = |kind| json!({"type":kind,"data":{"file":"base64://Zml4dHVyZQ=="}});
        let batch = vec![
            media("image"),
            media("record"),
            media("video"),
            media("image"),
        ];
        validate_parts(&batch).unwrap();
        let mut too_many = batch.clone();
        too_many.push(media("record"));
        assert_eq!(
            validate_parts(&too_many).unwrap_err()["wording"],
            "MEDIA_COUNT_LIMIT"
        );
        for late in [
            json!({"type":"image","data":{"file":"valid","sub_type":2}}),
            json!({"type":"image","data":{"file":"valid","summary":"x".repeat(1025)}}),
            json!({"type":"record","data":{"file":" "}}),
            json!({"type":"video","data":{"file":"valid","cover":42}}),
            json!({"type":"video","data":{"file":"valid","cover":"a","thumb":"b"}}),
        ] {
            assert!(validate_parts(&[media("image"), late]).is_err());
        }
        validate_parts(&[json!({"type":"video","data":{"url":"https://example.invalid/video","cover":"a","thumb":"a"}})]).unwrap();
    }
}
