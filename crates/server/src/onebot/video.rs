use super::*;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tong_runtime::core::media as wire;
pub(super) async fn stage(
    app: &App,
    r: &Record,
    source: &str,
) -> Result<(file_upload::Staged, transcode::Video), Value> {
    stage_with_cover(app, r, source, None).await
}
async fn stage_with_cover(
    app: &App,
    r: &Record,
    source: &str,
    cover: Option<&str>,
) -> Result<(file_upload::Staged, transcode::Video), Value> {
    let root = app.manager.as_ref().unwrap().root_for(r);
    let thumbnail = if let Some(cover) = cover {
        let bytes = media::load_image(app, r, cover).await?;
        if bytes.len() > 1024 * 1024 {
            return Err(failed(100, "VIDEO_THUMBNAIL_LIMIT"));
        }
        Some(bytes)
    } else {
        None
    };
    let staged = file_upload::stage(app, r, source, "").await?;
    // Upload the original video, as other QQ adapters do. Probing and extracting
    // a cover must not turn HEVC/AV1 or other containers into a full transcode.
    let metadata = transcode::video(&root, &staged.path, thumbnail).await?;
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
    let cover = part["data"]["cover"]
        .as_str()
        .or_else(|| part["data"]["thumb"].as_str())
        .filter(|s| !s.is_empty());
    let (mut staged, metadata) = stage_with_cover(app, r, source, cover).await?;
    let thumbnail = metadata.thumbnail;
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

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::Digest;

    async fn assert_original(app: &App, record: &Record, source: &std::path::Path) {
        let original = tokio::fs::read(source).await.unwrap();
        let started = Instant::now();
        let (mut staged, metadata) = stage(app, record, source.to_str().unwrap())
            .await
            .unwrap_or_else(|e| panic!("{}: {e}", source.display()));
        let mut bytes = Vec::new();
        // The upload reader must still be at offset zero after metadata probing.
        staged.file.read_to_end(&mut bytes).await.unwrap();
        assert_eq!(bytes.len(), original.len());
        assert!(bytes == original, "video staging changed the source bytes");
        assert_eq!(staged.info.size as usize, original.len());
        assert_eq!(staged.info.md5, md5::Md5::digest(&original).to_vec());
        assert_eq!(staged.info.sha1, sha1::Sha1::digest(&original).to_vec());
        assert!(metadata.width > 0 && metadata.height > 0);
        assert!(metadata.duration > 0 && metadata.duration_ms > 0);
        wire::image(&metadata.thumbnail).unwrap();
        eprintln!(
            "{}: preserved {} bytes, {}x{}, {} ms, staged in {:?}",
            source.file_name().unwrap().to_string_lossy(),
            bytes.len(),
            metadata.width,
            metadata.height,
            metadata.duration_ms,
            started.elapsed()
        );
    }

    #[tokio::test]
    #[ignore = "requires ffmpeg/ffprobe with libx264, libx265 and libaom-av1"]
    async fn video_staging_preserves_original_bytes_and_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let app = crate::open_client(Config {
            private_dir: temp.path().join(".private/video"),
            ui_dir: temp.path().join("web"),
            log_messages: false,
            max_requests: 4,
        })
        .unwrap();
        let manager = app.manager.as_ref().unwrap();
        let id = manager
            .add("12345678".into(), "video fixture".into(), "test-kernel")
            .await
            .unwrap();
        let record = manager.record_by_id(id).await.unwrap();
        for (codec, extension) in [
            ("libx264", "mp4"),
            ("libx265", "mp4"),
            ("libaom-av1", "mp4"),
            ("libx265", "mkv"),
        ] {
            let input = temp.path().join(format!("{codec}.{extension}"));
            let mut command = tokio::process::Command::new("ffmpeg");
            command.kill_on_drop(true);
            #[cfg(windows)]
            command.creation_flags(0x08000000);
            command.args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=64x48:r=2:d=1",
                "-c:v",
                codec,
                "-threads",
                "1",
            ]);
            if codec == "libx265" {
                command.args(["-x265-params", "pools=1:frame-threads=1"]);
            }
            let output =
                tokio::time::timeout(Duration::from_secs(45), command.arg(&input).output())
                    .await
                    .expect("fixture generation timed out")
                    .expect("ffmpeg is required for this regression test");
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_original(&app, &record, &input).await;
        }
        // Metadata can be readable even when this machine cannot decode frames.
        // An explicit cover must allow that original video to be staged anyway.
        let undecodable = temp.path().join("undecodable.mp4");
        let source = include_bytes!("../../../core/tests/fixtures/media/undecodable.mp4");
        tokio::fs::write(&undecodable, source).await.unwrap();
        assert!(
            stage(&app, &record, undecodable.to_str().unwrap())
                .await
                .is_err()
        );
        let cover = temp.path().join("cover.png");
        let png = include_bytes!("../../../core/tests/fixtures/media/still.png");
        tokio::fs::write(&cover, png).await.unwrap();
        let (mut staged, metadata) = stage_with_cover(
            &app,
            &record,
            undecodable.to_str().unwrap(),
            Some(cover.to_str().unwrap()),
        )
        .await
        .unwrap();
        assert_eq!(metadata.thumbnail, png);
        assert_eq!(
            (metadata.width, metadata.height, metadata.duration),
            (64, 48, 1)
        );
        let mut bytes = Vec::new();
        staged.file.read_to_end(&mut bytes).await.unwrap();
        assert_eq!(bytes, source);
        // Also exercise a real incident sample without adding private media to Git.
        if let Some(input) = std::env::var_os("TONG_TEST_VIDEO_INPUT") {
            assert_original(&app, &record, std::path::Path::new(&input)).await;
        }
        app.close().await.unwrap();
    }
}
