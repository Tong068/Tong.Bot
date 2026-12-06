//! Explicitly opted-in, bounded read-only evidence. No adapters or message logging.
//! Credentials arrive only through process environment; stdout contains aggregates.
use serde_json::json;
use std::{path::PathBuf, time::Duration};
use tong_runtime::{
    Events,
    manager::Manager,
    messages,
    remote::Endpoint,
    roster::{Kind, Snapshot},
};

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        println!("{}", json!({"operation":"probe","error":error.code}));
        std::process::exit(1);
    }
}

async fn run() -> tong_runtime::core::Result<()> {
    let env = |name| {
        std::env::var(name).map_err(|_| tong_runtime::core::Error {
            code: "PROBE_CONFIGURATION_MISSING",
        })
    };
    let root = PathBuf::from(env("TONG_READONLY_ACCOUNTS")?);
    let token = zeroize::Zeroizing::new(env("TONG_READONLY_SIGN_TOKEN")?);
    let renew = std::env::var("TONG_READONLY_RENEW_QR").as_deref() == Ok("1");
    let endpoint = Endpoint::new_tong(&env("TONG_READONLY_SIGN_URL")?, &token)?;
    let manager = Manager::open(&root, Events::new(), false)?;
    let result = async {
        let records = manager.records().await;
        tong_runtime::core::check(records.len() == 1, "PROBE_SINGLE_OWNER_REQUIRED")?;
        let record = &records[0];
        tong_runtime::core::check(!record.pending_login && !record.transfer_suspended, "PROBE_SAVED_OWNER_REQUIRED")?;
        endpoint.capabilities_for(record.profile).await?;
        println!("{}",json!({"operation":"profile","profile":record.profile,"hostOs":std::env::consts::OS,"hostArch":std::env::consts::ARCH}));
        manager.set_endpoint(endpoint).await?;
        let account = manager.account(Some(record.id)).await?;
        if renew { account.renew_qr().await?; } else { manager.start(Some(record.id), false).await?; }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(if renew {240} else {30});
        let mut qr_announced=false;
        loop {
            let status = account.status().await;
            if renew && !qr_announced && account.qr().await.is_ok() {
                qr_announced=true;
                println!("{}",json!({"operation":"qr_ready"}));
            }
            if status.online || !status.running || tokio::time::Instant::now() >= deadline {
                println!("{}",json!({"operation":"resume","online":status.online,"state":status.state,"code":status.code,"authenticated_heartbeats":status.heartbeat_count}));
                if !status.online { return Ok(()); }
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        if std::env::var("TONG_READONLY_RECENT_ONLY").as_deref() != Ok("1") {
        for (operation, kind) in [
            ("self_profile", Kind::Profile(record.uin.parse().map_err(|_| tong_runtime::core::Error {code:"PROBE_OWNER_INVALID"})?)),
            ("groups", Kind::Groups),
        ] {
            match manager.roster(record, kind, true, None).await {
                Ok(snapshot) => match &*snapshot {
                    Snapshot::Detail(value) => println!("{}",json!({"operation":operation,"ok":true,"fields":value.as_object().map(|o|o.keys().collect::<Vec<_>>())})),
                    Snapshot::Groups(groups) => println!("{}",json!({"operation":operation,"ok":true,"count":groups.len()})),
                    _ => unreachable!(),
                },
                Err(error) => println!("{}",json!({"operation":operation,"error":error.code})),
            }
        }
        }
        let mut pushes = account.owner_pushes();
        match account.sync_recent(true).await {
            Ok(()) => {
                let (contacts, unsupported) = messages::recent_with_metadata(&manager.root_for(record), 1000)?;
                println!("{}",json!({"operation":"recent","ok":true,"count":contacts.len(),"unsupported":unsupported}));
            }
            Err(error) => {
                println!("{}",json!({"operation":"recent","error":error.code,"delivery":format!("{:?}",error.delivery)}));
            },
        }
        let owner = record.uin.parse().map_err(|_| tong_runtime::core::Error { code: "PROBE_OWNER_INVALID" })?;
        let uid = account.own_uid()?;
        let mut skipped = tong_runtime::core::sso::sync::Skipped::default();
        let mut pages = 0;
        let mut seen = std::collections::HashSet::new();
        while let Ok((_, push)) = pushes.try_recv() {
            let tong_runtime::account::OwnerPush::InfoSync(raw) = push else { continue; };
            use sha2::{Digest, Sha256};
            if !seen.insert(Sha256::digest(&*raw)) { continue; }
            let nonce = tong_runtime::core::sso::sync::push_nonce(&raw)?;
            if let Ok(page) = tong_runtime::core::sso::sync::push(&raw, nonce, owner, &uid) {
                pages += 1;
                skipped.non_qq_sessions += page.skipped.non_qq_sessions;
                skipped.unavailable_group_messages += page.skipped.unavailable_group_messages;
                skipped.unsupported_messages += page.skipped.unsupported_messages;
                if page.skipped.unsupported_messages != 0 {
                    inspect_sync_shape(&raw);
                }
            } else {
                inspect_sync_shape(&raw);
            }
        }
        println!("{}", json!({"operation":"recent_skip_categories","pages":pages,"counts":skipped}));
        Ok(())
    }.await;
    let closed = manager.close().await;
    result.and(closed)
}

// Only protocol tags and wire types leave memory. Never print scalar payloads,
// strings, raw bytes, hashes, account IDs, message bodies or signing material.
fn inspect_sync_shape(raw: &[u8]) {
    use tong_runtime::core::{codec, message};
    fn children(raw: &[u8], tag: u32) -> Vec<Vec<u8>> {
        codec::decode(raw, 32768)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|f| {
                if f.number == tag
                    && let codec::Value::Bytes(b) = f.value
                {
                    Some(b)
                } else {
                    None
                }
            })
            .collect()
    }
    let mut shapes = std::collections::BTreeSet::new();
    for (outer, row, leaf) in [(7, 3, 6), (8, 4, 8)] {
        for group in children(raw, outer) {
            for node in children(&group, row) {
                for msg in children(&node, leaf) {
                    if let Err(error) = message::decode(&msg) {
                        let shape = |raw: &[u8]| {
                            codec::decode(raw,2048).unwrap_or_default().iter().map(|f|json!({"tag":f.number,"wire":match &f.value {codec::Value::Bytes(_)=>"bytes",codec::Value::UInt(_)=>"uint",_=>"other"}})).collect::<Vec<_>>()
                        };
                        let mut v = json!({"operation":"sync_message_shape","collection":outer,"error":error.code,"root":shape(&msg)});
                        for (tag, key) in [(1, "routing"), (2, "head"), (3, "body")] {
                            if let Some(raw) = children(&msg, tag).first() {
                                v[key] = json!(shape(raw));
                            }
                        }
                        if let Some(head) = children(&msg, 2).first() {
                            let f = codec::decode(head, 2048).unwrap_or_default();
                            for (tag, key) in [
                                (1, "message_type"),
                                (3, "message_subtype"),
                                (7, "package_count"),
                                (8, "package_index"),
                            ] {
                                v[key] = json!(codec::scalar(&f, tag).ok().flatten());
                            }
                        }
                        if let Some(body) = children(&msg, 3).first()
                            && let Some(rich) = children(body, 1).first()
                        {
                            v["rich_shape"] = json!(shape(rich));
                            v["element_shapes"] = json!(
                                children(rich, 2)
                                    .iter()
                                    .map(|raw| shape(raw))
                                    .collect::<Vec<_>>()
                            );
                        }
                        shapes.insert(v.to_string());
                    }
                }
            }
        }
    }
    for shape in shapes {
        println!("{shape}");
    }
}
