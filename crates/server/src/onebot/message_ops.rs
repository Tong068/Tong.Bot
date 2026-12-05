use super::*;
use tong_runtime::core::{
    codec::{bytes, uint},
    message_actions as wire,
};
pub(super) async fn execute(
    app: &App,
    record: &Record,
    name: &str,
    p: &Value,
) -> Result<Value, Value> {
    let manager = app.manager.as_ref().unwrap();
    let root = manager.root_for(record);
    let account = manager.account(Some(record.id)).await.map_err(from_error)?;
    let owner = record.uin.parse::<u32>().unwrap();
    if name == "_mark_all_as_read" {
        let groups = manager
            .roster(record, Kind::Groups, false, None)
            .await
            .map_err(from_error)?;
        let friends = manager
            .roster(record, Kind::Friends, false, None)
            .await
            .map_err(from_error)?;
        let mut targets = Vec::new();
        if let Snapshot::Groups(groups) = &*groups {
            for g in groups {
                targets.push(target(true, g.group_id, String::new()));
            }
        }
        if let Snapshot::Friends(friends) = &*friends {
            for f in &friends.friends {
                if !f.uid.starts_with("u_") || f.uid.len() <= 2 {
                    return Err(failed(100, "USER_UID_UNAVAILABLE"));
                }
                targets.push(target(false, f.user_id, f.uid.clone()));
            }
        }
        for chunk in targets.chunks(100) {
            mark(&account, chunk).await?;
        }
        return Ok(Value::Null);
    }
    let m = messages::get(&root, number(p, "message_id", None)?).map_err(from_error)?;
    let group = m["message_type"] == "group";
    let peer = if group {
        m["group_id"].as_u64()
    } else if m["user_id"] == owner {
        m["target_id"].as_u64()
    } else {
        m["user_id"].as_u64()
    }
    .filter(|n| *n > 0 && *n <= u32::MAX.into())
    .ok_or_else(|| failed(100, "MESSAGE_PEER_MISSING"))? as u32;
    if p.get("group_id").is_some() && (!group || id(p, "group_id")? != i64::from(peer)) {
        return Err(bad());
    }
    if name.starts_with("mark_") {
        if (name == "mark_group_msg_as_read" && !group)
            || (name == "mark_private_msg_as_read" && group)
        {
            return Err(bad());
        }
        for key in ["group_id", "user_id", "target_id"] {
            if p.get(key).is_some() && id(p, key)? != i64::from(peer) {
                return Err(bad());
            }
        }
        let uid = if group {
            String::new()
        } else {
            operations::uid(app, record, peer).await?
        };
        mark(&account, &[target(group, peer, uid)]).await?;
        return Ok(Value::Null);
    }
    let required = |key| {
        m[key]
            .as_u64()
            .filter(|v| *v <= u32::MAX.into())
            .map(|v| v as u32)
            .ok_or_else(|| failed(100, "MESSAGE_CONTEXT_MISSING"))
    };
    let sequence = required(if group { "message_seq" } else { "nt_sequence" })?;
    if sequence == 0 {
        return Err(failed(100, "MESSAGE_CONTEXT_MISSING"));
    }
    if matches!(name, "get_emoji_likes" | "fetch_emoji_like") {
        if !group {
            return Err(failed(100, "GROUP_MESSAGE_REQUIRED"));
        }
        return queries::reactions(app, record, name, p, peer, sequence).await;
    }
    if name.ends_with("group_todo") {
        if !group || id(p, "group_id")? != i64::from(peer) {
            return Err(bad());
        }
        let method = match name {
            "set_group_todo" => 1,
            "complete_group_todo" => 2,
            _ => 3,
        };
        operations::oidb(
            app,
            record,
            0xf90,
            method,
            [uint(1, peer.into()), uint(2, sequence.into())].concat(),
            false,
        )
        .await?;
        return Ok(Value::Null);
    }
    if name == "delete_msg" {
        let (command, body) = if group {
            (wire::GROUP_RECALL, wire::group_recall(peer, sequence))
        } else {
            if m["user_id"] != owner {
                return Err(failed(100, "PRIVATE_RECALL_NOT_OWN_MESSAGE"));
            }
            (
                wire::PRIVATE_RECALL,
                wire::private_recall(
                    &operations::uid(app, record, peer).await?,
                    required("client_sequence")?,
                    sequence,
                    required("message_random")?,
                    required("time")?,
                ),
            )
        };
        let response = account
            .request(command.into(), body)
            .await
            .map_err(request_error)?;
        wire::recall_response_for(&response.body, !group, sequence, group.then_some(peer))
            .map_err(operations::business_error)?;
    } else {
        if !group {
            return Err(failed(100, "GROUP_MESSAGE_REQUIRED"));
        }
        let (service, method, body) = if matches!(name, "set_msg_emoji_like" | "set_group_reaction")
        {
            let code = match &p[if name == "set_group_reaction" {
                "code"
            } else {
                "emoji_id"
            }] {
                Value::String(s) => s.clone(),
                v if v.as_u64().is_some() => v.to_string(),
                _ => return Err(bad()),
            };
            if code.is_empty() || code.len() > 64 || !code.bytes().all(|b| b.is_ascii_digit()) {
                return Err(bad());
            }
            (
                0x9082,
                if boolean(
                    p,
                    if name == "set_group_reaction" {
                        "is_set"
                    } else {
                        "set"
                    },
                    true,
                )? {
                    1
                } else {
                    2
                },
                [
                    uint(2, peer.into()),
                    uint(3, sequence.into()),
                    bytes(4, &code),
                    uint(5, if code.len() > 3 { 2 } else { 1 }),
                    uint(6, 0),
                    uint(7, 0),
                ]
                .concat(),
            )
        } else {
            (
                0xeac,
                if name == "set_essence_msg" { 1 } else { 2 },
                [
                    uint(1, peer.into()),
                    uint(2, sequence.into()),
                    uint(3, required("message_random")?.into()),
                ]
                .concat(),
            )
        };
        operations::oidb(app, record, service, method, body, false).await?;
    }
    Ok(Value::Null)
}
fn target(group: bool, id: u32, uid: String) -> wire::ReadTarget {
    wire::ReadTarget {
        group,
        id,
        uid,
        read: 0,
        latest: 0,
        time: 0,
    }
}
async fn mark(
    account: &tong_runtime::account::Account,
    targets: &[wire::ReadTarget],
) -> Result<(), Value> {
    if targets.is_empty() {
        return Ok(());
    }
    let generation = account.status().await.generation;
    account.history_slot().await;
    let r = account
        .request(wire::READ.into(), wire::read_request(targets, false))
        .await
        .map_err(request_error)?;
    let pending: Vec<_> = wire::read_response(&r.body, targets, false)
        .map_err(operations::business_error)?
        .into_iter()
        .filter(|t| t.latest > t.read)
        .collect();
    if !pending.is_empty() {
        account.history_slot().await;
        if account.status().await.generation != generation {
            return Err(failed(100, "READ_CONNECTION_CHANGED"));
        }
        let r = account
            .request(wire::READ.into(), wire::read_request(&pending, true))
            .await
            .map_err(request_error)?;
        wire::read_response(&r.body, &pending, true).map_err(operations::business_error)?;
    }
    Ok(())
}
