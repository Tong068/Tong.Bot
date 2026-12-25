//! Generated-data query benchmark. Never opens saved accounts or signs in to QQ.
//! cargo run --locked --release -p tong-runtime --example query_profile -- 20000 32
//! Append --without-lookup-indexes to compare the original SQL plans on the same build.
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{hint::black_box, time::Instant};
use tong_runtime::messages;

fn measure(mut work: impl FnMut(), queries: u32) -> Value {
    // Warm both the API and the operating system's file cache before sampling.
    work();
    let mut samples = Vec::new();
    for _ in 0..5 {
        let start = Instant::now();
        work();
        samples.push(start.elapsed().as_micros() as u64);
    }
    samples.sort_unstable();
    json!({"queries_per_sample":queries,"median_us":samples[2],"samples_us":samples})
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let rows: u32 = args.first().map_or(20000, |s| s.parse().unwrap());
    let queries: u32 = args.get(1).map_or(32, |s| s.parse().unwrap());
    assert!(
        args.len() <= 3,
        "expected rows, queries, and optional --without-lookup-indexes"
    );
    let without_indexes = match args.get(2).map(String::as_str) {
        None => false,
        Some("--without-lookup-indexes") => true,
        _ => panic!("unknown benchmark option"),
    };
    assert!((1..=1_000_000).contains(&rows));
    assert!((1..=10_000).contains(&queries));
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private");
    let owner = messages::Database::new(&root);
    messages::history(&root, "group", 9, 0, 0, true).unwrap();
    let mut conn = Connection::open(root.join("messages.sqlite")).unwrap();
    conn.execute_batch("PRAGMA cache_size=-256; PRAGMA mmap_size=0;")
        .unwrap();
    if without_indexes {
        // This database was just created inside our owned temporary directory.
        // Removing only the new indexes preserves the original query/write plans.
        conn.execute_batch(
            "DROP INDEX messages_group_sequence; DROP INDEX messages_observed_user;",
        )
        .unwrap();
    }
    let start = Instant::now();
    let text = "x".repeat(1024);
    {
        let tx = conn.transaction().unwrap();
        let mut insert = tx
            .prepare(
                "INSERT INTO messages(identity,kind,peer,timestamp,event) VALUES(?1,?2,?3,?4,?5)",
            )
            .unwrap();
        for seq in 1..=rows {
            for kind in ["group", "private"] {
                let user = 10_000 + seq;
                let peer = if kind == "group" { 9 } else { user };
                let event = json!({"message_type":kind,"group_id":9,"user_id":user,"time":seq,
                    "message_seq":seq,"nt_sequence":seq,"message_random":seq,
                    "sender":{"nickname":format!("user-{seq}")},
                    "message":[{"type":"text","data":{"text":text}}]});
                insert
                    .execute(params![
                        format!("{kind}-{seq}"),
                        kind,
                        peer,
                        seq,
                        event.to_string()
                    ])
                    .unwrap();
            }
        }
        drop(insert);
        tx.commit().unwrap();
    }
    let load_us = start.elapsed().as_micros();
    // Alternate hits spread over the conversation and misses that must prove absence.
    let keys: Vec<_> = (0..queries)
        .map(|i| {
            if i % 2 == 0 {
                1 + ((u64::from(i) * 7919) % u64::from(rows)) as u32
            } else {
                rows + 1
            }
        })
        .collect();
    let group = measure(
        || {
            for &seq in &keys {
                let result = messages::by_group_sequence(&root, 9, black_box(seq)).unwrap();
                if seq <= rows {
                    assert_eq!(result.unwrap()["message_seq"], seq);
                } else {
                    assert!(result.is_none());
                }
            }
        },
        queries,
    );
    let user = measure(
        || {
            for &seq in &keys {
                let result =
                    messages::observed(&root, "user", 0, black_box(i64::from(10_000 + seq)));
                if seq <= rows {
                    assert_eq!(result.unwrap()["nickname"], format!("user-{seq}"));
                } else {
                    assert_eq!(result.unwrap_err().code, "CONTACT_NOT_OBSERVED");
                }
            }
        },
        queries,
    );
    let plans: Vec<_> = [
        "EXPLAIN QUERY PLAN SELECT id,event FROM messages WHERE kind='group' AND peer=9 AND json_extract(event,'$.message_seq')=1 ORDER BY id LIMIT 17",
        "EXPLAIN QUERY PLAN SELECT event FROM messages WHERE kind='private' AND json_extract(event,'$.user_id')=10001 AND json_type(event,'$.sender.nickname')='text' ORDER BY timestamp DESC,id DESC LIMIT 1",
    ].iter().map(|sql| conn.prepare(sql).unwrap().query_map([], |r| r.get::<_, String>(3)).unwrap().map(Result::unwrap).collect::<Vec<_>>()).collect();
    let version: u32 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    let bytes = std::fs::metadata(root.join("messages.sqlite"))
        .unwrap()
        .len();
    // 另计媒体和身份表的装载成本，不混入历史消息的写入及空间统计。
    let start = Instant::now();
    {
        let tx = conn.transaction().unwrap();
        let mut media = tx
            .prepare("INSERT INTO media(id,kind,name,md5,resource) VALUES(?1,'file',?2,?3,?4)")
            .unwrap();
        let mut identity = tx
            .prepare("INSERT INTO identities(uid,uin) VALUES(?1,?2)")
            .unwrap();
        for seq in 1..=rows {
            let id = format!("id-{seq}");
            let name = format!("file-{seq}");
            let md5 = format!("{seq:032x}");
            let resource = json!({"id":id,"kind":"file","name":name,"md5":md5,"size":1,
                "sha1":"","index":[],"info":[],"url":""});
            media
                .execute(params![id, name, md5, resource.to_string()])
                .unwrap();
            identity.execute(params![format!("u_{seq}"), seq]).unwrap();
        }
        drop((media, identity));
        tx.commit().unwrap();
    }
    let auxiliary_load_us = start.elapsed().as_micros();
    let total_bytes = std::fs::metadata(root.join("messages.sqlite"))
        .unwrap()
        .len();
    let uid = measure(
        || {
            for &seq in &keys {
                let result = messages::uid_for(&root, seq);
                if seq <= rows {
                    assert_eq!(result.unwrap(), format!("u_{seq}"));
                } else {
                    assert_eq!(result.unwrap_err().code, "MENTION_UID_REQUIRED");
                }
            }
        },
        queries,
    );
    let media = measure(
        || {
            for (i, &seq) in keys.iter().enumerate() {
                let key = match (i / 2) % 3 {
                    0 => format!("id-{seq}"),
                    1 => format!("file-{seq}"),
                    _ => format!("{seq:032X}"),
                };
                let result = messages::resource(&root, &key, Some("file"));
                if seq <= rows {
                    assert_eq!(result.unwrap().id, format!("id-{seq}"));
                } else {
                    assert_eq!(result.unwrap_err().code, "MEDIA_NOT_FOUND");
                }
            }
        },
        queries,
    );
    println!("{}", serde_json::to_string_pretty(&json!({"rows_per_kind":rows,"text_bytes":1024,"schema_version":version,
        "lookup_indexes":!without_indexes,"sqlite_version":rusqlite::version(),
        "uid":uid,"media":media,
        "auxiliary_load_us":auxiliary_load_us,"total_database_bytes":total_bytes,
        "load_us":load_us,"database_bytes":bytes,"group_sequence":group,"observed_user":user,"query_plans":plans})).unwrap());
    drop(conn);
    drop(owner);
}
