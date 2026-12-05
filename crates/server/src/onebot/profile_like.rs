use super::*;
use operations::business_error;
use tong_runtime::core::{
    codec::{self, Field, bytes as b, uint as u},
    message_actions::{rows, scalar, text},
};
fn nested(f: &[Field], tag: u32) -> core::Result<Vec<Field>> {
    codec::decode(codec::blob(f, tag)?.unwrap_or_default(), 2048)
}
fn parameters(p: &Value) -> Result<(u64, u64, u64), Value> {
    let user = group_admin::word(p, "user_id", Some(0))?;
    let start = group_admin::word(p, "start", Some(0))?;
    let count = group_admin::word(p, "count", Some(10))?;
    if count > 100 || start.checked_add(count).is_none_or(|n| n > u32::MAX.into()) {
        return Err(failed(100, "PROFILE_LIKE_COUNT_LIMIT"));
    }
    Ok((user, start, count))
}
pub(super) async fn execute(app: &App, r: &Record, p: &Value) -> Result<Value, Value> {
    let (user, start, count) = parameters(p)?;
    let manager = app.manager.as_ref().unwrap();
    let a = manager.account(Some(r.id)).await.map_err(from_error)?;
    let own_uid = a.own_uid().map_err(from_error)?;
    let me = user == 0 || user.to_string() == r.uin;
    let uid = if me {
        own_uid.clone()
    } else {
        operations::uid(app, r, user as u32).await?
    };
    let mut result = load_page(
        &uid,
        start,
        count,
        |offset, limit| {
            let uid = &uid;
            async move {
                operations::oidb(
                    app,
                    r,
                    0x7ed,
                    if me { 13 } else { 12 },
                    [
                        b(1, &uid),
                        u(2, 1),
                        u(3, 1),
                        u(4, 0),
                        u(101, 1),
                        u(102, offset),
                        u(103, limit),
                    ]
                    .concat(),
                    true,
                )
                .await
            }
        },
        |user_uid| {
            if user_uid == own_uid {
                Ok(r.uin.parse::<u32>().unwrap())
            } else {
                Ok(messages::uin_for(&manager.root_for(r), user_uid)?.unwrap_or(0))
            }
        },
    )
    .await?;
    enrich_users(&mut result, Duration::from_secs(15), |uid| async move {
        operations::uin(app, r, &uid).await
    })
    .await;
    Ok(result)
}

fn next_offset(f: &[Field]) -> core::Result<Option<Option<u64>>> {
    // protobuf int32 -1 is normally sign-extended; accept the zero-extended
    // form too. Absence is an older service with no authoritative end marker.
    match codec::scalar(f, 101)? {
        None => Ok(None),
        Some(u64::MAX | 0xffff_ffff) => Ok(Some(None)),
        Some(n) if n <= i32::MAX as u64 => Ok(Some(Some(n))),
        _ => Err(Error {
            code: "PROFILE_LIKE_CURSOR_INVALID",
        }),
    }
}

fn slice_snapshot(info: &mut Value, start: u64, count: u64, complete: bool) {
    let rows = info["userInfos"].as_array_mut().unwrap();
    let end = rows.len() as u64;
    *rows = rows
        .iter()
        .skip(start as usize)
        .take(count as usize)
        .cloned()
        .collect();
    info["start"] = start.into();
    info["requested_count"] = count.into();
    let available = info["available"] != false;
    let more = start + count < end || !complete;
    info["has_more"] = if count == 0 || !available {
        Value::Null
    } else {
        more.into()
    };
    info["next_start"] = if count > 0 && available && more {
        (start + count).into()
    } else {
        Value::Null
    };
}

// The service always returns its favorite-user snapshot, independently of the
// vote offset/limit. Query the vote head first as well: on this service an
// out-of-range offset resets to the first users instead of returning an empty
// page. A complete head lets us implement exact offsets and count=0 locally.
async fn load_page<F, Fut, L>(
    uid: &str,
    start: u64,
    count: u64,
    fetch: F,
    lookup: L,
) -> Result<Value, Value>
where
    F: Fn(u64, u64) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<Field>, Value>>,
    L: Fn(&str) -> core::Result<u32>,
{
    let wire_count = if count == 0 { 1 } else { 100 };
    let head = fetch(0, wire_count).await?;
    let next = next_offset(&head).map_err(business_error)?;
    let mut value = response(&head, uid, wire_count, &lookup).map_err(business_error)?;
    let head_votes = value["voteInfo"]["userInfos"].as_array().unwrap().clone();
    let head_len = head_votes.len() as u64;
    if let Some(Some(next)) = next {
        if next == 0 || next != head_len {
            return Err(failed(100, "PROFILE_LIKE_CURSOR_INVALID"));
        }
    }
    let complete = next == Some(None) || (next.is_none() && head_len < wire_count);
    slice_snapshot(&mut value["favoriteInfo"], start, count, true);
    if count == 0 || complete || start + count <= head_len {
        slice_snapshot(&mut value["voteInfo"], start, count, complete);
        return Ok(value);
    }
    // Keep the complete favorite page if the requested vote page fails, hangs
    // or violates its cursor. Never present a first-page reset as that page.
    value["voteInfo"]["userInfos"] = json!([]);
    value["voteInfo"]["start"] = start.into();
    value["voteInfo"]["requested_count"] = count.into();
    value["voteInfo"]["next_start"] = start.into();
    value["voteInfo"]["has_more"] = Value::Null;
    let fields = json!({"data":value,"partial":true,"read_stage":"profile_like_vote_page"});
    progress::checkpoint(fields.clone());
    let tail = fetch(start, count)
        .await
        .map_err(|e| progress::preserve(e, &fields))?;
    let received = response(&tail, uid, count, &lookup).map_err(business_error)?;
    let users = received["voteInfo"]["userInfos"].as_array().unwrap();
    if start >= head_len {
        if users
            .iter()
            .any(|u| head_votes.iter().any(|h| h["uid"] == u["uid"]))
        {
            return Err(failed(100, "PROFILE_LIKE_CURSOR_RESET"));
        }
    } else {
        let overlap = (head_len - start).min(count) as usize;
        if users.len() < overlap
            || users[..overlap]
                .iter()
                .zip(&head_votes[start as usize..])
                .any(|(a, b)| a["uid"] != b["uid"])
        {
            return Err(failed(100, "PROFILE_LIKE_PAGE_CHANGED"));
        }
    }
    let next = next_offset(&tail).map_err(business_error)?;
    if let Some(Some(next)) = next {
        if next <= start || next != start + users.len() as u64 {
            return Err(failed(100, "PROFILE_LIKE_CURSOR_INVALID"));
        }
    }
    value["voteInfo"] = received["voteInfo"].clone();
    // Legacy fallback is only for an absent marker, never for explicit -1.
    let more = match next {
        Some(n) => n.is_some(),
        None => users.len() as u64 == count,
    };
    value["voteInfo"]["start"] = start.into();
    value["voteInfo"]["requested_count"] = count.into();
    value["voteInfo"]["has_more"] = if next.is_none() && more {
        Value::Null
    } else {
        more.into()
    };
    value["voteInfo"]["next_start"] = if more {
        next.flatten().unwrap_or(start + users.len() as u64).into()
    } else {
        Value::Null
    };
    Ok(value)
}

// Save the validated page before profile lookups. An outer action deadline can
// expire before this enrichment's own budget, and must not discard that page.
async fn enrich_users<F, Fut>(result: &mut Value, budget: Duration, lookup: F)
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = Result<u32, Value>>,
{
    use futures_util::{StreamExt, stream};
    let pending: std::collections::BTreeSet<String> = ["favoriteInfo", "voteInfo"]
        .into_iter()
        .flat_map(|key| result[key]["userInfos"].as_array().unwrap())
        .filter(|row| row["uin_resolved"] != true)
        .map(|row| row["uid"].as_str().unwrap().to_owned())
        .collect();
    let save = |result: &Value| {
        progress::checkpoint(
            json!({"data":result,"partial":true,"read_stage":"profile_enrichment"}),
        );
    };
    save(result);
    let lookups = stream::iter(pending.into_iter().map(|uid| {
        let future = lookup(uid.clone());
        async move { (uid, future.await) }
    }))
    .buffer_unordered(4);
    tokio::pin!(lookups);
    let _ = tokio::time::timeout(budget, async {
        while let Some((uid, value)) = lookups.next().await {
            apply_resolution(result, &uid, value);
            save(result);
        }
    })
    .await;
    for key in ["favoriteInfo", "voteInfo"] {
        for row in result[key]["userInfos"].as_array_mut().unwrap() {
            if row["uin_resolved"] != true && row.get("uin_resolution_error").is_none() {
                row["uin_resolution_error"] = "PROFILE_LIKE_RESOLUTION_TIMEOUT".into();
            }
        }
    }
    save(result);
}

fn apply_resolution(result: &mut Value, uid: &str, value: Result<u32, Value>) {
    for key in ["favoriteInfo", "voteInfo"] {
        for row in result[key]["userInfos"].as_array_mut().unwrap() {
            if row["uid"] != uid || row["uin_resolved"] == true {
                continue;
            }
            match &value {
                Ok(uin) if *uin > 0 => {
                    row["uin"] = (*uin).into();
                    row["uin_resolved"] = true.into();
                }
                Ok(_) => row["uin_resolution_error"] = "PROFILE_UIN_MISSING".into(),
                Err(error) => row["uin_resolution_error"] = error["wording"].clone(),
            }
        }
    }
}
pub(super) async fn resolve_users<F, Fut>(
    uids: std::collections::BTreeSet<String>,
    budget: Duration,
    lookup: F,
) -> HashMap<String, Result<u32, Value>>
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = Result<u32, Value>>,
{
    use futures_util::{StreamExt, stream};
    let mut completed = HashMap::new();
    let pending = stream::iter(uids.into_iter().map(|uid| {
        let future = lookup(uid.clone());
        async move { (uid, future.await) }
    }))
    .buffer_unordered(4);
    tokio::pin!(pending);
    let _ = tokio::time::timeout(budget, async {
        while let Some((uid, value)) = pending.next().await {
            completed.insert(uid, value);
        }
    })
    .await;
    completed
}
#[cfg(test)]
fn page_metadata(value: &mut Value, start: u64, count: u64) {
    for key in ["favoriteInfo", "voteInfo"] {
        let info = &mut value[key];
        let received = info["userInfos"].as_array().unwrap().len() as u64;
        info["start"] = start.into();
        info["requested_count"] = count.into();
        // total_count counts likes, not unique people. Only a short nonzero
        // page proves exhaustion; a full page offers an explicit next query.
        let available = info["available"] != false;
        info["has_more"] = if !available || count == 0 || received == count {
            Value::Null
        } else {
            false.into()
        };
        info["next_start"] = if available && count > 0 && received == count {
            (start + received).into()
        } else {
            Value::Null
        };
    }
}
fn response(
    f: &[Field],
    uid: &str,
    count: u64,
    lookup: impl Fn(&str) -> core::Result<u32>,
) -> core::Result<Value> {
    let infos = rows(&f, 1)?;
    core::check(infos.len() == 1, "PROFILE_LIKE_MISSING")?;
    let f = &infos[0];
    core::check(text(f, 1)? == uid, "PROFILE_IDENTITY_MISMATCH")?;
    let mut v = json!({"uid":uid,"time":scalar(f,2)?});
    for (key, tag, user_tag, fields) in [
        (
            "favoriteInfo",
            3,
            4,
            &[("total_count", 1), ("last_time", 2), ("today_count", 3)][..],
        ),
        (
            "voteInfo",
            4,
            5,
            &[
                ("total_count", 1),
                ("new_count", 2),
                ("new_nearby_count", 3),
                ("last_visit_time", 4),
            ][..],
        ),
    ] {
        let available = codec::blob(f, tag)?.is_some();
        let f = nested(f, tag)?;
        let mut info = json!({"available":available});
        for (key, tag) in fields {
            if let Some(value) = codec::scalar(&f, *tag)? {
                info[*key] = value.into();
            }
        }
        let mut users = Vec::new();
        let page = rows(&f, user_tag)?;
        core::check(
            page.len() as u64 <= if key == "favoriteInfo" { 10000 } else { count },
            "PROFILE_LIKE_PAGE_LIMIT",
        )?;
        let mut seen = std::collections::HashSet::new();
        for row in page {
            let user_uid = text(&row, 1)?;
            core::check(
                user_uid.starts_with("u_")
                    && user_uid.len() > 2
                    && user_uid.len() <= 128
                    && user_uid
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
                "PROFILE_LIKE_UID_MISSING",
            )?;
            core::check(seen.insert(user_uid.clone()), "PROFILE_LIKE_DUPLICATE_USER")?;
            let number = lookup(&user_uid)?;
            let mut user = json!({"uid":user_uid,"uin":number,"uin_resolved":number!=0,"nick":text(&row,101)?});
            for (key, tag) in [
                ("src", 2),
                ("latestTime", 3),
                ("count", 4),
                ("giftCount", 5),
                ("customId", 6),
                ("lastCharged", 8),
                ("bAvailableCnt", 21),
                ("bTodayVotedCnt", 22),
                ("gender", 102),
                ("age", 103),
            ] {
                if let Some(value) = codec::scalar(&row, tag)? {
                    user[key] = value.into();
                }
            }
            for (key, tag) in [("isFriend", 104), ("isvip", 105), ("isSvip", 106)] {
                if let Some(value) = codec::scalar(&row, tag)? {
                    user[key] = (value != 0).into();
                }
            }
            users.push(user);
        }
        info["userInfos"] = json!(users);
        v[key] = info;
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn enrichment_page() -> Value {
        let row = |uid| json!({"uid":uid,"uin":0,"uin_resolved":false,"nick":"fixture"});
        let mut page = json!({
            "uid":"u_owner","time":123,
            "favoriteInfo":{"available":true,"userInfos":[row("u_fast"),row("u_slow")]},
            "voteInfo":{"available":true,"userInfos":[row("u_fast"),row("u_denied")]}
        });
        page_metadata(&mut page, 10, 2);
        page
    }

    #[tokio::test]
    async fn enrichment_retains_both_pages_and_completed_users_on_outer_cancellation() {
        let called = std::sync::Mutex::new(Vec::new());
        let error = progress::run(Duration::from_millis(20), async {
            let mut page = enrichment_page();
            enrich_users(&mut page, Duration::from_secs(10), |uid| {
                called.lock().unwrap().push(uid.clone());
                async move {
                    match uid.as_str() {
                        "u_fast" => Ok(42),
                        "u_denied" => Err(failed(100, "PROFILE_PRIVATE")),
                        _ => std::future::pending().await,
                    }
                }
            })
            .await;
            Ok(page)
        })
        .await
        .unwrap_err();
        assert_eq!(error["wording"], "ACTION_TIMEOUT");
        assert_eq!(error["read_stage"], "profile_enrichment");
        for key in ["favoriteInfo", "voteInfo"] {
            assert_eq!(error["data"][key]["userInfos"].as_array().unwrap().len(), 2);
            assert_eq!(error["data"][key]["next_start"], 12);
            assert_eq!(error["data"][key]["userInfos"][0]["uin"], 42);
            assert_eq!(error["data"][key]["userInfos"][0]["uin_resolved"], true);
        }
        assert_eq!(
            error["data"]["favoriteInfo"]["userInfos"][1]["uin_resolved"],
            false
        );
        assert_eq!(
            error["data"]["voteInfo"]["userInfos"][1]["uin_resolution_error"],
            "PROFILE_PRIVATE"
        );
        let called = called.into_inner().unwrap();
        assert_eq!(called.len(), 3, "shared UID is looked up only once");
    }

    #[tokio::test]
    async fn enrichment_budget_keeps_success_and_never_marks_zero_uin_resolved() {
        let mut page = enrichment_page();
        enrich_users(&mut page, Duration::from_millis(10), |uid| async move {
            match uid.as_str() {
                "u_fast" => Ok(42),
                "u_denied" => Ok(0),
                _ => std::future::pending().await,
            }
        })
        .await;
        assert_eq!(page["favoriteInfo"]["userInfos"][0]["uin"], 42);
        assert_eq!(
            page["favoriteInfo"]["userInfos"][1]["uin_resolution_error"],
            "PROFILE_LIKE_RESOLUTION_TIMEOUT"
        );
        assert_eq!(page["voteInfo"]["userInfos"][1]["uin_resolved"], false);
        assert_eq!(
            page["voteInfo"]["userInfos"][1]["uin_resolution_error"],
            "PROFILE_UIN_MISSING"
        );
    }

    #[tokio::test]
    async fn unresolved_profile_enrichment_has_a_bounded_budget() {
        let resolved = resolve_users(
            ["u_good".into(), "u_slow".into()].into(),
            Duration::from_millis(20),
            |uid| async move {
                if uid == "u_slow" {
                    std::future::pending::<()>().await;
                }
                Ok(42)
            },
        )
        .await;
        assert_eq!(resolved["u_good"], Ok(42));
        assert!(!resolved.contains_key("u_slow"));
    }
    #[test]
    fn pagination_does_not_confuse_like_counts_with_user_counts() {
        let mut value = json!({"favoriteInfo":{"total_count":999,"userInfos":[{},{}]},"voteInfo":{"total_count":999,"userInfos":[{}]}});
        page_metadata(&mut value, 10, 2);
        assert_eq!(value["favoriteInfo"]["next_start"], 12);
        assert_eq!(value["voteInfo"]["has_more"], false);
        page_metadata(&mut value, 0, 0);
        assert!(value["voteInfo"]["has_more"].is_null());
    }
    #[test]
    fn paging_is_checked_before_owner_lookup() {
        assert_eq!(parameters(&json!({})).unwrap(), (0, 0, 10));
        assert_eq!(
            parameters(&json!({"start":u32::MAX,"count":0})).unwrap(),
            (0, u32::MAX.into(), 0)
        );
        for p in [
            json!({"count":101}),
            json!({"start":-1}),
            json!({"count":"bad"}),
            json!({"user_id":4294967296u64}),
        ] {
            assert!(parameters(&p).is_err());
        }
    }
    #[test]
    fn pages_require_identity_and_preserve_unresolved_users() {
        let page = |uid, rows: Vec<Vec<u8>>| {
            codec::decode(&b(1, [b(1, uid), b(3, rows.concat())].concat()), 2048).unwrap()
        };
        let user = b(
            4,
            [b(1, "u_synthetic"), b(101, "fixture"), u(4, 9)].concat(),
        );
        let f = page("u_owner", vec![user.clone()]);
        let value = response(&f, "u_owner", 1, |_| Ok(0)).unwrap();
        assert_eq!(value["favoriteInfo"]["userInfos"][0]["uin"], 0);
        assert_eq!(value["favoriteInfo"]["userInfos"][0]["uin_resolved"], false);
        assert_eq!(value["favoriteInfo"]["userInfos"][0]["count"], 9);
        assert_eq!(
            response(&f, "u_other", 1, |_| Ok(0)).unwrap_err().code,
            "PROFILE_IDENTITY_MISMATCH"
        );
        assert_eq!(
            response(&page("u_owner", vec![user; 2]), "u_owner", 1, |_| Ok(0))
                .unwrap_err()
                .code,
            "PROFILE_LIKE_DUPLICATE_USER"
        );
        assert_eq!(
            response(&page("u_owner", vec![b(4, [])]), "u_owner", 1, |_| Ok(0))
                .unwrap_err()
                .code,
            "PROFILE_LIKE_UID_MISSING"
        );
        assert!(response(&page("u_owner", vec![]), "u_owner", 0, |_| Ok(0)).is_ok());
    }

    fn wire_page(favorites: usize, start: usize, votes: usize, next: u64) -> Vec<Field> {
        let users = |tag, range: std::ops::Range<usize>| {
            range
                .map(|n| {
                    b(
                        tag,
                        [b(1, format!("u_test{n}")), b(101, "synthetic"), u(4, 9)].concat(),
                    )
                })
                .flatten()
                .collect::<Vec<_>>()
        };
        codec::decode(
            &[
                b(
                    1,
                    [
                        b(1, "u_owner"),
                        b(3, users(4, 0..favorites)),
                        b(4, users(5, start..start + votes)),
                    ]
                    .concat(),
                ),
                u(101, next),
            ]
            .concat(),
            2048,
        )
        .unwrap()
    }

    #[tokio::test]
    async fn actual_snapshot_and_vote_end_semantics_preserve_both_paginated_contracts() {
        for (start, count, favorites, votes, favorite_next, vote_next) in [
            (0, 5, 5, 5, json!(5), json!(5)),
            (5, 5, 5, 5, json!(10), Value::Null),
            (10, 5, 5, 0, json!(15), Value::Null),
            (24, 5, 0, 0, Value::Null, Value::Null),
            (0, 0, 0, 0, Value::Null, Value::Null),
        ] {
            let value = load_page(
                "u_owner",
                start,
                count,
                |offset, limit| async move {
                    assert_eq!(offset, 0, "do not request out-of-range remote offset");
                    assert!(limit > 0, "wire zero resets the requested limit");
                    Ok(wire_page(
                        24,
                        0,
                        if limit == 1 { 1 } else { 10 },
                        if limit == 1 { 1 } else { u64::MAX },
                    ))
                },
                |_| Ok(42),
            )
            .await
            .unwrap();
            assert_eq!(
                value["favoriteInfo"]["userInfos"].as_array().unwrap().len(),
                favorites
            );
            assert_eq!(
                value["voteInfo"]["userInfos"].as_array().unwrap().len(),
                votes
            );
            assert_eq!(value["favoriteInfo"]["next_start"], favorite_next);
            assert_eq!(value["voteInfo"]["next_start"], vote_next);
            if count == 0 {
                assert!(value["voteInfo"]["has_more"].is_null());
            }
        }
        let mut oversize = wire_page(24, 0, 101, u64::MAX);
        assert_eq!(
            response(&oversize, "u_owner", 100, |_| Ok(0))
                .unwrap_err()
                .code,
            "PROFILE_LIKE_PAGE_LIMIT"
        );
        oversize.push(codec::Field {
            number: 101,
            value: codec::Value::UInt(1),
        });
        assert!(
            next_offset(&oversize).is_err(),
            "duplicate cursor must fail"
        );
        for next in [0, 4, 6] {
            let result = load_page(
                "u_owner",
                0,
                5,
                |_, _| async move { Ok(wire_page(24, 0, 5, next)) },
                |_| Ok(42),
            )
            .await;
            assert_eq!(
                result.unwrap_err()["wording"],
                "PROFILE_LIKE_CURSOR_INVALID"
            );
        }
    }

    #[tokio::test]
    async fn vote_tail_preserves_favorites_and_handles_end_reset_change_and_cancel() {
        for mode in ["ok", "failure", "cancel", "reset", "stalled"] {
            let outcome = progress::run(
                Duration::from_millis(20),
                load_page(
                    "u_owner",
                    100,
                    5,
                    |offset, _| async move {
                        if offset == 0 {
                            return Ok(wire_page(110, 0, 100, 100));
                        }
                        match mode {
                            "failure" => Err(failed(100, "SYNTHETIC_DISCONNECT")),
                            "cancel" => std::future::pending().await,
                            "reset" => Ok(wire_page(110, 0, 5, u64::MAX)),
                            "stalled" => Ok(wire_page(110, 100, 5, 100)),
                            _ => Ok(wire_page(110, 100, 5, u64::MAX)),
                        }
                    },
                    |_| Ok(42),
                ),
            )
            .await;
            if mode == "ok" {
                let value = outcome.unwrap();
                assert_eq!(value["voteInfo"]["userInfos"][0]["uid"], "u_test100");
                assert_eq!(value["voteInfo"]["has_more"], false);
                assert!(value["voteInfo"]["next_start"].is_null());
            } else {
                let error = outcome.unwrap_err();
                assert_eq!(
                    error["data"]["favoriteInfo"]["userInfos"]
                        .as_array()
                        .unwrap()
                        .len(),
                    5
                );
                assert_eq!(error["data"]["voteInfo"]["next_start"], 100);
                assert_eq!(error["read_stage"], "profile_like_vote_page");
                assert_eq!(
                    error["wording"],
                    match mode {
                        "failure" => "SYNTHETIC_DISCONNECT",
                        "cancel" => "ACTION_TIMEOUT",
                        "reset" => "PROFILE_LIKE_CURSOR_RESET",
                        _ => "PROFILE_LIKE_CURSOR_INVALID",
                    }
                );
            }
        }
        let result = load_page(
            "u_owner",
            98,
            5,
            |offset, _| async move {
                Ok(if offset == 0 {
                    wire_page(110, 0, 100, 100)
                } else {
                    wire_page(110, 98, 5, 103)
                })
            },
            |_| Ok(42),
        )
        .await
        .unwrap();
        assert_eq!(result["voteInfo"]["next_start"], 103);
        assert_eq!(result["voteInfo"]["userInfos"][0]["uid"], "u_test98");
    }
}
