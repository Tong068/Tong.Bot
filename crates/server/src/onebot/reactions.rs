//! Bounded server paging. Continuations are tied to owner, message and emoji.
use super::*;
use base64::Engine;
use tong_runtime::core::{
    codec::{self, Field, bytes as b, uint as u},
    message_actions::{rows, scalar, text},
};

type Reactor = (u64, String, String);
const PREFIX: &str = "slreaction:1:";
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    owner: String,
    group: u32,
    sequence: u32,
    emoji: String,
    position: String,
    #[serde(default)]
    skip: usize,
}
fn encode_cursor(
    owner: &str,
    group: u32,
    sequence: u32,
    emoji: &str,
    position: &str,
    skip: usize,
) -> String {
    format!(
        "{PREFIX}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&Cursor {
                owner: owner.into(),
                group,
                sequence,
                emoji: emoji.into(),
                position: position.into(),
                skip
            })
            .unwrap()
        )
    )
}
fn resume(
    value: &str,
    owner: &str,
    group: u32,
    seq: u32,
    emoji: &str,
) -> Result<(String, usize), Value> {
    if value.is_empty() {
        return Ok((String::new(), 0));
    }
    if value.bytes().all(|v| v.is_ascii_digit()) && value.len() <= 4 {
        let offset = value.parse::<usize>().map_err(|_| bad())?;
        if offset <= 1000 {
            return Ok((String::new(), offset));
        }
    }
    let invalid = || failed(1400, "REACTION_CURSOR_INVALID");
    let raw = value
        .strip_prefix(PREFIX)
        .filter(|v| v.len() <= 8192)
        .ok_or_else(invalid)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(raw)
        .map_err(|_| invalid())?;
    let c: Cursor = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if c.owner != owner
        || c.group != group
        || c.sequence != seq
        || c.emoji != emoji
        || c.position.is_empty()
        || c.position.len() > 4096
        || c.skip > 1000
    {
        return Err(invalid());
    }
    Ok((c.position, c.skip))
}
fn page(f: &[Field], asked: usize) -> core::Result<(Vec<Reactor>, String, bool)> {
    let entries = rows(f, 1)?;
    core::check(entries.len() <= asked, "REACTION_PAGE_SIZE_LIMIT")?;
    let mut users = Vec::new();
    for row in entries {
        let id = scalar(&row, 1)?;
        core::check(id > 0 && id <= u32::MAX.into(), "REACTION_IDENTITY_MISSING")?;
        users.push((id, text(&row, 2)?, text(&row, 3)?));
    }
    let next = text(f, 2)?;
    core::check(next.len() <= 4096, "REACTION_CURSOR_LIMIT")?;
    let end = codec::scalar(f, 3)?;
    core::check(end.is_none_or(|n| n <= 1), "REACTION_END_INVALID")?;
    let last = end.map_or(next.is_empty(), |n| n == 1);
    core::check(last || !next.is_empty(), "REACTION_CURSOR_STALLED")?;
    Ok((users, next, last))
}
struct Page {
    users: Vec<Reactor>,
    next: String,
    last: bool,
    budget_exhausted: bool,
    skip: usize,
}
async fn collect<F, Fut>(
    mut position: String,
    mut skip: usize,
    count: usize,
    mut fetch: F,
    mut checkpoint: impl FnMut(&Page),
) -> Result<Page, Value>
where
    F: FnMut(String, usize) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<Field>, Value>>,
{
    let mut result = Page {
        users: Vec::new(),
        next: position.clone(),
        last: false,
        budget_exhausted: false,
        skip,
    };
    checkpoint(&result);
    if count == 0 {
        return Ok(result);
    }
    let mut cursors = std::collections::HashSet::from([position.clone()]);
    let mut identities = std::collections::HashSet::new();
    for _ in 0..20 {
        let asked = (skip + count - result.users.len()).min(100);
        let f = fetch(position.clone(), asked).await?;
        let (users, next, last) = page(&f, asked).map_err(operations::business_error)?;
        // Validate the entire page before publishing any row or advancing the cursor.
        let mut page_ids = std::collections::HashSet::new();
        for user in &users {
            if identities.contains(&user.0) || !page_ids.insert(user.0) {
                return Err(failed(100, "REACTION_DUPLICATE_USER"));
            }
        }
        if !last && !cursors.insert(next.clone()) {
            return Err(failed(100, "REACTION_CURSOR_STALLED"));
        }
        identities.extend(page_ids);
        for user in users {
            if skip > 0 {
                skip -= 1;
            } else {
                result.users.push(user);
            }
        }
        result.skip = skip;
        result.last = last;
        result.next = if last { String::new() } else { next.clone() };
        checkpoint(&result);
        if last {
            return Ok(result);
        }
        if result.users.len() == count {
            return Ok(result);
        }
        position = next;
    }
    result.budget_exhausted = true;
    Ok(result)
}
pub(super) async fn execute(
    app: &App,
    r: &Record,
    name: &str,
    p: &Value,
    group: u32,
    seq: u32,
) -> Result<Value, Value> {
    let paged = name == "fetch_emoji_like";
    let emoji = operations::string(p, if paged { "emojiId" } else { "emoji_id" }, None)?;
    if group == 0
        || seq == 0
        || emoji.is_empty()
        || emoji.len() > 64
        || !emoji.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(bad());
    }
    let count = if paged {
        group_admin::word(p, "count", Some(10))? as usize
    } else {
        1000
    };
    if count > 1000 {
        return Err(bad());
    }
    let input = operations::string(p, if paged { "cookie" } else { "cursor" }, Some(""))?;
    let (position, skip) = resume(input, &r.uin, group, seq, emoji)?;
    let mut snapshot = json!({});
    let page = collect(
        position,
        skip,
        count,
        |position, asked| async move {
            operations::oidb(
                app,
                r,
                0x9083,
                1,
                [
                    u(2, group.into()),
                    u(3, seq.into()),
                    u(4, if emoji.len() > 3 { 2 } else { 1 }),
                    b(5, emoji),
                    b(6, position),
                    u(8, asked as u64),
                ]
                .concat(),
                true,
            )
            .await
        },
        |page| {
            snapshot = read_checkpoint(page, paged, count, input, &r.uin, group, seq, emoji);
            progress::checkpoint(snapshot.clone());
        },
    )
    .await
    .map_err(|error| progress::preserve(error, &snapshot))?;
    let data =
        read_checkpoint(&page, paged, count, input, &r.uin, group, seq, emoji)["data"].clone();
    if page.budget_exhausted || (!paged && !page.last) {
        return Err(progress::preserve(
            failed(100, "REACTION_PAGE_LIMIT"),
            &snapshot,
        ));
    }
    Ok(data)
}
// Wire operation fields remain explicit at this protocol boundary.
#[allow(clippy::too_many_arguments)]
fn read_checkpoint(
    page: &Page,
    paged: bool,
    count: usize,
    input: &str,
    owner: &str,
    group: u32,
    seq: u32,
    emoji: &str,
) -> Value {
    let next = if count == 0 {
        input.to_owned()
    } else if page.last {
        String::new()
    } else if page.next.is_empty() {
        // A failed first page must remain a valid first-page/legacy-offset cursor.
        if page.skip == 0 {
            String::new()
        } else {
            page.skip.to_string()
        }
    } else {
        encode_cursor(owner, group, seq, emoji, &page.next, page.skip)
    };
    let users: Vec<_> = page
        .users
        .iter()
        .map(|(id, nick, head)| {
            if paged {
                json!({"tinyId":id.to_string(),"nickName":nick,"headUrl":head})
            } else {
                json!({"user_id":id.to_string(),"nick_name":nick})
            }
        })
        .collect();
    let data = if paged {
        json!({"result":0,"errMsg":"","emojiLikesList":users,"cookie":next,"isLastPage":page.last,"isFirstPage":input.is_empty(),"queried":count>0})
    } else {
        json!({"emoji_like_list":users,"next_cursor":next,"has_more":!page.last})
    };
    json!({"data":data,"next_cursor":next,"emoji_id":emoji})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn failed_page_keeps_prior_rows_and_resumes_before_the_invalid_page() {
        for failure in ["transport", "duplicate", "stalled", "oversized", "end"] {
            let mut calls = 0;
            let mut snapshot = json!({});
            let result = collect(
                String::new(),
                1,
                4,
                |position, _| {
                    calls += 1;
                    let result = if calls == 1 {
                        assert_eq!(position, "");
                        Ok(fields(&[1, 2], "page-2", 0))
                    } else {
                        assert_eq!(position, "page-2");
                        match failure {
                            "transport" => Err(failed(100, "SYNTHETIC_READ_FAILURE")),
                            "duplicate" => Ok(fields(&[3, 2], "page-3", 0)),
                            "stalled" => Ok(fields(&[3], "page-2", 0)),
                            "oversized" => Ok(fields(&[3, 4, 5, 6], "page-3", 0)),
                            _ => Ok(fields(&[3], "page-3", 2)),
                        }
                    };
                    async move { result }
                },
                |page| snapshot = read_checkpoint(page, false, 4, "1", "42", 7, 8, "1"),
            )
            .await;
            let error = progress::preserve(result.err().unwrap(), &snapshot);
            assert_eq!(calls, 2, "a failed read must not auto-retry");
            assert_eq!(
                error["data"]["emoji_like_list"],
                json!([{"user_id":"2","nick_name":""}])
            );
            let (position, skip) =
                resume(error["next_cursor"].as_str().unwrap(), "42", 7, 8, "1").unwrap();
            assert_eq!((position.as_str(), skip), ("page-2", 0));
            let remainder = collect(
                position,
                skip,
                3,
                |_, _| async { Ok(fields(&[3, 4, 5], "", 1)) },
                |_| {},
            )
            .await
            .unwrap();
            assert_eq!(
                remainder.users.iter().map(|u| u.0).collect::<Vec<_>>(),
                vec![3, 4, 5]
            );
        }
    }
    #[tokio::test]
    async fn first_page_failure_and_cancellation_keep_valid_resumable_offsets() {
        for offset in [0, 7] {
            let mut snapshot = json!({});
            let _ = collect(
                String::new(),
                offset,
                2,
                |_, _| async { Err(failed(100, "READ_FAILURE")) },
                |page| {
                    snapshot = read_checkpoint(page, true, 2, &offset.to_string(), "42", 7, 8, "1")
                },
            )
            .await;
            assert_eq!(
                resume(snapshot["next_cursor"].as_str().unwrap(), "42", 7, 8, "1")
                    .unwrap()
                    .1,
                offset
            );
        }
        let error = progress::run(Duration::from_millis(10), async {
            let mut calls = 0;
            collect(
                String::new(),
                0,
                2,
                |_, _| {
                    calls += 1;
                    let n = calls;
                    async move {
                        if n > 1 {
                            std::future::pending::<()>().await;
                        }
                        Ok(fields(&[1], "page-2", 0))
                    }
                },
                |page| progress::checkpoint(read_checkpoint(page, true, 2, "", "42", 7, 8, "1")),
            )
            .await?;
            Ok(Value::Null)
        })
        .await
        .unwrap_err();
        assert_eq!(error["wording"], "ACTION_TIMEOUT");
        assert_eq!(error["data"]["emojiLikesList"][0]["tinyId"], "1");
        assert_eq!(
            resume(error["next_cursor"].as_str().unwrap(), "42", 7, 8, "1")
                .unwrap()
                .0,
            "page-2"
        );
    }
    fn fields(users: &[u64], next: &str, last: u64) -> Vec<Field> {
        codec::decode(
            &[
                users
                    .iter()
                    .flat_map(|id| b(1, u(1, *id)))
                    .collect::<Vec<_>>(),
                b(2, next),
                u(3, last),
            ]
            .concat(),
            4096,
        )
        .unwrap()
    }
    #[test]
    fn continuation_binds_owner_message_and_emoji_and_keeps_legacy_offsets() {
        let cursor = encode_cursor("42", 7, 8, "128077", "server-page", 0);
        assert_eq!(
            resume(&cursor, "42", 7, 8, "128077").unwrap(),
            ("server-page".into(), 0)
        );
        for (owner, group, seq, emoji) in [
            ("43", 7, 8, "128077"),
            ("42", 9, 8, "128077"),
            ("42", 7, 9, "128077"),
            ("42", 7, 8, "1"),
        ] {
            assert_eq!(
                resume(&cursor, owner, group, seq, emoji).unwrap_err()["wording"],
                "REACTION_CURSOR_INVALID"
            );
        }
        assert_eq!(resume("1000", "42", 7, 8, "1").unwrap().1, 1000);
        assert!(resume("1001", "42", 7, 8, "1").is_err());
    }
    #[tokio::test]
    async fn paging_uses_server_position_and_does_not_scan_the_rest() {
        let mut calls = 0;
        let result = collect(
            "page-11".into(),
            0,
            2,
            |position, asked| {
                calls += 1;
                assert_eq!(position, "page-11");
                assert_eq!(asked, 2);
                async { Ok(fields(&[1001, 1002], "page-12", 0)) }
            },
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(result.users.len(), 2);
        assert_eq!(result.next, "page-12");
        assert!(!result.last);
        collect(
            "x".into(),
            0,
            0,
            |_, _| async { panic!("zero count must not fetch") },
            |_| {},
        )
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn legacy_offset_skips_once_and_budget_preserves_continuation() {
        let mut calls = 0;
        let result = collect(
            String::new(),
            2,
            2,
            |_, asked| {
                calls += 1;
                assert_eq!(asked, 4);
                async { Ok(fields(&[1, 2, 3, 4], "next", 0)) }
            },
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(
            result.users.iter().map(|u| u.0).collect::<Vec<_>>(),
            vec![3, 4]
        );
        let mut n = 0;
        let result = collect(
            String::new(),
            0,
            10,
            |_, _| {
                n += 1;
                let f = fields(&[], &n.to_string(), 0);
                async { Ok(f) }
            },
            |_| {},
        )
        .await
        .unwrap();
        assert!(result.budget_exhausted);
        assert_eq!(result.next, "20");
    }
    #[tokio::test]
    async fn rejects_duplicates_stalls_oversized_and_invalid_end_markers() {
        for (f, code) in [
            (fields(&[1, 1], "", 1), "REACTION_DUPLICATE_USER"),
            (fields(&[1, 2, 3], "", 1), "REACTION_PAGE_SIZE_LIMIT"),
            (fields(&[], "", 0), "REACTION_CURSOR_STALLED"),
            (fields(&[], "", 2), "REACTION_END_INVALID"),
        ] {
            assert_eq!(
                collect(
                    String::new(),
                    0,
                    2,
                    |_, _| {
                        let f = f.clone();
                        async { Ok(f) }
                    },
                    |_| {}
                )
                .await
                .err()
                .unwrap()["wording"],
                code
            );
        }
    }
}
