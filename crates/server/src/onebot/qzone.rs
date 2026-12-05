//! Personal Qzone CGI actions, using the same account-owned web session as RPC actions.
use super::*;
mod image_batch;
mod rights_update;
mod writing;
use base64::Engine;
use web::{Session, error, fetch, list, nonempty, param, string, success, uint, value_id};
pub(super) fn cgi(domain: &str, path: &str) -> String {
    format!("https://h5.qzone.qq.com/proxy/domain/{domain}/cgi-bin/{path}")
}
fn tok(s: &Session) -> Result<String, Value> {
    s.token(false).map(|n| n.to_string()).map_err(from_error)
}
async fn post(s: &Session, domain: &str, path: &str, p: &[(&str, String)]) -> Result<Value, Value> {
    let v = fetch(
        s,
        &format!("{}?g_tk={}", cgi(domain, path), tok(s)?),
        p,
        true,
    )
    .await?;
    success(&v)?;
    Ok(v)
}
fn page(p: &Value, key: &str, default: i64, min: i64, max: i64) -> Result<String, Value> {
    let n = number(p, key, Some(default))?;
    if !(min..=max).contains(&n) {
        Err(bad())
    } else {
        Ok(n.to_string())
    }
}
fn target(r: &Record, p: &Value) -> Result<String, Value> {
    if p.get("target_uin").is_some() {
        Ok(id(p, "target_uin")?.to_string())
    } else {
        Ok(r.uin.clone())
    }
}
fn rights(p: &Value) -> Result<(String, String), Value> {
    let n = number(p, "ugc_right", Some(1))?;
    if ![1, 4, 16, 64, 128].contains(&n) {
        return Err(bad());
    }
    let mut targets = Vec::new();
    if let Some(v) = p.get("target_uins") {
        for v in v.as_array().ok_or_else(bad)? {
            let n = integer(v)
                .filter(|n| *n > 0 && *n <= u32::MAX as i64)
                .ok_or_else(bad)?;
            if !targets.contains(&n) {
                targets.push(n);
            }
        }
    }
    if [16, 128].contains(&n) && targets.is_empty() {
        return Err(bad());
    }
    Ok((
        n.to_string(),
        if [16, 128].contains(&n) {
            targets
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("|")
        } else {
            String::new()
        },
    ))
}
pub(super) async fn detail(
    s: &Session,
    target: &str,
    tid: &str,
    p: &Value,
) -> Result<Value, Value> {
    let v = fetch(
        s,
        &cgi("taotao.qq.com", "emotion_cgi_msgdetail_v6"),
        &[
            ("uin", target.into()),
            ("tid", tid.into()),
            ("t1_source", "1".into()),
            ("not_trunc_con", "1".into()),
            ("need_right", "1".into()),
            ("not_adapt_outpic", "1".into()),
            ("g_tk", tok(s)?),
            ("pos", page(p, "pos", 0, 0, u32::MAX.into())?),
            ("num", page(p, "num", 20, 1, 100)?),
        ],
        false,
    )
    .await?;
    success(&v)?;
    if nonempty(&v["tid"])? != tid
        || v.get("uin")
            .is_some_and(|u| uint(u).ok().map(|u| u.to_string()).as_deref() != Some(target))
    {
        return Err(error(Error {
            code: "QZONE_POST_MISMATCH",
        }));
    }
    Ok(v)
}
fn comment(v: &Value) -> Result<Value, Value> {
    Ok(
        json!({"comment_id":value_id(&v["tid"])?,"uin":uint(&v["uin"])?,"name":string(&v["name"])?,"time":uint(&v["create_time"])?,"content":string(&v["content"])?}),
    )
}
fn map_detail(v: &Value) -> Result<Value, Value> {
    let mut comments = Vec::new();
    for c in list(&v["commentlist"], true)? {
        let mut row = comment(c)?;
        let mut replies = Vec::new();
        for r in list(&c["list_3"], true)? {
            let mut r = comment(r)?;
            r["parent_comment_id"] = row["comment_id"].clone();
            r["parent_comment_uin"] = row["uin"].clone();
            replies.push(r);
        }
        row["replies"] = json!(replies);
        comments.push(row);
    }
    Ok(
        json!({"tid":nonempty(&v["tid"])?,"content":string(&v["content"])?,"comment_num":uint(&v["cmtnum"])?,"comments":comments}),
    )
}
fn map_list(v: &Value, target: &str) -> Result<Value, Value> {
    success(v)?;
    let total = uint(&v["total"])?;
    let rows =
        if v["msglist"].is_null() && total == 0 && value_id(&v["logininfo"]["uin"])? == target {
            &[][..]
        } else {
            list(&v["msglist"], false)?
        };
    let mut out = Vec::new();
    for row in rows {
        let mut images = Vec::new();
        for pic in list(&row["pic"], true)? {
            for key in ["url3", "url2", "url1", "smallurl"] {
                if let Some(s) = pic[key].as_str().filter(|s| !s.is_empty()) {
                    images.push(s);
                    break;
                }
            }
        }
        out.push(json!({"tid":nonempty(&row["tid"])?,"content":string(&row["content"])?,"time":uint(&row["created_time"])?,"comment_num":uint(row.get("cmtnum").unwrap_or(&json!(0)))?,"is_private":uint(row.get("secret").unwrap_or(&json!(0)))?!=0,"images":images}));
    }
    Ok(json!({"total":total,"msglist":out}))
}
async fn images(
    app: &App,
    r: &Record,
    s: &Session,
    p: &Value,
    reply: bool,
) -> Result<String, Value> {
    let Some(images) = p.get("images") else {
        return Ok(String::new());
    };
    let images = images.as_array().ok_or_else(bad)?;
    if images.len() > 9 {
        return Err(failed(100, "QZONE_IMAGE_COUNT_LIMIT"));
    }
    let sources = images
        .iter()
        .map(|source| {
            source
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(bad)
        })
        .collect::<Result<Vec<_>, _>>()?;
    image_batch::run(sources, reply, |source| async move {
        let bytes = media::load_image(app, r, &source).await?;
        core::media::image(&bytes).map_err(from_error)?;
        let body = vec![
            ("filename", "filename".into()),
            ("uin", r.uin.clone()),
            ("skey", s.cookie("skey").unwrap_or("").into()),
            ("zzpaneluin", r.uin.clone()),
            ("p_uin", r.uin.clone()),
            ("p_skey", s.cookie("p_skey").unwrap_or("").into()),
            ("uploadtype", "1".into()),
            ("albumtype", "7".into()),
            ("exttype", "0".into()),
            ("refer", "shuoshuo".into()),
            ("output_type", "jsonhtml".into()),
            ("charset", "utf-8".into()),
            ("output_charset", "utf-8".into()),
            ("upload_hd", "1".into()),
            ("hd_width", "2048".into()),
            ("hd_height", "10000".into()),
            ("hd_quality", "96".into()),
            ("backUrls", format!("http://upbak.photo.qzone.qq.com/cgi-bin/upload/cgi_upload_image,http://119.147.64.75/cgi-bin/upload/cgi_upload_image&url=https://up.qzone.qq.com/cgi-bin/upload/cgi_upload_image?g_tk={}", tok(s)?)),
            ("base64", "1".into()),
            ("jsonhtml_callback", "callback".into()),
            (
                "picfile",
                base64::engine::general_purpose::STANDARD.encode(bytes),
            ),
            (
                "qzreferrer",
                format!("https://user.qzone.qq.com/{}/main", r.uin),
            ),
        ];
        let v = fetch(
            s,
            &format!(
                "https://up.qzone.qq.com/cgi-bin/upload/cgi_upload_image?g_tk={}",
                tok(s)?
            ),
            &body,
            true,
        )
        .await?;
        Ok(v)
    })
    .await
}
fn update_payload(
    v: &Value,
    self_uin: &str,
    tid: &str,
) -> Result<Vec<(&'static str, String)>, Value> {
    if nonempty(&v["tid"])? != tid
        || v.get("uin")
            .is_some_and(|u| uint(u).ok().map(|n| n.to_string()).as_deref() != Some(self_uin))
    {
        return Err(error(Error {
            code: "QZONE_POST_MISMATCH",
        }));
    }
    let mut richvals = Vec::new();
    let mut bos = Vec::new();
    let pics = list(&v["pic"], true)?;
    for pic in pics {
        let pid = nonempty(&pic["pic_id"])?;
        let bits: Vec<_> = pid.split(',').collect();
        if bits.len() < 3 || bits[1].is_empty() || bits[2].is_empty() {
            return Err(error(Error {
                code: "QZONE_IMAGE_FORMAT",
            }));
        }
        let typ = uint(
            pic.get("pictype")
                .or_else(|| pic.get("type"))
                .unwrap_or(&json!(22)),
        )?;
        let h = uint(
            pic.get("height")
                .or_else(|| pic.get("b_height"))
                .unwrap_or(&json!(0)),
        )?;
        let w = uint(
            pic.get("width")
                .or_else(|| pic.get("b_width"))
                .unwrap_or(&json!(0)),
        )?;
        richvals.push(format!(
            ",{},{},{},{typ},{h},{w},,0,0",
            bits[1], bits[2], bits[2]
        ));
        for key in ["smallurl", "url1", "url2", "url3"] {
            if let Some(url) = pic[key].as_str().and_then(|s| reqwest::Url::parse(s).ok())
                && let Some((_, bo)) = url.query_pairs().find(|(k, _)| k == "bo")
            {
                bos.push(bo.into_owned());
                break;
            }
        }
    }
    let fallback = if pics.is_empty() { "" } else { "1" };
    let richtype = v
        .get("richtype")
        .map(value_id)
        .transpose()?
        .unwrap_or_else(|| fallback.into());
    if richtype == "1" && richvals.is_empty() {
        return Err(error(Error {
            code: "QZONE_IMAGE_FORMAT",
        }));
    }
    if !matches!(richtype.as_str(), "" | "0" | "1") {
        return Err(failed(100, "QZONE_UPDATE_RICHTYPE_UNSUPPORTED"));
    }
    let mut content = string(&v["content"])?.to_owned();
    let con = list(&v["conlist"], true)?;
    if !con.is_empty() {
        content = con
            .iter()
            .map(|c| string(&c["con"]))
            .collect::<Result<Vec<_>, _>>()?
            .concat();
    }
    let bo = bos.join(",");
    let get = |key: &str, default: &str| -> Result<String, Value> {
        match v.get(key) {
            Some(Value::String(s)) => Ok(s.clone()),
            Some(v) => uint(v).map(|n| n.to_string()),
            None => Ok(default.into()),
        }
    };
    Ok(vec![
        ("syn_tweet_verson", "1".into()),
        ("tid", tid.into()),
        ("paramstr", "1".into()),
        ("pic_template", get("pic_template", "")?),
        ("richtype", richtype),
        (
            "richval",
            if richvals.is_empty() {
                get("richval", "")?
            } else {
                richvals.join("\t")
            },
        ),
        ("special_url", get("special_url", "")?),
        (
            "subrichtype",
            if v.get("t1_subtype").is_some() {
                get("t1_subtype", "")?
            } else {
                get("subrichtype", fallback)?
            },
        ),
        (
            "pic_bo",
            if bo.is_empty() {
                bo
            } else {
                format!("{bo}\t{bo}")
            },
        ),
        ("con", content),
        ("feedversion", get("feedversion", "1")?),
        ("ver", get("ver", "1")?),
        ("to_sign", get("to_sign", "0")?),
        ("ugcright_id", get("ugcright_id", tid)?),
        ("hostuin", self_uin.into()),
        ("code_version", get("code_version", "1")?),
        ("format", "fs".into()),
        (
            "qzreferrer",
            format!("https://user.qzone.qq.com/{self_uin}"),
        ),
    ])
}
pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    let owner = target(r, p)?;
    let tid = if matches!(
        name,
        "get_qzone_msg_detail"
            | "delete_qzone_msg"
            | "set_qzone_msg_right"
            | "like_qzone"
            | "unlike_qzone"
            | "comment_qzone"
    ) {
        param(p, "tid")?
    } else {
        ""
    };
    if p.get("images").is_some_and(|v| {
        !v.is_array()
            || v.as_array().is_some_and(|a| {
                a.len() > 9 || a.iter().any(|v| v.as_str().is_none_or(|s| s.is_empty()))
            })
    }) {
        return Err(bad());
    }
    if matches!(name, "send_qzone_msg" | "comment_qzone") {
        param(p, "content")?;
    }
    if matches!(name, "send_qzone_msg" | "set_qzone_msg_right") {
        rights(p)?;
    }
    let pos = page(p, "pos", 0, 0, u32::MAX.into())?;
    let num = page(p, "num", 20, 1, 100)?;
    if name == "set_qzone_profile" {
        if p.get("name").is_none() && p.get("description").is_none() {
            return Err(bad());
        }
        for key in ["name", "description"] {
            if p.get(key).is_some() {
                operations::string(p, key, None)?;
            }
        }
    }
    if name == "set_qzone_ban" {
        id(p, "user_id")?;
        boolean(p, "enable", true)?;
    }
    if matches!(name, "like_qzone" | "unlike_qzone") {
        page(p, "abstime", 0, 0, i64::MAX)?;
    }
    if name == "comment_qzone" {
        if p.get("comment_id").is_some() != p.get("comment_uin").is_some()
            || p.get("reply_uin").is_some() != p.get("reply_name").is_some()
        {
            return Err(bad());
        }
        if p.get("reply_uin").is_some() && p.get("comment_id").is_none() {
            return Err(bad());
        }
        if p.get("comment_id").is_some() {
            param(p, "comment_id")?;
            id(p, "comment_uin")?;
            if p["images"].as_array().is_some_and(|a| !a.is_empty()) {
                return Err(bad());
            }
        }
        if p.get("reply_uin").is_some() {
            id(p, "reply_uin")?;
            param(p, "reply_name")?;
        }
    }
    if name == "set_qzone_msg_right" {
        progress::checkpoint(json!({"delivery":"not-sent","read_stage":"qzone_right_session"}));
    }
    let s = web::session(app, r, "qzone.qq.com").await?;
    if matches!(name, "send_qzone_msg" | "comment_qzone") {
        return writing::run(
            &r.uin,
            &owner,
            name,
            p,
            |reply| images(app, r, &s, p, reply),
            |path, body| {
                let s = &s;
                async move { post(s, "taotao.qzone.qq.com", path, &body).await }
            },
        )
        .await;
    }
    let referrer = format!("https://user.qzone.qq.com/{}", r.uin);
    match name {
        "get_qzone_profile" => {
            let v = fetch(
                &s,
                &cgi("base.qzone.qq.com", "user/cgi_userinfo_get_all"),
                &[
                    ("uin", owner),
                    ("vuin", r.uin.clone()),
                    ("fupdate", "1".into()),
                    ("g_tk", tok(&s)?),
                ],
                false,
            )
            .await?;
            success(&v)?;
            Ok(
                json!({"name":string(&v["data"]["spacename"])?,"description":string(&v["data"]["desc"])?}),
            )
        }
        "set_qzone_profile" => {
            let mut body = vec![
                ("uin", r.uin.clone()),
                ("pageindex", "3".into()),
                ("fupdate", "1".into()),
            ];
            let mut bitmap = 0;
            for (input, key, mask) in [("name", "spacename", 2048), ("description", "desc", 4096)] {
                if let Some(v) = p.get(input) {
                    body.push((key, v.as_str().ok_or_else(bad)?.replace('\r', "")));
                    bitmap |= mask;
                }
            }
            body.push(("mb", bitmap.to_string()));
            post(
                &s,
                "w.qzone.qq.com",
                "user/cgi_apply_updateuserinfo_new",
                &body,
            )
            .await?;
            Ok(Value::Null)
        }
        "get_qzone_msg_list" => {
            let params = vec![
                ("uin", owner.clone()),
                ("ftype", "0".into()),
                ("sort", "0".into()),
                ("pos", pos),
                ("num", num),
                ("replynum", "100".into()),
                ("g_tk", tok(&s)?),
                ("callback", "_preloadCallback".into()),
                ("code_version", "1".into()),
                ("format", "jsonp".into()),
                ("need_private_comment", "1".into()),
            ];
            let mut v = fetch(
                &s,
                &cgi("taotao.qzone.qq.com", "emotion_cgi_msglist_v6"),
                &params,
                false,
            )
            .await?;
            if v["code"] == -10000 {
                let mut fallback = params;
                fallback.retain(|(k, _)| {
                    !matches!(
                        *k,
                        "callback" | "replynum" | "need_private_comment" | "format"
                    )
                });
                fallback.push(("format", "json".into()));
                v=fetch(&s,"https://user.qzone.qq.com/proxy/domain/taotao.qq.com/cgi-bin/emotion_cgi_msglist_v6",&fallback,false).await?;
            }
            map_list(&v, &owner)
        }
        "get_qzone_msg_detail" => map_detail(&detail(&s, &owner, tid, p).await?),
        "delete_qzone_msg" => {
            post(
                &s,
                "taotao.qzone.qq.com",
                "emotion_cgi_delete_v6",
                &[
                    ("hostuin", r.uin.clone()),
                    ("tid", tid.into()),
                    ("t1_source", "1".into()),
                    ("code_version", "1".into()),
                    ("format", "fs".into()),
                    ("qzreferrer", referrer),
                ],
            )
            .await?;
            Ok(Value::Null)
        }
        "set_qzone_msg_right" => {
            let session = &s;
            rights_update::run(
                &r.uin,
                tid,
                p,
                detail(session, &r.uin, tid, p),
                |body| async move {
                    post(session, "taotao.qzone.qq.com", "emotion_cgi_update", &body).await
                },
            )
            .await
        }
        "like_qzone" | "unlike_qzone" => {
            let key = format!("http://user.qzone.qq.com/{owner}/mood/{tid}");
            post(
                &s,
                "w.qzone.qq.com",
                if name == "like_qzone" {
                    "likes/internal_dolike_app"
                } else {
                    "likes/internal_unlike_app"
                },
                &[
                    ("qzreferrer", referrer),
                    ("opuin", r.uin.clone()),
                    ("unikey", key.clone()),
                    ("curkey", key),
                    ("appid", "311".into()),
                    ("typeid", "0".into()),
                    ("abstime", page(p, "abstime", 0, 0, i64::MAX)?),
                    ("fid", tid.into()),
                    ("from", "1".into()),
                    ("active", "0".into()),
                    ("fupdate", "1".into()),
                    ("format", "json".into()),
                ],
            )
            .await?;
            Ok(Value::Null)
        }
        "set_qzone_ban" => {
            post(
                &s,
                "w.qzone.qq.com",
                "right/cgi_black_action_new",
                &[
                    ("uin", r.uin.clone()),
                    ("act_uin", id(p, "user_id")?.to_string()),
                    (
                        "action",
                        if boolean(p, "enable", true)? {
                            "1"
                        } else {
                            "2"
                        }
                        .into(),
                    ),
                    ("fupdate", "1".into()),
                    ("qzreferrer", format!("{referrer}/main")),
                ],
            )
            .await?;
            Ok(Value::Null)
        }
        _ => Err(failed(100, "QZONE_UNAVAILABLE")),
    }
}
fn publish_receipt(v: &Value) -> Result<Value, Value> {
    let tid = confirmed_id(v.get("t1_tid").unwrap_or(&v["tid"]))?;
    let time = v
        .get("t1_time")
        .or_else(|| v.get("now"))
        .and_then(|v| uint(v).ok())
        .filter(|v| *v > 0);
    let Some(time) = time else {
        let mut error = failed(100, "QZONE_PUBLISH_TIME_MISSING");
        error["delivery"] = "server-accepted".into();
        error["data"] = json!({"tid":tid});
        return Err(error);
    };
    Ok(json!({"tid":tid,"time":time}))
}
fn confirmed_id(value: &Value) -> Result<String, Value> {
    let id = value_id(value)?;
    if id.trim().is_empty() || id == "0" {
        return Err(error(Error {
            code: "QZONE_WRITE_RECEIPT_MISSING",
        }));
    }
    Ok(id)
}
fn comment_receipt(v: &Value) -> Result<String, Value> {
    let value = v
        .get("commentid")
        .or_else(|| v.get("commentId"))
        .ok_or_else(|| {
            error(Error {
                code: "QZONE_COMMENT_RECEIPT_MISSING",
            })
        })?;
    let id = value_id(value)?;
    if id.is_empty() || id == "0" {
        return Err(error(Error {
            code: "QZONE_COMMENT_RECEIPT_MISSING",
        }));
    }
    Ok(id)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn publishing_requires_real_time_and_keeps_the_accepted_post_id() {
        assert_eq!(
            publish_receipt(&json!({"t1_tid":"post","t1_time":123})).unwrap(),
            json!({"tid":"post","time":123})
        );
        assert_eq!(
            publish_receipt(&json!({"tid":"post","now":"123"})).unwrap(),
            json!({"tid":"post","time":123})
        );
        for value in [
            json!({"tid":"post"}),
            json!({"tid":"post","now":0}),
            json!({"tid":"post","now":"bad"}),
        ] {
            let error = publish_receipt(&value).unwrap_err();
            assert_eq!(error["delivery"], "server-accepted");
            assert_eq!(error["data"]["tid"], "post");
            assert!(error["data"].get("time").is_none());
        }
    }
    #[test]
    fn right_update_preserves_images_and_text() {
        let v = json!({"tid":"t","uin":"123","content":"short","conlist":[{"con":"full"},{"con":" text"}],"pic":[{"pic_id":",album,loc","height":10,"width":20,"smallurl":"https://img.qq.com/x?bo=a%2Bb"}],"richtype":1});
        let p = update_payload(&v, "123", "t").unwrap();
        assert!(p.contains(&("con", "full text".into())));
        assert!(p.contains(&("richval", ",album,loc,loc,22,10,20,,0,0".into())));
        assert!(p.contains(&("pic_bo", "a+b\ta+b".into())));
        assert!(update_payload(&v, "456", "t").is_err());
        let mut v = v;
        v["pic"][0]["pic_id"] = json!("");
        assert!(update_payload(&v, "123", "t").is_err());
    }

    #[test]
    fn permission_update_preserves_whitespace_and_rejects_unsupported_media() {
        let mut v = json!({"tid":"t","uin":123,"content":"fallback","conlist":[{"con":"  first\n"},{"con":"last  "}],"richtype":0});
        assert!(
            update_payload(&v, "123", "t")
                .unwrap()
                .contains(&("con", "  first\nlast  ".into()))
        );
        v["richtype"] = 2.into();
        assert_eq!(
            update_payload(&v, "123", "t").unwrap_err()["message"],
            "QZONE_UPDATE_RICHTYPE_UNSUPPORTED"
        );
        assert!(rights(&json!({"ugc_right":16,"target_uins":[0]})).is_err());
        assert_eq!(
            rights(&json!({"ugc_right":16,"target_uins":[123,"123",456]}))
                .unwrap()
                .1,
            "123|456"
        );
    }

    #[test]
    fn missing_comment_receipt_is_unknown_instead_of_empty_success() {
        for value in [Value::Null, json!(0), json!("0"), json!("")] {
            assert_eq!(confirmed_id(&value).unwrap_err()["delivery"], "unknown");
        }
        assert_eq!(confirmed_id(&json!("post-id")).unwrap(), "post-id");
        for v in [json!({}), json!({"commentid":""}), json!({"commentId":0})] {
            assert_eq!(comment_receipt(&v).unwrap_err()["delivery"], "unknown");
        }
        assert_eq!(comment_receipt(&json!({"commentid":"123"})).unwrap(), "123");
        assert_eq!(comment_receipt(&json!({"commentId":123})).unwrap(), "123");
    }
}
