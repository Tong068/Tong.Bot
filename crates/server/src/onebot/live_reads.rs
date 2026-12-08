//! Explicitly opted-in read-only acceptance through the actual OneBot dispatcher.
//! No listeners, adapters, tracing subscriber, raw result artifacts or writes.
//! Interactive mode retains the same QQ connection and signing owner until an
//! explicit `quit` command. Real results and selector values stay in memory.
use super::*;
mod qzone_test;

fn allowed(action: &str) -> bool {
    matches!(
        action,
        "get_login_info"
            | "get_stranger_info"
            | "get_group_list"
            | "get_profile_like"
            | "get_recent_contact"
            | "get_group_info"
            | "get_group_info_ex"
            | "get_group_detail_info"
            | "get_group_member_info"
            | "get_group_msg_history"
            | "get_friend_msg_history"
            | "get_msg"
            | "fetch_ptt_text"
            | "get_ptt_text"
            | "get_record_text"
            | "get_msg_emoji_likes"
            | "fetch_emoji_like"
            | "get_emoji_likes"
            | "get_group_member_list"
            | "_get_model_show"
            | "get_forward_msg"
            | "get_qzone_msg_list"
            | "get_qzone_msg_detail"
            | "get_qzone_feeds"
    )
}
async fn read(app: &Arc<App>, owner: &Record, action: &str, params: Value) -> Value {
    if !allowed(action) {
        return failed(1400, "PROBE_READ_ONLY_ACTION_REQUIRED");
    }
    let result = last(
        app.clone(),
        owner.clone(),
        json!({"action":action,"params":params}),
    )
    .await;
    let code = result["message"].as_str().filter(|s| {
        s.len() <= 96
            && s.bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
    });
    println!(
        "{}",
        json!({"operation":action,"ok":result["status"]=="ok","retcode":result["retcode"],"code":code,
        "delivery":result["delivery"],"rows":result["data"].as_array().map(Vec::len),
        "fields":result["data"].as_object().map(|o|o.keys().collect::<Vec<_>>())})
    );
    result
}

fn select(value: &mut Value, saved: &HashMap<String, Value>, owner: &Record) -> bool {
    match value {
        Value::String(s) if s == "$owner" => *value = json!(owner.uin),
        Value::String(s) if s.starts_with('$') => {
            let Some((slot, pointer)) = s[1..].split_once('#') else {
                return false;
            };
            let Some(found) = saved.get(slot).and_then(|v| v.pointer(pointer)) else {
                return false;
            };
            *value = found.clone();
        }
        Value::Object(o) => return o.values_mut().all(|v| select(v, saved, owner)),
        Value::Array(a) => return a.iter_mut().all(|v| select(v, saved, owner)),
        _ => (),
    }
    true
}

async fn interactive(app: &Arc<App>, owner: &Record) {
    use tokio::io::AsyncBufReadExt;
    let account = app
        .manager
        .as_ref()
        .unwrap()
        .account(Some(owner.id))
        .await
        .unwrap();
    let mut input = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    let mut saved = HashMap::new();
    let mut previous_likes: [Vec<String>; 2] = Default::default();
    println!("{}", json!({"operation":"probe_ready","persistent":true}));
    let mut qr_announced = false;
    let mut qzone_test = qzone_test::State::default();
    loop {
        tokio::select! {
            line = input.next_line() => {
                let Ok(Some(line)) = line else { break; };
                if line.len()>65536 { continue; }
                let Ok(mut command) = serde_json::from_str::<Value>(&line) else { continue; };
                let action = command["action"].as_str().unwrap_or("").to_owned();
                if action == "quit" { break; }
                if action == "qzone_self_test" {
                    let result=qzone_test.run(app,owner).await;
                    println!("{}",result);
                    continue;
                }
                if action == "status" {
                    let state = account.status().await;
                    println!("{}",json!({"operation":"status","online":state.online,"running":state.running,"code":state.code,"generation":state.generation,"authenticated_heartbeats":state.heartbeat_count}));
                    continue;
                }
                if action == "renew_qr" {
                    if account.status().await.running {
                        println!("{}",json!({"operation":"renew_qr","code":"ACCOUNT_ALREADY_RUNNING"}));
                    } else {
                        qr_announced = false;
                        if let Err(e)=account.renew_qr().await { println!("{}",json!({"operation":"renew_qr","code":e.code})); }
                    }
                    continue;
                }
                if action == "inspect_profile_like" {
                    use tong_runtime::core::{codec::{bytes as b, uint as u},message_actions::{rows,text,scalar,nested}};
                    let count=command["params"]["count"].as_u64().unwrap_or(10);
                    let start=command["params"]["start"].as_u64().unwrap_or(0);
                    if count>100 || start+count>u32::MAX.into() { continue; }
                    let uid=account.own_uid().unwrap();
                    match operations::oidb(app,owner,0x7ed,13,[b(1,&uid),u(2,1),u(3,1),u(4,0),u(101,1),u(102,start),u(103,count)].concat(),true).await {
                        Ok(fields) => {
                            let infos=rows(&fields,1).unwrap_or_default();
                            if infos.len()!=1 || text(&infos[0],1).ok().as_deref()!=Some(&uid) { println!("{}",json!({"operation":"inspect_profile_like","code":"IDENTITY_OR_INFO_COUNT_MISMATCH"})); continue; }
                            for (i,(tag,user_tag)) in [(3,4),(4,5)].into_iter().enumerate() {
                                let info=nested(&infos[0],tag).unwrap_or_default();
                                let users=rows(&info,user_tag).unwrap_or_default();
                                let ids=users.iter().map(|r|text(r,1).unwrap_or_default()).collect::<Vec<_>>();
                                let overlap=ids.iter().filter(|id|previous_likes[i].contains(id)).count();
                                println!("{}",json!({"operation":"inspect_profile_like","kind":if i==0 {"favorite"}else{"vote"},"requested":count,"offset":start,"received":ids.len(),"response_start":scalar(&fields,101).ok(),"overlap_previous":overlap,"same_previous":ids==previous_likes[i]}));
                                previous_likes[i]=ids;
                            }
                        }
                        Err(e)=>println!("{}",json!({"operation":"inspect_profile_like","code":e["wording"]})),
                    }
                    continue;
                }
                if !allowed(&action) {
                    println!("{}",json!({"operation":"probe","code":"PROBE_READ_ONLY_ACTION_REQUIRED"}));
                    continue;
                }
                if !select(&mut command["params"],&saved,owner) {
                    println!("{}",json!({"operation":"probe","code":"PROBE_SELECTOR_MISSING"}));
                    continue;
                }
                let result = read(app,owner,&action,command["params"].clone()).await;
                if let Some(slot)=command["save"].as_str().filter(|s|s.len()<=32 && s.bytes().all(|b|b.is_ascii_alphanumeric() || b==b'_'))
                    && (saved.len()<32 || saved.contains_key(slot)) {
                    saved.insert(slot.into(),result);
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(200)), if !qr_announced => {
                if account.qr().await.is_ok() {
                    qr_announced = true;
                    println!("{}",json!({"operation":"qr_ready"}));
                }
            }
        }
    }
}

#[tokio::test]
#[ignore = "requires explicitly authorized existing owner and temporary signing environment"]
async fn authorized_readonly_acceptance() {
    let directory = tempfile::tempdir().unwrap();
    let original_root =
        PathBuf::from(std::env::var("TONG_READONLY_ACCOUNTS").expect("owner directory required"));
    let secret = zeroize::Zeroizing::new(
        std::env::var("TONG_READONLY_SIGN_TOKEN").expect("temporary token required"),
    );
    let endpoint = tong_runtime::remote::Endpoint::new_tong(
        &std::env::var("TONG_READONLY_SIGN_URL").expect("endpoint required"),
        &secret,
    )
    .unwrap();
    let events = Events::new();
    let manager = Manager::open(&original_root, events, false).unwrap();
    let records = manager.records().await;
    assert_eq!(records.len(), 1, "requires single saved owner");
    let owner = records[0].clone();
    assert!(!owner.pending_login && !owner.transfer_suspended);
    manager.set_endpoint(endpoint).await.unwrap();
    let mut app = Arc::try_unwrap(
        crate::open_client(Config {
            private_dir: directory.path().join(".private/probe"),
            ui_dir: directory.path().join("absent"),
            log_messages: false,
            max_requests: 8,
        })
        .unwrap(),
    )
    .ok()
    .unwrap();
    app.manager = Some(manager.clone());
    let app = Arc::new(app);
    let account = manager.account(Some(owner.id)).await.unwrap();
    if std::env::var("TONG_READONLY_RENEW_QR").as_deref() == Ok("1") {
        account.renew_qr().await.unwrap();
    } else {
        manager.start(Some(owner.id), false).await.unwrap();
    }
    if std::env::var("TONG_READONLY_INTERACTIVE").as_deref() == Ok("1") {
        interactive(&app, &owner).await;
        app.stop.cancel();
        manager.close().await.unwrap();
        return;
    }
    let result = tokio::time::timeout(Duration::from_secs(240), async {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let state = account.status().await;
            if state.online { break; }
            if !state.running || tokio::time::Instant::now() >= deadline {
                println!("{}", json!({"operation":"resume","online":false,"code":state.code}));
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        println!("{}", json!({"operation":"resume","online":true}));
        read(&app,&owner,"get_login_info",json!({})).await;
        read(&app,&owner,"get_stranger_info",json!({"user_id":owner.uin,"no_cache":true})).await;
        read(&app,&owner,"get_profile_like",json!({"count":5})).await;
        let recent = read(&app,&owner,"get_recent_contact",json!({"count":20,"no_cache":true,"with_metadata":true})).await;
        let groups = read(&app,&owner,"get_group_list",json!({"no_cache":true})).await;
        let mut messages = Vec::new();
        for group in groups["data"].as_array().into_iter().flatten().take(3) {
            let gid = &group["group_id"];
            for action in ["get_group_info","get_group_info_ex","get_group_detail_info"] {
                read(&app,&owner,action,json!({"group_id":gid,"no_cache":true})).await;
            }
            read(&app,&owner,"get_group_member_info",json!({"group_id":gid,"user_id":owner.uin,"no_cache":true})).await;
            let history = read(&app,&owner,"get_group_msg_history",json!({"group_id":gid,"count":30})).await;
            if let Some(rows) = history["data"]["messages"].as_array() { messages.extend(rows.iter().cloned()); }
        }
        for peer in recent["data"]["contacts"].as_array().into_iter().flatten().filter(|r| r["chatType"]==1).take(2) {
            let history = read(&app,&owner,"get_friend_msg_history",json!({"user_id":peer["peerUin"],"count":20})).await;
            if let Some(rows) = history["data"]["messages"].as_array() { messages.extend(rows.iter().cloned()); }
        }
        let mut media_counts = std::collections::BTreeMap::<String,usize>::new();
        for message in &messages {
            for part in message["message"].as_array().into_iter().flatten() {
                if let Some(kind @ ("image"|"record"|"video"|"file")) = part["type"].as_str() {
                    *media_counts.entry(kind.into()).or_default() += 1;
                }
            }
        }
        println!("{}",json!({"operation":"history_media_inventory","messages":messages.len(),"counts":media_counts}));
        if let Some(message) = messages.iter().find(|m| m["message"].as_array().is_some_and(|p|p.iter().any(|p|p["type"]=="image"))) {
            read(&app,&owner,"get_msg",json!({"message_id":message["message_id"]})).await;
        }
        if let Some(message) = messages.iter().find(|m| m["message"].as_array().is_some_and(|p|p.iter().filter(|p|p["type"]=="record").count()==1)) {
            // Aliases are checked on the same existing voice; no new audio is sent.
            for action in ["fetch_ptt_text","get_ptt_text","get_record_text"] {
                read(&app,&owner,action,json!({"message_id":message["message_id"]})).await;
            }
        } else {
            println!("{}",json!({"operation":"transcription_sample","available":false}));
        }
    }).await;
    app.stop.cancel();
    manager.close().await.unwrap();
    assert!(
        result.is_ok(),
        "bounded read-only acceptance timed out; owner closed"
    );
}
