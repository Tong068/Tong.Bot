//! Authenticated Qzone album uploads use bounded disk slices and the same owner session.
use super::*;
use base64::Engine;
use sha2::Digest;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
const BASE: &str = "https://h5.qzone.qq.com/webapp/json/sliceUpload";
async fn control(
    session: &web::Session,
    body: Value,
    checksum: &str,
    legacy: bool,
) -> Result<(String, usize), Value> {
    let raw = session
        .request(
            reqwest::Method::POST,
            &format!(
                "{BASE}/FileBatchControl/{checksum}?g_tk={}",
                session.token(legacy).map_err(from_error)?
            ),
            Some(json!({"control_req":[body]}).to_string()),
            "application/json",
            &[],
        )
        .await
        .map_err(request_error)?;
    let response = core::web::jsonp(&raw).map_err(web::error)?;
    core::web::success(&response, &["ret"]).map_err(web::error)?;
    let id = web::nonempty(&response["data"]["session"])?;
    let size = match response["data"].get("slice_size") {
        None => 16384,
        Some(value) => web::uint(value)? as usize,
    };
    if id.len() > 16384 || !(1..=1024 * 1024).contains(&size) {
        return Err(failed(100, "ALBUM_UPLOAD_SESSION_INVALID"));
    }
    Ok((id.into(), size))
}
async fn slices(
    session: &web::Session,
    r: &Record,
    staged: &mut file_upload::Staged,
    id: &str,
    size: usize,
    video: bool,
    legacy: bool,
) -> Result<Value, Value> {
    let mut offset = 0;
    let mut sequence = 0;
    let mut result = Value::Null;
    let mut hash = sha1::Sha1::new();
    while offset < staged.info.size as usize {
        let mut data = vec![0; size.min(staged.info.size as usize - offset)];
        staged
            .file
            .read_exact(&mut data)
            .await
            .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
        hash.update(&data);
        let end = offset + data.len();
        let boundary = format!("tong{}", Uuid::new_v4().simple());
        let mut body = Vec::new();
        let fields = [
            ("uin", r.uin.clone()),
            ("appid", if video { "video_qun" } else { "qun" }.into()),
            ("session", id.into()),
            ("offset", offset.to_string()),
            ("checksum", String::new()),
            ("check_type", u8::from(video).to_string()),
            ("retry", "0".into()),
            ("seq", sequence.to_string()),
            ("end", end.to_string()),
            ("cmd", "FileUpload".into()),
            (
                "slice_size",
                if legacy { size } else { data.len() }.to_string(),
            ),
        ];
        for (key, value) in fields {
            body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{key}\"\r\n\r\n{value}\r\n").as_bytes());
        }
        if legacy {
            body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"biz_req.iUploadType\"\r\n\r\n0\r\n").as_bytes());
        }
        body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"data\"; filename=\"blob\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
        body.extend(data);
        body.extend(format!("\r\n--{boundary}--\r\n").as_bytes());
        let cmd = if video {
            "FileUploadVideo"
        } else {
            "FileUpload"
        };
        let url = format!(
            "{BASE}/{cmd}?seq={sequence}&retry=0&offset={offset}&end={end}&total={}&type=form&g_tk={}",
            staged.info.size,
            session.token(legacy).map_err(from_error)?
        );
        let raw = session
            .request_bytes(
                reqwest::Method::POST,
                &url,
                Some(body),
                &format!("multipart/form-data; boundary={boundary}"),
                &[],
            )
            .await
            .map_err(request_error)?;
        let response = core::web::jsonp(&raw).map_err(web::error)?;
        core::web::success(&response, &["ret"]).map_err(web::error)?;
        if let Some(echo) = response["data"]["session"].as_str()
            && echo != id
        {
            return Err(failed(100, "ALBUM_UPLOAD_SESSION_MISMATCH"));
        }
        for (key, want) in [("offset", offset), ("end", end)] {
            if let Some(value) = response["data"].get(key)
                && web::uint(value)? != want as u64
            {
                return Err(failed(100, "ALBUM_UPLOAD_OFFSET_MISMATCH"));
            }
        }
        if response["data"]["biz"].is_object() {
            result = response["data"]["biz"].clone();
        }
        offset = end;
        sequence += 1;
    }
    if hash.finalize()[..] != staged.info.sha1 {
        return Err(failed(100, "ALBUM_SOURCE_CHANGED"));
    }
    Ok(result)
}
fn common(
    r: &Record,
    session: &web::Session,
    info: &core::media::Image,
    check: u8,
    reference: &str,
    command: &str,
    biz: Value,
) -> Result<Value, Value> {
    let checksum = hex::encode(if check == 1 { &info.sha1 } else { &info.md5 });
    Ok(
        json!({"uin":r.uin,"token":{"type":4,"data":session.cookie("p_skey").ok_or_else(||failed(100,"WEB_PSKEY_MISSING"))?,"appid":5},"appid":if check==1{"video_qun"}else{"qun"},"checksum":checksum,"check_type":check,"file_len":info.size,"env":{"refer":reference,"deviceInfo":"h5"},"model":0,"biz_req":biz,"session":"","asy_upload":0,"cmd":command}),
    )
}
fn picture(group: &str, aid: &str, name: &str, title: &str, time: u64) -> Value {
    json!({"sPicTitle":title,"sPicDesc":"","sAlbumName":name,"sAlbumID":aid,"iAlbumTypeID":0,"iBitmap":0,"iUploadType":0,"iUpPicType":0,"iBatchID":time,"sPicPath":"","iPicWidth":0,"iPicHight":0,"iWaterType":0,"iDistinctUse":0,"iNeedFeeds":1,"iUploadTime":time,"mapExt":{"appid":"qun","userid":group},"stExtendInfo":{"mapParams":{"photo_num":"1","video_num":"0","batch_num":"1"}}})
}
pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    let group = id(p, "group_id")?.to_string();
    let aid = web::param(p, "album_id")?;
    let album = web::param(p, "album_name")?;
    let file = media::source(p, "file")?;
    let video = name == "upload_video_to_qun_album";
    let (mut staged, probe) = if video {
        let (staged, probe) = video::stage(app, r, file).await?;
        (staged, Some(probe))
    } else {
        (file_upload::stage(app, r, file, "").await?, None)
    };
    if !video {
        if staged.info.size > 8 * 1024 * 1024 {
            return Err(failed(100, "MEDIA_SIZE_LIMIT"));
        }
        let mut data = Vec::new();
        staged
            .file
            .read_to_end(&mut data)
            .await
            .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
        let root = app.manager.as_ref().unwrap().root_for(r);
        let normalized = transcode::image(&root, data).await?;
        let image = core::media::image(&normalized).map_err(from_error)?;
        if image.md5 == staged.info.md5 {
            staged
                .file
                .rewind()
                .await
                .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
        } else {
            let directory = tempfile::tempdir_in(root).map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
            let path = directory.path().join(&image.name);
            tokio::fs::write(&path, normalized)
                .await
                .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
            staged =
                file_upload::stage(app, r, path.to_str().ok_or_else(bad)?, &image.name).await?;
        }
    }
    let session = web::session(app, r, "qzone.qq.com").await?;
    let now = core::clock_micros().map_err(from_error)? / 1000000;
    if !video {
        let req = common(
            r,
            &session,
            &staged.info,
            0,
            "qzone",
            "FileUpload",
            picture(&group, aid, album, &staged.info.name, now),
        )?;
        let (id, _) = control(&session, req, &hex::encode(&staged.info.md5), true).await?;
        slices(&session, r, &mut staged, &id, 16384, false, true).await?;
        return Ok(Value::Null);
    }
    let probe = probe.unwrap();
    let biz = json!({"sPicTitle":staged.info.name,"sPicDesc":"","sAlbumName":"","sAlbumID":"","iAlbumTypeID":0,"iBitmap":0,"iUploadType":3,"iUpPicType":0,"iBatchID":0,"sPicPath":"","iPicWidth":0,"iPicHight":0,"iWaterType":0,"iDistinctUse":0,"sTitle":staged.info.name,"sDesc":"","iFlag":0,"iUploadTime":now,"iPlayTime":probe.duration_ms,"sCoverUrl":"","iIsNew":111,"iIsOriginalVideo":0,"iIsFormatF20":0,"extend_info":{"video_type":"3","domainid":"5","photo_num":"0","video_num":"1","qun_id":group}});
    let req = common(
        r,
        &session,
        &staged.info,
        1,
        "qzone",
        "FileUploadVideo",
        biz,
    )?;
    let (id, size) = control(&session, req, &hex::encode(&staged.info.sha1), false).await?;
    let result = slices(&session, r, &mut staged, &id, size, true, false).await?;
    let vid = web::nonempty(&result["sVid"])?.to_owned();
    let cover = async {
        let mut cover = file_upload::stage(
            app,
            r,
            &format!(
                "base64://{}",
                base64::engine::general_purpose::STANDARD.encode(probe.thumbnail)
            ),
            "cover.jpg",
        )
        .await?;
        let mut biz = picture(&group, aid, album, &staged.info.name, now);
        biz["iUploadType"] = 2.into();
        biz["iUploadTime"] = (core::clock_micros().map_err(from_error)? / 1000000).into();
        biz["mutliPicInfo"] = json!({"iBatUploadNum":1,"iCurUpload":0,"iSuccNum":0,"iFailNum":0});
        biz["stExtendInfo"] = json!({"mapParams":{"vid":vid,"photo_num":"0","video_num":"1"}});
        biz["stExternalMapExt"] =
            json!({"is_client_upload_cover":"1","is_pic_video_mix_feeds":"1"});
        for key in [
            "sExif_CameraMaker",
            "sExif_CameraModel",
            "sExif_Time",
            "sExif_LatitudeRef",
            "sExif_Latitude",
            "sExif_LongitudeRef",
            "sExif_Longitude",
        ] {
            biz[key] = "".into();
        }
        let req = common(r, &session, &cover.info, 0, "huodong", "", biz)?;
        let (id, size) = control(&session, req, &hex::encode(&cover.info.md5), false).await?;
        let result = slices(&session, r, &mut cover, &id, size, false, false).await?;
        web::nonempty(&result["sPhotoID"])?;
        web::nonempty(&result["sBURL"])?;
        Ok::<_, Value>(())
    }
    .await;
    if let Err(mut e) = cover {
        e["video_id"] = vid.into();
        e["video_uploaded"] = true.into();
        e["delivery"] = "unknown".into();
        return Err(e);
    }
    Ok(json!({"id":vid}))
}
