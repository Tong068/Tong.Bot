use super::*;

pub fn recall(
    root: &Path,
    owner: u32,
    own_uid: &str,
    n: crate::core::message::recall::Recall,
) -> Result<Option<Value>> {
    let conn = open(root)?;
    let author = resolve_notice_user(&conn, owner, own_uid, &n.author)?;
    let operator = n
        .operator
        .as_deref()
        .map(|uid| resolve_notice_user(&conn, owner, own_uid, uid))
        .transpose()?
        .unwrap_or(0);
    let (kind, peer) = if let Some(group) = n.group {
        ("group", group)
    } else {
        let recipient = resolve_notice_user(
            &conn,
            owner,
            own_uid,
            n.recipient.as_deref().ok_or(Error {
                code: "RECALL_FORMAT",
            })?,
        )?;
        crate::core::check(
            author == owner || recipient == owner,
            "RECALL_OWNER_MISMATCH",
        )?;
        ("private", if author == owner { recipient } else { author })
    };
    let mut stmt=conn.prepare("SELECT id,event FROM messages WHERE kind=?1 AND peer=?2 AND json_extract(event,'$.user_id')=?3 AND (CASE WHEN kind='private' THEN COALESCE(json_extract(event,'$.nt_sequence'),json_extract(event,'$.message_seq')) ELSE json_extract(event,'$.message_seq') END)=?4 LIMIT 17").map_err(db_error)?;
    let rows = stmt
        .query_map(params![kind, peer, author, n.sequence], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(db_error)?;
    let mut matches = Vec::new();
    for row in rows {
        let (id, raw) = row.map_err(db_error)?;
        let row = event_json(raw, id)?;
        if n.message_time
            .is_some_and(|t| row["time"].as_u64() != Some(t))
            || n.random
                .is_some_and(|r| row["message_random"].as_u64() != Some(r.into()))
        {
            continue;
        }
        matches.push(id);
    }
    crate::core::check(matches.len() <= 1, "MESSAGE_IDENTITY_CONFLICT")?;
    // Missing notification time is normal in protobuf control pushes. Use the
    // receipt time, never the original message's timestamp, in that case.
    let time = if n.time == 0 {
        crate::core::clock_micros()? / 1_000_000
    } else {
        n.time
    };
    let mut event = json!({"post_type":"notice","notice_type":if n.group.is_some(){"group_recall"}else{"friend_recall"},
        "time":time,"self_id":owner,"user_id":author,"message_seq":n.sequence,
        "message_id":matches.first().copied().unwrap_or(0),"message_id_available":!matches.is_empty()});
    if let Some(group) = n.group {
        event["group_id"] = group.into();
        event["operator_id"] = operator.into();
    }
    unique_notice(&conn, n.identity, event)
}
