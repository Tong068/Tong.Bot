//! Modern Qzone RPC: full upstream cells, account-bound cursors and business results.
use super::*;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use web::{Session, error, nonempty, object, param, string};
const READER: &str = "trpc.qzone.feeds_reader.FeedsReader";
const INTERACTION: &str = "trpc.qzone.interaction_writer.InteractionWriter";
async fn rpc(
    s: &Session,
    service: &str,
    method: &str,
    oidb: &str,
    p: &Value,
) -> Result<Value, Value> {
    let (command, kind) = oidb.split_once('_').unwrap();
    let token = s.token(false).map_err(from_error)?;
    let text = s
        .request(
            reqwest::Method::POST,
            &format!("https://h5.qzone.qq.com/http2rpc/gotrpc/v1/{service}/{method}?g_tk={token}"),
            Some(p.to_string()),
            "application/json",
            &[
                (
                    "Referer",
                    "https://h5.qzone.qq.com/pc-qzone/index.html".into(),
                ),
                ("x-web-qua", "V1_HT5_QZ_9.9.32_001_IDC_B".into()),
                (
                    "x-oidb",
                    json!({"uint32_command":command,"uint32_service_type":kind}).to_string(),
                ),
            ],
        )
        .await
        .map_err(request_error)?;
    let v: Value = serde_json::from_str(&text).map_err(|_| error(Error { code: "WEB_JSON" }))?;
    core::web::success(&v, &["retcode"]).map_err(error)?;
    object(&v["data"])?;
    // Known nested errors cannot be hidden by a successful RPC envelope.
    if let Some(code) = v["data"].get("ret_code")
        && code != 0
        && code != "0"
        && !code.is_null()
    {
        return Err(error(Error {
            code: "WEB_BUSINESS_REJECTED",
        }));
    }
    if let Some(err) = v["data"].get("err").filter(|e| !e.is_null()) {
        object(err)?;
        if let Some(code) = err.get("code") {
            if !code.is_i64() {
                return Err(error(Error { code: "WEB_FORMAT" }));
            }
            if code != 0 {
                return Err(error(Error {
                    code: "WEB_BUSINESS_REJECTED",
                }));
            }
        }
    }
    Ok(v["data"].clone())
}
fn obj_param<'a>(p: &'a Value, k: &str) -> Result<&'a Value, Value> {
    if p[k].is_object() {
        Ok(&p[k])
    } else {
        Err(bad())
    }
}
fn feed_params(feed: &Value) -> Result<Value, Value> {
    let id = &feed["cell_common"]["union_id"];
    if !id.is_object() || id.as_object().unwrap().is_empty() {
        return Err(bad());
    }
    let mut p = json!({"union_id":id});
    if let Some(transfer) = feed.get("cell_feed_transfer") {
        p["cell_feed_transfer"] = transfer.clone();
    }
    Ok(p)
}
fn cursor(value: Option<&Value>, uin: &str, host: Option<&str>) -> Result<Option<Value>, Value> {
    let Some(value) = value else { return Ok(None) };
    let s = value
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 65536)
        .ok_or_else(bad)?;
    let bytes = URL_SAFE_NO_PAD.decode(s).map_err(|_| bad())?;
    if URL_SAFE_NO_PAD.encode(&bytes) != s {
        return Err(bad());
    }
    let v: Value = serde_json::from_slice(&bytes).map_err(|_| bad())?;
    if v["version"] != 1 || v["uin"] != uin || !v["attach_info"].is_string() {
        return Err(bad());
    }
    if let Some(host) = host {
        if v["kind"] != "home" || v["host_uin"] != host || v["attach_info"] == "" {
            return Err(bad());
        }
    } else if v.get("kind").is_some()
        || v["refresh_id"].as_str().is_none_or(|s| s.is_empty())
        || !(v["last_client_feed_union_id"].is_null() || v["last_client_feed_union_id"].is_object())
    {
        return Err(bad());
    }
    Ok(Some(v))
}
fn encode_cursor(v: &Value) -> Result<String, Value> {
    let s = URL_SAFE_NO_PAD.encode(v.to_string());
    if s.len() > 65536 {
        Err(error(Error {
            code: "QZONE_CURSOR_LIMIT",
        }))
    } else {
        Ok(s)
    }
}
fn rich(p: &Value) -> Result<Value, Value> {
    match &p["content"] {
        Value::String(s) if !s.is_empty() && s.len() <= 65536 => {
            Ok(json!([{"type":0,"content":s}]))
        }
        Value::Array(v) if !v.is_empty() && v.len() <= 256 && v.iter().all(Value::is_object) => {
            Ok(json!(v))
        }
        _ => Err(bad()),
    }
}
fn response_field(v: Value, k: &str) -> Result<Value, Value> {
    if v.get(k).is_none_or(|v| v.is_null() || v == false) {
        Err(error(Error {
            code: "QZONE_RESULT_MISSING",
        }))
    } else {
        Ok(v)
    }
}
pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    if matches!(name, "get_qzone_home_feeds" | "get_qzone_public_feeds") {
        let home = name == "get_qzone_home_feeds";
        let target = if p.get("target_uin").is_some() {
            id(p, "target_uin")?.to_string()
        } else {
            r.uin.clone()
        };
        let state = cursor(p.get("cursor"), &r.uin, home.then_some(target.as_str()))?;
        let attach = state
            .as_ref()
            .and_then(|s| s["attach_info"].as_str())
            .unwrap_or("");
        let mut state=state.clone().unwrap_or_else(||json!({"version":1,"uin":r.uin,"refresh_id":format!("{}_{}",r.uin,core::clock_micros().unwrap_or(0)/1000),"attach_info":"","last_client_feed_union_id":null}));
        let args = if home {
            json!({"host_uid":"","host_uin":target,"attach_info":attach,"refresh_attach_info":"","feed_action_domain_type":1})
        } else {
            let mut a = json!({"refresh_id":state["refresh_id"]});
            if p.get("cursor").is_some() {
                a["attach_info"] = json!(attach);
                if !state["last_client_feed_union_id"].is_null() {
                    a["last_client_feed_union_id"] = state["last_client_feed_union_id"].clone();
                }
            }
            a
        };
        let s = web::session(app, r, "qzone.qq.com").await?;
        let mut v = rpc(
            &s,
            READER,
            if home {
                "GetMainPageFeeds"
            } else {
                "GetPublicRecomFeeds"
            },
            if home { "0x9794_2" } else { "0x9a38_0" },
            &args,
        )
        .await?;
        let more = v["has_more"].as_bool().ok_or_else(|| {
            error(Error {
                code: "QZONE_PAGE_FORMAT",
            })
        })?;
        let mut feeds = Vec::new();
        for row in web::list(&v["feeds"], false)? {
            object(&row["feed"])?;
            let feed = &row["feed"];
            if !home
                && feed["cell_common"]["feed_type"] != 3
                && feed["cell_common"]["union_id"].is_object()
            {
                state["last_client_feed_union_id"] = feed["cell_common"]["union_id"].clone();
            }
            feeds.push(feed.clone());
        }
        v["next_cursor"] = if more {
            let next = nonempty(&v["attach_info"])?;
            if next == attach {
                return Err(error(Error {
                    code: "QZONE_CURSOR_STALLED",
                }));
            }
            if home {
                state = json!({"version":1,"kind":"home","uin":r.uin,"host_uin":target,"attach_info":next});
            } else {
                state["attach_info"] = json!(next);
            }
            json!(encode_cursor(&state)?)
        } else {
            Value::Null
        };
        v["feeds"] = json!(feeds);
        return Ok(v);
    }
    if name == "get_qzone_feed_detail" {
        let tid = param(p, "tid")?.to_lowercase();
        let bytes = hex::decode(&tid).map_err(|_| bad())?;
        if bytes.len() != 12 {
            return Err(bad());
        }
        use tong_runtime::core::codec::{bytes as b, uint as u};
        let ugc = [
            u(1, 311),
            u(
                2,
                u32::from_le_bytes(bytes[0..4].try_into().unwrap()).into(),
            ),
            u(
                3,
                u32::from_le_bytes(bytes[4..8].try_into().unwrap()).into(),
            ),
            b(4, []),
            b(5, []),
            b(6, "0"),
            b(8, &tid),
        ]
        .concat();
        let s = web::session(app, r, "qzone.qq.com").await?;
        let mut v=rpc(&s,READER,"GetFeedDetail","0x97b1_1",&json!({"union_id":{"feed_id":tid,"ugc_id":STANDARD.encode(ugc),"adv_id":null},"feed_action_domain_type":1,"from_page":1})).await?;
        let feed = v["feed"]["feed"].clone();
        object(&feed)?;
        if string(&feed["cell_common"]["union_id"]["feed_id"])?.to_lowercase() != tid {
            return Err(error(Error {
                code: "QZONE_POST_MISMATCH",
            }));
        }
        if !v["attach_info"].is_null() && !v["attach_info"].is_string() {
            return Err(error(Error {
                code: "QZONE_CURSOR_FORMAT",
            }));
        }
        v["feed"] = feed;
        if v.get("attach_info").is_none() {
            v["attach_info"] = Value::Null;
        }
        return Ok(v);
    }
    if name == "get_qzone_public_capabilities" {
        let s = web::session(app, r, "qzone.qq.com").await?;
        let v = rpc(
            &s,
            "trpc.public_qzone.entrance_ctrl.EntranceCtrl",
            "BatchEntranceWhitelist",
            "0x9741_0",
            &json!({"uins":[r.uin],"entrance_types":[1,15]}),
        )
        .await?;
        let rows = web::list(&v["results"], false)?;
        let matches = rows
            .iter()
            .filter(|v| web::value_id(&v["uin"]).ok().as_ref() == Some(&r.uin))
            .collect::<Vec<_>>();
        if matches.len() != 1 {
            return Err(error(Error {
                code: "WEB_OWNER_MISMATCH",
            }));
        }
        object(&matches[0]["entrances"])?;
        return Ok(matches[0]["entrances"].clone());
    }
    let feed = obj_param(p, "feed")?;
    if name == "get_qzone_share_ark" {
        let share = &feed["cell_operation"]["share_outside"];
        let resource = &share["share_access_resource"];
        if let Some(mask) = feed["cell_common"].get("operate_mask") {
            let mask = mask
                .as_u64()
                .filter(|n| *n <= 9007199254740991)
                .ok_or_else(bad)?;
            if mask & (1 << 17) != 0 {
                return Err(failed(100, "QZONE_SHARING_FORBIDDEN"));
            }
        }
        let busi = resource["busi_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(bad)?;
        let resource = resource["resource_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(bad)?;
        let transfer = feed["cell_feed_transfer"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(bad)?;
        let s = web::session(app, r, "qzone.qq.com").await?;
        let v=rpc(&s,"trpc.qq.share.Service","CreateShare","0x9409_1",&json!({"info":{"busi_id":busi,"resource_id":resource,"template":"ark_busi_select","busi_data":transfer,"plat":1,"target":3}})).await?;
        let ark = nonempty(&v["template_data"])?;
        let parsed: Value = serde_json::from_str(ark).map_err(|_| {
            error(Error {
                code: "QZONE_ARK_FORMAT",
            })
        })?;
        object(&parsed)?;
        let mut confirm = false;
        let mut notice = Value::Null;
        if let Some(info) = v.get("info") {
            object(info)?;
            if let Some(encoded) = info.get("busi_data") {
                let text = string(encoded)?;
                if !text.is_empty() {
                    let bytes = STANDARD
                        .decode(format!(
                            "{}{}",
                            text.trim_end_matches('='),
                            "=".repeat((4 - text.trim_end_matches('=').len() % 4) % 4)
                        ))
                        .map_err(|_| {
                            error(Error {
                                code: "QZONE_SHARE_PERMISSION_FORMAT",
                            })
                        })?;
                    if STANDARD.encode(&bytes).trim_end_matches('=') != text.trim_end_matches('=') {
                        return Err(error(Error {
                            code: "QZONE_SHARE_PERMISSION_FORMAT",
                        }));
                    }
                    let permission: Value = serde_json::from_slice(&bytes).map_err(|_| {
                        error(Error {
                            code: "QZONE_SHARE_PERMISSION_FORMAT",
                        })
                    })?;
                    if !permission.is_null() {
                        object(&permission)?;
                        confirm = permission
                            .get("need_break")
                            .map(|v| {
                                v.as_bool().ok_or_else(|| {
                                    error(Error {
                                        code: "QZONE_SHARE_PERMISSION_FORMAT",
                                    })
                                })
                            })
                            .transpose()?
                            .unwrap_or(false);
                        if let Some(s) = permission["tips"]["content"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                        {
                            notice = json!(s);
                        }
                        if confirm && notice.is_null() {
                            notice = json!("你的空间有权限，分享出去的页面所有人都可以看。");
                        }
                    }
                }
            }
        }
        return Ok(json!({"ark":ark,"requires_confirmation":confirm,"notice":notice}));
    }
    let mut args = feed_params(feed)?;
    let enable = boolean(p, "enable", true)?;
    let mut required = None;
    let (service, method, oidb) = match name {
        "get_qzone_public_feed_detail" => {
            args["feed_action_domain_type"] = json!(3);
            args["from_page"] = json!(1);
            (READER, "GetFeedDetail", "0x97b1_1")
        }
        "get_qzone_public_comments" => {
            args["attach_info"] = json!(param(p, "cursor")?);
            (READER, "GetComment", "0x9bfd_1")
        }
        "get_qzone_public_replies" => {
            let comment = obj_param(p, "comment")?;
            let page = number(p, "page_size", Some(20))?;
            if !(1..=1000).contains(&page) {
                return Err(bad());
            }
            let next = operations::string(p, "cursor", Some(""))?;
            let next = if next.is_empty() {
                comment["reply_attach_info"].as_str().unwrap_or("")
            } else {
                next
            };
            args["cur_comment"] = comment.clone();
            args["comment_attach_info"] = json!("");
            args["reply_attach_info"] = json!(next);
            args["page_size"] = json!(page);
            (READER, "GetReplies", "0x9bfe_1")
        }
        "set_qzone_public_upvote" => {
            required = Some("upvote");
            (
                "trpc.public_qzone.interaction.UFOComment",
                if enable { "Upvote" } else { "Downvote" },
                if enable { "0x9d18_1" } else { "0x9d19_1" },
            )
        }
        "set_qzone_public_like" | "set_qzone_public_comment_like" => {
            let (key, typ) = if name == "set_qzone_public_like" {
                (&feed["cell_common"]["cur_like_key"], 1)
            } else {
                let comment = obj_param(p, "comment")?;
                if p.get("reply").is_some() {
                    (&obj_param(p, "reply")?["like"]["id"], 3)
                } else {
                    (&comment["like"]["id"], 2)
                }
            };
            args["like_key"] = json!(key.as_str().filter(|s| !s.is_empty()).ok_or_else(bad)?);
            args["like_type"] = json!(typ);
            required = Some("like");
            (
                INTERACTION,
                if enable { "DoLike" } else { "UnLike" },
                if enable { "0x9699_1" } else { "0x969c_1" },
            )
        }
        "comment_qzone_public_feed" | "reply_qzone_public_feed" => {
            let content = rich(p)?;
            let account = app
                .manager
                .as_ref()
                .unwrap()
                .account(Some(r.id))
                .await
                .map_err(from_error)?;
            let user = json!({"uin":r.uin,"uid":account.own_uid().map_err(from_error)?,"nick":account.status().await.login_nickname.unwrap_or_default()});
            if name == "comment_qzone_public_feed" {
                args["comment"] = json!({"user":user,"content":content});
                required = Some("comment");
                (INTERACTION, "AddComment", "0x9676_1")
            } else {
                let comment = obj_param(p, "comment")?;
                let target = if p.get("reply").is_some() {
                    &obj_param(p, "reply")?["user"]
                } else {
                    &comment["user"]
                };
                if !target.is_object() {
                    return Err(bad());
                }
                args["comment"] = comment.clone();
                args["reply"] = json!({"user":user,"target_user":target,"content":content});
                required = Some("reply");
                (INTERACTION, "AddReply", "0x9677_1")
            }
        }
        "delete_qzone_public_comment" => {
            args["comment"] = obj_param(p, "comment")?.clone();
            (INTERACTION, "DeleteComment", "0x9989_0")
        }
        "delete_qzone_public_reply" => {
            args["comment"] = obj_param(p, "comment")?.clone();
            args["reply"] = obj_param(p, "reply")?.clone();
            (INTERACTION, "DeleteReply", "0x998a_0")
        }
        "set_qzone_public_follow" => {
            let user = &feed["cell_user_info"]["user"];
            let uid = user["uid"].as_str().unwrap_or("").trim();
            let uin = user["uin"].as_str().unwrap_or("").trim();
            let use_uid =
                (feed["cell_common"]["domain_type"] == 3 && !uid.is_empty()) || uin.is_empty();
            if if use_uid {
                uid.is_empty()
            } else {
                uin.is_empty()
            } {
                return Err(bad());
            }
            let mut follow = json!({"follow_from_type":1});
            follow[if use_uid { "target_uid" } else { "target_uin" }] =
                json!(if use_uid { uid } else { uin });
            if let Some(id) = args["union_id"]
                .get("uf_key")
                .filter(|v| !v.is_null() && *v != "")
            {
                follow["follow_feed_id"] = id.clone();
            }
            if let Some(transfer) = args.get("cell_feed_transfer") {
                follow["cell_feed_transfer"] = transfer.clone();
            }
            args = follow;
            (
                "trpc.public_qzone.relation.RelationService",
                if enable { "Follow" } else { "Unfollow" },
                if enable { "0x9d1a_1" } else { "0x9d1b_1" },
            )
        }
        "forward_qzone_public_feed" => {
            args["reason"] = json!(operations::string(p, "reason", Some(""))?);
            (
                "trpc.qzone.feeds_writer.FeedsWriter",
                "ForwardFeed",
                "0x969a_1",
            )
        }
        _ => return Err(failed(100, "QZONE_UNAVAILABLE")),
    };
    let s = web::session(app, r, "qzone.qq.com").await?;
    let v = rpc(&s, service, method, oidb, &args).await?;
    if let Some(key) = required {
        response_field(v, key)
    } else {
        Ok(v)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn account_cursor_binding() {
        let v =
            json!({"version":1,"kind":"home","uin":"123","host_uin":"456","attach_info":"next"});
        let s = json!(encode_cursor(&v).unwrap());
        assert!(cursor(Some(&s), "123", Some("456")).is_ok());
        assert!(cursor(Some(&s), "124", Some("456")).is_err());
        assert!(cursor(Some(&s), "123", Some("457")).is_err());
        assert!(cursor(Some(&s), "123", None).is_err());
        assert!(
            cursor(
                Some(&json!(format!("{}=", s.as_str().unwrap()))),
                "123",
                Some("456")
            )
            .is_err()
        );
    }
}
