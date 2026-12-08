use super::*;
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process::Stdio,
};
fn executable(name: &str) -> PathBuf {
    let executable = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.into()
    };
    if let Ok(current) = std::env::current_exe()
        && let Some(root) = current.parent()
    {
        for p in [root.join(&executable), root.join("media").join(&executable)] {
            if p.is_file() {
                return p;
            }
        }
    }
    executable.into()
}
pub(super) fn available() -> bool {
    ["ffmpeg", "tong-media-tool"].iter().all(|name| {
        let path = executable(name);
        path.is_file()
            || std::env::var_os("PATH")
                .is_some_and(|paths| std::env::split_paths(&paths).any(|p| p.join(&path).is_file()))
    })
}
async fn run(name: &str, args: &[&OsStr]) -> Result<(), Value> {
    // Decoders allocate outside the Rust heap. Bound child processes globally,
    // including across accounts, instead of multiplying their frame buffers.
    static SLOTS: Semaphore = Semaphore::const_new(2);
    let _slot = tokio::time::timeout(Duration::from_secs(45), SLOTS.acquire())
        .await
        .map_err(|_| failed(100, "MEDIA_CODEC_TIMEOUT"))?
        .map_err(|_| failed(100, "MEDIA_CODEC_UNAVAILABLE"))?;
    let mut command = tokio::process::Command::new(executable(name));
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let mut child = command
        .spawn()
        .map_err(|_| failed(100, "MEDIA_CODEC_UNAVAILABLE"))?;
    let status = tokio::time::timeout(Duration::from_secs(45), child.wait())
        .await
        .map_err(|_| failed(100, "MEDIA_CODEC_TIMEOUT"))?
        .map_err(|_| failed(100, "MEDIA_CODEC_IO"))?;
    if !status.success() {
        return Err(failed(100, "MEDIA_CODEC_FAILED"));
    }
    Ok(())
}
/// Normalize still-image formats that QQ's upload metadata cannot describe.
/// Native PNG/JPEG/GIF/WebP/BMP/TIFF bytes keep their identity, including animation.
/// For formats requiring conversion, reject multi-frame inputs rather than flattening them.
pub(super) async fn image(root: &Path, source: Vec<u8>) -> Result<Vec<u8>, Value> {
    match core::media::image(&source) {
        Ok(_) => return Ok(source),
        Err(e) if e.code == "IMAGE_FORMAT_UNSUPPORTED" => {}
        Err(e) => return Err(from_error(e)),
    }
    let bitmap = source.get(4..8) == Some(b"ftyp")
        && source.get(8..12).is_some_and(|brand| {
            matches!(
                brand,
                b"avif" | b"avis" | b"heic" | b"heix" | b"mif1" | b"msf1"
            )
        });
    if !bitmap {
        return Err(failed(100, "IMAGE_FORMAT_UNSUPPORTED"));
    }
    let directory = tempfile::tempdir_in(root).map_err(|_| failed(100, "MEDIA_CODEC_IO"))?;
    let input = directory.path().join("image");
    let probe = directory.path().join("probe.json");
    tokio::fs::write(&input, source)
        .await
        .map_err(|_| failed(100, "MEDIA_CODEC_IO"))?;
    let mut args = [
        "-v",
        "error",
        "-max_alloc",
        "67108864",
        "-protocol_whitelist",
        "file,pipe",
        "-select_streams",
        "v:0",
        "-count_frames",
        "-show_entries",
        "stream=width,height,nb_read_frames",
        "-of",
        "json",
        "-o",
    ]
    .map(OsStr::new)
    .to_vec();
    args.extend([probe.as_os_str(), input.as_os_str()]);
    run("ffprobe", &args).await?;
    if tokio::fs::metadata(&probe)
        .await
        .map_err(|_| failed(100, "MEDIA_CODEC_IO"))?
        .len()
        > 65536
    {
        return Err(failed(100, "IMAGE_METADATA_INVALID"));
    }
    let metadata: Value = serde_json::from_slice(
        &tokio::fs::read(&probe)
            .await
            .map_err(|_| failed(100, "MEDIA_CODEC_IO"))?,
    )
    .map_err(|_| failed(100, "IMAGE_METADATA_INVALID"))?;
    let stream = &metadata["streams"][0];
    let width = stream["width"].as_u64().unwrap_or(0);
    let height = stream["height"].as_u64().unwrap_or(0);
    if width == 0 || height == 0 || width > 16384 || height > 16384 || width * height > 32_000_000 {
        return Err(failed(100, "IMAGE_DIMENSIONS"));
    }
    if stream["nb_read_frames"] != "1" {
        return Err(failed(100, "IMAGE_MULTIFRAME_REQUIRES_GIF"));
    }
    let output = directory.path().join("image.png");
    let mut args = [
        "-nostdin",
        "-v",
        "error",
        "-max_alloc",
        "67108864",
        "-protocol_whitelist",
        "file,pipe",
        "-i",
    ]
    .map(OsStr::new)
    .to_vec();
    args.push(input.as_os_str());
    args.extend(
        [
            "-map",
            "0:v:0",
            "-frames:v",
            "1",
            "-c:v",
            "png",
            "-fs",
            "8388609",
            "-update",
            "1",
        ]
        .map(OsStr::new),
    );
    args.push(output.as_os_str());
    run("ffmpeg", &args).await?;
    if tokio::fs::metadata(&output)
        .await
        .map_err(|_| failed(100, "MEDIA_CODEC_IO"))?
        .len()
        > 8 * 1024 * 1024
    {
        return Err(failed(100, "MEDIA_SIZE_LIMIT"));
    }
    let bytes = tokio::fs::read(output)
        .await
        .map_err(|_| failed(100, "MEDIA_CODEC_IO"))?;
    core::media::image(&bytes).map_err(from_error)?;
    Ok(bytes)
}
async fn pcm(root: &Path, source: &[u8]) -> Result<(tempfile::TempDir, PathBuf), Value> {
    let directory = tempfile::tempdir_in(root).map_err(|_| failed(100, "MEDIA_CODEC_IO"))?;
    let input = directory.path().join("input");
    let output = directory.path().join("output.pcm");
    tokio::fs::write(&input, source)
        .await
        .map_err(|_| failed(100, "MEDIA_CODEC_IO"))?;
    if source.starts_with(b"#!SILK_V3") || source.starts_with(b"\x02#!SILK_V3") {
        run(
            "tong-media-tool",
            &[OsStr::new("decode"), input.as_os_str(), output.as_os_str()],
        )
        .await?;
    } else {
        let args = [
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "file,pipe",
            "-i",
        ]
        .map(OsStr::new);
        let mut all = args.to_vec();
        all.push(input.as_os_str());
        // Decode one second beyond the public limit so overlong media is rejected,
        // never silently accepted as a shortened clip.
        all.extend(
            [
                "-vn", "-t", "601", "-f", "s16le", "-ar", "24000", "-ac", "1",
            ]
            .map(OsStr::new),
        );
        all.push(output.as_os_str());
        run("ffmpeg", &all).await?;
    }
    let size = tokio::fs::metadata(&output)
        .await
        .map_err(|_| failed(100, "MEDIA_CODEC_IO"))?
        .len();
    if size == 0 || size > 600 * 48000 || size % 2 != 0 {
        return Err(failed(100, "MEDIA_DURATION_LIMIT"));
    }
    Ok((directory, output))
}
pub(super) async fn voice(root: &Path, source: &[u8]) -> Result<(Vec<u8>, u32), Value> {
    let (directory, pcm) = pcm(root, source).await?;
    let bytes = tokio::fs::metadata(&pcm)
        .await
        .map_err(|_| failed(100, "MEDIA_CODEC_IO"))?
        .len();
    if bytes == 0 || bytes > 600 * 48000 {
        return Err(failed(100, "MEDIA_DURATION_LIMIT"));
    }
    let duration = bytes.div_ceil(48000) as u32;
    if source.starts_with(b"#!SILK_V3") || source.starts_with(b"\x02#!SILK_V3") {
        return Ok((source.to_vec(), duration));
    }
    let output = directory.path().join("output.silk");
    run(
        "tong-media-tool",
        &[OsStr::new("encode"), pcm.as_os_str(), output.as_os_str()],
    )
    .await?;
    let data = tokio::fs::read(output)
        .await
        .map_err(|_| failed(100, "MEDIA_CODEC_IO"))?;
    Ok((data, duration))
}
/// Actual media gets a frame; generic files get a neutral document icon.
/// Both outputs have the declared encoding and a usable 526x360 canvas.
pub(super) async fn flash_thumbnails(
    root: &Path,
    source: Option<&Path>,
) -> Result<(Vec<u8>, Vec<u8>), Value> {
    let directory = tempfile::tempdir_in(root).map_err(|_| failed(100, "MEDIA_CODEC_IO"))?;
    let png = directory.path().join("cover.png");
    let jpg = directory.path().join("cover.jpg");
    let mut args = [
        "-nostdin",
        "-v",
        "error",
        "-protocol_whitelist",
        "file,pipe",
    ]
    .map(OsStr::new)
    .to_vec();
    if let Some(source) = source {
        args.extend([OsStr::new("-i"), source.as_os_str()]);
    } else {
        args.extend(["-f", "lavfi", "-i", "color=c=0x263747:s=526x360"].map(OsStr::new));
    }
    args.extend(["-frames:v","1","-vf",if source.is_some(){"scale=526:360:force_original_aspect_ratio=decrease,pad=526:360:(ow-iw)/2:(oh-ih)/2:color=0x263747"}else{"drawbox=x=183:y=68:w=160:h=224:color=0xc7d6e4:t=fill,drawbox=x=211:y=116:w=104:h=12:color=0x506980:t=fill,drawbox=x=211:y=152:w=104:h=12:color=0x506980:t=fill,drawbox=x=211:y=188:w=75:h=12:color=0x506980:t=fill"},"-update","1"].map(OsStr::new));
    args.push(png.as_os_str());
    run("ffmpeg", &args).await?;
    let mut args = ["-nostdin", "-v", "error", "-i"].map(OsStr::new).to_vec();
    args.push(png.as_os_str());
    args.extend(["-frames:v", "1", "-q:v", "4", "-update", "1"].map(OsStr::new));
    args.push(jpg.as_os_str());
    run("ffmpeg", &args).await?;
    let read = async |path: &Path| -> Result<Vec<u8>, Value> {
        if tokio::fs::metadata(path)
            .await
            .map_err(|_| failed(100, "MEDIA_CODEC_IO"))?
            .len()
            > 1024 * 1024
        {
            return Err(failed(100, "MEDIA_THUMBNAIL_LIMIT"));
        }
        tokio::fs::read(path)
            .await
            .map_err(|_| failed(100, "MEDIA_CODEC_IO"))
    };
    Ok((read(&png).await?, read(&jpg).await?))
}
pub(super) async fn convert(root: &Path, source: &[u8], format: &str) -> Result<Vec<u8>, Value> {
    let (codec, container, rate) = match format {
        "mp3" => ("libmp3lame", "mp3", "24000"),
        "wav" => ("pcm_s16le", "wav", "24000"),
        "flac" => ("flac", "flac", "24000"),
        "ogg" => ("libopus", "ogg", "24000"),
        "m4a" => ("aac", "ipod", "24000"),
        "wma" => ("wmav2", "asf", "24000"),
        "spx" => ("libspeex", "ogg", "16000"),
        "amr" => ("libopencore_amrnb", "amr", "8000"),
        _ => return Err(bad()),
    };
    let (directory, input) = pcm(root, source).await?;
    let output = directory.path().join("result");
    let mut args = [
        "-nostdin", "-v", "error", "-f", "s16le", "-ar", "24000", "-ac", "1", "-i",
    ]
    .map(OsStr::new)
    .to_vec();
    args.push(input.as_os_str());
    args.extend(["-ar", rate, "-ac", "1", "-c:a", codec, "-f", container].map(OsStr::new));
    args.push(output.as_os_str());
    run("ffmpeg", &args).await?;
    let size = tokio::fs::metadata(&output)
        .await
        .map_err(|_| failed(100, "MEDIA_CODEC_IO"))?
        .len();
    if size > 64 * 1024 * 1024 {
        return Err(failed(100, "MEDIA_SIZE_LIMIT"));
    }
    tokio::fs::read(output)
        .await
        .map_err(|_| failed(100, "MEDIA_CODEC_IO"))
}
pub(super) struct Video {
    pub width: u32,
    pub height: u32,
    pub duration: u32,
    pub duration_ms: u64,
    pub thumbnail: Vec<u8>,
}
pub(super) async fn video(
    root: &Path,
    input: &Path,
    thumbnail: Option<Vec<u8>>,
) -> Result<Video, Value> {
    let directory = tempfile::tempdir_in(root).map_err(|_| failed(100, "MEDIA_CODEC_IO"))?;
    let output = directory.path().join("probe.json");
    let mut args = [
        "-v",
        "error",
        "-protocol_whitelist",
        "file,pipe",
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=width,height,duration:format=duration",
        "-of",
        "json",
        "-o",
    ]
    .map(OsStr::new)
    .to_vec();
    args.push(output.as_os_str());
    args.push(input.as_os_str());
    run("ffprobe", &args).await?;
    if tokio::fs::metadata(&output)
        .await
        .map_err(|_| failed(100, "MEDIA_CODEC_IO"))?
        .len()
        > 65536
    {
        return Err(failed(100, "VIDEO_METADATA_INVALID"));
    }
    let data = tokio::fs::read(output)
        .await
        .map_err(|_| failed(100, "MEDIA_CODEC_IO"))?;
    let metadata: Value =
        serde_json::from_slice(&data).map_err(|_| failed(100, "VIDEO_METADATA_INVALID"))?;
    let stream = &metadata["streams"][0];
    let width = stream["width"].as_u64().unwrap_or(0);
    let height = stream["height"].as_u64().unwrap_or(0);
    let duration = metadata["format"]["duration"]
        .as_str()
        .or_else(|| stream["duration"].as_str())
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    if width == 0
        || height == 0
        || width > 16384
        || height > 16384
        || !duration.is_finite()
        || duration <= 0.0
        || duration > 86400.0
    {
        return Err(failed(100, "VIDEO_METADATA_INVALID"));
    }
    let thumbnail = match thumbnail {
        Some(bytes) => bytes,
        None => video_thumbnail(directory.path(), input).await?,
    };
    Ok(Video {
        width: width as u32,
        height: height as u32,
        duration: duration.ceil() as u32,
        duration_ms: (duration * 1000.0).round() as u64,
        thumbnail,
    })
}
async fn video_thumbnail(directory: &Path, input: &Path) -> Result<Vec<u8>, Value> {
    let output = directory.join("cover.jpg");
    let mut args = [
        "-nostdin",
        "-v",
        "error",
        "-protocol_whitelist",
        "file,pipe",
        "-i",
    ]
    .map(OsStr::new)
    .to_vec();
    args.push(input.as_os_str());
    args.extend(
        [
            "-map",
            "0:v:0",
            "-frames:v",
            "1",
            "-vf",
            "scale='min(1920,iw)':'min(1080,ih)':force_original_aspect_ratio=decrease",
            "-q:v",
            "4",
            "-update",
            "1",
        ]
        .map(OsStr::new),
    );
    args.push(output.as_os_str());
    run("ffmpeg", &args).await?;
    if tokio::fs::metadata(&output)
        .await
        .map_err(|_| failed(100, "MEDIA_CODEC_IO"))?
        .len()
        > 1024 * 1024
    {
        return Err(failed(100, "VIDEO_THUMBNAIL_LIMIT"));
    }
    tokio::fs::read(output)
        .await
        .map_err(|_| failed(100, "MEDIA_CODEC_IO"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn native_images_bypass_codecs_and_preserve_all_frames() {
        let root = tempfile::tempdir().unwrap();
        // Any attempt to create codec scratch files here must fail.
        let absent = root.path().join("must-not-be-created");
        for original in [
            include_bytes!("../../../core/tests/fixtures/media/still.png").as_slice(),
            include_bytes!("../../../core/tests/fixtures/media/still.jpg").as_slice(),
            include_bytes!("../../../core/tests/fixtures/media/animated.gif").as_slice(),
            include_bytes!("../../../core/tests/fixtures/media/lossy.webp").as_slice(),
            include_bytes!("../../../core/tests/fixtures/media/lossless.webp").as_slice(),
            include_bytes!("../../../core/tests/fixtures/media/animated.webp").as_slice(),
            include_bytes!("../../../core/tests/fixtures/media/still.bmp").as_slice(),
            include_bytes!("../../../core/tests/fixtures/media/still.tiff").as_slice(),
            include_bytes!("../../../core/tests/fixtures/media/pages.tiff").as_slice(),
        ] {
            let result = image(&absent, original.to_vec()).await.unwrap();
            assert_eq!(result, original);
        }
        assert!(!absent.exists());
    }
}
