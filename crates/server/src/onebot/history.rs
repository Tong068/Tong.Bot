use super::*;
use base64::Engine;
#[cfg(test)]
mod paging_tests;
#[cfg(feature = "synthetic-peer")]
mod profile;
#[cfg(feature = "synthetic-peer")]
pub(crate) use profile::prepare;
#[derive(Clone, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    version: u8,
    owner: String,
    kind: String,
    peer: u32,
    older: bool,
    roam: bool,
    sequence: u32,
    time: u32,
    random: u32,
}
fn resume(p: &Value, record: &Record, kind: &str, peer: u32) -> Result<Option<Cursor>, Value> {
    let Some(value) = p.get("cursor") else {
        return Ok(None);
    };
    let text = value.as_str().filter(|s| s.len() <= 1024).ok_or_else(bad)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(text)
        .map_err(|_| bad())?;
    let cursor: Cursor = serde_json::from_slice(&bytes).map_err(|_| bad())?;
    if cursor.version != 1
        || cursor.owner != record.uin
        || cursor.kind != kind
        || cursor.peer != peer
        || number(p, "message_id", Some(0))? != 0
        || p.get("reverse_order")
            .is_some_and(|_| boolean(p, "reverse_order", true).ok() != Some(cursor.older))
        || (!cursor.roam && cursor.sequence == 0)
        || (cursor.roam && (kind != "private" || !cursor.older || cursor.time == 0))
    {
        return Err(failed(1400, "HISTORY_CURSOR_INVALID"));
    }
    Ok(Some(cursor))
}
fn next(cursor: Cursor) -> Value {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(serde_json::to_vec(&cursor).unwrap())
        .into()
}
fn direction(p: &Value, anchor: i64, resumed: Option<&Cursor>) -> Result<bool, Value> {
    let requested = boolean(p, "reverse_order", true)?;
    Ok(resumed.map_or(anchor == 0 || requested, |c| c.older))
}
fn indexed_group_sequence(local: &Value, anchor: i64) -> Result<u32, Value> {
    let sequence = local["messages"][0]["message_seq"]
        .as_u64()
        .filter(|n| *n > 0 && *n <= u32::MAX.into());
    if anchor != 0 && sequence.is_none() {
        return Err(failed(100, "HISTORY_SEQUENCE_MISSING"));
    }
    Ok(sequence.unwrap_or(0) as u32)
}
fn page_size(actual: usize, requested: u32) -> Result<(), Value> {
    if actual > requested as usize {
        return Err(failed(100, "HISTORY_PAGE_LIMIT"));
    }
    Ok(())
}
pub(super) fn local_target(p: &Value) -> Result<Option<(&'static str, i64)>, Value> {
    if p.get("group_id").is_some() && p.get("user_id").is_some() {
        return Err(bad());
    }
    for (key, kind) in [("group_id", "group"), ("user_id", "private")] {
        if p.get(key).is_some() {
            return Ok(Some((kind, id(p, key)?)));
        }
    }
    Ok(None)
}
pub(super) fn check_local_target(
    message: &Value,
    target: Option<(&str, i64)>,
    owner: &str,
) -> Result<(), Value> {
    let Some((kind, want)) = target else {
        return Ok(());
    };
    let peer = if kind == "group" {
        integer(&message["group_id"])
    } else if integer(&message["user_id"]).is_some_and(|id| id.to_string() != owner) {
        integer(&message["user_id"])
    } else {
        integer(&message["target_id"])
    };
    if message["message_type"] != kind || peer != Some(want) {
        return Err(failed(1400, "MESSAGE_TARGET_MISMATCH"));
    }
    Ok(())
}
fn checkpoint(messages: &std::sync::Arc<std::sync::Mutex<Vec<Value>>>, cursor: Cursor) {
    let key = if cursor.kind == "group" {
        "message_seq"
    } else {
        "nt_sequence"
    };
    let next_cursor = if (!cursor.roam && cursor.sequence == 0) || (cursor.roam && cursor.time == 0)
    {
        Value::Null
    } else {
        next(cursor)
    };
    progress::checkpoint_history(
        messages.clone(),
        json!({"data":{"source":"qq","partial":true,"next_cursor":next_cursor},"next_cursor":next_cursor}),
        key,
    );
}
pub(super) async fn single(app: &App, record: &Record, p: &Value) -> Result<Value, Value> {
    if number(p, "message_id", Some(0))? != 0
        || p.get("group_id").is_some() == p.get("user_id").is_some()
    {
        return Err(bad());
    }
    let group = p.get("group_id").is_some();
    let peer = id(p, if group { "group_id" } else { "user_id" })? as u32;
    if p.get(if group { "nt_sequence" } else { "message_seq" })
        .is_some()
    {
        return Err(bad());
    }
    let seq = id(p, if group { "message_seq" } else { "nt_sequence" })? as u32;
    let manager = app.manager.as_ref().unwrap();
    let account = manager.account(Some(record.id)).await.map_err(from_error)?;
    let generation = account.status().await.generation;
    let uid = if group {
        String::new()
    } else {
        operations::uid(app, record, peer).await?
    };
    let body = if group {
        core::history::group_request(peer, seq, seq)
    } else {
        core::history::private_request(&uid, seq, seq)
    }
    .map_err(from_error)?;
    account.history_slot().await;
    if account.status().await.generation != generation {
        return Err(failed(100, "HISTORY_CONNECTION_CHANGED"));
    }
    let reply = account
        .request(
            if group {
                core::history::GROUP
            } else {
                core::history::PRIVATE
            }
            .into(),
            body,
        )
        .await
        .map_err(request_error)?;
    let rows = if group {
        core::history::group_response(&reply.body, peer, seq, seq)
    } else {
        core::history::private_response(
            &reply.body,
            record.uin.parse().unwrap(),
            peer,
            &uid,
            Some((seq, seq)),
        )
        .map(|v| v.messages)
    }
    .map_err(operations::business_error)?;
    if rows.len() != 1 {
        return Err(failed(100, "REMOTE_MESSAGE_UNAVAILABLE"));
    }
    messages::history_message(&manager.root_for(record), &record.uin, &rows[0]).map_err(from_error)
}

#[derive(Clone, Copy)]
struct PageQuery {
    range: Option<(u32, u32)>,
    time: u32,
    random: u32,
    count: u32,
}

/// One paging engine for sequence windows and private roaming. A fetch must
/// decode and validate the whole page before any message can enter the index.
async fn scan<F, Fut, I, IndexFuture>(
    mut cursor: Cursor,
    count: u32,
    mut fetch: F,
    mut index: I,
) -> Result<Value, Value>
where
    F: FnMut(PageQuery) -> Fut,
    Fut: std::future::Future<Output = Result<core::history::PrivatePage, Value>>,
    I: FnMut(core::message::Message) -> IndexFuture,
    IndexFuture: std::future::Future<Output = Result<Value, Value>>,
{
    let out = std::sync::Arc::new(std::sync::Mutex::new(Vec::with_capacity(count as usize)));
    let mut identities = HashMap::new();
    let mut cursors = std::collections::HashSet::from([(cursor.time, cursor.random)]);
    let mut complete = !cursor.roam && cursor.sequence == 0;
    for _ in 0..12 {
        let out_len = out.lock().unwrap().len();
        if complete || out_len >= count as usize {
            break;
        }
        checkpoint(&out, cursor.clone());
        let remain = count - out_len as u32;
        let range = if cursor.roam {
            None
        } else {
            let span = remain.min(30);
            Some(if cursor.older {
                (
                    cursor.sequence.saturating_sub(span - 1).max(1),
                    cursor.sequence,
                )
            } else {
                (cursor.sequence, cursor.sequence.saturating_add(span - 1))
            })
        };
        let page = fetch(PageQuery {
            range,
            time: cursor.time,
            random: cursor.random,
            count: remain,
        })
        .await?;
        page_size(
            page.messages.len(),
            range.map_or(remain, |(a, b)| b - a + 1),
        )?;
        if cursor.roam
            && !page.complete
            && (page.cursor.0 == 0 || page.cursor.0 > cursor.time || !cursors.insert(page.cursor))
        {
            return Err(failed(100, "HISTORY_CURSOR_STALLED"));
        }
        // Overlapping roam pages can repeat a boundary message. They may not
        // change the identity associated with an already observed sequence.
        let mut page_identities = HashMap::new();
        for message in &page.messages {
            let seq = if cursor.kind == "group" {
                message.sequence.parse::<u32>().ok()
            } else {
                message.nt_sequence
            }
            .filter(|n| *n > 0)
            .ok_or_else(|| failed(100, "HISTORY_SEQUENCE_MISSING"))?;
            let identity = json!([
                message.sender_uin,
                message.recipient_uin,
                message.group_uin,
                message.message_uid,
                message.random,
                message.time_seconds
            ]);
            if page_identities.insert(seq, identity.clone()).is_some()
                || identities.get(&seq).is_some_and(|old| *old != identity)
            {
                return Err(failed(100, "HISTORY_MESSAGE_IDENTITY_CONFLICT"));
            }
        }
        for message in &page.messages {
            let seq = if cursor.kind == "group" {
                message.sequence.parse::<u32>().unwrap()
            } else {
                message.nt_sequence.unwrap()
            };
            if !identities.contains_key(&seq) {
                let indexed = index(message.clone()).await?;
                out.lock().unwrap().push(indexed);
                // The retry cursor remains at this page until all its rows commit.
                checkpoint(&out, cursor.clone());
            }
        }
        identities.extend(page_identities);
        if let Some((a, b)) = range {
            cursor.sequence = if cursor.older {
                a - 1
            } else {
                b.checked_add(1).unwrap_or(0)
            };
            complete = cursor.sequence == 0;
        } else {
            complete = page.complete;
            (cursor.time, cursor.random) = page.cursor;
        }
    }
    progress::clear_history_checkpoint();
    let mut out = std::sync::Arc::try_unwrap(out)
        .unwrap()
        .into_inner()
        .unwrap();
    let key = if cursor.kind == "group" {
        "message_seq"
    } else {
        "nt_sequence"
    };
    out.sort_by_key(|v| v[key].as_u64().unwrap_or(0));
    let next_cursor = if complete { Value::Null } else { next(cursor) };
    Ok(
        json!({"messages":out,"source":"qq","partial":!complete && out.len()<count as usize,"next_cursor":next_cursor}),
    )
}
pub(super) async fn private(app: &App, record: &Record, p: &Value) -> Result<Value, Value> {
    let peer = id(p, "user_id")?;
    let anchor = number(p, "message_id", Some(0))?;
    let count = number(p, "count", Some(20))?;
    if !(0..=200).contains(&count) {
        return Err(bad());
    }
    let resumed = resume(p, record, "private", peer as u32)?;
    let older = direction(p, anchor, resumed.as_ref())?;
    let roam = resumed.as_ref().map_or(anchor == 0, |c| c.roam);
    let manager = app.manager.as_ref().unwrap();
    let root = manager.root_for(record);
    if count == 0 {
        return Ok(
            json!({"messages":[],"source":"not_queried","partial":false,"next_cursor":p.get("cursor").cloned().unwrap_or(Value::Null)}),
        );
    }
    let account = manager.account(Some(record.id)).await.map_err(from_error)?;
    let generation = account.status().await.generation;
    if !account.status().await.online {
        if resumed.is_some() {
            return Err(failed(100, "ACCOUNT_OFFLINE"));
        }
        let mut v = messages::run(root.clone(), move |root| {
            messages::history(root, "private", peer, anchor, count as u32, older)
        })
        .await
        .map_err(from_error)?;
        v["source"] = "local_index".into();
        v["partial"] = true.into();
        return Ok(v);
    }
    let uid = operations::uid(app, record, peer as u32).await?;
    let seq = if let Some(cursor) = &resumed {
        cursor.sequence
    } else if anchor == 0 {
        0
    } else {
        let v = messages::run(root.clone(), move |root| {
            messages::history(root, "private", peer, anchor, 1, older)
        })
        .await
        .map_err(from_error)?;
        v["messages"][0]["nt_sequence"]
            .as_u64()
            .filter(|n| *n > 0 && *n <= u32::MAX.into())
            .ok_or_else(|| failed(100, "HISTORY_NT_SEQUENCE_MISSING"))? as u32
    };
    let mut cursor = (
        (core::clock_micros().map_err(from_error)? / 1_000_000)
            .saturating_add(1)
            .min(u32::MAX.into()) as u32,
        0u32,
    );
    if let Some(c) = resumed {
        cursor = (c.time, c.random);
    }
    scan(
        Cursor {
            version: 1,
            owner: record.uin.clone(),
            kind: "private".into(),
            peer: peer as u32,
            older,
            roam,
            sequence: seq,
            time: cursor.0,
            random: cursor.1,
        },
        count as u32,
        |query| {
            let account = &account;
            let uid = &uid;
            async move {
                let (command, body) = if let Some((a, b)) = query.range {
                    (
                        core::history::PRIVATE,
                        core::history::private_request(uid, a, b),
                    )
                } else {
                    (
                        core::history::ROAM,
                        core::history::roam_request(uid, query.time, query.random, query.count),
                    )
                };
                account.history_slot().await;
                if account.status().await.generation != generation {
                    return Err(failed(100, "HISTORY_CONNECTION_CHANGED"));
                }
                let response = account
                    .request(command.into(), body.map_err(from_error)?)
                    .await
                    .map_err(request_error)?;
                core::history::private_response(
                    &response.body,
                    record.uin.parse().unwrap(),
                    peer as u32,
                    uid,
                    query.range,
                )
                .map_err(operations::business_error)
            }
        },
        |message| {
            let account = &account;
            async move { account.index_history(message).await.map_err(from_error) }
        },
    )
    .await
}
pub(super) async fn group(app: &App, record: &Record, p: &Value) -> Result<Value, Value> {
    let group = id(p, "group_id")?;
    let anchor = number(p, "message_id", Some(0))?;
    let count = number(p, "count", Some(20))?;
    if !(0..=200).contains(&count) {
        return Err(bad());
    }
    let resumed = resume(p, record, "group", group as u32)?;
    let older = direction(p, anchor, resumed.as_ref())?;
    let manager = app.manager.as_ref().unwrap();
    let root = manager.root_for(record);
    if count == 0 {
        return Ok(
            json!({"messages":[],"source":"not_queried","partial":false,"next_cursor":p.get("cursor").cloned().unwrap_or(Value::Null)}),
        );
    }
    let local = messages::run(root.clone(), move |root| {
        messages::history(root, "group", group, anchor, 1, older)
    })
    .await
    .map_err(from_error)?;
    let account = manager.account(Some(record.id)).await.map_err(from_error)?;
    if !account.status().await.online {
        if resumed.is_some() {
            return Err(failed(100, "ACCOUNT_OFFLINE"));
        }
        let mut v = messages::run(root.clone(), move |root| {
            messages::history(root, "group", group, anchor, count as u32, older)
        })
        .await
        .map_err(from_error)?;
        v["source"] = "local_index".into();
        v["partial"] = true.into();
        return Ok(v);
    }
    let mut sequence = if let Some(cursor) = &resumed {
        cursor.sequence
    } else {
        indexed_group_sequence(&local, anchor)?
    };
    if resumed.is_none() && anchor == 0 {
        let snapshot = manager
            .roster(
                record,
                Kind::GroupDetail(group as u32),
                true,
                Some(group as u32),
            )
            .await
            .map_err(from_error)?;
        let Snapshot::Detail(detail) = &*snapshot else {
            unreachable!()
        };
        sequence = detail["last_sequence"]
            .as_u64()
            .filter(|n| *n <= u32::MAX.into())
            .ok_or_else(|| failed(100, "HISTORY_SEQUENCE_MISSING"))? as u32;
        if sequence == 0 {
            return Ok(json!({"messages":[],"source":"qq","partial":false,"next_cursor":null}));
        }
    }
    let generation = account.status().await.generation;
    scan(
        Cursor {
            version: 1,
            owner: record.uin.clone(),
            kind: "group".into(),
            peer: group as u32,
            older,
            roam: false,
            sequence,
            time: 0,
            random: 0,
        },
        count as u32,
        |query| {
            let account = &account;
            async move {
                let (start, end) = query.range.unwrap();
                account.history_slot().await;
                if account.status().await.generation != generation {
                    return Err(failed(100, "HISTORY_CONNECTION_CHANGED"));
                }
                let body =
                    core::history::group_request(group as u32, start, end).map_err(from_error)?;
                let response = account
                    .request(core::history::GROUP.into(), body)
                    .await
                    .map_err(request_error)?;
                let messages =
                    core::history::group_response(&response.body, group as u32, start, end)
                        .map_err(operations::business_error)?;
                Ok(core::history::PrivatePage {
                    messages,
                    cursor: (0, 0),
                    complete: false,
                })
            }
        },
        |message| {
            let account = &account;
            async move { account.index_history(message).await.map_err(from_error) }
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_message_target_checks_both_directions_and_group_kind() {
        for message in [
            json!({"message_type":"private","user_id":42}),
            json!({"message_type":"private","user_id":123,"target_id":42}),
        ] {
            assert!(check_local_target(&message, Some(("private", 42)), "123").is_ok());
            assert_eq!(
                check_local_target(&message, Some(("private", 123)), "123").unwrap_err()["wording"],
                "MESSAGE_TARGET_MISMATCH"
            );
            assert!(check_local_target(&message, Some(("group", 42)), "123").is_err());
        }
        assert!(
            check_local_target(
                &json!({"message_type":"group","group_id":42}),
                Some(("group", 42)),
                "123"
            )
            .is_ok()
        );
        assert!(
            check_local_target(
                &json!({"message_type":"private","user_id":123}),
                Some(("private", 42)),
                "123"
            )
            .is_err()
        );
        for params in [
            json!({"group_id":42,"user_id":42}),
            json!({"user_id":0}),
            json!({"group_id":"bad"}),
        ] {
            assert!(local_target(&params).is_err());
        }
    }
    #[tokio::test]
    async fn history_error_checkpoint_is_ordered_and_binds_the_first_unread_window() {
        for kind in ["group", "private"] {
            let mut c = cursor();
            c.kind = kind.into();
            c.roam = false;
            c.sequence = 30;
            let messages = std::sync::Arc::new(std::sync::Mutex::new(vec![
                json!({"message_seq":32,"nt_sequence":32}),
                json!({"message_seq":31,"nt_sequence":31}),
            ]));
            let error = progress::run(Duration::from_millis(20), async move {
                checkpoint(&messages, c);
                Err(failed(100, "SYNTHETIC_HISTORY_FAILURE"))
            })
            .await
            .unwrap_err();
            let next = resume(&json!({"cursor":error["next_cursor"]}), &record(), kind, 9)
                .unwrap()
                .unwrap();
            assert_eq!(next.sequence, 30);
            assert_eq!(error["data"]["messages"][0]["message_seq"], 31);
            assert_eq!(error["data"]["partial"], true);
        }
    }
    fn record() -> Record {
        Record {
            id: Uuid::nil(),
            uin: "123".into(),
            label: String::new(),
            profile: Default::default(),
            pending_login: false,
            transfer_suspended: false,
            packet_debug: false,
            roster_cache: true,
        }
    }
    fn cursor() -> Cursor {
        Cursor {
            version: 1,
            owner: "123".into(),
            kind: "private".into(),
            peer: 9,
            older: true,
            roam: true,
            sequence: 0,
            time: u32::MAX,
            random: u32::MAX,
        }
    }
    #[test]
    fn cursor_binds_owner_peer_kind_anchor_direction_and_limits() {
        let p = json!({"cursor":next(cursor())});
        let result = resume(&p, &record(), "private", 9).unwrap().unwrap();
        assert_eq!((result.time, result.random), (u32::MAX, u32::MAX));
        assert!(resume(&p, &record(), "private", 10).is_err());
        assert!(resume(&p, &record(), "group", 9).is_err());
        let mut other = record();
        other.uin = "456".into();
        assert!(resume(&p, &other, "private", 9).is_err());
        for extra in [
            json!({"message_id":1}),
            json!({"reverse_order":false}),
            json!({"reverse_order":"bad"}),
        ] {
            let mut invalid = p.clone();
            invalid
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assert!(resume(&invalid, &record(), "private", 9).is_err());
        }
        let mut c = cursor();
        c.time = 0;
        assert!(resume(&json!({"cursor":next(c)}), &record(), "private", 9).is_err());
        let mut c = cursor();
        c.roam = false;
        assert!(resume(&json!({"cursor":next(c)}), &record(), "private", 9).is_err());
    }
    #[test]
    fn history_does_not_ignore_invalid_direction_or_missing_anchor_sequence() {
        assert!(direction(&json!({"reverse_order":"bad"}), 0, None).is_err());
        assert!(direction(&json!({"reverse_order":false}), 0, None).unwrap());
        assert!(!direction(&json!({"reverse_order":false}), 1, None).unwrap());
        for v in [
            json!({"messages":[]}),
            json!({"messages":[{"message_seq":u64::from(u32::MAX)+1}]}),
        ] {
            assert_eq!(
                indexed_group_sequence(&v, 1).unwrap_err()["message"],
                "HISTORY_SEQUENCE_MISSING"
            );
        }
        assert_eq!(
            indexed_group_sequence(&json!({"messages":[]}), 0).unwrap(),
            0
        );
        assert!(page_size(21, 20).is_err());
        assert!(page_size(20, 20).is_ok());
    }
}
