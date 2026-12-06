use serde_json::{Value, json};
use tong_runtime::{core::sso::sync::Contact, messages};

fn contact(kind: &'static str, peer: u32, time: u64) -> Contact {
    Contact {
        kind,
        peer,
        time,
        value: json!({
            "chatType": if kind == "group" { 2 } else { 1 },
            "peerUin": peer.to_string(),
            "lastMsgTime": time,
            "source": "owner_server_sync"
        }),
    }
}

#[test]
fn sync_skip_categories_are_atomic_owner_scoped_and_unknown_for_old_snapshots() {
    use tong_runtime::core::sso::sync::Skipped;
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join(".private/first");
    let second = root.path().join(".private/second");
    let skipped = Skipped {
        non_qq_sessions: 2,
        unavailable_group_messages: 4,
        unsupported_messages: 5,
    };
    messages::save_recent_details(&first, vec![contact("group", 42, 123)], 11, Some(&skipped))
        .unwrap();
    let (rows, total, detail) = messages::recent_with_details(&first, 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(total, Some(11));
    assert_eq!(detail, Some(skipped.clone()));
    assert_eq!(
        messages::recent_with_details(&second, 10).unwrap(),
        (vec![], None, None)
    );
    assert_eq!(
        messages::save_recent_details(&first, vec![], 10, Some(&skipped))
            .unwrap_err()
            .code,
        "SYNC_METADATA_INVALID"
    );
    assert_eq!(
        messages::recent_with_details(&first, 10).unwrap().0.len(),
        1,
        "invalid snapshot must not replace previous state"
    );
    messages::save_recent_details(&first, vec![], 11, Some(&skipped)).unwrap();
    assert_eq!(
        messages::recent_with_details(&first, 10).unwrap(),
        (vec![], Some(11), Some(skipped))
    );
    messages::save_recent(&first, vec![], 0).unwrap();
    assert_eq!(
        messages::recent_with_details(&first, 10).unwrap(),
        (vec![], Some(0), None),
        "old callers must not retain stale categories"
    );
    assert_eq!(
        messages::recent_with_details(&first, 0).unwrap(),
        (vec![], None, None)
    );
}

fn local_message(root: &std::path::Path, key: &str, kind: &str, peer: u32, time: i64) {
    let event = json!({
        "message_type": kind,
        "time": time,
        "user_id": peer,
        "self_id": 12345678,
        "group_id": if kind == "group" { json!(peer) } else { Value::Null },
        "group_name": "local group",
        "sender": {"nickname": "local sender"},
        "message": [],
        "raw_message": ""
    });
    messages::insert(root, key, event, i64::from(peer))
        .unwrap()
        .unwrap();
}

#[test]
fn server_recent_snapshot_merges_newer_local_messages_and_keeps_source_truthful() {
    let root = tempfile::tempdir().unwrap();
    let private = root.path().join(".private");
    messages::save_recent(
        &private,
        vec![contact("group", 100, 100), contact("private", 200, 300)],
        2,
    )
    .unwrap();
    local_message(&private, "newer-group", "group", 100, 200);
    local_message(&private, "older-private", "private", 200, 250);
    local_message(&private, "local-only", "private", 300, 400);

    let rows = messages::recent(&private, 10).unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["peerUin"], "300");
    assert_eq!(rows[0]["source"], "owner_local_index");
    assert_eq!(rows[1]["peerUin"], "200");
    assert_eq!(rows[1]["lastMsgTime"], 300);
    assert!(rows[1].get("lastestMsg").is_none());
    assert_eq!(rows[1]["source"], "owner_server_sync");
    assert_eq!(rows[2]["peerUin"], "100");
    assert_eq!(rows[2]["lastMsgTime"], 200);
    assert_eq!(rows[2]["lastestMsg"]["message_id"], 1);
    assert_eq!(rows[2]["source"], "owner_server_sync_and_local_index");
    assert_eq!(rows[2]["syncUnsupportedEntries"], 2);

    let local = messages::recent_local(&private, 10).unwrap();
    assert_eq!(local.len(), 3);
    assert!(local.iter().all(|row| row["source"] == "owner_local_index"));
    assert!(
        local
            .iter()
            .all(|row| row["lastMsgTime"] == row["lastestMsg"]["time"])
    );
    assert!(messages::recent(&private, 0).unwrap().is_empty());
}

#[test]
fn recent_snapshot_replacement_is_atomic_and_count_limits_apply_after_merge() {
    let root = tempfile::tempdir().unwrap();
    let private = root.path().join(".private");
    messages::save_recent(&private, vec![contact("group", 10, 10)], 0).unwrap();
    messages::save_recent(&private, vec![contact("private", 20, 20)], 1).unwrap();
    let rows = messages::recent(&private, 1).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["peerUin"], "20");
    assert_eq!(rows[0]["syncUnsupportedEntries"], 1);
    assert!(messages::recent_local(&private, 10).unwrap().is_empty());
}

#[test]
fn unsupported_only_and_empty_snapshots_keep_metadata_isolated_per_owner() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join(".private/first");
    let second = root.path().join(".private/second");
    assert_eq!(
        messages::recent_with_metadata(&first, 10).unwrap(),
        (vec![], None)
    );
    messages::save_recent(&first, vec![contact("private", 10, 50)], 1).unwrap();
    messages::save_recent(&first, vec![], 7).unwrap();
    assert_eq!(
        messages::recent_with_metadata(&first, 10).unwrap(),
        (vec![], Some(7))
    );
    assert_eq!(
        messages::recent_with_metadata(&second, 10).unwrap(),
        (vec![], None)
    );
    messages::save_recent(&first, vec![], 0).unwrap();
    assert_eq!(
        messages::recent_with_metadata(&first, 10).unwrap(),
        (vec![], Some(0))
    );
}

#[test]
fn zero_count_does_not_open_or_create_the_owner_database() {
    let root = tempfile::tempdir().unwrap();
    let owner = root.path().join("absent");
    assert!(messages::recent_local(&owner, 0).unwrap().is_empty());
    assert_eq!(
        messages::recent_with_metadata(&owner, 0).unwrap(),
        (vec![], None)
    );
    assert!(!owner.exists());
}

#[test]
fn failed_snapshot_update_preserves_both_rows_and_metadata() {
    let root = tempfile::tempdir().unwrap();
    let owner = root.path().join(".private/owner");
    messages::save_recent(&owner, vec![contact("group", 10, 20)], 2).unwrap();
    let conn = rusqlite::Connection::open(owner.join("messages.sqlite")).unwrap();
    conn.execute_batch("CREATE TRIGGER fail_sync BEFORE UPDATE ON recent_sync BEGIN SELECT RAISE(ABORT, 'synthetic failure'); END;").unwrap();
    assert!(messages::save_recent(&owner, vec![contact("group", 30, 40)], 5).is_err());
    let (rows, unsupported) = messages::recent_with_metadata(&owner, 10).unwrap();
    assert_eq!(unsupported, Some(2));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["peerUin"], "10");
}

#[test]
fn group_nodes_and_notification_rows_merge_fields_without_stale_time_regression() {
    let root = tempfile::tempdir().unwrap();
    let owner = root.path().join(".private");
    let mut detail = contact("group", 77, 100);
    detail.value["peerName"] = "synthetic group".into();
    let mut latest = contact("group", 77, 200);
    latest.value["lastMsgSeq"] = 90.into();
    for contacts in [vec![detail.clone(), latest.clone()], vec![latest, detail]] {
        messages::save_recent(&owner, contacts, 0).unwrap();
        let rows = messages::recent(&owner, 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["lastMsgTime"], 200);
        assert_eq!(rows[0]["lastMsgSeq"], 90);
        assert_eq!(rows[0]["peerName"], "synthetic group");
    }
}

#[test]
fn same_second_snapshot_rows_keep_larger_sequences_in_either_arrival_order() {
    let temp = tempfile::tempdir().unwrap();
    let owner = temp.path().join(".private");
    let mut newer = contact("group", 77, 100);
    newer.value["lastMsgSeq"] = "9007199254740993".into();
    let mut older = contact("group", 77, 100);
    older.value["lastMsgSeq"] = 99.into();
    older.value["peerName"] = "fixture".into();
    for rows in [vec![newer.clone(), older.clone()], vec![older, newer]] {
        messages::save_recent(&owner, rows, 0).unwrap();
        let rows = messages::recent(&owner, 10).unwrap();
        assert_eq!(rows[0]["lastMsgSeq"], "9007199254740993");
        assert_eq!(rows[0]["peerName"], "fixture");
    }
}

#[test]
fn same_second_history_uses_conversation_sequence_and_never_attaches_an_older_body() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private");
    for (kind, peer) in [("group", 77), ("private", 88)] {
        let mut server = contact(kind, peer, 1000);
        server.value["lastMsgSeq"] = 200.into();
        messages::save_recent(&root, vec![server.clone()], 0).unwrap();
        let put = |key: &str, seq: u64, nt: Option<u64>| {
            messages::insert(
                &root,
                &format!("{kind}/{key}"),
                json!({
                    "message_type":kind, "time":1000, "user_id":peer,
                    "self_id":12345678, "message_seq":seq, "nt_sequence":nt,
                    "sender":{}, "message":[], "raw_message":""
                }),
                peer.into(),
            )
            .unwrap();
        };
        // Private client sequences are deliberately unrelated to NT sequences.
        put("latest", if kind == "group" { 200 } else { 5 }, Some(200));
        put(
            "late-arriving-history",
            if kind == "group" { 199 } else { 900 },
            Some(199),
        );
        let rows = messages::recent(&root, 10).unwrap();
        let peer_text = peer.to_string();
        let row = rows
            .iter()
            .find(|r| r["peerUin"] == peer_text.as_str())
            .unwrap();
        assert_eq!(
            row["lastestMsg"][if kind == "group" {
                "message_seq"
            } else {
                "nt_sequence"
            }],
            200
        );

        // A more recent server placeholder must not borrow a stale local body,
        // even though both messages have the same second-resolution timestamp.
        server.value["lastMsgSeq"] = "201".into();
        messages::save_recent(&root, vec![server], 0).unwrap();
        let rows = messages::recent(&root, 10).unwrap();
        let row = rows
            .iter()
            .find(|r| r["peerUin"] == peer_text.as_str())
            .unwrap();
        assert!(row.get("lastestMsg").is_none());
        assert_eq!(row["source"], "owner_server_sync");
    }
}

#[test]
fn missing_nt_sequence_does_not_use_client_sequence_to_claim_current_private_body() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private");
    let mut server = contact("private", 88, 1000);
    server.value["lastMsgSeq"] = 20.into();
    messages::save_recent(&root, vec![server], 0).unwrap();
    messages::insert(
        &root,
        "old-legacy",
        json!({
            "message_type":"private", "time":1000, "user_id":88,
            "self_id":12345678, "message_seq":999, "sender":{}, "message":[]
        }),
        88,
    )
    .unwrap();
    let rows = messages::recent(&root, 10).unwrap();
    assert!(rows[0].get("lastestMsg").is_none());
    assert_eq!(
        messages::recent_local(&root, 10).unwrap()[0]["lastestMsg"]["message_seq"],
        999
    );
}
