//! Account-owned QunAlbum SSO operations. Unknown feed cells survive comment writes.
use super::*;
use operations::{business_error, string};
use tong_runtime::core::{
    codec::{self, Field, bytes as b, uint as u},
    message_actions::{nested, rows, scalar, success, text},
};
use std::collections::HashSet;
const MEDIA: &str = "QunAlbum.trpc.qzone.webapp_qun_media.QunMedia.";
const WRITER: &str = "QunAlbum.trpc.qzone.webapp_qun_operation.FeedsWriter.";
fn key() -> String {
    Uuid::new_v4().simple().to_string()
}
fn optional(f: &[Field], tag: u32) -> core::Result<Vec<Field>> {
    codec::decode(codec::blob(f, tag)?.unwrap_or_default(), 2048)
}
fn data(f: &[Field], tag: u32) -> core::Result<Vec<u8>> {
    Ok(codec::blob(f, tag)?
        .ok_or(Error {
            code: "ALBUM_CELL_MISSING",
        })?
        .to_vec())
}
fn envelope(seq: u64, body: Vec<u8>, test: bool) -> Vec<u8> {
    let meta = if test { "h5_test" } else { "" };
    [
        u(1, seq),
        b(2, meta),
        b(3, meta),
        b(4, body),
        b(5, key()),
        b(10, [b(1, "fc-appid"), b(2, "100")].concat()),
    ]
    .concat()
}
async fn request(app: &App, r: &Record, cmd: &str, body: Vec<u8>) -> Result<Vec<Field>, Value> {
    let a = app
        .manager
        .as_ref()
        .unwrap()
        .account(Some(r.id))
        .await
        .map_err(from_error)?;
    let rsp = a.request(cmd.into(), body).await.map_err(request_error)?;
    codec::decode(&rsp.body, 65536).map_err(business_error)
}
fn url(f: &[Field]) -> core::Result<Value> {
    Ok(json!({"url":text(f,1)?,"width":scalar(f,2)?,"height":scalar(f,3)?}))
}
fn urls(f: &[Field], tag: u32) -> core::Result<Vec<Value>> {
    rows(f,tag)?.iter().map(|f|Ok(json!({"spec":scalar(f,1)?,"url":if codec::blob(f,2)?.is_some(){url(&nested(f,2)?)?}else{Value::Null}}))).collect()
}
fn image(f: &[Field]) -> core::Result<Value> {
    Ok(
        json!({"name":text(f,1)?,"sloc":text(f,2)?,"lloc":text(f,3)?,"photoUrls":urls(f,4)?,"defaultUrl":if codec::blob(f,5)?.is_some(){url(&nested(f,5)?)?}else{Value::Null},"isGif":scalar(f,6)?!=0,"hasRaw":scalar(f,7)?!=0}),
    )
}
fn media(f: &[Field]) -> core::Result<Value> {
    let video = if codec::blob(f, 3)?.is_some() {
        let v = nested(f, 3)?;
        json!({"id":text(&v,1)?,"url":text(&v,2)?,"cover":if codec::blob(&v,3)?.is_some(){image(&nested(&v,3)?)?}else{Value::Null},"width":scalar(&v,4)?,"height":scalar(&v,5)?,"videoTime":scalar(&v,6)?.to_string(),"videoUrl":urls(&v,7)?})
    } else {
        Value::Null
    };
    Ok(
        json!({"type":scalar(f,1)?,"image":if codec::blob(f,2)?.is_some(){image(&nested(f,2)?)?}else{Value::Null},"video":video,"uploader":text(f,6)?,"batchId":scalar(f,7)?.to_string(),"uploadTime":scalar(f,8)?.to_string()}),
    )
}
fn album(f: &[Field], legacy: bool) -> core::Result<Value> {
    let id = text(f, 1)?;
    core::check(!id.is_empty(), "ALBUM_ID_MISSING")?;
    let owner = text(f, 2)?;
    let c = optional(f, 10)?;
    let cover = if codec::blob(f, 9)?.is_some() {
        let mut v = media(&nested(f, 9)?)?;
        v.as_object_mut()
            .unwrap()
            .retain(|k, _| ["type", "image"].contains(&k.as_str()));
        v
    } else {
        Value::Null
    };
    if legacy {
        for tag in [5, 7, 8] {
            core::check(scalar(f, tag)? <= 9007199254740991, "ALBUM_NUMBER_LIMIT")?;
        }
        let cuin = text(&c, 13)?;
        let uid = text(&c, 1)?;
        return Ok(
            json!({"id":id,"name":text(f,3)?,"desc":text(f,4)?,"picNum":scalar(f,8)?,"createTime":scalar(f,5)?,"last_upload_time":scalar(f,7)?,"owner":owner,"createuin":if !cuin.is_empty(){cuin}else if !owner.is_empty(){owner}else{uid},"createnickname":text(&c,2)?,"cover":cover}),
        );
    }
    let mut v =
        json!({"album_id":id,"owner":owner,"name":text(f,3)?,"desc":text(f,4)?,"cover":cover});
    for (k, t) in [
        ("create_time", 5),
        ("modify_time", 6),
        ("last_upload_time", 7),
        ("upload_number", 8),
        ("top_flag", 11),
    ] {
        v[k] = scalar(f, t)?.to_string().into();
    }
    for (k, t) in [
        ("busi_type", 12),
        ("status", 13),
        ("qz_album_type", 20),
        ("cover_type", 23),
        ("sort_type", 30),
    ] {
        v[k] = json!(scalar(f, t)? as i32);
    }
    for (k, t) in [
        ("allow_share", 15),
        ("is_subscribe", 16),
        ("is_share_album", 18),
    ] {
        v[k] = json!(scalar(f, t)? != 0);
    }
    for (k, t) in [("bitmap", 17), ("default_desc", 26)] {
        v[k] = text(f, t)?.into();
    }
    if !c.is_empty() {
        let mut creator = json!({});
        for (k, t) in [
            ("uid", 1),
            ("nick", 2),
            ("custom_id", 8),
            ("poly_id", 9),
            ("portrait", 10),
            ("uin", 13),
            ("ditto_uin", 14),
        ] {
            creator[k] = text(&c, t)?.into();
        }
        for (k, t) in [("is_sweet", 5), ("is_special", 6), ("is_super_like", 7)] {
            creator[k] = json!(scalar(&c, t)? != 0);
        }
        for (k, t) in [("can_follow", 11), ("isfollowed", 12)] {
            creator[k] = json!(scalar(&c, t)? as i32);
        }
        v["creator"] = creator;
    }
    Ok(v)
}
async fn list_page(
    app: &App,
    r: &Record,
    group: &str,
    cursor: &str,
    legacy: bool,
) -> Result<(Vec<Value>, String, bool), Value> {
    let f = request(
        app,
        r,
        &format!("{MEDIA}GetAlbumList"),
        envelope(3331, [b(1, group), b(2, cursor)].concat(), false),
    )
    .await?;
    (|| -> core::Result<_> {
        success(&f, 2)?;
        core::check(
            codec::scalar(&f, 1)?.is_none_or(|n| n == 3331),
            "ALBUM_OPERATION_MISMATCH",
        )?;
        let f = nested(&f, 4)?;
        let next = text(&f, 2)?;
        let more = scalar(&f, 3)? != 0;
        core::check(
            !more || (!next.is_empty() && next != cursor),
            "ALBUM_CURSOR_STALLED",
        )?;
        Ok((
            rows(&f, 1)?
                .iter()
                .map(|f| album(f, legacy))
                .collect::<core::Result<Vec<_>>>()?,
            next,
            more,
        ))
    })()
    .map_err(business_error)
}
async fn media_page(
    app: &App,
    r: &Record,
    group: &str,
    aid: &str,
    cursor: &str,
) -> Result<(Vec<Value>, String), Value> {
    let f = request(
        app,
        r,
        &format!("{MEDIA}GetMediaList"),
        envelope(
            0,
            [b(1, group), b(2, aid), u(3, 0), b(4, []), b(5, cursor)].concat(),
            false,
        ),
    )
    .await?;
    (|| -> core::Result<_> {
        success(&f, 1)?;
        let f = nested(&f, 4)?;
        let a = optional(&f, 1)?;
        core::check(
            codec::blob(&a, 1)?.is_none() || text(&a, 1)? == aid,
            "ALBUM_IDENTITY_MISMATCH",
        )?;
        let next = text(&f, 5)?;
        core::check(next.is_empty() || next != cursor, "ALBUM_CURSOR_STALLED")?;
        Ok((
            rows(&f, 3)?
                .iter()
                .map(|f| media(f))
                .collect::<core::Result<Vec<_>>>()?,
            next,
        ))
    })()
    .map_err(business_error)
}
async fn resolve(app: &App, r: &Record, name: &str, p: &Value) -> Result<(String, u64), Value> {
    let group = id(p, "group_id")?.to_string();
    let aid = web::param(p, "album_id")?;
    let lloc = web::param(p, "lloc")?;
    let scope = json!({"group":group,"album":aid,"lloc":lloc});
    let mut cursor = pagination::read(r, name, &scope, p)?
        .map(|v| {
            v.as_str()
                .filter(|s| s.len() <= 8192)
                .map(str::to_owned)
                .ok_or_else(bad)
        })
        .transpose()?
        .unwrap_or_default();
    let mut seen = HashSet::new();
    for _ in 0..20 {
        let (rows, next) = media_page(app, r, &group, aid, &cursor).await?;
        for row in rows {
            if row["image"]["lloc"] == lloc
                || row["video"]["id"] == lloc
                || row["video"]["cover"]["lloc"] == lloc
            {
                let id = if row["video"].is_object() {
                    row["video"]["cover"]["lloc"].as_str()
                } else {
                    row["image"]["lloc"].as_str()
                }
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    business_error(Error {
                        code: "ALBUM_MEDIA_ID_MISSING",
                    })
                })?;
                let batch = row["batchId"].as_str().unwrap().parse::<u64>().unwrap();
                if batch == 0 {
                    return Err(business_error(Error {
                        code: "ALBUM_BATCH_MISSING",
                    }));
                }
                return Ok((id.into(), batch));
            }
        }
        if next.is_empty() {
            return Err(failed(100, "ALBUM_MEDIA_NOT_FOUND"));
        }
        if !seen.insert(next.clone()) {
            return Err(business_error(Error {
                code: "ALBUM_CURSOR_STALLED",
            }));
        }
        cursor = next;
    }
    let mut result = failed(100, "ALBUM_RESOLUTION_CONTINUE");
    result["delivery"] = "not-sent".into();
    result["data"] = json!({"next_cursor":pagination::next(r, name, scope, cursor.into())});
    Err(result)
}
pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    let group = id(p, "group_id")?.to_string();
    if matches!(name, "get_group_album_list" | "get_qun_album_list") {
        let legacy = name == "get_group_album_list";
        let paged = legacy && (boolean(p, "paged", false)? || p.get("cursor").is_some());
        let scope = json!({"group":group});
        let mut cursor = if legacy {
            pagination::read(r, name, &scope, p)?
                .map(|v| {
                    v.as_str()
                        .filter(|s| s.len() <= 8192)
                        .map(str::to_owned)
                        .ok_or_else(bad)
                })
                .transpose()?
                .unwrap_or_default()
        } else {
            string(p, "attach_info", Some(""))?.into()
        };
        let mut seen = HashSet::new();
        let mut ids = HashSet::new();
        let mut result = Vec::new();
        for _ in 0..20 {
            let (page, next, more) = list_page(app, r, &group, &cursor, legacy).await?;
            if !legacy {
                return Ok(json!({"album_list":page,"attach_info":next,"has_more":more}));
            }
            if paged {
                return Ok(
                    json!({"albums":page,"has_more":more,"next_cursor":if more { pagination::next(r,name,scope,next.into()) } else { Value::Null }}),
                );
            }
            for a in page {
                if !ids.insert(a["id"].as_str().unwrap().to_owned()) {
                    return Err(business_error(Error {
                        code: "ALBUM_DUPLICATE",
                    }));
                }
                result.push(a);
            }
            if !more {
                return Ok(json!(result));
            }
            if !seen.insert(next.clone()) {
                return Err(business_error(Error {
                    code: "ALBUM_CURSOR_STALLED",
                }));
            }
            cursor = next;
        }
        let mut error = failed(100, "ALBUM_LIST_CONTINUE");
        error["data"] =
            json!({"albums":result,"next_cursor":pagination::next(r,name,scope,cursor.into())});
        return Err(error);
    }
    let aid = web::param(p, "album_id")?;
    if name == "get_group_album_media_list" {
        let (page, next) =
            media_page(app, r, &group, aid, string(p, "attach_info", Some(""))?).await?;
        return Ok(json!({"mediaList":page,"nextAttachInfo":next}));
    }
    if matches!(
        name,
        "set_group_album_media_like" | "cancel_group_album_media_like"
    ) {
        let batch = web::param(p, "batch_id")?
            .parse::<u64>()
            .map_err(|_| bad())?;
        if batch == 0 {
            return Err(bad());
        }
        let lloc = string(p, "lloc", Some(""))?;
        let head = format!("421_1_0_{group}|{aid}|{batch}");
        let id = if lloc.is_empty() {
            head
        } else {
            format!("{head}^||^421_1_0_{group}|{aid}|{lloc}^||^0")
        };
        let like = name == "set_group_album_media_like";
        let status = u64::from(!like);
        let body = [
            u(2, if like { 2 } else { 1 }),
            b(3, [b(1, &id), u(3, status)].concat()),
            b(
                4,
                [
                    b(
                        1,
                        [
                            u(3, core::clock_micros().map_err(from_error)? / 1000),
                            b(4, format!("422_0_{batch}")),
                        ]
                        .concat(),
                    ),
                    b(2, b(1, b(13, &r.uin))),
                    b(5, [b(3, aid), u(5, batch)].concat()),
                    b(12, b(1, &group)),
                ]
                .concat(),
            ),
            b(5, key()),
        ]
        .concat();
        let f = request(
            app,
            r,
            &format!("{WRITER}DoQunLike"),
            envelope(5495, body, true),
        )
        .await?;
        return (|| -> core::Result<Value> {
            core::check(scalar(&f, 1)? == 5495, "ALBUM_OPERATION_MISMATCH")?;
            success(&f, 2)?;
            let f = nested(&nested(&f, 4)?, 2)?;
            core::check(
                text(&f, 1)? == id && scalar(&f, 3)? == status,
                "ALBUM_LIKE_NOT_CONFIRMED",
            )?;
            Ok(json!({"id":id,"status":status}))
        })()
        .map_err(business_error);
    }
    web::param(p, "lloc")?;
    let content = if name == "do_group_album_comment" {
        web::param(p, "content")?
    } else {
        ""
    };
    let (media_id, batch) = resolve(app, r, name, p).await?;
    if name == "del_group_album_media" {
        let f = request(
            app,
            r,
            &format!("{MEDIA}DeleteMedias"),
            envelope(
                8694,
                [
                    b(1, &group),
                    b(2, aid),
                    b(3, media_id),
                    b(4, batch.to_string()),
                ]
                .concat(),
                true,
            ),
        )
        .await?;
        return (|| -> core::Result<Value> {
            core::check(scalar(&f, 1)? == 8694, "ALBUM_OPERATION_MISMATCH")?;
            success(&f, 2)?;
            Ok(json!({"success":true}))
        })()
        .map_err(business_error);
    }
    let f = request(
        app,
        r,
        "QunAlbum.trpc.qzone.webapp_qun_feeds.FeedsReader.GetQunFeedDetail",
        envelope(
            0,
            [
                b(2, &group),
                b(3, []),
                u(4, 20),
                b(5, []),
                b(6, aid),
                b(7, batch.to_string()),
                b(8, &media_id),
            ]
            .concat(),
            false,
        ),
    )
    .await?;
    let cells = (|| -> core::Result<Vec<u8>> {
        success(&f, 2)?;
        let f = nested(&nested(&nested(&f, 4)?, 2)?, 1)?;
        let head = data(&f, 1)?;
        let user = data(&f, 2)?;
        let media = data(&f, 5)?;
        let h = codec::decode(&head, 2048)?;
        let m = codec::decode(&media, 2048)?;
        core::check(
            !text(&h, 4)?.is_empty() && text(&m, 3)? == aid && scalar(&m, 5)? == batch,
            "ALBUM_FEED_MISMATCH",
        )?;
        core::check(
            rows(&m, 1)?.iter().any(|f| {
                let v = media_item_id(f);
                v.as_deref() == Ok(media_id.as_str())
            }),
            "ALBUM_FEED_MISMATCH",
        )?;
        Ok([b(1, head), b(2, user), b(5, media)].concat())
    })()
    .map_err(business_error)?;
    let client_key = (core::clock_micros().map_err(from_error)? / 1000).to_string();
    let body = [
        b(2, &group),
        u(3, 2),
        b(4, cells),
        b(
            5,
            [
                b(2, [b(13, &r.uin), u(14, r.uin.parse().unwrap())].concat()),
                b(3, [u(1, 0), b(2, content)].concat()),
                b(7, &client_key),
            ]
            .concat(),
        ),
    ]
    .concat();
    let f = request(
        app,
        r,
        &format!("{WRITER}DoQunComment"),
        envelope(8527, body, false),
    )
    .await?;
    (||->core::Result<Value>{
        success(&f,2)?;core::check(codec::scalar(&f,1)?.is_none_or(|n|n==8527),"ALBUM_OPERATION_MISMATCH")?;
        let outer=nested(&f,4)?;let inner=optional(&outer,2)?;
        let f=if !text(&inner,1)?.is_empty(){inner}else{outer};
        let id=text(&f,1)?;core::check(!id.is_empty(),"ALBUM_COMMENT_MISSING")?;
        let owner=text(&optional(&f,2)?,13)?;let ck=text(&f,7)?;
        core::check((owner.is_empty()||owner==r.uin)&&(ck.is_empty()||ck==client_key),"ALBUM_COMMENT_MISMATCH")?;
        let cells=rows(&f,3)?.iter().map(|v|Ok(json!({"type":scalar(v,1)?,"content":text(v,2)?}))).collect::<core::Result<Vec<_>>>()?;
        Ok(json!({"id":id,"user":{"uin":if owner.is_empty(){&r.uin}else{&owner}},"content":cells,"time":scalar(&f,4)?.to_string(),"clientKey":if ck.is_empty(){client_key}else{ck}}))
    })().map_err(business_error)
}
fn media_item_id(f: &[Field]) -> core::Result<String> {
    if codec::blob(f, 3)?.is_some() {
        text(&nested(&nested(f, 3)?, 3)?, 3)
    } else {
        text(&nested(f, 2)?, 3)
    }
}
