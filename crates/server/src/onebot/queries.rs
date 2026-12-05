//! Additional public SSO queries and filtered request handling.
use super::*;
use operations::{business_error, oidb_form, string};
use tong_runtime::core::{
    codec::{self, Field, Value as Wire, bytes as b, uint as u},
    message_actions::{nested, rows, scalar, success, text},
};
fn required<T>(v: Option<T>, code: &'static str) -> core::Result<T> {
    v.ok_or(Error { code })
}
pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    let manager = app.manager.as_ref().unwrap();
    let account = manager.account(Some(r.id)).await.map_err(from_error)?;
    if name == "get_private_file_url" {
        if p.get("user_id").is_some() {
            id(p, "user_id")?;
        }
        let fid = web::param(p, "file_id")?;
        let hash = string(p, "file_hash", Some(""))?;
        let body = [
            u(1, 1200),
            u(2, 1),
            b(
                14,
                [
                    b(10, account.own_uid().map_err(from_error)?),
                    b(20, fid),
                    u(30, 2),
                    b(60, hash),
                    u(601, 0),
                ]
                .concat(),
            ),
            u(101, 3),
            u(102, 103),
            u(200, 1),
            b(99999, [0xc0, 0x85, 0x2c, 0x01]),
        ]
        .concat();
        let f = oidb_form(app, r, (0xe37, 1200), body, true, false).await?;
        return (|| -> core::Result<Value> {
            let f = nested(&nested(&f, 14)?, 30)?;
            let host = text(&f, 20)?;
            let port = scalar(&f, 40)?;
            let path = text(&f, 50)?;
            core::check(
                !host.is_empty()
                    && !host
                        .chars()
                        .any(|c| c.is_whitespace() || "/@?#:".contains(c))
                    && (1..=65535).contains(&port)
                    && path.starts_with('/')
                    && !path.starts_with("//"),
                "FILE_URL_INVALID",
            )?;
            let mut url =
                reqwest::Url::parse(&format!("http://{host}:{port}{path}")).map_err(|_| Error {
                    code: "FILE_URL_INVALID",
                })?;
            core::check(
                url.fragment().is_none() && url.username().is_empty(),
                "FILE_URL_INVALID",
            )?;
            url.query_pairs_mut().append_pair("isthumb", "0");
            Ok(json!({"url":url.as_str()}))
        })()
        .map_err(business_error);
    }
    if name == "trans_group_file" {
        let f = oidb_form(
            app,
            r,
            (0x6d9, 0),
            b(
                1,
                [
                    u(1, id(p, "group_id")? as u64),
                    u(2, 7),
                    u(3, 102),
                    b(4, web::param(p, "file_id")?),
                ]
                .concat(),
            ),
            true,
            false,
        )
        .await?;
        success(&nested(&f, 1).map_err(business_error)?, 1).map_err(business_error)?;
        return Ok(json!({"ok":true}));
    }
    if name == "get_ai_characters" {
        let f = oidb_form(
            app,
            r,
            (0x929d, 0),
            [
                u(1, id(p, "group_id")? as u64),
                u(2, group_admin::word(p, "chat_type", Some(1))?),
            ]
            .concat(),
            true,
            false,
        )
        .await?;
        return (||->core::Result<Value>{let mut result=Vec::new();for category in rows(&f,1)?{let mut voices=Vec::new();for voice in rows(&category,2)?{let id=text(&voice,1)?;core::check(!id.is_empty(),"AI_VOICE_ID_MISSING")?;voices.push(json!({"character_id":id,"character_name":text(&voice,2)?,"preview_url":text(&voice,3)?}));}result.push(json!({"type":text(&category,1)?,"characters":voices}));}Ok(json!(result))})().map_err(business_error);
    }
    if name == "ocr_image" {
        let image = media::source(p, "image")?;
        let owned_url;
        let image = if image.starts_with("https://") || image.starts_with("http://") {
            image
        } else {
            let root = manager.root_for(r);
            owned_url = if messages::resource(&root, image, Some("image")).is_ok() {
                resources::info(app, r, image, Some("image")).await?.url
            } else {
                let mut parts = vec![json!({"type":"image","data":{"file":image}})];
                let elements = media::prepare(
                    app,
                    r,
                    None,
                    r.uin.parse().map_err(|_| bad())?,
                    &mut parts,
                    None,
                )
                .await?;
                let Some(core::message::OutgoingSegment::Media { info, business, .. }) =
                    elements.first()
                else {
                    return Err(failed(100, "OCR_IMAGE_RESOURCE_MISSING"));
                };
                let resource = core::media::resource(info, *business, None).map_err(from_error)?;
                resources::info(app, r, &resource.id, Some("image"))
                    .await?
                    .url
            };
            &owned_url
        };
        let url = reqwest::Url::parse(image).map_err(|_| failed(100, "OCR_URL_INVALID"))?;
        if !["http", "https"].contains(&url.scheme())
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(bad());
        }
        let f = oidb_form(
            app,
            r,
            (0xe07, 0),
            [
                u(1, 1),
                u(2, 0),
                u(3, 1),
                b(
                    10,
                    [
                        b(1, image),
                        b(10, []),
                        b(11, []),
                        b(12, []),
                        b(13, []),
                        b(14, []),
                        u(15, 0),
                    ]
                    .concat(),
                ),
            ]
            .concat(),
            true,
            false,
        )
        .await?;
        return (||->core::Result<Value>{success(&f,1)?;let f=nested(&f,10)?;let mut texts=Vec::new();for row in rows(&f,1)?{let mut coordinates=Vec::new();for c in rows(&nested(&row,3)?,1)?{coordinates.push(json!({"x":scalar(&c,1)? as i32,"y":scalar(&c,2)? as i32}));}texts.push(json!({"text":text(&row,1)?,"confidence":scalar(&row,2)?,"coordinates":coordinates}));}Ok(json!({"texts":texts,"language":text(&f,2)?}))})().map_err(business_error);
    }
    if name == "get_group_shut_list" {
        let snapshot = manager
            .roster(r, Kind::Members(id(p, "group_id")? as u32), false, None)
            .await
            .map_err(from_error)?;
        let Snapshot::Members { members, .. } = &*snapshot else {
            unreachable!()
        };
        let now = core::clock_micros().map_err(from_error)? / 1_000_000;
        return Ok(json!(members.iter().filter(|m|u64::from(m.shut_up_timestamp)>now).map(|m|json!({"user_id":m.user_id,"nickname":m.nickname,"shut_up_time":m.shut_up_timestamp})).collect::<Vec<_>>()));
    }
    if matches!(name, "get_rkey" | "get_rkey_server") {
        let body = [
            b(
                1,
                [
                    b(1, [u(1, 1), u(2, 202)].concat()),
                    b(2, [u(101, 2), u(102, 1), u(200, 0)].concat()),
                    b(3, u(1, 2)),
                ]
                .concat(),
            ),
            b(4, [u(1, 10), u(1, 20), u(1, 2)].concat()),
        ]
        .concat();
        let f = oidb_form(app, r, (0x9067, 202), body, true, true).await?;
        return (|| -> core::Result<Value> {
            success(&nested(&f, 1)?, 2)?;
            let mut result = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for row in rows(&nested(&f, 4)?, 1)? {
                let typ = scalar(&row, 5)?;
                let key = text(&row, 1)?;
                let ttl = scalar(&row, 2)?;
                let created = scalar(&row, 4)?;
                core::check(
                    !key.is_empty() && key.len() <= 16384 && seen.insert(typ),
                    "RKEY_FORMAT",
                )?;
                core::check(ttl <= 9007199254740991, "RKEY_TTL_INVALID")?;
                result.push(json!({"rkey":key,"type":typ,"ttl":ttl,"create_time":created}));
            }
            core::check(!result.is_empty(), "RKEY_MISSING")?;
            if name == "get_rkey" {
                return Ok(json!(result));
            }
            let mut server = json!({"name":"Tong"});
            let mut ttl = None;
            for row in result {
                let key = match row["type"].as_u64() {
                    Some(10) => "private_rkey",
                    Some(20) => "group_rkey",
                    _ => continue,
                };
                server[key] = row["rkey"].clone();
                let t = row["ttl"].as_u64().unwrap();
                if t > 0 {
                    ttl = Some(ttl.map_or(t, |n: u64| n.min(t)));
                }
            }
            core::check(
                server.get("private_rkey").is_some() || server.get("group_rkey").is_some(),
                "RKEY_MISSING",
            )?;
            server["expired_time"] = json!(core::clock_micros()? / 1_000_000 + ttl.unwrap_or(0));
            Ok(server)
        })()
        .map_err(business_error);
    }
    if matches!(
        name,
        "fetch_sys_faces" | "fetch_face_entity" | "search_sys_faces" | "fetch_super_face_id"
    ) {
        return faces(app, r, name, p).await;
    }
    if name == "get_unidirectional_friend_list" {
        let body = [
            u(2, 0),
            b(
                3,
                json!({"uint64_uin":r.uin,"uint64_top":0,"uint32_req_num":99,"bytes_cookies":""})
                    .to_string(),
            ),
        ]
        .concat();
        let rsp = account
            .request("MQUpdateSvc_com_qq_ti.web.OidbSvc.0xe17_0".into(), body)
            .await
            .map_err(request_error)?;
        return (|| -> core::Result<Value> {
            let f = codec::decode(&rsp.body, 256)?;
            success(&f, 3)?;
            let v: Value = serde_json::from_str(&text(&f, 4)?).map_err(|_| Error {
                code: "BUSINESS_JSON",
            })?;
            core::check(
                v["ActionStatus"] == "OK" && v["ErrorCode"] == 0,
                "BUSINESS_REJECTED",
            )?;
            let rows = required(v["rpt_block_list"].as_array(), "BUSINESS_BODY_MISSING")?;
            core::check(
                rows.len() <= 99 && rows.iter().all(Value::is_object),
                "BUSINESS_FORMAT",
            )?;
            Ok(json!(rows))
        })()
        .map_err(business_error);
    }
    if name == "get_group_share_link" {
        group_admin::word(p, "src_id", Some(73))?;
        let body = [
            u(1, 2),
            b(
                12,
                [
                    u(1, id(p, "group_id")? as u64),
                    b(3, string(p, "additional_param", Some(""))?),
                    u(4, boolean(p, "need_short_url", true)?.into()),
                ]
                .concat(),
            ),
        ]
        .concat();
        let f = oidb_form(app, r, (0x9060, 3), body, true, true).await?;
        return (|| -> core::Result<Value> {
            let url = text(&nested(&f, 12)?, 1)?;
            core::check(!url.trim().is_empty(), "SHARE_LINK_MISSING")?;
            Ok(json!({"url":url}))
        })()
        .map_err(business_error);
    }
    if name == "nc_get_user_status" {
        let user = id(p, "user_id")? as u64;
        let f = oidb_form(
            app,
            r,
            (0xfe1, 2),
            [u(1, user), b(3, u(1, 27372))].concat(),
            true,
            true,
        )
        .await?;
        return (|| -> core::Result<Value> {
            let f = nested(&f, 1)?;
            for tag in [1, 3] {
                core::check(
                    codec::scalar(&f, tag)?.is_none_or(|n| n == user),
                    "PROFILE_IDENTITY_MISMATCH",
                )?;
            }
            let properties = rows(&nested(&f, 2)?, 1)?;
            let matches = properties
                .iter()
                .filter(|f| scalar(f, 1) == Ok(27372))
                .collect::<Vec<_>>();
            core::check(matches.len() == 1, "USER_STATUS_MISSING")?;
            let value = required(codec::scalar(matches[0], 2)?, "USER_STATUS_MISSING")?;
            Ok(if value <= 10 {
                json!({"status":value*10,"ext_status":0})
            } else {
                json!({"status":10,"ext_status":(value&0xff00)+((value>>16)&0xff)})
            })
        })()
        .map_err(business_error);
    }
    if name == "set_doubt_friends_add_request" {
        let flag = string(p, "flag", None)?;
        if !flag.starts_with("u_")
            || flag.len() < 3
            || flag.len() > 128
            || !flag
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        {
            return Err(bad());
        }
        let approve = boolean(p, "approve", true)?;
        let (cmd, body, form) = if approve {
            (
                (0xd72, 0),
                [
                    b(1, account.own_uid().map_err(from_error)?),
                    b(2, flag),
                    u(3, 0),
                    b(4, []),
                ]
                .concat(),
                false,
            )
        } else {
            ((0xd69, 0), [u(1, 3), b(3, b(1, flag))].concat(), true)
        };
        oidb_form(app, r, cmd, body, false, form).await?;
        return Ok(Value::Null);
    }
    if name == "get_doubt_friends_add_request" {
        let count = group_admin::word(p, "count", Some(50))?;
        if count > 100 {
            return Err(failed(100, "REQUEST_COUNT_LIMIT"));
        }
        let f = oidb_form(
            app,
            r,
            (0xd69, 0),
            [u(1, 1), b(2, [u(1, count), b(2, [])].concat())].concat(),
            true,
            true,
        )
        .await?;
        return (|| -> core::Result<Value> {
            core::check(codec::scalar(&f,1)?.is_none_or(|n|n==1),"REQUEST_OPERATION_MISMATCH")?;let items=rows(&nested(&f,2)?,1)?;
            core::check(items.len()<=100,"REQUEST_COUNT_LIMIT")?;
            items.iter().map(|f|{
                let (uid,user)=match codec::unique(f,1)? {Some(Wire::UInt(n)) if *n>0&&*n<=u32::MAX.into()=>(String::new(),*n),Some(Wire::Bytes(v))=>(String::from_utf8(v.clone()).map_err(|_|Error{code:"BUSINESS_UTF8"})?,0),_=>return Err(Error{code:"REQUEST_IDENTITY_MISSING"})};
                let group=scalar(f,9)?;
                Ok(json!({"uid":uid,"user_id":user,"nick":text(f,2)?,"msg":text(f,5)?,"source":text(f,6)?,"reason":text(f,7)?,"reqTime":scalar(f,8)?,"group_code":if group==0{String::new()}else{group.to_string()}}))
            }).collect::<core::Result<Vec<_>>>().map(|v|json!(v))
        })().map_err(business_error);
    }
    Err(failed(100, "ACTION_BACKEND_UNAVAILABLE"))
}
pub(super) use super::reactions::execute as reactions;
fn face(f: &[Field]) -> core::Result<Value> {
    let sid = text(f, 1)?;
    core::check(!sid.is_empty(), "FACE_ID_MISSING")?;
    let aliases = f
        .iter()
        .filter(|f| f.number == 9)
        .map(|f| match &f.value {
            Wire::Bytes(v) => String::from_utf8(v.clone()).map_err(|_| Error {
                code: "BUSINESS_UTF8",
            }),
            _ => Err(Error {
                code: "BUSINESS_FORMAT",
            }),
        })
        .collect::<core::Result<Vec<_>>>()?;
    let mut result = json!({"q_sid":sid,"q_des":text(f,2)?,"em_code":text(f,3)?,"emoji_name_alias":aliases,"url":if codec::blob(f,8)?.is_some(){Some(text(&nested(f,8)?,1)?)}else{None},"is_super":scalar(f,5)?>0});
    for (key, tag) in [
        ("q_cid", 4),
        ("ani_sticker_type", 5),
        ("ani_sticker_pack_id", 6),
        ("ani_sticker_id", 7),
        ("ani_sticker_width", 13),
        ("ani_sticker_height", 14),
    ] {
        result[key] = json!(codec::scalar(f, tag)?.map(|n| n as i32));
    }
    Ok(result)
}
async fn faces(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    boolean(p, "refresh", false)?;
    let query = if name == "search_sys_faces" {
        let q = string(p, "query", None)?.trim().to_lowercase();
        if q.is_empty() {
            return Err(bad());
        }
        Some(q)
    } else {
        None
    };
    let id = if matches!(name, "fetch_face_entity" | "fetch_super_face_id") {
        Some(group_admin::word(p, "face_id", None)?.to_string())
    } else {
        None
    };
    let f = operations::oidb(
        app,
        r,
        0x9154,
        1,
        [u(1, 0), u(2, 7), u(3, 0)].concat(),
        true,
    )
    .await?;
    let packs=(||->core::Result<Vec<Value>>{
        let mut packs=Vec::new();
        for tag in [2,3,4] { if codec::blob(&f,tag)?.is_none(){continue;}for pack in rows(&nested(&f,tag)?,1)? {
            let name=text(&pack,1)?;
            let emojis=rows(&pack,2)?.iter().map(|e|face(e)).collect::<core::Result<Vec<_>>>()?;
            packs.push(json!({"pack_name":if tag==4&&name.is_empty(){"MagicFace".into()}else{name},"emojis":emojis}));
        }}
        Ok(packs)
    })().map_err(business_error)?;
    if let Some(id) = id {
        let mut found = packs
            .iter()
            .flat_map(|p| p["emojis"].as_array().unwrap())
            .find(|e| e["q_sid"] == id)
            .cloned();
        if found.is_none() {
            let f = operations::oidb(app, r, 0x9155, 1, b(1, &id), true).await?;
            if codec::blob(&f, 1).map_err(business_error)?.is_some() {
                let entry =
                    face(&nested(&f, 1).map_err(business_error)?).map_err(business_error)?;
                if entry["q_sid"] != id {
                    return Err(business_error(Error {
                        code: "FACE_ID_MISMATCH",
                    }));
                }
                found = Some(entry);
            }
        }
        return Ok(if name == "fetch_super_face_id" {
            json!({"is_super":found.as_ref().is_some_and(|f|f["is_super"]==true)})
        } else {
            found.unwrap_or(Value::Null)
        });
    }
    if let Some(q) = query {
        let mut found = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for pack in &packs {
            let group = pack["pack_name"]
                .as_str()
                .unwrap()
                .to_lowercase()
                .contains(&q);
            for face in pack["emojis"].as_array().unwrap() {
                let matched = group
                    || ["q_sid", "q_des", "em_code"]
                        .iter()
                        .any(|k| face[k].as_str().unwrap().to_lowercase().contains(&q))
                    || face["emoji_name_alias"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|v| v.as_str().unwrap().to_lowercase().contains(&q));
                if matched && seen.insert(face["q_sid"].as_str().unwrap().to_owned()) {
                    found.push(face.clone());
                }
            }
        }
        return Ok(json!({"faces":found}));
    }
    Ok(json!({"packs":packs}))
}
