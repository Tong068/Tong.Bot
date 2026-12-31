//! Owner-bound callbacks and persisted notification references.
use super::*;
mod transcription;
use tong_runtime::{
    account::{Account, OwnerPush},
    core::{
        codec::{self, bytes as b, uint as u},
        message_actions::scalar,
    },
};
async fn generation(account: &Account, want: u64) -> Result<(), Value> {
    let status = account.status().await;
    if !status.online || status.generation != want {
        Err(unknown("INTERACTION_CONNECTION_CHANGED"))
    } else {
        Ok(())
    }
}
fn unknown(code: &str) -> Value {
    let mut e = failed(100, code);
    e["delivery"] = "unknown".into();
    e
}
fn reaction_rows(
    p: &Value,
    observed: Result<Vec<Value>, Error>,
) -> Result<(Vec<Value>, &'static str), Value> {
    let Some(codes) = p.get("emoji_ids") else {
        return observed
            .map(|rows| (rows, "observed_pushes"))
            .map_err(from_error);
    };
    let codes = codes
        .as_array()
        .filter(|v| !v.is_empty() && v.len() <= 32)
        .ok_or_else(bad)?;
    let mut seen = std::collections::HashSet::new();
    let mut rows = Vec::new();
    for code in codes {
        let code = code
            .as_str()
            .filter(|v| !v.is_empty() && v.len() <= 64 && v.bytes().all(|v| v.is_ascii_digit()))
            .ok_or_else(bad)?;
        if !seen.insert(code) {
            return Err(bad());
        }
        rows.push(json!({"emoji_id":code}));
    }
    Ok((rows, "requested_codes"))
}
async fn next(
    account: &Account,
    want: u64,
    rx: &mut tokio::sync::broadcast::Receiver<(u64, OwnerPush)>,
) -> Result<OwnerPush, Value> {
    loop {
        generation(account, want).await?;
        tokio::select! {value=rx.recv()=>{let (epoch,event)=value.map_err(|_|unknown("INTERACTION_CALLBACK_GAP"))?;if epoch!=want{return Err(unknown("INTERACTION_CONNECTION_CHANGED"));}return Ok(event);},_=tokio::time::sleep(Duration::from_millis(200))=>{}}
    }
}
async fn transcription(app: &App, r: &Record, p: &Value) -> Result<Value, Value> {
    let manager = app.manager.as_ref().unwrap();
    let root = manager.root_for(r);
    let message = messages::get(&root, number(p, "message_id", None)?).map_err(from_error)?;
    let records = message["message"]
        .as_array()
        .ok_or_else(bad)?
        .iter()
        .filter(|p| p["type"] == "record")
        .collect::<Vec<_>>();
    if records.len() != 1 {
        return Err(failed(100, "PTT_MESSAGE_NOT_UNIQUE"));
    }
    let resource = messages::resource(
        &root,
        records[0]["data"]["file"].as_str().ok_or_else(bad)?,
        Some("record"),
    )
    .map_err(from_error)?;
    let owner = r.uin.parse::<u32>().unwrap();
    let group = message["message_type"] == "group";
    let sender = message["user_id"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n > 0)
        .ok_or_else(|| failed(100, "MESSAGE_SENDER_MISSING"))?;
    let receiver = if group {
        message["group_id"].as_u64()
    } else if sender == owner {
        message["target_id"].as_u64()
    } else {
        Some(owner.into())
    }
    .and_then(|n| u32::try_from(n).ok())
    .filter(|n| *n > 0)
    .ok_or_else(|| failed(100, "MESSAGE_PEER_MISSING"))?;
    // Per-invocation nonce prevents a late callback for the same message satisfying a new call.
    let nonce = u64::from_le_bytes(core::random().map_err(from_error)?) | 1;
    let (cmd, body) = core::interactions::transcribe(&core::interactions::Transcription {
        id: nonce,
        sender,
        receiver,
        group,
        resource: &resource,
    })
    .map_err(from_error)?;
    let wire_uuid = core::media::legacy_ptt::wire_uuid(&resource).map_err(from_error)?;
    let account = manager.account(Some(r.id)).await.map_err(from_error)?;
    let epoch = account.status().await.generation;
    let rx = tokio::sync::Mutex::new(account.owner_pushes());
    transcription::run(
        transcription::Context {
            group,
            nonce,
            sender,
            receiver,
            uuid: wire_uuid,
        },
        async {
            generation(&account, epoch).await?;
            let response = account
                .request(cmd.into(), body)
                .await
                .map_err(request_error)?;
            Ok(response.body)
        },
        || async { next(&account, epoch, &mut *rx.lock().await).await },
        Duration::from_secs(20),
    )
    .await
}
async fn ai(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    let group = id(p, "group_id")? as u32;
    let character = operations::string(p, "character", None)?;
    let text = operations::string(p, "text", None)?;
    let chat = group_admin::word(p, "chat_type", Some(1))?;
    if character.is_empty()
        || character.len() > 256
        || text.trim().is_empty()
        || text.len() > 4096
        || chat > u32::MAX.into()
    {
        return Err(bad());
    }
    let manager = app.manager.as_ref().unwrap();
    let root = manager.root_for(r);
    let owner = r.uin.parse::<u32>().unwrap();
    let account = manager.account(Some(r.id)).await.map_err(from_error)?;
    let epoch = account.status().await.generation;
    let mut rx = account.owner_pushes();
    let session = u32::from_le_bytes(core::random().map_err(from_error)?) | 1;
    let body = [
        u(1, group.into()),
        b(2, character),
        b(3, text),
        u(4, chat),
        b(5, u(1, session.into())),
    ]
    .concat();
    tokio::time::timeout(Duration::from_secs(60), async {
        let mut found = None;
        for _ in 0..30 {
            generation(&account, epoch).await?;
            let f = operations::oidb(app, r, 0x929b, 0, body.clone(), true).await?;
            generation(&account, epoch).await?;
            if scalar(&f, 1).map_err(operations::business_error)? != 0 {
                let mut e = failed(100, "AI_VOICE_REJECTED");
                e["delivery"] = "server-rejected".into();
                return Err(e);
            }
            if let Some(info) = codec::blob(&f, 4)
                .map_err(operations::business_error)?
                .filter(|v| !v.is_empty())
            {
                let resource = core::media::resource(info, 22, Some(group))
                    .map_err(operations::business_error)?;
                messages::save_resource(&root, &resource).map_err(from_error)?;
                found = Some(resource);
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        let resource = found.ok_or_else(|| unknown("AI_VOICE_RENDER_TIMEOUT"))?;
        if name == "get_ai_record" {
            return Ok(resources::info(app, r, &resource.id, Some("record"))
                .await?
                .url
                .into());
        }
        // 0x929b already publishes the voice. Never send a second PbSendMsg.
        loop {
            if let OwnerPush::Message(m) = next(&account, epoch, &mut rx).await?
                && m["message_type"] == "group"
                && m["group_id"] == group
                && m["user_id"] == owner
                && m["message_seq"].as_u64().is_some_and(|v| v > 0)
                && m["message"].as_array().is_some_and(|parts| {
                    parts
                        .iter()
                        .any(|p| p["type"] == "record" && p["data"]["file"] == resource.id)
                })
            {
                let id = m["message_id"]
                    .as_i64()
                    .ok_or_else(|| unknown("MESSAGE_INDEX_INVALID"))?;
                messages::claim_receipt(&root, id).map_err(|e| unknown(e.code))?;
                return Ok(json!({"message_id":id,"delivery":"server-accepted"}));
            }
        }
    })
    .await
    .map_err(|_| unknown("AI_VOICE_RECEIPT_TIMEOUT"))?
}
pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    if name == "fetch_ptt_text" {
        return transcription(app, r, p).await;
    }
    if matches!(name, "get_ai_record" | "send_group_ai_record") {
        return ai(app, r, name, p).await;
    }
    let manager = app.manager.as_ref().unwrap();
    let root = manager.root_for(r);
    if name == "get_msg_emoji_likes" {
        let m = messages::get(&root, number(p, "message_id", None)?).map_err(from_error)?;
        if m["message_type"] != "group" {
            return Err(failed(100, "GROUP_MESSAGE_REQUIRED"));
        }
        let group = m["group_id"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(bad)?;
        let seq = m["message_seq"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(bad)?;
        let (rows, source) = reaction_rows(
            p,
            if p.get("emoji_ids").is_some() {
                Ok(vec![])
            } else {
                messages::reaction_summary(&root, group, seq)
            },
        )?;
        return reaction_summary(rows, source, |emoji| async move {
            queries::reactions(
                app,
                r,
                "get_emoji_likes",
                &json!({"emoji_id":emoji}),
                group,
                seq,
            )
            .await
        })
        .await;
    }
    let id = operations::string(p, "poke_id", None)?;
    if id.len() != 48
        || !id.starts_with("poke_")
        || !id[5..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    {
        return Err(bad());
    }
    let lock = app
        .interaction_operations
        .lock()
        .await
        .entry(r.id)
        .or_default()
        .clone();
    let _guard = lock.lock().await;
    let fallback = boolean(p, "allow_group_uid_fallback", false)?;
    let account = manager.account(Some(r.id)).await.map_err(from_error)?;
    recall_once(&root, id, fallback, |body| async move {
        let response = account
            .request("OidbSvcTrpcTcp.0xf51_1".into(), body)
            .await
            .map_err(request_error)?;
        Ok(response.body)
    })
    .await
}
async fn reaction_summary<F, Fut>(
    mut rows: Vec<Value>,
    source: &str,
    mut fetch: F,
) -> Result<Value, Value>
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = Result<Value, Value>>,
{
    let mut completed = Vec::new();
    for row in &mut rows {
        let emoji = row["emoji_id"].as_str().ok_or_else(bad)?.to_owned();
        let fields = json!({"completed_reactions":completed,"emoji_id":emoji,"read_stage":"reaction_summary"});
        progress::checkpoint(fields.clone());
        let result = fetch(emoji)
            .await
            .map_err(|e| progress::preserve(e, &fields))?;
        let users = result["emoji_like_list"]
            .as_array()
            .ok_or_else(|| progress::preserve(failed(100, "REACTION_FORMAT"), &fields))?
            .iter()
            .map(|v| {
                let user = v["user_id"]
                    .as_str()
                    .and_then(|s| s.parse::<u32>().ok())
                    .filter(|n| *n > 0)
                    .ok_or_else(|| {
                        progress::preserve(failed(100, "REACTION_IDENTITY_MISSING"), &fields)
                    })?;
                Ok(json!({"user_id":user}))
            })
            .collect::<Result<Vec<_>, Value>>()?;
        row["count"] = users.len().into();
        row["users"] = users.into();
        row["emoji_type"] = if row["emoji_id"].as_str().unwrap().len() > 3 {
            2
        } else {
            1
        }
        .into();
        row["summary_complete"] = false.into();
        row["source"] = source.into();
        progress::append("completed_reactions", row.clone());
        completed.push(row.clone());
    }
    Ok(rows.into())
}
async fn recall_once<F, Fut>(
    root: &std::path::Path,
    id: &str,
    fallback: bool,
    send: F,
) -> Result<Value, Value>
where
    F: FnOnce(Vec<u8>) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<u8>, Value>>,
{
    let target = messages::poke_target(root, id).map_err(from_error)?;
    let body = core::interactions::recall(&target, fallback).map_err(from_error)?;
    single_use::execute(&root, &format!("recall:{id}"), || async {
        let response = send(core::oidb::request(0xf51, 1, &body, false)).await?;
        let f = codec::decode(&response, 2048).map_err(operations::business_error)?;
        if codec::scalar(&f, 1).map_err(operations::business_error)? != Some(0xf51)
            || codec::scalar(&f, 2).map_err(operations::business_error)? != Some(1)
        {
            return Err(unknown("POKE_REPLY_MISMATCH"));
        }
        // A matching OIDB envelope may omit the default zero result. The
        // reference protocol explicitly accepts this bodyless success ACK.
        core::oidb::response(&response, 0xf51, 1, false).map_err(operations::business_error)?;
        messages::poke_recalled(&root, id).map_err(|e| {
            let mut e = from_error(e);
            e["delivery"] = "server-accepted".into();
            e
        })?;
        Ok(Value::Null)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn requested_reaction_summary_preserves_completed_codes_on_failure_and_cancellation() {
        for mode in ["ok", "denied", "cancel", "identity"] {
            let calls = std::cell::RefCell::new(Vec::new());
            let (rows, source) =
                reaction_rows(&json!({"emoji_ids":["66","128512"]}), Ok(vec![])).unwrap();
            let result = progress::run(
                Duration::from_millis(15),
                reaction_summary(rows, source, |code| {
                    calls.borrow_mut().push(code.clone());
                    async move {
                        if code == "128512" {
                            if mode == "cancel" {
                                return std::future::pending().await;
                            }
                            if mode == "denied" {
                                return Err(failed(100, "OIDB_REJECTED"));
                            }
                            if mode == "identity" {
                                return Ok(json!({"emoji_like_list":[{"user_id":"4294967296"}]}));
                            }
                        }
                        Ok(json!({"emoji_like_list":[{"user_id":"42"},{"user_id":"43"}]}))
                    }
                }),
            )
            .await;
            assert_eq!(*calls.borrow(), ["66", "128512"]);
            if mode == "ok" {
                let value = result.unwrap();
                assert_eq!(value[1]["count"], 2);
                assert_eq!(value[1]["users"], json!([{"user_id":42},{"user_id":43}]));
                assert_eq!(value[1]["summary_complete"], false);
                assert_eq!(value[1]["source"], "requested_codes");
                assert!(value[1].get("last_reaction_time").is_none());
            } else {
                let error = result.unwrap_err();
                assert_eq!(error["completed_reactions"].as_array().unwrap().len(), 1);
                assert_eq!(error["completed_reactions"][0]["emoji_id"], "66");
                assert_eq!(error["emoji_id"], "128512");
            }
        }
    }
    fn synthetic_poke(group: bool) -> core::interactions::Poke {
        core::interactions::Poke {
            group,
            peer: 456,
            actor: "u_owner".into(),
            target: "u_peer".into(),
            from: 123,
            from_uid: "u_owner".into(),
            to: 456,
            to_uid: "u_peer".into(),
            sequence: 42,
            timestamp: 123456,
            message_uid: 789,
            business: 1,
            tips: 2,
            recallable: true,
            action: "poke".into(),
            action_img_url: String::new(),
            suffix: String::new(),
        }
    }
    #[tokio::test]
    async fn poke_recall_uses_owner_reference_exact_wire_ack_and_never_replays_unknown_result() {
        for group in [false, true] {
            for mode in [
                "ok",
                "default-zero",
                "mismatch",
                "denied",
                "cancel",
                "empty",
            ] {
                let tmp = tempfile::tempdir().unwrap();
                let root = tmp.path().join(".private/owner");
                let event = messages::poke(&root, 123, "u_owner", synthetic_poke(group))
                    .unwrap()
                    .unwrap();
                let id = event["poke_id"].as_str().unwrap();
                let calls = std::cell::Cell::new(0);
                if group {
                    assert_eq!(
                        recall_once(&root, id, false, |_| async {
                            panic!("fallback must be explicitly opted in")
                        })
                        .await
                        .unwrap_err()["wording"],
                        "POKE_GROUP_UID_FALLBACK_REQUIRED"
                    );
                }
                let result = progress::run(
                    Duration::from_millis(10),
                    recall_once(&root, id, group, |body| {
                        calls.set(calls.get() + 1);
                        async move {
                            let env = codec::decode(&body, 128).unwrap();
                            assert_eq!(codec::scalar(&env, 1).unwrap(), Some(0xf51));
                            let request =
                                codec::decode(codec::blob(&env, 4).unwrap().unwrap(), 128).unwrap();
                            let target = codec::decode(
                                codec::blob(&request, if group { 2 } else { 1 })
                                    .unwrap()
                                    .unwrap(),
                                128,
                            )
                            .unwrap();
                            assert_eq!(scalar(&target, 1).unwrap(), 456);
                            assert_eq!(scalar(&target, 3).unwrap(), 42);
                            assert_eq!(scalar(&target, 4).unwrap(), 123456);
                            assert_eq!(scalar(&target, 5).unwrap(), 789);
                            if mode == "cancel" {
                                return std::future::pending().await;
                            }
                            if mode == "empty" {
                                return Ok(vec![]);
                            }
                            Ok([
                                u(1, if mode == "mismatch" { 0xf52 } else { 0xf51 }),
                                u(2, 1),
                                if mode == "default-zero" {
                                    vec![]
                                } else {
                                    u(3, if mode == "denied" { 7 } else { 0 })
                                },
                            ]
                            .concat())
                        }
                    }),
                )
                .await;
                assert_eq!(calls.get(), 1);
                if matches!(mode, "ok" | "default-zero") {
                    assert!(result.is_ok());
                    assert_eq!(
                        messages::poke_target(&root, id).unwrap_err().code,
                        "POKE_ALREADY_RECALLED"
                    );
                } else {
                    let error = result.unwrap_err();
                    assert_eq!(
                        error["delivery"],
                        if mode == "denied" {
                            "server-rejected"
                        } else {
                            "unknown"
                        }
                    );
                    assert!(messages::poke_target(&root, id).is_ok());
                    if mode != "denied" {
                        let error = recall_once(&root, id, group, |_| async {
                            panic!("unknown recall must not retry")
                        })
                        .await
                        .unwrap_err();
                        assert_eq!(error["previous_delivery"], "unknown");
                    }
                }
                assert!(
                    recall_once(&tmp.path().join(".private/other"), id, group, |_| async {
                        panic!("cross-owner target must not dispatch")
                    })
                    .await
                    .is_err()
                );
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let mut poke = synthetic_poke(false);
        poke.actor = "u_peer".into();
        let event = messages::poke(&tmp.path().join(".private"), 123, "u_owner", poke)
            .unwrap()
            .unwrap();
        assert!(event.get("poke_id").is_none());
    }
    #[test]
    fn reaction_summary_can_query_explicit_codes_without_inventing_discovery() {
        let missing = || {
            Err(Error {
                code: "REACTION_SUMMARY_NOT_OBSERVED",
            })
        };
        assert!(reaction_rows(&json!({}), missing()).is_err());
        let (rows, source) =
            reaction_rows(&json!({"emoji_ids":["128077","1"]}), missing()).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(source, "requested_codes");
        for p in [
            json!({"emoji_ids":[]}),
            json!({"emoji_ids":["1","1"]}),
            json!({"emoji_ids":["x"]}),
        ] {
            assert!(reaction_rows(&p, missing()).is_err());
        }
    }
}
