use rusqlite::{Connection, params};
use serde_json::json;
use tong_runtime::{
    core::{
        codec::{bytes as b, uint as u},
        message::Message,
        sso::sync::Skipped,
    },
    messages,
};

fn message(seq: u64) -> Message {
    tong_runtime::core::message::decode(
        &[
            b(1, [u(1, 23456789), u(5, 12345678)].concat()),
            b(2, [u(1, 166), u(4, seq), u(5, seq), u(6, 100)].concat()),
            b(3, b(1, b(2, b(1, b(1, "fixture"))))),
        ]
        .concat(),
    )
    .unwrap()
}

#[test]
fn migration_and_triggers_match_history_order_after_update_delete_and_rollback() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private");
    std::fs::create_dir(&root).unwrap();
    let mut conn = Connection::open(root.join("messages.sqlite")).unwrap();
    conn.execute_batch("CREATE TABLE messages(id INTEGER PRIMARY KEY,identity TEXT UNIQUE,kind TEXT,peer INTEGER,timestamp INTEGER,event TEXT);").unwrap();
    for (id, seq) in [(1, Some(8)), (2, Some(7)), (3, None)] {
        conn.execute(
            "INSERT INTO messages VALUES(?1,?2,'private',42,100,?3)",
            params![
                id,
                id.to_string(),
                json!({"message_type":"private","time":100,"nt_sequence":seq,"message":[]})
                    .to_string()
            ],
        )
        .unwrap();
    }
    let owner = messages::Database::new(&root);
    assert_eq!(
        messages::recent_local(&root, 10).unwrap()[0]["lastestMsg"]["message_id"],
        1
    );
    conn.execute(
        "UPDATE messages SET event=?1 WHERE id=2",
        [json!({"message_type":"private","time":100,"nt_sequence":9,"message":[]}).to_string()],
    )
    .unwrap();
    assert_eq!(
        messages::recent_local(&root, 10).unwrap()[0]["lastestMsg"]["message_id"],
        2
    );
    {
        let tx = conn.transaction().unwrap();
        tx.execute("DELETE FROM messages WHERE id=2", []).unwrap();
        tx.rollback().unwrap();
    }
    assert_eq!(
        messages::recent_local(&root, 10).unwrap()[0]["lastestMsg"]["message_id"],
        2
    );
    conn.execute("DELETE FROM messages WHERE id=2", []).unwrap();
    assert_eq!(
        messages::recent_local(&root, 10).unwrap()[0]["lastestMsg"]["message_id"],
        1
    );
    let plan: Vec<String>=conn.prepare("EXPLAIN QUERY PLAN SELECT m.id,m.event FROM latest_messages l JOIN messages m ON m.id=l.id ORDER BY l.timestamp DESC,l.id DESC LIMIT 10").unwrap().query_map([],|r|r.get(3)).unwrap().map(Result::unwrap).collect();
    assert!(
        plan.iter().any(|s| s.contains("latest_messages_time")),
        "{plan:?}"
    );
    assert!(!plan.iter().any(|s| s.contains("TEMP B-TREE")), "{plan:?}");
    drop(owner);
    drop(conn);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn sync_batch_rolls_back_messages_and_metadata_on_invalid_message() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private");
    let skipped = Skipped {
        non_qq_sessions: 0,
        unavailable_group_messages: 0,
        unsupported_messages: 0,
    };
    let first = message(1);
    let mut invalid = message(2);
    invalid.sender_uin = None;
    assert!(
        messages::save_sync(
            &root,
            "12345678",
            &[first.clone(), invalid],
            vec![],
            0,
            &skipped
        )
        .is_err()
    );
    assert_eq!(
        messages::recent_with_details(&root, 10).unwrap(),
        (vec![], None, None)
    );
    messages::save_sync(
        &root,
        "12345678",
        &[first.clone(), message(2)],
        vec![],
        0,
        &skipped,
    )
    .unwrap();
    assert!(
        messages::receive(&root, "12345678", &first)
            .unwrap()
            .is_none()
    );
    assert_eq!(messages::recent_with_details(&root, 10).unwrap().1, Some(0));
}

#[tokio::test(flavor = "current_thread")]
async fn database_job_keeps_runtime_responsive_and_commits_before_reply() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private");
    let copy = root.clone();
    let (started, ready) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let job = tokio::spawn(messages::run(root, move |root| {
        started.send(()).unwrap();
        wait.recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        messages::receive(root, "12345678", &message(1))
    }));
    ready.await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    release.send(()).unwrap();
    let event = job.await.unwrap().unwrap().unwrap();
    assert!(messages::get(&copy, event["message_id"].as_i64().unwrap()).is_ok());
}

#[test]
fn background_commit_keeps_owner_lock_after_caller_releases_store() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private");
    let owner = tong_runtime::store::Store::acquire(&root).unwrap();
    let worker = owner.clone();
    drop(owner);
    assert_eq!(
        tong_runtime::store::Store::acquire(&root)
            .err()
            .unwrap()
            .code,
        "SESSION_STORE_BUSY"
    );
    drop(worker);
    assert!(tong_runtime::store::Store::acquire(&root).is_ok());
}
