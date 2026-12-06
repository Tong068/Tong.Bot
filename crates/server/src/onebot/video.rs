use super::*;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tong_runtime::core::media as wire;
pub(super) async fn stage(
    app: &App,
    r: &Record,
    source: &str,
) -> Result<(file_upload::Staged, transcode::Video), Value> {
    let root = app.manager.as_ref().unwrap().root_for(r);
    let mut staged = file_upload::stage(app, r, source, "").await?;
    let mut metadata = transcode::video(&root, &staged.path).await?;
    let mut header = [0; 12];
    staged
        .file
        .read_exact(&mut header)
        .await
        .map_err(|_| bad())?;
    staged
        .file
        .rewind()
        .await
        .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
    if !metadata.h264 || &header[4..8] != b"ftyp" {
        let (_directory, path) =
            transcode::normalize_video(&root, &staged.path, metadata.h264).await?;
        staged = file_upload::stage(app, r, path.to_str().ok_or_else(bad)?, "video.mp4").await?;
        metadata = transcode::video(&root, &staged.path).await?;
        if !metadata.h264 {
            return Err(failed(100, "VIDEO_CODEC_MISMATCH"));
        }
    }
    Ok((staged, metadata))
}
pub(super) async fn prepare(
    app: &App,
    r: &Record,
    group: Option<u32>,
    uid: &str,
    part: &mut Value,
    temporary: Option<u32>,
) -> Result<core::message::OutgoingSegment, Value> {
    let source = part["data"]["file"]
        .as_str()
        .or_else(|| part["data"]["url"].as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(bad)?;
    let manager = app.manager.as_ref().unwrap();
    let root = manager.root_for(r);
    let account = manager.account(Some(r.id)).await.map_err(from_error)?;
    let generation = account.status().await.generation;
    let (mut staged, metadata) = stage(app, r, source).await?;
    let thumbnail = if let Some(source) = part["data"]["cover"]
        .as_str()
        .or_else(|| part["data"]["thumb"].as_str())
        .filter(|s| !s.is_empty())
    {
        media::load_image(app, r, source).await?
    } else {
        metadata.thumbnail
    };
    if thumbnail.len() > 1024 * 1024 {
        return Err(failed(100, "VIDEO_THUMBNAIL_LIMIT"));
    }
    let thumb = wire::image(&thumbnail).map_err(from_error)?;
    staged.info.width = metadata.width;
    staged.info.height = metadata.height;
    let mut hasher = wire::VideoHash::default();
    let mut buffer = vec![0; 65536];
    loop {
        let n = staged
            .file
            .read(&mut buffer)
            .await
            .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    let hashes = hasher.finish(&staged.info.sha1);
    staged
        .file
        .rewind()
        .await
        .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
    if account.status().await.generation != generation {
        return Err(failed(100, "MEDIA_CONNECTION_CHANGED"));
    }
    let body = wire::video_request(&staged.info, &thumb, metadata.duration, group, uid)
        .map_err(from_error)?;
    let body = if let Some(g) = temporary {
        wire::temporary_request(&body, g, uid).map_err(from_error)?
    } else {
        body
    };
    media::upload_started();
    let response = operations::oidb_form(
        app,
        r,
        (if group.is_some() { 0x11ea } else { 0x11e9 }, 100),
        body,
        true,
        true,
    )
    .await?;
    let [main, cover] =
        wire::video_response(&response, &staged.info, &thumb, &hashes, group.is_some())
            .map_err(operations::business_error)?;
    let business = if group.is_some() { 21 } else { 11 };
    let resource = wire::resource(&main.info, business, group).map_err(from_error)?;
    if !main.key.is_empty() {
        file_upload::upload(
            app,
            r,
            if group.is_some() { 1005 } else { 1001 },
            &mut staged,
            &main.extend,
            generation,
        )
        .await?;
    }
    progress::uploaded(&resource.id, "main");
    if !cover.key.is_empty() {
        media::highway(
            app,
            r,
            if group.is_some() { 1006 } else { 1002 },
            &thumb,
            &thumbnail,
            &cover.extend,
        )
        .await?;
    }
    progress::uploaded(&resource.id, "complete");
    if account.status().await.generation != generation {
        return Err(failed(100, "MEDIA_CONNECTION_CHANGED"));
    }
    messages::save_resource(&root, &resource).map_err(from_error)?;
    *part = json!({"type":"video","data":{"file":resource.id,"file_size":resource.size,"width":metadata.width,"height":metadata.height,"duration":metadata.duration}});
    Ok(core::message::OutgoingSegment::Media {
        info: main.info,
        business,
        compatibility: Vec::new(),
    })
}
