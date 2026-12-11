use super::*;
use tong_runtime::core::codec::{bytes as b, uint as u};

fn start(kind: &str, sequence: u32, older: bool) -> Cursor {
    Cursor {
        version: 1,
        owner: "123".into(),
        kind: kind.into(),
        peer: 9,
        older,
        roam: false,
        sequence,
        time: 1000,
        random: 0,
    }
}
fn record() -> Record {
    Record {
        id: Uuid::nil(),
        uin: "123".into(),
        label: String::new(),
        profile: Default::default(),
        pending_login: false,
        transfer_suspended: false,
        packet_debug: false,
        roster_cache: true,
    }
}
fn message(kind: &str, seq: u32) -> Vec<u8> {
    let route = if kind == "group" {
        [u(1, 456), b(8, u(1, 9))].concat()
    } else {
        [u(1, 9), b(2, "u_peer"), u(5, 123)].concat()
    };
    [
        b(1, route),
        b(
            2,
            [
                u(1, if kind == "group" { 82 } else { 166 }),
                u(4, 7),
                u(5, seq.into()),
                u(6, 1000),
                u(11, seq.into()),
            ]
            .concat(),
        ),
        b(3, b(1, b(2, b(1, b(1, "fixture"))))),
    ]
    .concat()
}
fn decode_window(
    kind: &str,
    query: PageQuery,
    seqs: &[u32],
) -> Result<core::history::PrivatePage, Value> {
    let (a, z) = query.range.unwrap();
    if kind == "group" {
        let rows: Vec<_> = seqs
            .iter()
            .flat_map(|seq| b(6, message(kind, *seq)))
            .collect();
        let raw = b(3, [u(3, 9), u(4, a.into()), u(5, z.into()), rows].concat());
        let messages =
            core::history::group_response(&raw, 9, a, z).map_err(operations::business_error)?;
        Ok(core::history::PrivatePage {
            messages,
            cursor: (0, 0),
            complete: false,
        })
    } else {
        let rows: Vec<_> = seqs
            .iter()
            .flat_map(|seq| b(7, message(kind, *seq)))
            .collect();
        core::history::private_response(
            &[b(4, "u_peer"), rows].concat(),
            123,
            9,
            "u_peer",
            query.range,
        )
        .map_err(operations::business_error)
    }
}
fn decode_roam(
    seqs: &[u32],
    next: (u32, u32),
    end: u64,
) -> Result<core::history::PrivatePage, Value> {
    let rows: Vec<_> = seqs
        .iter()
        .flat_map(|seq| b(7, message("private", *seq)))
        .collect();
    let raw = [
        b(3, "u_peer"),
        u(4, end),
        u(5, next.0.into()),
        u(6, next.1.into()),
        rows,
    ]
    .concat();
    core::history::private_response(&raw, 123, 9, "u_peer", None)
        .map_err(operations::business_error)
}
fn project(m: &core::message::Message) -> Result<Value, Value> {
    Ok(json!({"message_seq":m.sequence.parse::<u32>().unwrap(),"nt_sequence":m.nt_sequence}))
}

#[tokio::test]
async fn both_window_types_preserve_real_index_ids_order_direction_and_endpoints() {
    for kind in ["group", "private"] {
        for older in [true, false] {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path().join(".private");
            let mut ranges = Vec::new();
            let result = scan(
                start(kind, if older { 61 } else { 1 }, older),
                35,
                |q| {
                    ranges.push(q.range.unwrap());
                    let (a, z) = q.range.unwrap();
                    std::future::ready(decode_window(kind, q, &(a..=z).collect::<Vec<_>>()))
                },
                |m| {
                    std::future::ready(
                        messages::history_message(&root, "123", &m).map_err(from_error),
                    )
                },
            )
            .await
            .unwrap();
            assert_eq!(
                ranges,
                if older {
                    vec![(32, 61), (27, 31)]
                } else {
                    vec![(1, 30), (31, 35)]
                }
            );
            let rows = result["messages"].as_array().unwrap();
            assert_eq!(rows.len(), 35);
            assert_eq!(rows[0]["message_seq"], if older { 27 } else { 1 });
            assert_eq!(rows[34]["message_seq"], if older { 61 } else { 35 });
            for row in rows {
                let id = row["message_id"].as_i64().unwrap();
                assert_ne!(id, 0);
                assert_eq!(
                    messages::get(&root, id).unwrap()["message_seq"],
                    row["message_seq"]
                );
            }
            let cursor = resume(&json!({"cursor":result["next_cursor"]}), &record(), kind, 9)
                .unwrap()
                .unwrap();
            assert_eq!(cursor.sequence, if older { 26 } else { 36 });
            let end = scan(
                start(kind, 3, true),
                5,
                |q| std::future::ready(decode_window(kind, q, &[1, 3])),
                |m| std::future::ready(project(&m)),
            )
            .await
            .unwrap();
            assert_eq!(end["messages"].as_array().unwrap().len(), 2);
            assert_eq!(end["partial"], false);
            assert!(end["next_cursor"].is_null());
        }
    }
    let empty = scan(
        start("group", 0, true),
        20,
        |_| async { panic!("empty group has no history window") },
        |m| std::future::ready(project(&m)),
    )
    .await
    .unwrap();
    assert_eq!(
        empty,
        json!({"messages":[],"source":"qq","partial":false,"next_cursor":null})
    );
}

#[tokio::test]
async fn empty_windows_exhaust_budget_with_a_usable_continuation() {
    for kind in ["group", "private"] {
        let calls = std::cell::Cell::new(0);
        let result = scan(
            start(kind, 500, true),
            2,
            |q| {
                calls.set(calls.get() + 1);
                std::future::ready(decode_window(kind, q, &[]))
            },
            |m| std::future::ready(project(&m)),
        )
        .await
        .unwrap();
        assert_eq!(calls.get(), 12);
        assert_eq!(result["partial"], true);
        let c = resume(&json!({"cursor":result["next_cursor"]}), &record(), kind, 9)
            .unwrap()
            .unwrap();
        assert_eq!(c.sequence, 476);
        let result = scan(
            c,
            2,
            |q| {
                assert_eq!(q.range, Some((475, 476)));
                std::future::ready(decode_window(kind, q, &[475, 476]))
            },
            |m| std::future::ready(project(&m)),
        )
        .await
        .unwrap();
        assert_eq!(result["messages"].as_array().unwrap().len(), 2);
        assert_eq!(result["partial"], false);
    }
}

#[tokio::test]
async fn roam_empty_and_overlapping_pages_can_advance_within_one_timestamp() {
    let mut c = start("private", 0, true);
    c.roam = true;
    let mut page = 0;
    let value = scan(
        c,
        5,
        |q| {
            assert!(q.range.is_none());
            assert_eq!(q.time, 1000);
            assert_eq!(q.random, page);
            page += 1;
            std::future::ready(match page {
                1 => decode_roam(&[10], (1000, 1), 0),
                2 => decode_roam(&[], (1000, 2), 0),
                3 => decode_roam(&[9, 10], (1000, 3), 0),
                _ => decode_roam(&[8], (0, 0), 1),
            })
        },
        |m| std::future::ready(project(&m)),
    )
    .await
    .unwrap();
    assert_eq!(page, 4);
    assert_eq!(
        value["messages"],
        json!([{"message_seq":8,"nt_sequence":8},{"message_seq":9,"nt_sequence":9},{"message_seq":10,"nt_sequence":10}])
    );
    assert_eq!(value["partial"], false);
    assert!(value["next_cursor"].is_null());
}

#[tokio::test]
async fn roam_cycles_and_changed_message_identities_fail_before_indexing_the_bad_page() {
    for conflict in [false, true] {
        let mut c = start("private", 0, true);
        c.roam = true;
        let mut page = 0;
        let indexed = std::cell::Cell::new(0);
        let error = progress::run(
            Duration::from_secs(1),
            scan(
                c,
                10,
                |_| {
                    page += 1;
                    let response = if page == 1 {
                        decode_roam(&[10], (1000, 1), 0)
                    } else if conflict {
                        let mut page = decode_roam(&[9, 10], (1000, 2), 0).unwrap();
                        page.messages[1].random += 1;
                        Ok(page)
                    } else if page == 2 {
                        decode_roam(&[9], (1000, 2), 0)
                    } else {
                        decode_roam(&[8], (1000, 1), 0)
                    };
                    std::future::ready(response)
                },
                |m| {
                    indexed.set(indexed.get() + 1);
                    std::future::ready(project(&m))
                },
            ),
        )
        .await
        .unwrap_err();
        assert_eq!(
            error["wording"],
            if conflict {
                "HISTORY_MESSAGE_IDENTITY_CONFLICT"
            } else {
                "HISTORY_CURSOR_STALLED"
            }
        );
        assert_eq!(indexed.get(), if conflict { 1 } else { 2 });
        let c = resume(
            &json!({"cursor":error["next_cursor"]}),
            &record(),
            "private",
            9,
        )
        .unwrap()
        .unwrap();
        assert_eq!(c.random, if conflict { 1 } else { 2 });
        assert_eq!(
            error["data"]["messages"].as_array().unwrap().len(),
            indexed.get()
        );
    }
}

#[tokio::test]
async fn same_window_failure_and_timeout_keep_committed_rows_and_retry_cursor() {
    for timeout in [false, true] {
        let error = progress::run(
            Duration::from_millis(20),
            scan(
                start("group", 3, true),
                3,
                |query| std::future::ready(decode_window("group", query, &[1, 2, 3])),
                move |message| async move {
                    if message.sequence == "2" {
                        if timeout {
                            std::future::pending::<Result<Value, Value>>().await
                        } else {
                            Err(failed(100, "SYNTHETIC_HISTORY_REJECTED"))
                        }
                    } else {
                        project(&message)
                    }
                },
            ),
        )
        .await
        .unwrap_err();
        assert_eq!(
            error["wording"],
            if timeout {
                "ACTION_TIMEOUT"
            } else {
                "SYNTHETIC_HISTORY_REJECTED"
            }
        );
        assert_eq!(
            error["data"]["messages"],
            json!([{"message_seq":1,"nt_sequence":1}])
        );
        let cursor = resume(
            &json!({"cursor":error["next_cursor"]}),
            &record(),
            "group",
            9,
        )
        .unwrap()
        .unwrap();
        assert_eq!(cursor.sequence, 3);
    }
}

#[tokio::test]
async fn second_window_failure_or_cancellation_keeps_stable_ids_and_resumes() {
    for timeout in [false, true] {
        for kind in ["group", "private"] {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path().join(".private");
            let error = progress::run(
                Duration::from_millis(30),
                scan(
                    start(kind, 40, true),
                    35,
                    |q| async move {
                        if q.range == Some((11, 40)) {
                            return decode_window(kind, q, &[39, 40]);
                        }
                        if timeout {
                            std::future::pending::<()>().await;
                        }
                        Err(failed(100, "SYNTHETIC_HISTORY_REJECTED"))
                    },
                    |m| {
                        std::future::ready(
                            messages::history_message(&root, "123", &m).map_err(from_error),
                        )
                    },
                ),
            )
            .await
            .unwrap_err();
            assert_eq!(
                error["wording"],
                if timeout {
                    "ACTION_TIMEOUT"
                } else {
                    "SYNTHETIC_HISTORY_REJECTED"
                }
            );
            let rows = error["data"]["messages"].as_array().unwrap();
            assert_eq!(rows.len(), 2);
            let c = resume(&json!({"cursor":error["next_cursor"]}), &record(), kind, 9)
                .unwrap()
                .unwrap();
            assert_eq!(c.sequence, 10);
            let value = scan(
                c,
                33,
                |q| std::future::ready(decode_window(kind, q, &[1, 10])),
                |m| {
                    std::future::ready(
                        messages::history_message(&root, "123", &m).map_err(from_error),
                    )
                },
            )
            .await
            .unwrap();
            assert!(value["next_cursor"].is_null());
            for row in rows {
                assert_eq!(
                    messages::get(&root, row["message_id"].as_i64().unwrap()).unwrap()["message_seq"],
                    row["message_seq"]
                );
            }
        }
    }
}
