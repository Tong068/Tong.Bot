//! Saved expressions belong to the active account. Metadata follows the pinned Linux profile.
use super::*;
use tong_runtime::core::{
    codec::{self, bytes as b, uint as u},
    media::Image,
    message_actions::{nested, rows, success, text},
};
const SERVICE: &str = "Faceroam.OpReq";
fn md5(id: &str) -> Result<String, Value> {
    if id.len() > 1024 || !id.bytes().all(|v| v.is_ascii_alphanumeric() || v == b'_') {
        return Err(failed(100, "CUSTOM_FACE_ID_INVALID"));
    }
    let hash = id
        .split('_')
        .nth(4)
        .filter(|s| s.len() == 32 && s.bytes().all(|v| v.is_ascii_hexdigit()))
        .ok_or_else(|| failed(100, "CUSTOM_FACE_ID_INVALID"))?;
    Ok(hash.to_ascii_uppercase())
}
fn url(r: &Record, id: &str) -> String {
    format!("https://p.qpic.cn/qq_expression/{}/{id}/0", r.uin)
}
fn request(r: &Record, os: &str, operation: u64, id: Option<&str>) -> Result<Vec<u8>, Value> {
    // Fixed-wrapper FetchFavEmojiList: desktop platform table -> 1, environment
    // properties 5008 -> inner.2 and 5029 -> inner.3; request operation/flag=1.
    let inner = [
        u(1, 1),
        b(2, os),
        if operation == 1 {
            b(3, "3.2.35-54395")
        } else {
            vec![]
        },
    ]
    .concat();
    Ok([
        b(1, inner),
        u(2, r.uin.parse().map_err(|_| bad())?),
        u(3, operation),
        id.map_or_else(Vec::new, |id| b(5, b(1, id))),
        if operation == 1 { u(6, 1) } else { vec![] },
    ]
    .concat())
}
async fn list(app: &App, r: &Record, os: &str) -> Result<Vec<String>, Value> {
    let account = app
        .manager
        .as_ref()
        .unwrap()
        .account(Some(r.id))
        .await
        .map_err(from_error)?;
    let response = account
        .request(SERVICE.into(), request(r, os, 1, None)?)
        .await
        .map_err(request_error)?;
    let parse = || -> core::Result<Vec<String>> {
        let f = codec::decode(&response.body, 128)?;
        success(&f, 1)?;
        core::check(
            codec::scalar(&f, 3)?.is_none_or(|v| v == 1),
            "CUSTOM_FACE_OPERATION_MISMATCH",
        )?;
        let item = codec::decode(
            codec::blob(&f, 4)?.ok_or(Error {
                code: "CUSTOM_FACE_LIST_MISSING",
            })?,
            8200,
        )?;
        let mut ids = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for entry in item.iter().filter(|f| f.number == 1) {
            let codec::Value::Bytes(bytes) = &entry.value else {
                return Err(Error {
                    code: "CUSTOM_FACE_ID_INVALID",
                });
            };
            let id = std::str::from_utf8(bytes)
                .map_err(|_| Error {
                    code: "CUSTOM_FACE_ID_INVALID",
                })?
                .to_string();
            core::check(
                ids.len() < 8192 && seen.insert(id.clone()),
                "CUSTOM_FACE_LIST_INVALID",
            )?;
            ids.push(id);
        }
        // Field 4 is the account's storage capacity (500 even for a confirmed
        // empty list in the fixed-version live response), not the row count.
        if let Some(capacity) = codec::scalar(&item, 4)? {
            core::check(capacity >= ids.len() as u64, "CUSTOM_FACE_CAPACITY_INVALID")?;
        }
        Ok(ids)
    };
    let ids = parse().map_err(operations::business_error)?;
    for id in &ids {
        md5(id)?;
    }
    Ok(ids)
}
fn emoji(id: &str) -> Result<Vec<u8>, Value> {
    Ok([b(1, id), b(2, md5(id)?)].concat())
}
async fn detail(app: &App, r: &Record, os: &str, ids: &[String]) -> Result<Vec<Value>, Value> {
    let mut descriptions = HashMap::new();
    for batch in ids.chunks(100) {
        let mut body = [u(1, 1), b(2, os), u(3, 2)].concat();
        for id in batch {
            body.extend(b(4, emoji(id)?));
        }
        let response = operations::oidb_form(app, r, (0x902e, 1), body, true, true).await?;
        success(&response, 1).map_err(operations::business_error)?;
        for entry in rows(&response, 4).map_err(operations::business_error)? {
            let id = text(&nested(&entry, 1).map_err(operations::business_error)?, 1)
                .map_err(operations::business_error)?;
            if !batch.contains(&id) || descriptions.contains_key(&id) {
                return Err(failed(100, "CUSTOM_FACE_IDENTITY_MISMATCH"));
            }
            let current = text(&entry, 3).map_err(operations::business_error)?;
            let description = if current.is_empty() {
                text(&entry, 2).map_err(operations::business_error)?
            } else {
                current
            };
            descriptions.insert(id, description);
        }
    }
    ids.iter().map(|id|Ok(json!({"emoji_id":id,"resId":id,"url":url(r,id),"md5":md5(id)?,"desc":descriptions.get(id).map(String::as_str).unwrap_or("")}))).collect()
}
fn upload_request(r: &Record, image: &Image) -> Result<Vec<u8>, Value> {
    Ok([
        u(1, 3),
        u(2, 1),
        b(
            3,
            [
                u(1, 0),
                u(2, r.uin.parse().map_err(|_| bad())?),
                u(3, 0),
                b(4, &image.md5),
                u(5, image.size.into()),
                u(7, 2),
                u(8, 8),
                u(9, 1),
                b(13, "1.0.0"),
                u(16, 1),
            ]
            .concat(),
        ),
        u(7, 9),
        b(
            1001,
            [b(1, [u(1, 0), u(2, 0), b(3, "0")].concat()), u(2, 1)].concat(),
        ),
    ]
    .concat())
}
fn frame(
    r: &Record,
    image: &Image,
    id: &str,
    ticket: &[u8],
    offset: usize,
    sequence: u32,
    chunk: &[u8],
) -> Vec<u8> {
    use sha2::Digest;
    let head = [
        b(
            1,
            [
                u(1, 1),
                b(2, &r.uin),
                b(3, "PicUp.DataUp"),
                u(4, sequence.into()),
                u(5, 0),
                u(6, image.size.into()),
                u(7, 16),
                u(8, 9),
            ]
            .concat(),
        ),
        b(
            2,
            [
                u(1, 0),
                u(2, image.size.into()),
                u(3, offset as u64),
                u(4, chunk.len() as u64),
                b(6, ticket),
                b(8, md5::Md5::digest(chunk)),
                b(9, &image.md5),
            ]
            .concat(),
        ),
        b(3, b(1, id)),
        u(4, 0),
        u(8, 9),
    ]
    .concat();
    [
        vec![0x28],
        (head.len() as u32).to_be_bytes().to_vec(),
        (chunk.len() as u32).to_be_bytes().to_vec(),
        head,
        chunk.to_vec(),
        vec![0x29],
    ]
    .concat()
}
async fn add(app: &App, r: &Record, os: &str, p: &Value) -> Result<Value, Value> {
    let data = media::load_image(app, r, operations::string(p, "file", None)?).await?;
    let image = core::media::image(&data).map_err(from_error)?;
    let account = app
        .manager
        .as_ref()
        .unwrap()
        .account(Some(r.id))
        .await
        .map_err(from_error)?;
    let generation = account.status().await.generation;
    let response = account
        .request(
            "ImgStore.BDHExpressionRoam".into(),
            upload_request(r, &image)?,
        )
        .await
        .map_err(request_error)?;
    let fields = codec::decode(&response.body, 128).map_err(operations::business_error)?;
    let inner = nested(&fields, 3).map_err(operations::business_error)?;
    // Nonzero result is an explicit rejection; a ticket alone cannot overrule it.
    success(&inner, 1).map_err(operations::business_error)?;
    let ticket = codec::blob(&inner, 8)
        .map_err(operations::business_error)?
        .filter(|v| !v.is_empty())
        .ok_or_else(|| failed(100, "CUSTOM_FACE_TICKET_MISSING"))?;
    let response = account
        .request("HttpConn.0x6ff_501".into(), core::media::session_request())
        .await
        .map_err(request_error)?;
    let session =
        core::media::session_response(&response.body).map_err(operations::business_error)?;
    let id = format!("{}_0_0_0_{}_0_0", r.uin, hex::encode_upper(&image.md5));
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
    let (host, port) = &session.servers[0];
    for (i, chunk) in data.chunks(1024 * 1024).enumerate() {
        if account.status().await.generation != generation {
            return Err(failed(100, "MEDIA_CONNECTION_CHANGED"));
        }
        let offset = i * 1024 * 1024;
        let sequence = i as u32 + 1;
        let request = frame(r, &image, &id, ticket, offset, sequence, chunk);
        let response = client
            .post(format!(
                "http://{host}:{port}/cgi-bin/httpconn?htcmd=0x6FF0087&uin={}",
                r.uin
            ))
            .header("Accept-Encoding", "identity")
            .body(request)
            .send()
            .await
            .map_err(|_| {
                let mut e = failed(100, "HIGHWAY_HTTP_IO");
                e["delivery"] = "unknown".into();
                e
            })?;
        core::media::acknowledgment(
            &media::bounded(response, 1024 * 1024).await?,
            image.size,
            offset,
            chunk.len(),
            sequence,
        )
        .map_err(operations::business_error)?;
    }
    for i in 0..4 {
        if i > 0 {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        if account.status().await.generation != generation {
            break;
        }
        match list(app, r, os).await {
            Ok(ids) if ids.contains(&id) => return Ok(json!({"emoji_id":id})),
            Ok(_) => {}
            Err(mut e) => {
                e["delivery"] = "unknown".into();
                e["upload_accepted"] = true.into();
                return Err(e);
            }
        }
    }
    let mut e = failed(100, "CUSTOM_FACE_CONFIRMATION_PENDING");
    e["delivery"] = "unknown".into();
    Err(e)
}
pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    if r.profile == core::profile::Profile::Mac {
        return Err(failed(100, "MAC_CUSTOM_FACE_UNVERIFIED"));
    }
    let lock = app
        .face_operations
        .lock()
        .await
        .entry(r.id)
        .or_default()
        .clone();
    let _guard = lock.lock().await;
    let manager = app.manager.as_ref().unwrap();
    let root = manager.root_for(r);
    let bytes = tong_runtime::store::read_private(&root, "device.json")
        .map_err(from_error)?
        .ok_or_else(|| failed(100, "ACCOUNT_DEVICE_MISSING"))?;
    let device: tong_runtime::device::Device =
        serde_json::from_slice(&bytes).map_err(|_| failed(100, "DEVICE_STATE_INVALID"))?;
    device.validate().map_err(from_error)?;
    let os = &device.os_version;
    if name == "add_custom_face" {
        return add(app, r, os, p).await;
    }
    if name.starts_with("fetch_") {
        let count = number(
            p,
            "count",
            Some(if name == "fetch_custom_face_detail" {
                48
            } else {
                10
            }),
        )?;
        if !(0..=8192).contains(&count) {
            return Err(bad());
        }
        let format = operations::string(p, "return_type", Some("url"))?;
        if !matches!(format, "url" | "id") {
            return Err(bad());
        }
        if count == 0 {
            return Ok(json!([]));
        }
        let mut ids = list(app, r, os).await?;
        ids.truncate(count as usize);
        return if name == "fetch_custom_face_detail" {
            Ok(detail(app, r, os, &ids).await?.into())
        } else {
            Ok(ids
                .iter()
                .map(|id| {
                    if format == "id" {
                        id.clone()
                    } else {
                        url(r, id)
                    }
                })
                .collect::<Vec<_>>()
                .into())
        };
    }
    let requested = operations::string(p, "emoji_id", None)?;
    let mut ids = list(app, r, os).await?;
    let matching = ids
        .iter()
        .filter(|id| {
            *id == requested
                || (requested.len() == 32
                    && md5(id).is_ok_and(|h| h.eq_ignore_ascii_case(requested)))
        })
        .cloned()
        .collect::<Vec<_>>();
    if matching.len() != 1 {
        return Err(failed(100, "CUSTOM_FACE_NOT_FOUND"));
    }
    let id = &matching[0];
    if name == "send_custom_face" {
        let group = p.get("group_id").filter(|v| !v.is_null());
        let user = p.get("user_id").filter(|v| !v.is_null());
        if group.is_some() == user.is_some() {
            return Err(bad());
        }
        let mut parts = Vec::new();
        if let Some(reply) = p.get("reply_to") {
            parts.push(json!({"type":"reply","data":{"id":reply}}));
        }
        parts.push(
            json!({"type":"image","data":{"file":url(r,id),"sub_type":1,"summary":"[动画表情]"}}),
        );
        let params = if let Some(group) = group {
            json!({"group_id":group,"message":parts})
        } else {
            json!({"user_id":user.unwrap(),"message":parts})
        };
        return Box::pin(super::execute(
            app,
            r,
            if group.is_some() {
                Handler::GroupSend
            } else {
                Handler::PrivateSend
            },
            &Value::Null,
            &params,
        ))
        .await;
    }
    let account = manager.account(Some(r.id)).await.map_err(from_error)?;
    let generation = account.status().await.generation;
    if name == "delete_custom_face" {
        let response = account
            .request(SERVICE.into(), request(r, os, 2, Some(id))?)
            .await
            .map_err(request_error)?;
        if response.body.is_empty() {
            return Err(failed(100, "CUSTOM_FACE_REPLY_MISSING"));
        }
        let f = codec::decode(&response.body, 128).map_err(operations::business_error)?;
        success(&f, 1).map_err(operations::business_error)?;
        if codec::scalar(&f, 3)
            .map_err(operations::business_error)?
            .is_some_and(|v| v != 2)
        {
            return Err(failed(100, "CUSTOM_FACE_OPERATION_MISMATCH"));
        }
    } else if name == "modify_custom_face" {
        let description = operations::string(p, "desc", Some(""))?;
        if description.len() > 4096 {
            return Err(bad());
        }
        let body = [
            u(1, 1),
            b(2, os),
            u(3, 3),
            b(5, [b(1, emoji(id)?), b(2, description)].concat()),
            u(12, 1),
        ]
        .concat();
        let f = operations::oidb_form(app, r, (0x902e, 1), body, true, false).await?;
        success(&f, 1).map_err(operations::business_error)?;
    } else if name == "move_custom_face_to_front" {
        // Fixed Linux wrapper OrderEmoji uses implat=1031 (Windows uses 1024).
        let body = [
            b(1, [u(1, 1031), b(2, os), b(3, "3.2.35")].concat()),
            b(2, id),
            u(3, 1),
        ]
        .concat();
        let f = operations::oidb_form(app, r, (0x902f, 1), body, true, true).await?;
        success(&f, 1).map_err(operations::business_error)?;
        if account.status().await.generation != generation {
            return Err(failed(100, "CUSTOM_FACE_CONNECTION_CHANGED"));
        }
        ids.retain(|v| v != id);
        ids.insert(0, id.clone());
        let mut body = [u(1, 1), b(2, os), u(3, 2)].concat();
        for id in ids {
            body.extend(b(4, emoji(&id)?));
        }
        let f = operations::oidb_form(app, r, (0x902e, 1), body, true, true).await?;
        success(&f, 1).map_err(operations::business_error)?;
    } else {
        return Err(bad());
    }
    Ok(Value::Null)
}
