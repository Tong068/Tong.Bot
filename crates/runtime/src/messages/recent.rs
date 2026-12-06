use super::*;

pub fn recent_local(root: &Path, count: u32) -> Result<Vec<Value>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let conn = open(root)?;
    recent_local_from(&conn, count)
}
fn recent_local_from(conn: &Connection, count: u32) -> Result<Vec<Value>> {
    // History pages can arrive in reverse order. Local IDs record insertion,
    // not message order; NT sequence (private) and QQ sequence (group) break
    // ties within one timestamp before falling back to the local index.
    let mut query=conn.prepare("SELECT m.id,m.kind,m.peer,m.event FROM latest_messages l JOIN messages m ON m.id=l.id ORDER BY l.timestamp DESC,l.id DESC LIMIT ?1").map_err(db_error)?;
    let rows = query
        .query_map([count], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(db_error)?;
    rows.map(|row| {let (id,kind,peer,event)=row.map_err(db_error)?;let last=event_json(event,id)?;
        let mut value=json!({"chatType":if kind=="group"{2}else{1},"peerUin":peer.to_string(),"lastMsgTime":last["time"],"lastestMsg":last,"source":"owner_local_index"});
        if kind=="group" {if let Some(name)=last["group_name"].as_str(){value["peerName"]=name.into();}}
        else if last["user_id"]==peer&&let Some(name)=last["sender"]["nickname"].as_str(){value["peerName"]=name.into();}
        Ok(value)
    }).collect()
}
pub fn save_recent(
    root: &Path,
    contacts: Vec<crate::core::sso::sync::Contact>,
    unsupported: usize,
) -> Result<()> {
    save_recent_details(root, contacts, unsupported, None)
}
pub fn save_recent_details(
    root: &Path,
    contacts: Vec<crate::core::sso::sync::Contact>,
    unsupported: usize,
    skipped: Option<&crate::core::sso::sync::Skipped>,
) -> Result<()> {
    let mut conn = open(root)?;
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(db_error)?;
    save_recent_on(&tx, contacts, unsupported, skipped)?;
    tx.commit().map_err(db_error)
}
fn save_recent_on(
    tx: &Connection,
    contacts: Vec<crate::core::sso::sync::Contact>,
    unsupported: usize,
    skipped: Option<&crate::core::sso::sync::Skipped>,
) -> Result<()> {
    if let Some(s) = skipped {
        crate::core::check(
            s.non_qq_sessions
                .checked_add(s.unavailable_group_messages)
                .and_then(|n| n.checked_add(s.unsupported_messages))
                == Some(unsupported),
            "SYNC_METADATA_INVALID",
        )?;
    }
    let mut merged =
        std::collections::BTreeMap::<(&str, u32), crate::core::sso::sync::Contact>::new();
    for mut row in contacts {
        if let Some(old) = merged.get_mut(&(row.kind, row.peer)) {
            let newer = row.time > old.time
                || (row.time == old.time
                    && sequence(&row.value["lastMsgSeq"]) >= sequence(&old.value["lastMsgSeq"]));
            let (base, overlay) = if newer {
                (&mut old.value, &row.value)
            } else {
                (&mut row.value, &old.value)
            };
            let fields = base.as_object_mut().ok_or(Error {
                code: "MESSAGE_INDEX_INVALID",
            })?;
            for (key, value) in overlay.as_object().ok_or(Error {
                code: "MESSAGE_INDEX_INVALID",
            })? {
                fields.insert(key.clone(), value.clone());
            }
            if newer {
                old.time = row.time;
            } else {
                old.value = row.value;
            }
        } else {
            merged.insert((row.kind, row.peer), row);
        }
    }
    tx.execute("DELETE FROM recent_contacts", [])
        .map_err(db_error)?;
    for mut row in merged.into_values() {
        row.value["syncUnsupportedEntries"] = unsupported.into();
        tx.execute(
            "INSERT INTO recent_contacts(kind,peer,timestamp,contact) VALUES(?1,?2,?3,?4)",
            params![row.kind, row.peer, row.time, row.value.to_string()],
        )
        .map_err(db_error)?;
    }
    tx.execute("INSERT INTO recent_sync(id,unsupported) VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET unsupported=excluded.unsupported", [unsupported as u64]).map_err(db_error)?;
    tx.execute("DELETE FROM recent_sync_details", [])
        .map_err(db_error)?;
    if let Some(skipped) = skipped {
        tx.execute(
            "INSERT INTO recent_sync_details(id,details) VALUES(1,?1)",
            [serde_json::to_string(skipped).map_err(|_| Error {
                code: "SYNC_METADATA_INVALID",
            })?],
        )
        .map_err(db_error)?;
    }
    Ok(())
}
/// Merge server-provided conversations with newer locally received messages.
/// A server sequence with no indexed body is never replaced by an older body.
pub fn recent(root: &Path, count: u32) -> Result<Vec<Value>> {
    recent_with_metadata(root, count).map(|(contacts, _)| contacts)
}
/// Read contacts and the completed synchronization metadata from one snapshot.
/// None means not queried or no completed snapshot, never zero skipped entries.
pub fn recent_with_metadata(root: &Path, count: u32) -> Result<(Vec<Value>, Option<u64>)> {
    recent_with_details(root, count).map(|(contacts, unsupported, _)| (contacts, unsupported))
}
pub fn recent_with_details(
    root: &Path,
    count: u32,
) -> Result<(
    Vec<Value>,
    Option<u64>,
    Option<crate::core::sso::sync::Skipped>,
)> {
    if count == 0 {
        return Ok((Vec::new(), None, None));
    }
    let mut conn = open(root)?;
    let tx = conn.transaction().map_err(db_error)?;
    let local = recent_local_from(&tx, count)?;
    let unsupported = tx
        .query_row("SELECT unsupported FROM recent_sync WHERE id=1", [], |r| {
            r.get::<_, u64>(0)
        })
        .optional()
        .map_err(db_error)?;
    let skipped: Option<String> = tx
        .query_row(
            "SELECT details FROM recent_sync_details WHERE id=1",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_error)?;
    let skipped = skipped
        .map(|v| {
            serde_json::from_str(&v).map_err(|_| Error {
                code: "SYNC_METADATA_INVALID",
            })
        })
        .transpose()?;
    let mut query = tx
        .prepare("SELECT contact FROM recent_contacts ORDER BY timestamp DESC,kind,peer LIMIT ?1")
        .map_err(db_error)?;
    let server = query
        .query_map([count], |r| r.get::<_, String>(0))
        .map_err(db_error)?;
    let mut merged = std::collections::HashMap::new();
    for raw in server {
        let value: Value = serde_json::from_str(&raw.map_err(db_error)?).map_err(|_| Error {
            code: "MESSAGE_INDEX_INVALID",
        })?;
        let key = (
            value["chatType"].as_u64().unwrap_or(0),
            value["peerUin"].as_str().unwrap_or("").to_owned(),
        );
        merged.insert(key, value);
    }
    for mut row in local {
        let key = (
            row["chatType"].as_u64().unwrap_or(0),
            row["peerUin"].as_str().unwrap_or("").to_owned(),
        );
        let local_time = row["lastestMsg"]["time"].as_u64().unwrap_or(0);
        if let Some(server) = merged.get_mut(&key) {
            if is_current_message(server, &row["lastestMsg"]) {
                server["lastestMsg"] = row["lastestMsg"].take();
                server["lastMsgTime"] = local_time.into();
                server["source"] = "owner_server_sync_and_local_index".into();
                if server.get("peerName").is_none()
                    && let Some(name) = row.get("peerName")
                {
                    server["peerName"] = name.clone();
                }
            }
        } else {
            row["lastMsgTime"] = local_time.into();
            merged.insert(key, row);
        }
    }
    let mut out: Vec<_> = merged.into_values().collect();
    out.sort_by(|a, b| {
        b["lastMsgTime"]
            .as_u64()
            .cmp(&a["lastMsgTime"].as_u64())
            .then_with(|| a["chatType"].as_u64().cmp(&b["chatType"].as_u64()))
            .then_with(|| a["peerUin"].as_str().cmp(&b["peerUin"].as_str()))
    });
    out.truncate(count as usize);
    Ok((out, unsupported, skipped))
}

fn sequence(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

fn is_current_message(server: &Value, local: &Value) -> bool {
    let local_time = local["time"].as_u64().unwrap_or(0);
    let server_time = server["lastMsgTime"].as_u64().unwrap_or(0);
    if local_time != server_time {
        return local_time > server_time;
    }
    let Some(last) = sequence(&server["lastMsgSeq"]).filter(|n| *n != 0) else {
        return true;
    };
    // A C2C client sequence is not the NT history sequence. Do not compare
    // different sequence domains or attach an older same-second body.
    let key = if server["chatType"] == 2 {
        "message_seq"
    } else {
        "nt_sequence"
    };
    sequence(&local[key]).is_some_and(|n| n >= last)
}

/// History bodies and synchronization metadata become visible together.
pub fn save_sync(
    root: &Path,
    owner: &str,
    messages: &[Message],
    contacts: Vec<crate::core::sso::sync::Contact>,
    unsupported: usize,
    skipped: &crate::core::sso::sync::Skipped,
) -> Result<()> {
    let mut conn = open(root)?;
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(db_error)?;
    for message in messages {
        history_message_on(&tx, owner, message)?;
    }
    save_recent_on(&tx, contacts, unsupported, Some(skipped))?;
    tx.commit().map_err(db_error)
}
