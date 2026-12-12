//! OneBot 11 `sender` objects on message events. A group sender carries a
//! nickname, a card and a membership role; a private sender carries the nickname
//! alone. The role is never guessed when the owning connection could not read
//! the member roster.
use serde_json::json;
use tong_runtime::{
    core::{
        codec::{bytes as b, uint as u},
        message::{self, Message},
    },
    messages,
};

const OWNER: &str = "999";
const SENDER: u64 = 3457153885;

fn group_message(sequence: u64, card: &str) -> Message {
    let group = [u(1, 123456), b(4, card)].concat();
    message::decode(
        &[
            b(1, [u(1, SENDER), b(8, group)].concat()),
            b(
                2,
                [u(1, 82), u(4, sequence), u(5, sequence), u(6, 100)].concat(),
            ),
            b(3, b(1, b(2, b(1, b(1, "测试消息"))))),
        ]
        .concat(),
    )
    .unwrap()
}

fn private_message(sequence: u64) -> Message {
    message::decode(
        &[
            b(1, [u(1, SENDER), u(5, OWNER.parse().unwrap())].concat()),
            b(
                2,
                [u(1, 166), u(4, sequence), u(5, sequence), u(6, 100)].concat(),
            ),
            b(3, b(1, b(2, b(1, b(1, "测试消息"))))),
        ]
        .concat(),
    )
    .unwrap()
}

#[test]
fn group_message_events_carry_nickname_card_and_the_resolved_role() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private");
    let mut message = group_message(1, "群名片");
    message.sender_nickname = Some("昵称".into());
    message.sender_role = Some("owner");
    let event = messages::receive(&root, OWNER, &message).unwrap().unwrap();
    assert_eq!(event["message_type"], "group");
    assert_eq!(event["sender"]["user_id"], SENDER);
    assert_eq!(event["sender"]["nickname"], "昵称");
    assert_eq!(event["sender"]["card"], "群名片");
    assert_eq!(event["sender"]["role"], "owner");
    assert_eq!(event["sender"]["is_owner"], true);
    assert_eq!(event["sender"]["is_admin"], true);
    assert!(event["anonymous"].is_null());
    // The index keeps the same sender: `get_msg` and history replay the row.
    let stored = messages::get(&root, event["message_id"].as_i64().unwrap()).unwrap();
    assert_eq!(stored["sender"]["role"], "owner");
    assert_eq!(stored["sender"]["nickname"], "昵称");
}

#[test]
fn an_unresolved_group_role_is_absent_instead_of_guessed() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private");
    let event = messages::receive(&root, OWNER, &group_message(2, "群名片"))
        .unwrap()
        .unwrap();
    // Without a roster reading the displayed card stands in for the nickname
    // and no membership role is invented.
    assert_eq!(event["sender"]["nickname"], "群名片");
    assert_eq!(event["sender"]["card"], "群名片");
    assert!(event["sender"].get("role").is_none());
    assert!(event["sender"].get("is_owner").is_none());
    assert!(event["sender"].get("is_admin").is_none());
}

#[test]
fn private_message_senders_keep_only_their_nickname() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private");
    let mut message = private_message(3);
    message.sender_name = Some("好友昵称".into());
    let event = messages::receive(&root, OWNER, &message).unwrap().unwrap();
    assert_eq!(
        event["sender"],
        json!({"user_id": SENDER, "nickname": "好友昵称"})
    );
    assert!(event.get("anonymous").is_none());
    assert!(event.get("group_id").is_none());
}

#[test]
fn group_role_and_permission_flags_stay_consistent_in_live_and_stored_events() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private");
    for (index, (role, owner, admin)) in [
        ("owner", true, true),
        ("admin", false, true),
        ("member", false, false),
    ]
    .into_iter()
    .enumerate()
    {
        let mut message = group_message(index as u64 + 10, "名片");
        message.sender_role = Some(role);
        let event = messages::receive(&root, OWNER, &message).unwrap().unwrap();
        assert_eq!(event["sender"]["role"], role);
        assert_eq!(event["sender"]["is_owner"], owner);
        assert_eq!(event["sender"]["is_admin"], admin);
        let stored = messages::get(&root, event["message_id"].as_i64().unwrap()).unwrap();
        assert_eq!(stored["sender"], event["sender"]);
    }
}
