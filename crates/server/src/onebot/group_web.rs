//! Group web actions share the account-owned Cookie/SSO channel.
use super::*;
use web::{Session, error, fetch, list, nonempty, param, string, uint};
fn token(s: &Session, skey: bool) -> Result<String, Value> {
    s.token(skey).map(|n| n.to_string()).map_err(from_error)
}
fn success(v: &Value, k: &str) -> Result<(), Value> {
    core::web::success(v, &[k]).map_err(error)
}
fn collection(v: Option<&Value>) -> Result<Vec<&Value>, Value> {
    match v {
        None => Ok(vec![]),
        Some(Value::Array(a)) => Ok(a.iter().collect()),
        Some(Value::Object(m)) => Ok(m.values().collect()),
        _ => Err(error(Error { code: "WEB_FORMAT" })),
    }
}
fn picture_url(id: &str) -> Result<String, Value> {
    if id.trim().is_empty() || id.chars().any(|c| c.is_whitespace() || "/?#".contains(c)) {
        return Err(error(Error {
            code: "NOTICE_IMAGE_FORMAT",
        }));
    }
    let mut url = reqwest::Url::parse("https://gdynamic.qpic.cn/gdynamic/").unwrap();
    url.path_segments_mut()
        .unwrap()
        .pop_if_empty()
        .push(id)
        .push("0");
    Ok(url.to_string())
}
fn notices(v: &Value) -> Result<Value, Value> {
    let mut rows = Vec::new();
    for (key, new) in [("feeds", false), ("inst", true)] {
        for item in collection(v.get(key))? {
            let fid = nonempty(&item["fid"])?;
            let mut images = Vec::new();
            for pic in list(&item["msg"]["pics"], true)? {
                let id = nonempty(&pic["id"])?;
                images.push(json!({"id":id,"url":picture_url(id)?,"width":uint(&pic["w"])?,"height":uint(&pic["h"])?}));
            }
            let settings = item.get("settings").ok_or_else(|| {
                error(Error {
                    code: "NOTICE_SETTINGS_MISSING",
                })
            })?;
            let kind = uint(item.get("type").unwrap_or(&json!(if new { 20 } else { 1 })))?;
            let row = json!({"notice_id":fid,"sender_id":uint(&item["u"])?,"publish_time":uint(&item["pubt"])?,"message":{"text":string(&item["msg"]["text"])?,"image":images,"images":images},"settings":settings,"read_num":uint(&item["read_num"])?,"type":kind,"pinned":uint(item.get("pinned").unwrap_or(&json!(0)))?,"send_to_new_members":new||kind==20});
            if let Some(i) = rows.iter().position(|v: &Value| v["notice_id"] == fid) {
                if new {
                    rows[i] = row;
                }
            } else {
                rows.push(row);
            }
        }
    }
    Ok(json!(rows))
}
fn binary(p: &Value, k: &str, default: i64) -> Result<i64, Value> {
    let n = number(p, k, Some(default))?;
    if [0, 1].contains(&n) {
        Ok(n)
    } else {
        Err(bad())
    }
}
/// Current official mannounce client uses next_index when nonzero, otherwise
/// -1 minus the count of ordinary feeds already read. sta + nonnegative
/// next_index is terminal. It requests instructions (ni=1) only on page one.
async fn notice_list(s: &Session, r: &Record, group: i64, p: &Value) -> Result<Value, Value> {
    let count = number(p, "count", Some(20))?;
    if !(1..=50).contains(&count) {
        return Err(bad());
    }
    let paged = boolean(p, "paged", false)? || p.get("cursor").is_some();
    let scope = json!({"group":group,"count":count});
    let resumed = pagination::read(r, "_get_group_notice", &scope, p)?;
    let mut offset = 0u64;
    let mut index = -1i64;
    if let Some(position) = resumed {
        offset = position["offset"]
            .as_u64()
            .filter(|n| *n < i32::MAX as u64)
            .ok_or_else(bad)?;
        index = position["index"]
            .as_i64()
            .filter(|n| *n < 0 && *n >= i32::MIN as i64)
            .ok_or_else(bad)?;
    }
    let mut visited = std::collections::HashSet::new();
    let mut output: Vec<Value> = Vec::new();
    for page in 0..20 {
        if !visited.insert(index) {
            return Err(failed(100, "NOTICE_CURSOR_STALLED"));
        }
        let mut params = vec![
            ("qid", group.to_string()),
            ("bkn", token(s, true)?),
            ("ft", "23".into()),
            ("s", index.to_string()),
            ("n", count.to_string()),
            ("i", "1".into()),
        ];
        if offset == 0 {
            params.push(("ni", "1".into()));
        }
        let v = fetch(
            s,
            &format!(
                "https://web.qun.qq.com/cgi-bin/announce/list_announce?bkn={}",
                token(s, false)?
            ),
            &params,
            true,
        )
        .await?;
        success(&v, "ec")?;
        if v.get("feeds").is_none() && v.get("inst").is_none() {
            return Err(failed(100, "NOTICE_LIST_MISSING"));
        }
        let feeds = collection(v.get("feeds"))?;
        let next = v
            .get("next_index")
            .map(|v| {
                integer(v)
                    .filter(|n| (i32::MIN as i64..=i32::MAX as i64).contains(n))
                    .ok_or_else(|| failed(100, "NOTICE_CURSOR_FORMAT"))
            })
            .transpose()?;
        let terminal = match v.get("sta") {
            None => false,
            Some(v) if v == true || v == 1 || v == "1" => next.is_some_and(|n| n >= 0),
            Some(v) if v == false || v == 0 || v == "0" => false,
            _ => return Err(failed(100, "NOTICE_CURSOR_FORMAT")),
        };
        for row in notices(&v)?.as_array().unwrap() {
            if let Some(existing) = output
                .iter_mut()
                .find(|item| item["notice_id"] == row["notice_id"])
            {
                if existing["send_to_new_members"] != true {
                    *existing = row.clone();
                }
            } else {
                output.push(row.clone());
            }
        }
        if terminal || feeds.is_empty() {
            return Ok(if paged {
                json!({"notices":output,"has_more":false,"next_cursor":null})
            } else {
                json!(output)
            });
        }
        offset = offset
            .checked_add(feeds.len() as u64)
            .filter(|n| *n < i32::MAX as u64)
            .ok_or_else(|| failed(100, "NOTICE_CURSOR_LIMIT"))?;
        index = match next {
            Some(n) if n != 0 => n,
            _ => -1 - offset as i64,
        };
        if index >= 0 || visited.contains(&index) {
            return Err(failed(100, "NOTICE_CURSOR_STALLED"));
        }
        let cursor = pagination::next(
            r,
            "_get_group_notice",
            scope.clone(),
            json!({"offset":offset,"index":index}),
        );
        if paged {
            return Ok(json!({"notices":output,"has_more":true,"next_cursor":cursor}));
        }
        if page == 19 {
            let mut error = failed(100, "NOTICE_LIST_CONTINUE");
            error["data"] = json!({"notices":output,"has_more":true,"next_cursor":cursor});
            return Err(error);
        }
    }
    unreachable!()
}
pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    let group = id(p, "group_id")?;
    let mut body = vec![("qid", group.to_string())];
    let mut kind = 1;
    if name == "_send_group_notice" {
        param(p, "content")?;
        kind = number(
            p,
            "type",
            Some(if boolean(p, "send_to_new_members", false)? {
                20
            } else {
                1
            }),
        )?;
        if ![1, 20].contains(&kind)
            || p.get("send_to_new_members")
                .is_some_and(|_| boolean(p, "send_to_new_members", false).ok() != Some(kind == 20))
        {
            return Err(bad());
        }
        body.extend([("text",param(p,"content")?.into()),("type",kind.to_string()),("pinned",binary(p,"pinned",0)?.to_string()),("settings",json!({"is_show_edit_card":binary(p,"is_show_edit_card",1)?,"tip_window_type":binary(p,"tip_window_type",1)?,"confirm_required":binary(p,"confirm_required",1)?}).to_string())]);
        operations::string(p, "image", Some(""))?;
    }
    if name == "_del_group_notice" {
        let fid = operations::string(p, "fid", Some(""))?;
        body.push((
            "fid",
            if fid.is_empty() {
                param(p, "notice_id")?
            } else {
                fid
            }
            .into(),
        ));
    }
    let honor = if name == "get_group_honor_info" {
        let t = operations::string(p, "type", Some("all"))?;
        if ![
            "all",
            "talkative",
            "performer",
            "legend",
            "strong_newbie",
            "emotion",
        ]
        .contains(&t)
        {
            return Err(bad());
        }
        t
    } else {
        ""
    };
    if name == "get_essence_msg_list" {
        pagination::read(r, name, &json!({"group":group}), p)?;
    }
    if name == "_get_group_notice" {
        let count = number(p, "count", Some(20))?;
        if !(1..=50).contains(&count) {
            return Err(bad());
        }
        pagination::read(r, name, &json!({"group":group,"count":count}), p)?;
    }
    let s = web::session(app, r, "qun.qq.com").await?;
    if name == "_get_group_notice" {
        return notice_list(&s, r, group, p).await;
    }
    if name == "get_essence_msg_list" {
        return essence(app, r, &s, group, p).await;
    }
    if name == "get_group_honor_info" {
        let mut result = json!({"group_id":group,"current_talkative":null,"talkative_list":[],"performer_list":[],"legend_list":[],"emotion_list":[],"strong_newbie_list":[]});
        for (name, typ, endpoint, field) in [
            ("talkative", 1, "honor_talkative", "talkative_list"),
            ("performer", 2, "honor_continuous", "continuous_list"),
            ("legend", 3, "honor_continuous", "continuous_list"),
            ("strong_newbie", 5, "honor_continuous", "continuous_list"),
            ("emotion", 6, "honor_emotion", "emotion_list"),
        ] {
            if honor != "all" && honor != name {
                continue;
            }
            let mut params = vec![
                ("gc", group.to_string()),
                ("num", "3000".into()),
                ("bkn", token(&s, true)?),
            ];
            if endpoint == "honor_continuous" {
                params.push(("continuous_type", typ.to_string()));
            }
            let v = fetch(
                &s,
                &format!("https://qun.qq.com/cgi-bin/qunapp/{endpoint}"),
                &params,
                false,
            )
            .await?;
            success(&v, "retcode")?;
            let rows = list(&v["data"][field], false)?;
            let total = v["data"].get(if typ == 1 {
                "talkative_amount"
            } else {
                "total"
            });
            if total
                .map(uint)
                .transpose()?
                .is_some_and(|n| n > rows.len() as u64)
            {
                return Err(error(Error {
                    code: "HONOR_PAGE_LIMIT",
                }));
            }
            result[format!("{name}_list")] = json!(
                rows.iter()
                    .map(|row| honor_item(row, typ))
                    .collect::<Result<Vec<_>, _>>()?
            );
            if typ == 1 && !v["data"]["current_talkative"].is_null() {
                let item = &v["data"]["current_talkative"];
                let mut current = honor_item(item, 0)?;
                current["day_count"] = json!(uint(&item["day_count"])?);
                result["current_talkative"] = current;
            }
        }
        return Ok(result);
    }
    if name == "get_group_signed_list" {
        let date = time::OffsetDateTime::now_utc()
            .to_offset(time::UtcOffset::from_hms(8, 0, 0).unwrap())
            .date();
        let day = format!(
            "{:04}{:02}{:02}",
            date.year(),
            u8::from(date.month()),
            date.day()
        );
        let mut rows = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut total = None;
        for _ in 0..100 {
            let offset = rows.len();
            let text=s.request(reqwest::Method::POST,&format!("https://qun.qq.com/v2/signin/trpc/GetDaySignedList?g_tk={}",token(&s,false)?),Some(json!({"dayYmd":day,"offset":offset,"limit":100,"uid":r.uin,"groupId":group.to_string()}).to_string()),"application/json",&[]).await.map_err(request_error)?;
            let v = core::web::jsonp(&text).map_err(error)?;
            core::web::success(&v, &["retCode", "funcCode"]).map_err(error)?;
            if let Some(code) = v["response"]["ret"].get("code")
                && code != 0
                && code != "0"
                && code != "Succ"
            {
                return Err(error(Error {
                    code: "WEB_BUSINESS_REJECTED",
                }));
            }
            let pages = list(&v["response"]["page"], false)?;
            if pages.is_empty() {
                return Err(failed(100, "SIGNIN_PAGE_MISSING"));
            }
            for page in pages {
                let count = uint(&page["total"])?;
                if count > 10000 || total.is_some_and(|n| n != count) {
                    return Err(failed(100, "SIGNIN_TOTAL_CHANGED_OR_LIMIT"));
                }
                total = Some(count);
                if uint(&page["offset"])? != rows.len() as u64 {
                    return Err(failed(100, "SIGNIN_OFFSET_MISMATCH"));
                }
                let items = list(&page["infos"], true)?;
                if items.len() > 100 {
                    return Err(failed(100, "SIGNIN_PAGE_LIMIT"));
                }
                for item in items {
                    let user = uint(&item["uid"])?;
                    let rank = uint(&item["signInRank"])?;
                    if user == 0 || user > u32::MAX.into() || rank == 0 || !seen.insert(user) {
                        return Err(failed(100, "SIGNIN_IDENTITY_INVALID"));
                    }
                    rows.push(json!({"user_id":user,"nick":string(&item["uidGroupNick"])?,"time":uint(&item["signedTimeStamp"])?,"rank":(rank as f64-1.0)/2.0+1.0}));
                }
            }
            if total == Some(rows.len() as u64) {
                return Ok(json!(rows));
            }
            if rows.len() == offset || total.is_some_and(|n| n < rows.len() as u64) {
                return Err(failed(100, "SIGNIN_PAGE_STALLED"));
            }
        }
        return Err(failed(100, "SIGNIN_PAGE_LIMIT"));
    }
    body.push(("bkn", token(&s, true)?));
    let endpoint = match name {
        "_del_group_notice" => "del_feed",
        "_send_group_notice" => {
            let image = operations::string(p, "image", Some(""))?;
            if !image.is_empty() {
                let image = media::load_image(app, r, image).await?;
                let metadata = core::media::image(&image).map_err(from_error)?;
                let mime = match metadata.format {
                    1001 => "image/png",
                    1002 => "image/webp",
                    1005 => "image/bmp",
                    1006 => "image/tiff",
                    2000 => "image/gif",
                    _ => "image/jpeg",
                };
                let boundary = format!("tong{}", Uuid::new_v4().simple());
                let mut bytes = Vec::new();
                for (key, value) in [
                    ("bkn", token(&s, true)?),
                    ("source", "troopNotice".into()),
                    ("m", "0".into()),
                ] {
                    bytes.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{key}\"\r\n\r\n{value}\r\n").as_bytes());
                }
                bytes.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"pic_up\"; filename=\"{}\"\r\nContent-Type: {mime}\r\n\r\n", metadata.name).as_bytes());
                bytes.extend_from_slice(&image);
                bytes.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
                let text = s
                    .request_bytes(
                        reqwest::Method::POST,
                        "https://web.qun.qq.com/cgi-bin/announce/upload_img",
                        Some(bytes),
                        &format!("multipart/form-data; boundary={boundary}"),
                        &[],
                    )
                    .await
                    .map_err(request_error)?;
                let v = core::web::jsonp(&text).map_err(error)?;
                success(&v, "ec")?;
                let metadata: Value = serde_json::from_str(
                    &nonempty(&v["id"])?.replace("&quot;", "\""),
                )
                .map_err(|_| {
                    error(Error {
                        code: "NOTICE_IMAGE_FORMAT",
                    })
                })?;
                let id = nonempty(&metadata["id"])?;
                picture_url(id)?;
                let w = uint(&metadata["w"])?;
                let h = uint(&metadata["h"])?;
                if w == 0 || h == 0 {
                    return Err(error(Error {
                        code: "NOTICE_IMAGE_FORMAT",
                    }));
                }
                body.extend([
                    ("pic", id.into()),
                    ("imgWidth", w.to_string()),
                    ("imgHeight", h.to_string()),
                ]);
            }
            if kind == 20 {
                "add_qun_instruction"
            } else {
                "add_qun_notice"
            }
        }
        _ => return Err(failed(100, "ACTION_BACKEND_UNAVAILABLE")),
    };
    let v = fetch(
        &s,
        &format!(
            "https://web.qun.qq.com/cgi-bin/announce/{endpoint}?bkn={}",
            token(&s, false)?
        ),
        &body,
        true,
    )
    .await?;
    success(&v, "ec")?;
    Ok(Value::Null)
}
fn honor_item(v: &Value, typ: u8) -> Result<Value, Value> {
    let uid = uint(&v["uin"])?;
    if uid == 0 || uid > u32::MAX as u64 {
        return Err(error(Error {
            code: "HONOR_IDENTITY_INVALID",
        }));
    }
    let days = uint(
        v.get(if typ == 1 {
            "day_count_history"
        } else {
            "day_count"
        })
        .unwrap_or(&json!(0)),
    )?;
    let description = match typ {
        1 => format!("累计获得龙王 {days} 天"),
        2 | 3 => format!("连续发送消息 {days} 天"),
        5 => format!("入群后连续发送消息 {days} 天"),
        6 => format!("连续发送表情包 {days} 天"),
        _ => String::new(),
    };
    let avatar = string(v.get("avatar").unwrap_or(&json!("")))?.to_owned();
    let avatar = if avatar.is_empty() {
        avatar
    } else {
        format!(
            "{avatar}{}",
            uint(v.get("avatar_size").unwrap_or(&json!(140)))?
        )
    };
    Ok(
        json!({"user_id":uid,"nickname":string(v.get("nick").unwrap_or(&json!("")))?,"avatar":avatar,"description":description}),
    )
}
fn content(v: &Value) -> Result<Value, Value> {
    let typ = uint(&v["msg_type"])?;
    Ok(match typ {
        1 => json!({"type":"text","data":{"text":string(&v["text"])?}}),
        2 => json!({"type":"face","data":{"id":uint(&v["face_index"])?.to_string()}}),
        3 => json!({"type":"image","data":{"file":"","url":nonempty(&v["image_url"])?}}),
        4 => {
            let name = nonempty(&v["file_name"])?;
            let id = nonempty(&v["file_id"])?;
            let size = uint(&v["file_size"])?;
            json!({"type":"file","data":{"file":name,"name":name,"file_id":id,"id":id,"file_size":size,"size":size,"busid":uint(&v["file_bus_id"])?}})
        }
        _ => {
            let mut parts = Vec::new();
            for key in [
                "share_brief",
                "share_title",
                "share_summary",
                "text",
                "share_url",
            ] {
                if let Some(t) = v[key].as_str().filter(|s| !s.is_empty())
                    && !parts.contains(&t)
                {
                    parts.push(t);
                }
            }
            json!({"type":"text","data":{"text":if parts.is_empty(){format!("[essence type {typ}]")}else{parts.join("\n")}}})
        }
    })
}
async fn essence(
    app: &App,
    r: &Record,
    s: &Session,
    group: i64,
    p: &Value,
) -> Result<Value, Value> {
    let scope = json!({"group":group});
    let paged = boolean(p, "paged", false)? || p.get("cursor").is_some();
    let start = pagination::read(r, "get_essence_msg_list", &scope, p)?
        .map(|v| {
            v.as_u64()
                .filter(|n| *n <= u32::MAX as u64 - 20)
                .ok_or_else(bad)
        })
        .transpose()?
        .unwrap_or(0);
    let pages = if paged { 1 } else { 20 };
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut ended = false;
    for page in start..start + pages {
        let v = fetch(
            s,
            "https://qun.qq.com/cgi-bin/group_digest/digest_list",
            &[
                ("bkn", token(s, false)?),
                ("page_start", page.to_string()),
                ("page_limit", "50".into()),
                ("group_code", group.to_string()),
            ],
            false,
        )
        .await?;
        success(&v, "retcode")?;
        let end = v["data"]["is_end"].as_bool().ok_or_else(|| {
            error(Error {
                code: "ESSENCE_PAGE_FORMAT",
            })
        })?;
        for item in list(&v["data"]["msg_list"], end)?
            .iter()
            .filter(|v| !v.is_null())
        {
            let seq = uint(&item["msg_seq"])?;
            let random = uint(&item["msg_random"])?;
            if uint(&item["group_code"])? != group as u64
                || seq == 0
                || seq > u32::MAX.into()
                || random > u32::MAX.into()
                || !seen.insert((seq, random))
            {
                return Err(error(Error {
                    code: "ESSENCE_IDENTITY_MISMATCH",
                }));
            }
            let content = list(&item["msg_content"], false)?
                .iter()
                .map(content)
                .collect::<Result<Vec<_>, _>>()?;
            out.push(json!({"msg_seq":seq,"msg_random":random,"sender_id":uint(&item["sender_uin"])?,"sender_nick":string(&item["sender_nick"])?,"sender_time":uint(&item["sender_time"])?,"operator_id":uint(&item["add_digest_uin"])?,"operator_nick":string(&item["add_digest_nick"])?,"operator_time":uint(&item["add_digest_time"])?,"content":content}));
        }
        if end {
            ended = true;
            break;
        }
    }
    let root = app.manager.as_ref().unwrap().root_for(r);
    for row in &mut out {
        let sender = essence_sender(app, r, group as u32, row).await;
        let event = json!({"post_type":"message","message_type":"group","sub_type":"normal","self_id":r.uin.parse::<u64>().map_err(|_|bad())?,"user_id":row["sender_id"],"sender":sender,"group_id":group,"time":row["sender_time"],"message_seq":row["msg_seq"],"message_random":row["msg_random"],"message":row["content"],"raw_message":raw_output(row["content"].as_array().unwrap()),"font":0,"anonymous":null});
        let key = format!(
            "digest:{group}:{}:{}:{}",
            row["msg_seq"], row["msg_random"], row["sender_time"]
        );
        let saved = messages::digest_message(&root, &key, event, group).map_err(from_error)?;
        row["message_id"] = saved["message_id"].clone();
    }
    let next = if ended {
        Value::Null
    } else {
        pagination::next(r, "get_essence_msg_list", scope, json!(start + pages))
    };
    if paged {
        Ok(json!({"messages":out,"has_more":!ended,"next_cursor":next}))
    } else if ended {
        Ok(json!(out))
    } else {
        let mut result = failed(100, "ESSENCE_LIST_CONTINUE");
        result["data"] = json!({"messages":out,"next_cursor":next});
        Err(result)
    }
}

/// Essence rows name only the sender nickname. Complete the OneBot 11 group
/// `sender` shape from the member roster when it is available, keeping the web
/// row as the fallback instead of inventing a membership role.
async fn essence_sender(app: &App, r: &Record, group: u32, row: &Value) -> Value {
    let mut sender = json!({"user_id":row["sender_id"],"nickname":row["sender_nick"],"card":""});
    let Some(user) = row["sender_id"].as_u64() else {
        return sender;
    };
    let Ok(user) = u32::try_from(user) else {
        return sender;
    };
    let Some(manager) = app.manager.as_ref() else {
        return sender;
    };
    let Some(identity) = super::member_identity(manager, r, group, user).await else {
        return sender;
    };
    if !identity.nickname.is_empty() {
        sender["nickname"] = identity.nickname.into();
    }
    sender["card"] = identity.card.into();
    sender["role"] = identity.role.into();
    sender
}
