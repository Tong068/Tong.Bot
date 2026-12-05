//! Legacy friend-feed pagination. Preserve source HTML and extract fields from
//! the matching feed only; missing structures remain explicitly unknown.
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
const NUMERIC: [&str; 8] = [
    "begintime",
    "dayspac",
    "pagenum",
    "aisortEndTime",
    "aisortOffset",
    "aisortBeginTime",
    "aisortNextTime",
    "icServerTime",
];
const STRINGS: [&str; 3] = ["externparam", "daylist", "uinlist"];
fn initial() -> Value {
    let mut v = json!({});
    for k in NUMERIC {
        v[k] = json!(if k == "pagenum" { "1" } else { "0" });
    }
    for k in STRINGS {
        v[k] = json!("");
    }
    v
}
fn advance(v: &Value, old: &Value) -> Result<Value, Value> {
    web::object(v)?;
    let mut next = old.clone();
    for k in NUMERIC {
        if let Some(value) = v.get(k).filter(|v| *v != "") {
            let n = web::uint(value)?;
            if k == "pagenum" && n == 0 {
                return Err(web::error(Error {
                    code: "QZONE_CURSOR_FORMAT",
                }));
            }
            next[k] = json!(n.to_string());
        }
    }
    for k in STRINGS {
        if let Some(v) = v.get(k).filter(|v| k == "uinlist" || *v != "") {
            let s = web::string(v)?;
            if s.len() > 32768 {
                return Err(web::error(Error {
                    code: "QZONE_CURSOR_LIMIT",
                }));
            }
            next[k] = json!(s);
        }
    }
    Ok(next)
}
fn position(v: &Value) -> String {
    let mut v = v.clone();
    v.as_object_mut().unwrap().remove("icServerTime");
    v.to_string()
}
fn remote_state(v: &Value) -> Value {
    let mut v = v.clone();
    v.as_object_mut().unwrap().remove("_offset");
    v.as_object_mut().unwrap().remove("_page_hash");
    v.as_object_mut().unwrap().remove("_previous_keys");
    v
}
fn validate_state(v: &Value) -> Result<Value, Value> {
    if let Some(previous) = v.get("_previous_keys") {
        let keys = previous
            .as_array()
            .filter(|keys| keys.len() <= 1000)
            .ok_or_else(bad)?;
        let mut seen = std::collections::HashSet::new();
        for key in keys {
            let key = key
                .as_str()
                .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                .ok_or_else(bad)?;
            if !seen.insert(key) {
                return Err(bad());
            }
        }
    }
    let offset = v
        .get("_offset")
        .map(|n| n.as_u64().filter(|n| *n > 0 && *n < 1000).ok_or_else(bad))
        .transpose()?;
    let hash = v
        .get("_page_hash")
        .map(|s| {
            s.as_str()
                .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                .ok_or_else(bad)
        })
        .transpose()?;
    if offset.is_some() != hash.is_some()
        || v.as_object().is_none_or(|m| {
            m.len()
                != 11
                    + if offset.is_some() { 2 } else { 0 }
                    + usize::from(v.get("_previous_keys").is_some())
        })
    {
        return Err(bad());
    }
    let remote = remote_state(v);
    if advance(&remote, &initial()).map_err(|_| bad())? != remote {
        return Err(bad());
    }
    Ok(v.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn page(next: u32, more: bool) -> Value {
        json!({"code":0,"data":{"main":{"hasMoreFeeds":more,"pagenum":next.to_string()},"data":[
            {"uin":42,"nickname":"fixture","abstime":100,"appid":311,"key":format!("page-{next}"),"html":""}
        ]}})
    }
    #[tokio::test]
    async fn later_failure_and_cancellation_keep_valid_feed_and_first_unread_cursor() {
        for cancel in [false, true] {
            let error = progress::run(
                Duration::from_millis(10),
                scan(1, 2, initial(), 1, "42", "owner", |state| async move {
                    if state["pagenum"] == "1" {
                        Ok(page(2, true))
                    } else {
                        if cancel {
                            std::future::pending::<()>().await;
                        }
                        Err(failed(100, "SYNTHETIC_HTTP_FAILED"))
                    }
                }),
            )
            .await
            .unwrap_err();
            assert_eq!(error["data"]["feeds"][0]["key"], "page-2");
            assert_eq!(error["data"]["page_num"], 1);
            let cursor: Value = serde_json::from_slice(
                &URL_SAFE_NO_PAD
                    .decode(error["next_cursor"].as_str().unwrap())
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(cursor["page"], 2);
            assert_eq!(cursor["owner"], "owner");
            let result = scan(
                2,
                2,
                cursor["state"].clone(),
                1,
                "42",
                "owner",
                |state| async move {
                    assert_eq!(state["pagenum"], "2");
                    Ok(page(3, false))
                },
            )
            .await
            .unwrap();
            assert_eq!(result["feeds"][0]["key"], "page-3");
            assert_eq!(result["has_more"], false);
            assert!(result["next_cursor"].is_null());
        }
    }
    #[tokio::test]
    async fn page_budget_stalls_and_invalid_pages_do_not_discard_progress() {
        let error = scan(1, 20, initial(), 1, "42", "owner", |state| async move {
            let n = state["pagenum"].as_str().unwrap().parse::<u32>().unwrap();
            Ok(page(n + 1, true))
        })
        .await
        .unwrap_err();
        assert_eq!(error["wording"], "QZONE_FEED_CONTINUE");
        assert_eq!(error["data"]["page_num"], 12);
        assert_eq!(error["data"]["target_page"], 20);
        assert_eq!(
            error["data"]["completed_pages"].as_array().unwrap().len(),
            12
        );
        assert_eq!(
            error["data"]["completed_pages"][0]["feeds"][0]["key"],
            "page-2"
        );
        assert_eq!(
            error["data"]["completed_pages"][11]["feeds"][0]["key"],
            "page-13"
        );
        for stall in [false, true] {
            let error = scan(1, 2, initial(), 1, "42", "owner", |state| async move {
                if state["pagenum"] == "1" {
                    Ok(page(2, true))
                } else if stall {
                    Ok(page(2, true))
                } else {
                    let mut v = page(3, true);
                    v["data"]["data"] = json!(vec![json!({}); 1001]);
                    Ok(v)
                }
            })
            .await
            .unwrap_err();
            assert_eq!(
                error["wording"],
                if stall {
                    "QZONE_CURSOR_STALLED"
                } else {
                    "QZONE_FEED_COUNT_LIMIT"
                }
            );
            assert_eq!(error["data"]["feeds"][0]["key"], "page-2");
            assert_eq!(error["data"]["page_num"], 1);
        }
    }
    #[test]
    fn feed_cursor_progress_ignores_clock_only_changes_and_rejects_bad_positions() {
        let initial = initial();
        let clock = advance(&json!({"icServerTime":"123"}), &initial).unwrap();
        assert_eq!(position(&clock), position(&initial));
        let next = advance(
            &json!({"pagenum":"2","externparam":"synthetic-next"}),
            &initial,
        )
        .unwrap();
        assert_ne!(position(&next), position(&initial));
        for v in [
            json!({"pagenum":0}),
            json!({"pagenum":-1}),
            json!({"externparam":1}),
            json!({"uinlist":"x".repeat(32769)}),
        ] {
            assert!(advance(&v, &initial).is_err());
        }
    }
    #[tokio::test]
    async fn overlapping_feed_pages_deduplicate_across_cursor_calls_and_repeated_pages_stop() {
        let page = |ids: &[&str], next, more| json!({"code":0,"data":{"main":{"hasMoreFeeds":more,"pagenum":next},"data":ids.iter().map(|key|json!({"uin":42,"appid":311,"key":key,"html":""})).collect::<Vec<_>>()}});
        let first = scan(1, 1, initial(), 2, "42", "owner", |_| {
            std::future::ready(Ok(page(&["a", "b"], 2, true)))
        })
        .await
        .unwrap();
        let cursor: Value = serde_json::from_slice(
            &URL_SAFE_NO_PAD
                .decode(first["next_cursor"].as_str().unwrap())
                .unwrap(),
        )
        .unwrap();
        let state = validate_state(&cursor["state"]).unwrap();
        let second = scan(2, 2, state.clone(), 2, "42", "owner", |wire| {
            assert!(wire.get("_previous_keys").is_none());
            std::future::ready(Ok(page(&["b", "c", "d"], 3, false)))
        })
        .await
        .unwrap();
        assert_eq!(
            second["feeds"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f["key"].clone())
                .collect::<Vec<_>>(),
            json!(["c", "d"]).as_array().unwrap().clone()
        );
        assert_eq!(second["has_more"], false);
        let repeated = scan(2, 2, state.clone(), 2, "42", "owner", |_| {
            std::future::ready(Ok(page(&["a", "b"], 3, true)))
        })
        .await
        .unwrap_err();
        assert_eq!(repeated["wording"], "QZONE_FEED_PAGE_REPEATED");
        assert_eq!(repeated["next_cursor"], first["next_cursor"]);
        let duplicate = scan(2, 2, state, 2, "42", "owner", |_| {
            std::future::ready(Ok(page(&["c", "c"], 3, true)))
        })
        .await
        .unwrap_err();
        assert_eq!(duplicate["wording"], "QZONE_FEED_DUPLICATE");
    }
    #[tokio::test]
    async fn oversized_server_page_preserves_unread_suffix_and_detects_changed_snapshot() {
        let response = json!({"code":0,"data":{"main":{"hasMoreFeeds":false},"data":(0..5).map(|n|json!({"uin":42,"nickname":"fixture","abstime":100,"appid":311,"key":format!("item-{n}"),"html":""})).collect::<Vec<_>>()}});
        let mut state = initial();
        let mut seen = Vec::new();
        for page in 1..=3 {
            let result = scan(page, page, state.clone(), 2, "42", "owner", |wire| {
                assert_eq!(wire, initial(), "suffix rereads the same remote page");
                std::future::ready(Ok(response.clone()))
            })
            .await
            .unwrap();
            seen.extend(
                result["feeds"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|f| f["key"].clone()),
            );
            if page < 3 {
                let cursor: Value = serde_json::from_slice(
                    &URL_SAFE_NO_PAD
                        .decode(result["next_cursor"].as_str().unwrap())
                        .unwrap(),
                )
                .unwrap();
                state = validate_state(&cursor["state"]).unwrap();
                let mut changed = response.clone();
                changed["data"]["data"][0]["key"] = "changed".into();
                let error = scan(page + 1, page + 1, state.clone(), 2, "42", "owner", |_| {
                    std::future::ready(Ok(changed.clone()))
                })
                .await
                .unwrap_err();
                assert_eq!(error["wording"], "QZONE_FEED_PAGE_CHANGED");
                assert!(error["next_cursor"].is_string());
            } else {
                assert_eq!(result["has_more"], false);
                assert!(result["next_cursor"].is_null());
            }
        }
        assert_eq!(
            seen,
            (0..5)
                .map(|n| json!(format!("item-{n}")))
                .collect::<Vec<_>>()
        );
    }
}
pub(super) async fn execute(app: &App, r: &Record, p: &Value) -> Result<Value, Value> {
    let count = number(p, "count", Some(10))?;
    let page = number(p, "page_num", Some(1))?;
    if !(1..=50).contains(&count) || !(1..=i32::MAX as i64).contains(&page) {
        return Err(bad());
    }
    let mut state = initial();
    let mut first = 1;
    let mut target = page;
    if p.get("cursor").is_some() {
        let cursor = web::param(p, "cursor")?;
        if cursor.len() > 65536 {
            return Err(bad());
        }
        let bytes = URL_SAFE_NO_PAD.decode(cursor).map_err(|_| bad())?;
        if URL_SAFE_NO_PAD.encode(&bytes) != cursor {
            return Err(bad());
        }
        let v: Value = serde_json::from_slice(&bytes).map_err(|_| bad())?;
        if v["version"] != 2
            || v["uin"] != r.uin
            || v["owner"] != r.id.to_string()
            || v["count"] != count
        {
            return Err(bad());
        }
        first = v["page"]
            .as_i64()
            .filter(|v| (1..=i32::MAX as i64).contains(v))
            .ok_or_else(bad)?;
        if page != 1 && page < first {
            return Err(bad());
        }
        state = validate_state(&v["state"])?;
        target = if page == 1 { first } else { page };
    }
    let s = web::session(app, r, "qzone.qq.com").await?;
    let token = s.token(false).map_err(from_error)?.to_string();
    scan(
        first,
        target,
        state,
        count,
        &r.uin,
        &r.id.to_string(),
        |state| {
            let s = &s;
            let token = &token;
            async move {
                let mut query = vec![
                    ("uin", r.uin.clone()),
                    ("scope", "0".into()),
                    ("view", "1".into()),
                    ("gid", "".into()),
                    ("flag", "1".into()),
                    ("filter", "all".into()),
                    ("applist", "all".into()),
                    ("refresh", "0".into()),
                    ("firstGetGroup", "0".into()),
                    ("mixnocache", "0".into()),
                    ("scene", "0".into()),
                    ("sidomain", "qzonestyle.gtimg.cn".into()),
                    ("count", count.to_string()),
                    (
                        "getAisort",
                        state["aisortNextTime"].as_str().unwrap().into(),
                    ),
                    ("g_tk", token.clone()),
                    ("callback", "_preloadCallback".into()),
                    ("format", "jsonp".into()),
                    ("useutf8", "1".into()),
                    ("outputhtmlfeed", "1".into()),
                    (
                        "usertime",
                        (core::clock_micros().map_err(from_error)? / 1000).to_string(),
                    ),
                ];
                for k in NUMERIC.into_iter().chain(STRINGS) {
                    if k != "aisortNextTime" {
                        query.push((k, state[k].as_str().unwrap().into()));
                    }
                }
                web::fetch(
                    &s,
                    &qzone::cgi("ic2.qzone.qq.com", "feeds/feeds3_html_more"),
                    &query,
                    false,
                )
                .await
            }
        },
    )
    .await
}
async fn scan<F, Fut>(
    first: i64,
    target: i64,
    mut state: Value,
    count: i64,
    uin: &str,
    owner: &str,
    mut fetch: F,
) -> Result<Value, Value>
where
    F: FnMut(Value) -> Fut,
    Fut: std::future::Future<Output = Result<Value, Value>>,
{
    let mut seen = std::collections::HashSet::from([position(&state)]);
    let budget_end = target.min(first + 11);
    let initial_cursor = URL_SAFE_NO_PAD.encode(
        json!({"version":2,"uin":uin,"owner":owner,"count":count,"page":first,"state":state})
            .to_string(),
    );
    let mut checkpoint = json!({"data":{"feeds":[],"partial":true,"next_cursor":initial_cursor,"target_page":target},"next_cursor":initial_cursor,"read_stage":"feed_pagination"});
    let mut completed_pages = Vec::new();
    progress::checkpoint(checkpoint.clone());
    let result=async {
    for page in first..=budget_end {
        let offset=state["_offset"].as_u64().unwrap_or(0) as usize;
        let original_state=remote_state(&state);
        let v=fetch(original_state.clone()).await?;
        web::success(&v)?;
        let main = v["data"].get("main");
        if let Some(main) = main {
            web::object(main)?;
            if main.get("error").is_some_and(|v| v != "") {
                return Err(web::error(Error {
                    code: "WEB_BUSINESS_REJECTED",
                }));
            }
        }
        let end = main
            .map(|m| &m["hasMoreFeeds"])
            .unwrap_or(&v["data"]["hasmore"]);
        let more = if end == true || end == 1 || end == "1" {
            true
        } else if end == false || end == 0 || end == "0" {
            false
        } else {
            return Err(web::error(Error {
                code: "QZONE_PAGE_FORMAT",
            }));
        };
        let mut feeds = Vec::new();
        for row in web::list(&v["data"]["data"], false)?
            .iter()
            .filter(|v| !v.is_null())
        {
            web::object(row)?;
            feeds.push(json!({"uin":web::uint(row.get("uin").unwrap_or(&json!(0)))?,"nickname":web::string(row.get("nickname").unwrap_or(&json!("")))?,"time":web::uint(row.get("abstime").unwrap_or(&json!(0)))?,"appid":web::uint(row.get("appid").unwrap_or(&json!(0)))?,"key":web::string(row.get("key").or_else(||row.get("feedskey")).unwrap_or(&json!("")))?,"html":web::string(row.get("html").unwrap_or(&json!("")))?,"tid":null,"content":null,"content_complete":null,"images":null,"like_count":web::uint(&row["likecnt"]).ok(),"comment_count":web::uint(&row["commentcnt"]).ok()}));
        }
        if feeds.len()>1000 {return Err(failed(100,"QZONE_FEED_COUNT_LIMIT"));}
        // Some CGI versions ignore count and return a full server page. Keep
        // the unread suffix via a page fingerprint and offset, never drop it.
        use sha2::{Digest,Sha256};
        let keys: Vec<_> = feeds.iter().map(|f| {
            let identity = if f["key"].as_str().is_some_and(|s| !s.is_empty()) {
                json!([f["uin"], f["appid"], f["key"]])
            } else { f.clone() };
            hex::encode(&Sha256::digest(identity.to_string().as_bytes())[..16])
        }).collect();
        let unique: std::collections::HashSet<_> = keys.iter().collect();
        if unique.len() != keys.len() { return Err(failed(100,"QZONE_FEED_DUPLICATE")); }
        let previous = state["_previous_keys"].as_array().cloned().unwrap_or_default();
        let full_hash=hex::encode(Sha256::digest(serde_json::to_vec(&feeds).unwrap()));
        feeds=feeds.into_iter().zip(&keys).filter(|(_, key)| !previous.iter().any(|v| v.as_str()==Some(key.as_str()))).map(|(f,_)| f).collect();
        if feeds.is_empty() && !keys.is_empty() && more {
            let next = advance(main.ok_or_else(|| failed(100,"QZONE_CURSOR_MISSING"))?, &original_state)?;
            return Err(failed(100, if position(&next)==position(&original_state) {"QZONE_CURSOR_STALLED"} else {"QZONE_FEED_PAGE_REPEATED"}));
        }
        let hash=full_hash;
        if offset>feeds.len() || (offset>0 && state["_page_hash"]!=hash) {
            return Err(failed(100,"QZONE_FEED_PAGE_CHANGED"));
        }
        let unread=offset.saturating_add(count as usize)<feeds.len();
        let more=more || unread;
        let next = if more {
            state = if unread {
                let mut next=original_state;
                next["_offset"]=(offset+count as usize).into();
                next["_page_hash"]=hash.into();
                if !previous.is_empty() { next["_previous_keys"]=json!(previous); }
                next
            } else {let mut next = advance(
                main.ok_or_else(|| {
                    web::error(Error {
                        code: "QZONE_CURSOR_MISSING",
                    })
                })?,
                &original_state,
            )?; if position(&next)==position(&original_state) { return Err(failed(100,"QZONE_CURSOR_STALLED")); } if !keys.is_empty() { next["_previous_keys"]=json!(keys); } else if !previous.is_empty() { next["_previous_keys"]=json!(previous); } next};
            if !seen.insert(position(&state)) {
                return Err(web::error(Error {
                    code: "QZONE_CURSOR_STALLED",
                }));
            }
            let cursor = URL_SAFE_NO_PAD
                .encode(json!({"version":2,"uin":uin,"owner":owner,"count":count,"page":page+1,"state":state}).to_string());
            if cursor.len() > 65536 {
                return Err(web::error(Error {
                    code: "QZONE_CURSOR_LIMIT",
                }));
            }
            json!(cursor)
        } else {
            Value::Null
        };
        for feed in &mut feeds {
            feed_content::extract(feed)?;
        }
        let feeds:Vec<_>=feeds.into_iter().skip(offset).take(count as usize).collect();
        completed_pages.push(json!({"page_num":page,"feeds":feeds}));
        checkpoint=json!({"data":{"feeds":feeds,"completed_pages":completed_pages,"has_more":more,"next_cursor":next,"page_num":page,"target_page":target,"partial":true},"next_cursor":next,"read_stage":"feed_pagination"});
        progress::checkpoint(checkpoint.clone());
        if page == target {
            return Ok(json!({"feeds":feeds,"has_more":more,"next_cursor":next}));
        }
        if !more {
            return Ok(json!({"feeds":[],"has_more":false,"next_cursor":null}));
        }
        if page == budget_end {
            let mut error = failed(100, "QZONE_FEED_CONTINUE");
            error=progress::preserve(error,&checkpoint);
            return Err(error);
        }
    }
    Err(failed(100, "QZONE_FEED_PAGE_LIMIT"))
    }.await;
    result.map_err(|error| progress::preserve(error, &checkpoint))
}
