//! Opt-in fixture for profiling the real paging engine without QQ or SQLite I/O.
use super::*;
use std::collections::BTreeMap;
use tong_runtime::core::codec::{bytes as b, uint as u};

pub(crate) fn prepare(
    count: u32,
    text_bytes: usize,
) -> impl std::future::Future<Output = Result<Value, Value>> {
    assert!((1..=200).contains(&count));
    assert!((1..=65536).contains(&text_bytes));
    // Construct inputs before the returned future is measured.
    let text = "x".repeat(text_bytes);
    let mut messages = BTreeMap::new();
    let mut events = BTreeMap::new();
    for seq in 1..=count {
        let raw = [
            b(1, [u(1, 456), b(8, u(1, 9))].concat()),
            b(
                2,
                [u(1, 82), u(4, 7), u(5, seq.into()), u(6, 1000)].concat(),
            ),
            b(3, b(1, b(2, b(1, b(1, &text))))),
        ]
        .concat();
        messages.insert(seq, core::message::decode(&raw).unwrap());
        events.insert(
            seq,
            json!({"message_id":seq,"message_seq":seq,"raw_message":text,
            "message":[{"type":"text","data":{"text":text}}]}),
        );
    }
    progress::run(
        Duration::from_secs(30),
        scan(
            Cursor {
                version: 1,
                owner: "123".into(),
                kind: "group".into(),
                peer: 9,
                older: true,
                roam: false,
                sequence: count,
                time: 1000,
                random: 0,
            },
            count,
            move |query| {
                let (a, z) = query.range.unwrap();
                std::future::ready(Ok(core::history::PrivatePage {
                    messages: (a..=z).map(|seq| messages.remove(&seq).unwrap()).collect(),
                    cursor: (0, 0),
                    complete: false,
                }))
            },
            move |message| {
                std::future::ready(Ok(events
                    .remove(&message.sequence.parse().unwrap())
                    .unwrap()))
            },
        ),
    )
}
