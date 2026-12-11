use rusqlite::{Connection, StatementStatus, params};
use serde_json::{Value, json};
use std::path::PathBuf;
use tong_runtime::messages;

fn fixture() -> (tempfile::TempDir, PathBuf, messages::Database) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private");
    let owner = messages::Database::new(&root);
    messages::history(&root, "group", 9, 0, 0, true).unwrap();
    (temp, root, owner)
}

fn event(kind: &str, seq: u32, user: u32, time: u32, nickname: Value) -> Value {
    json!({"message_type":kind,"group_id":9,"user_id":user,"time":time,
        "message_seq":seq,"nt_sequence":seq,"message_random":7,
        "sender":{"user_id":user,"nickname":nickname},"message":[]})
}

fn schema_version(conn: &Connection) -> u32 {
    conn.pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap()
}

#[test]
fn lookup_plans_seek_both_keys_without_scanning_or_sorting_history() {
    let (_temp, root, _owner) = fixture();
    let mut conn = Connection::open(root.join("messages.sqlite")).unwrap();
    assert_eq!(schema_version(&conn), 2);
    {
        let tx = conn.transaction().unwrap();
        for seq in 1..=512 {
            for kind in ["group", "private"] {
                let mut row = event(kind, seq, 10_000 + seq, seq, json!("fixture"));
                row["message"] = json!([{"type":"text","data":{"text":"x".repeat(1024)}}]);
                tx.execute("INSERT INTO messages(identity,kind,peer,timestamp,event) VALUES(?1,?2,?3,?4,?5)",
                    params![format!("{kind}-{seq}"),kind,if kind=="group" {9} else {10_000+seq},seq,row.to_string()]).unwrap();
            }
        }
        tx.commit().unwrap();
    }
    let queries = [
        (
            "SELECT id,event FROM messages WHERE kind='group' AND peer=?1 AND json_extract(event,'$.message_seq')=?2 ORDER BY id LIMIT 17",
            "messages_group_sequence",
            vec![9, 256],
            vec![9, 513],
        ),
        (
            "SELECT event FROM messages WHERE kind='private' AND json_extract(event,'$.user_id')=?1 AND json_type(event,'$.sender.nickname')='text' ORDER BY timestamp DESC,id DESC LIMIT 1",
            "messages_observed_user",
            vec![10256],
            vec![10513],
        ),
    ];
    for (sql, index, hit, miss) in queries {
        let plan: Vec<String> = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap()
            .query_map(rusqlite::params_from_iter(&hit), |r| r.get(3))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert!(
            plan.iter()
                .any(|s| s.contains(index) && s.contains("SEARCH")),
            "{plan:?}"
        );
        assert!(!plan.iter().any(|s| s.contains("TEMP B-TREE")), "{plan:?}");
        for (values, count) in [(hit, 1), (miss, 0)] {
            let mut stmt = conn.prepare(sql).unwrap();
            let actual = stmt
                .query_map(rusqlite::params_from_iter(values), |_| Ok(()))
                .unwrap()
                .map(Result::unwrap)
                .count();
            assert_eq!(actual, count);
            assert_eq!(stmt.get_status(StatementStatus::FullscanStep), 0);
            assert_eq!(stmt.get_status(StatementStatus::Sort), 0);
            assert!(
                stmt.get_status(StatementStatus::VmStep) < 100,
                "{index} walked history"
            );
        }
    }
}

#[test]
fn version_one_migration_preserves_ids_and_does_not_rerun_latest_backfill() {
    let (_temp, root, owner) = fixture();
    let row = messages::insert(
        &root,
        "existing",
        event("group", 1, 42, 100, json!("旧昵称")),
        9,
    )
    .unwrap()
    .unwrap();
    let id = row["message_id"].as_i64().unwrap();
    let before = messages::get(&root, id).unwrap();
    let conn = Connection::open(root.join("messages.sqlite")).unwrap();
    conn.execute_batch("DROP INDEX messages_group_sequence; DROP INDEX messages_observed_user; PRAGMA user_version=1;
        CREATE TRIGGER forbid_latest_backfill BEFORE INSERT ON latest_messages BEGIN SELECT RAISE(ABORT,'unexpected backfill'); END;").unwrap();
    owner.close_idle();
    assert_eq!(messages::get(&root, id).unwrap(), before);
    assert_eq!(schema_version(&conn), 2);
    assert_eq!(
        conn.query_row(
            "SELECT id FROM latest_messages WHERE kind='group' AND peer=9",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        id
    );
    assert_eq!(
        messages::by_group_sequence(&root, 9, 1).unwrap().unwrap()["message_id"],
        id
    );
    // Reopening a migrated database performs no DDL/backfill either.
    owner.close_idle();
    assert_eq!(messages::get(&root, id).unwrap(), before);
    assert_eq!(schema_version(&conn), 2);
}

#[test]
fn version_zero_migration_backfills_latest_and_adds_lookup_indexes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private");
    std::fs::create_dir(&root).unwrap();
    let conn = Connection::open(root.join("messages.sqlite")).unwrap();
    conn.execute_batch("CREATE TABLE messages(id INTEGER PRIMARY KEY,identity TEXT UNIQUE,kind TEXT,peer INTEGER,timestamp INTEGER,event TEXT);").unwrap();
    conn.execute(
        "INSERT INTO messages VALUES(77,'legacy','group',9,100,?1)",
        [event("group", 1, 42, 100, json!("legacy")).to_string()],
    )
    .unwrap();
    let _owner = messages::Database::new(&root);
    assert_eq!(
        messages::by_group_sequence(&root, 9, 1).unwrap().unwrap()["message_id"],
        77
    );
    assert_eq!(
        messages::recent_local(&root, 10).unwrap()[0]["lastestMsg"]["message_id"],
        77
    );
    assert_eq!(schema_version(&conn), 2);
    assert_eq!(conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name IN ('messages_group_sequence','messages_observed_user')", [], |r| r.get::<_, u32>(0)).unwrap(), 2);
}

#[test]
fn failed_index_migration_rolls_back_all_indexes_and_can_be_retried() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private");
    std::fs::create_dir(&root).unwrap();
    let conn = Connection::open(root.join("messages.sqlite")).unwrap();
    // A damaged legacy JSON row must not leave a partially upgraded schema.
    conn.execute_batch("CREATE TABLE messages(id INTEGER PRIMARY KEY,identity TEXT UNIQUE,kind TEXT,peer INTEGER,timestamp INTEGER,event TEXT); PRAGMA user_version=1;").unwrap();
    conn.execute(
        "INSERT INTO messages VALUES(1,'valid','group',9,100,?1)",
        [event("group", 1, 42, 100, json!("valid")).to_string()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages VALUES(2,'damaged','private',42,100,'{')",
        [],
    )
    .unwrap();
    let _owner = messages::Database::new(&root);
    assert_eq!(
        messages::get(&root, 1).unwrap_err().code,
        "MESSAGE_INDEX_IO"
    );
    assert_eq!(schema_version(&conn), 1);
    assert_eq!(conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name IN ('messages_group_sequence','messages_observed_user')", [], |r| r.get::<_, u32>(0)).unwrap(), 0);
    assert_eq!(
        conn.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        2
    );
    conn.execute(
        "UPDATE messages SET event=?1 WHERE id=2",
        [event("private", 2, 42, 100, json!("repaired")).to_string()],
    )
    .unwrap();
    assert_eq!(messages::get(&root, 1).unwrap()["message_id"], 1);
    assert_eq!(schema_version(&conn), 2);
}

#[test]
fn group_lookup_preserves_identity_checks_scope_and_index_updates() {
    let (_temp, root, _owner) = fixture();
    let row = event("group", 1, 42, 100, json!("fixture"));
    let first = messages::insert(&root, "first", row.clone(), 9)
        .unwrap()
        .unwrap();
    let id = first["message_id"].as_i64().unwrap();
    let duplicate = messages::insert(&root, "duplicate", row.clone(), 9)
        .unwrap()
        .unwrap();
    messages::insert(&root, "another-group", row.clone(), 10).unwrap();
    messages::insert(
        &root,
        "private",
        event("private", 1, 42, 100, json!("private")),
        9,
    )
    .unwrap();
    assert_eq!(
        messages::by_group_sequence(&root, 9, 1).unwrap().unwrap()["message_id"],
        id
    );
    let conn = Connection::open(root.join("messages.sqlite")).unwrap();
    conn.execute(
        "DELETE FROM messages WHERE id=?1",
        [duplicate["message_id"].as_i64().unwrap()],
    )
    .unwrap();
    for key in ["user_id", "time", "message_random"] {
        let mut conflict = row.clone();
        conflict[key] = 99.into();
        let added = messages::insert(&root, "conflict", conflict, 9)
            .unwrap()
            .unwrap();
        assert_eq!(
            messages::by_group_sequence(&root, 9, 1).unwrap_err().code,
            "MESSAGE_IDENTITY_CONFLICT"
        );
        conn.execute(
            "DELETE FROM messages WHERE id=?1",
            [added["message_id"].as_i64().unwrap()],
        )
        .unwrap();
    }
    let mut updated = row.clone();
    updated["message_seq"] = 2.into();
    conn.execute(
        "UPDATE messages SET event=?1 WHERE id=?2",
        params![updated.to_string(), id],
    )
    .unwrap();
    assert!(messages::by_group_sequence(&root, 9, 1).unwrap().is_none());
    assert_eq!(
        messages::by_group_sequence(&root, 9, 2).unwrap().unwrap()["message_id"],
        id
    );
    for n in 0..17 {
        messages::insert(&root, &format!("too-many-{n}"), row.clone(), 9).unwrap();
    }
    assert_eq!(
        messages::by_group_sequence(&root, 9, 1).unwrap_err().code,
        "MESSAGE_IDENTITY_CONFLICT"
    );
    let (_other_temp, other_root, _other_owner) = fixture();
    assert!(
        messages::by_group_sequence(&other_root, 9, 1)
            .unwrap()
            .is_none()
    );
}

#[test]
fn observed_user_retains_nickname_predicate_order_and_account_isolation() {
    let (_temp, root, _owner) = fixture();
    messages::insert(
        &root,
        "old",
        event("private", 1, 42, 100, json!("旧昵称")),
        42,
    )
    .unwrap();
    let newer = messages::insert(
        &root,
        "new",
        event("private", 2, 42, 100, json!("新昵称🙂")),
        43,
    )
    .unwrap()
    .unwrap();
    messages::insert(
        &root,
        "no-nickname",
        event("private", 3, 42, 200, Value::Null),
        42,
    )
    .unwrap();
    messages::insert(
        &root,
        "group",
        event("group", 4, 42, 300, json!("群昵称")),
        9,
    )
    .unwrap();
    messages::insert(
        &root,
        "another-user",
        event("private", 5, 43, 400, json!("其他人")),
        43,
    )
    .unwrap();
    let observed = messages::observed(&root, "user", 0, 42).unwrap();
    assert_eq!(observed["nickname"], "新昵称🙂");
    assert_eq!(observed["source"], "local_message");
    assert_eq!(observed["partial"], true);
    let conn = Connection::open(root.join("messages.sqlite")).unwrap();
    conn.execute(
        "UPDATE messages SET event=?1 WHERE id=?2",
        params![
            event("private", 2, 42, 100, Value::Null).to_string(),
            newer["message_id"].as_i64().unwrap()
        ],
    )
    .unwrap();
    assert_eq!(
        messages::observed(&root, "user", 0, 42).unwrap()["nickname"],
        "旧昵称"
    );
    conn.execute("DELETE FROM messages WHERE identity='old'", [])
        .unwrap();
    assert_eq!(
        messages::observed(&root, "user", 0, 42).unwrap_err().code,
        "CONTACT_NOT_OBSERVED"
    );
    let (_other_temp, other_root, _other_owner) = fixture();
    messages::insert(
        &other_root,
        "other-account",
        event("private", 1, 42, 100, json!("另一账号")),
        42,
    )
    .unwrap();
    assert_eq!(
        messages::observed(&other_root, "user", 0, 42).unwrap()["nickname"],
        "另一账号"
    );
    assert_eq!(
        messages::observed(&root, "user", 0, 42).unwrap_err().code,
        "CONTACT_NOT_OBSERVED"
    );
}
