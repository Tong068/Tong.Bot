//! First-view synchronization, independently checked against the 54395 wrapper.
//! This is an owner operation: raw callers cannot change its nonce or flags.
use crate::{
    Error, Result, check,
    codec::{self, Field, bytes, uint},
    message::Message,
};
use serde_json::{Value, json};

pub const REQUEST: &str = "trpc.msg.register_proxy.RegisterProxy.SsoInfoSync";
pub const PUSH: &str = "trpc.msg.register_proxy.RegisterProxy.InfoSyncPush";
pub const PARAMS: &str = "trpc.msg.register_proxy.RegisterProxy.PushParams";
// 54395 StartMsgSync uses 0x6df. The owner has already registered; omit the
// independently observed 0x40 NeedRegisterProxyOnline bit and registration body.
pub const FLAGS: u64 = 0x6df & !0x40;

pub fn request(nonce: u32) -> Result<Vec<u8>> {
    check(nonce != 0, "SYNC_NONCE_INVALID")?;
    Ok([
        uint(1, FLAGS),
        uint(2, nonce.into()),
        uint(4, 2),
        uint(5, 0),
        bytes(
            6,
            [bytes(1, uint(1, 0)), uint(2, 0), bytes(3, uint(1, 0))].concat(),
        ),
        bytes(8, []),
        bytes(11, [uint(1, 0), uint(2, 0), uint(3, 0)].concat()),
    ]
    .concat())
}
fn fields(raw: &[u8]) -> Result<Vec<Field>> {
    check(raw.len() <= 16 * 1024 * 1024, "SYNC_SIZE_LIMIT")?;
    codec::decode(raw, 32768)
}
fn number(f: &[Field], tag: u32) -> Result<u64> {
    Ok(codec::scalar(f, tag)?.unwrap_or(0))
}
fn text(f: &[Field], tag: u32) -> Result<String> {
    String::from_utf8(codec::blob(f, tag)?.unwrap_or_default().to_vec()).map_err(|_| Error {
        code: "SYNC_TEXT_INVALID",
    })
}
fn children(f: &[Field], tag: u32) -> Result<Vec<&[u8]>> {
    f.iter()
        .filter(|v| v.number == tag)
        .map(|v| match &v.value {
            codec::Value::Bytes(b) => Ok(b.as_slice()),
            _ => Err(Error {
                code: "SYNC_FORMAT",
            }),
        })
        .collect()
}
fn business(f: &[Field]) -> Result<()> {
    check(
        number(f, 1)? == 0 && text(f, 2)?.is_empty(),
        "SYNC_REJECTED",
    )
}
pub fn acknowledgement(raw: &[u8], nonce: u32) -> Result<()> {
    let f = fields(raw)?;
    business(&f)?;
    check(number(&f, 3)? == u64::from(nonce), "SYNC_NONCE_MISMATCH")?;
    if let Some(raw) = codec::blob(&f, 10)? {
        check(number(&fields(raw)?, 1)? == 0, "SYNC_RETRY_REQUIRED")?;
    }
    Ok(())
}
/// MacQQ 54395 MsgSyncWorker::HandlePushParamInfo (0xe3dbda): PushParams
/// tag 4 is the online-device snapshot. It is separate from 0x210/349
/// change notifications. States 1 and 2 are included by the native client.
pub fn online_devices(raw: &[u8]) -> Result<Vec<crate::message::OnlineDevice>> {
    let f = fields(raw)?;
    business(&f)?;
    // PushParams is also an unsolicited snapshot. MacQQ only logs seq; the
    // server legitimately omits it (protobuf default zero), even on refresh.
    params_nonce(raw)?;
    let rows = children(&f, 4)?;
    check(rows.len() <= 256, "ONLINE_DEVICE_LIMIT")?;
    let mut devices = Vec::new();
    for raw in rows {
        let item = fields(raw)?;
        if !matches!(number(&item, 3)?, 1 | 2) {
            continue;
        }
        let app_id = u32::try_from(number(&item, 1)?).map_err(|_| Error {
            code: "ONLINE_DEVICE_INVALID",
        })?;
        let client = u32::try_from(number(&item, 2)?).map_err(|_| Error {
            code: "ONLINE_DEVICE_INVALID",
        })?;
        let mut device_name = text(&item, 11)?;
        if device_name.is_empty() {
            device_name = text(&item, 7)?;
        }
        check(device_name.len() <= 1024, "ONLINE_DEVICE_INVALID")?;
        devices.push(crate::message::OnlineDevice {
            app_id,
            device_name,
            device_kind: crate::message::device_kind(client),
        });
    }
    Ok(devices)
}
pub fn params_nonce(raw: &[u8]) -> Result<Option<u32>> {
    let value = u32::try_from(number(&fields(raw)?, 3)?).map_err(|_| Error {
        code: "SYNC_NONCE_INVALID",
    })?;
    Ok((value != 0).then_some(value))
}
pub fn push_nonce(raw: &[u8]) -> Result<u32> {
    let f = fields(raw)?;
    u32::try_from(number(&f, 4)?)
        .ok()
        .filter(|v| *v != 0)
        .ok_or(Error {
            code: "SYNC_NONCE_INVALID",
        })
}
#[derive(Clone)]
pub struct Contact {
    pub kind: &'static str,
    pub peer: u32,
    pub time: u64,
    pub value: Value,
}
pub struct Page {
    pub complete: bool,
    pub contacts: Vec<Contact>,
    pub messages: Vec<Message>,
    pub unsupported: usize,
    pub skipped: Skipped,
}
/// Counts describe different units: non-QQ conversations versus unavailable
/// message bodies. Keeping them separate avoids reporting missing messages as
/// missing contacts. The legacy `unsupported` total remains compatible.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Skipped {
    pub non_qq_sessions: usize,
    pub unavailable_group_messages: usize,
    pub unsupported_messages: usize,
}
fn peer(value: u64) -> Result<u32> {
    u32::try_from(value).ok().filter(|v| *v > 0).ok_or(Error {
        code: "SYNC_PEER_INVALID",
    })
}
fn contact(kind: &'static str, peer: u32, time: u64) -> Result<Contact> {
    check(time <= u32::MAX.into(), "SYNC_TIME_INVALID")?;
    Ok(Contact {
        kind,
        peer,
        time,
        value: json!({"chatType":if kind=="group" {2} else {1},"peerUin":peer.to_string(),"lastMsgTime":time,"source":"owner_server_sync"}),
    })
}
fn optional_number(row: &mut Value, f: &[Field], tag: u32, name: &str) -> Result<()> {
    if let Some(n) = codec::scalar(f, tag)? {
        row[name] = if n > 9_007_199_254_740_991 {
            n.to_string().into()
        } else {
            n.into()
        };
    }
    Ok(())
}
fn message(
    page: &mut Page,
    raw: &[u8],
    owner: u32,
    owner_uid: &str,
    kind: &str,
    peer: u32,
    peer_uid: &str,
) -> Result<()> {
    if kind == "group" && unavailable_group_message(raw, peer)? {
        // InfoSync can supply a sequence placeholder with display text but no
        // sender, timestamp or message random. It is not an indexable message.
        page.unsupported += 1;
        page.skipped.unavailable_group_messages += 1;
        return Ok(());
    }
    let mut m = match crate::message::decode(raw) {
        Ok(m) => m,
        Err(e) if e.code == "MESSAGE_TYPE_UNSUPPORTED" => {
            page.unsupported += 1;
            page.skipped.unsupported_messages += 1;
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let owner = owner.to_string();
    let peer = peer.to_string();
    if kind == "group" {
        check(
            m.kind == "group" && m.group_uin.as_deref() == Some(&peer),
            "SYNC_MESSAGE_PEER_MISMATCH",
        )?;
    } else {
        check(m.kind == "private", "SYNC_MESSAGE_PEER_MISMATCH")?;
        for (uin, uid) in [
            (&mut m.sender_uin, &m.sender_uid),
            (&mut m.recipient_uin, &m.recipient_uid),
        ] {
            let bound = match uid.as_deref() {
                Some(s) if s == owner_uid => Some(&owner),
                Some(s) if !peer_uid.is_empty() && s == peer_uid => Some(&peer),
                _ => None,
            };
            if let Some(bound) = bound {
                check(
                    uin.as_ref().is_none_or(|u| u == bound),
                    "SYNC_MESSAGE_PEER_MISMATCH",
                )?;
                *uin = Some(bound.clone());
            }
        }
        check(
            (m.sender_uin.as_ref() == Some(&owner) && m.recipient_uin.as_ref() == Some(&peer))
                || (m.sender_uin.as_ref() == Some(&peer)
                    && m.recipient_uin.as_ref() == Some(&owner)),
            "SYNC_MESSAGE_PEER_MISMATCH",
        )?;
    }
    page.messages.push(m);
    Ok(())
}
fn unavailable_group_message(raw: &[u8], group: u32) -> Result<bool> {
    let msg = fields(raw)?;
    let Some(route) = codec::blob(&msg, 1)? else {
        return Ok(false);
    };
    let route = fields(route)?;
    if route.len() != 1 || route[0].number != 8 {
        return Ok(false);
    }
    let Some(group_raw) = codec::blob(&route, 8)? else {
        return Ok(false);
    };
    let Some(head) = codec::blob(&msg, 2)? else {
        return Ok(false);
    };
    let head = fields(head)?;
    if !head.iter().all(|f| matches!(f.number, 1 | 3 | 5 | 7))
        || number(&head, 1)? != 82
        || number(&head, 3)? != 1
        || number(&head, 7)? != 1
        || !(1..=u32::MAX as u64).contains(&number(&head, 5)?)
    {
        return Ok(false);
    }
    check(
        number(&fields(group_raw)?, 1)? == u64::from(group),
        "SYNC_MESSAGE_PEER_MISMATCH",
    )?;
    let Some(body) = codec::blob(&msg, 3)? else {
        return Ok(false);
    };
    let body = fields(body)?;
    if body.len() != 1 || body[0].number != 1 {
        return Ok(false);
    }
    let rich = fields(codec::blob(&body, 1)?.unwrap_or_default())?;
    // Recognize only the observed text-only shape. Unknown rich variants still
    // go through the strict message decoder and retain their original error.
    if rich.len() != 1 || rich[0].number != 2 {
        return Ok(false);
    }
    let elem = fields(codec::blob(&rich, 2)?.unwrap_or_default())?;
    if elem.len() != 1 || elem[0].number != 1 {
        return Ok(false);
    }
    let text = fields(codec::blob(&elem, 1)?.unwrap_or_default())?;
    Ok(codec::blob(&text, 1)?.is_some())
}
pub fn push(raw: &[u8], nonce: u32, owner: u32, owner_uid: &str) -> Result<Page> {
    let f = fields(raw)?;
    check(
        number(&f, 4)? == u64::from(nonce) && nonce != 0,
        "SYNC_NONCE_MISMATCH",
    )?;
    business(&f)?;
    check(number(&f, 5)? == 0, "SYNC_RETRY_REQUIRED")?;
    let flag = number(&f, 3)?;
    check((1..=5).contains(&flag), "SYNC_PUSH_FLAG_INVALID")?;
    let mut page = Page {
        complete: flag == 4,
        contacts: vec![],
        messages: vec![],
        unsupported: 0,
        skipped: Skipped::default(),
    };
    for raw in children(&f, 6)? {
        let node = fields(raw)?;
        let mut row = contact("group", peer(number(&node, 1)?)?, number(&node, 8)?)?;
        if codec::blob(&node, 9)?.is_some() {
            row.value["peerName"] = text(&node, 9)?.into();
        }
        for (tag, name) in [
            (2, "lastMsgSeq"),
            (3, "readMsgSeq"),
            (4, "mask"),
            (10, "longestMsgSeq"),
            (11, "uinFlagEx2"),
            (12, "allMsgExpired"),
            (13, "noFurtherMsgs"),
            (14, "groupMaxEventSeq"),
            (15, "needToCheckSeqOnAioOpen"),
            (16, "totalSeq"),
        ] {
            optional_number(&mut row.value, &node, tag, name)?;
        }
        page.contacts.push(row);
    }
    if let Some(raw) = codec::blob(&f, 7)? {
        let group = fields(raw)?;
        business(&group)?;
        for raw in children(&group, 3)? {
            let row = fields(raw)?;
            business(&row)?;
            let group = peer(number(&row, 3)?)?;
            for raw in children(&row, 6)? {
                message(&mut page, raw, owner, owner_uid, "group", group, "")?;
            }
        }
    }
    if let Some(raw) = codec::blob(&f, 8)? {
        let private = fields(raw)?;
        business(&private)?;
        for raw in children(&private, 4)? {
            let node = fields(raw)?;
            // Guild/tiny-ID service types are not QQ UIN conversations.
            if number(&node, 10)? != 0 {
                page.unsupported += 1;
                page.skipped.non_qq_sessions += 1;
                continue;
            }
            let peer = peer(number(&node, 1)?)?;
            let uid = text(&node, 2)?;
            // First-view notifications also include group conversations in this
            // collection: their peerUid is the decimal group UIN, not an NT UID.
            // Lagrange's SystemNotificationsInfo documents the same discriminator.
            let group = uid == peer.to_string();
            check(
                group
                    || (uid.starts_with("u_")
                        && uid.len() <= 128
                        && uid
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))),
                "SYNC_UID_INVALID",
            )?;
            let kind = if group { "group" } else { "private" };
            let mut row = contact(kind, peer, number(&node, 5)?)?;
            if !group {
                row.value["peerUid"] = uid.clone().into();
            }
            for (tag, name) in [
                (3, "readMsgTime"),
                (4, "readMsgSeq"),
                (6, "lastMsgSeq"),
                (7, "messageWindowComplete"),
                (9, "c2cType"),
            ] {
                optional_number(&mut row.value, &node, tag, name)?;
            }
            for raw in children(&node, 8)? {
                message(
                    &mut page,
                    raw,
                    owner,
                    owner_uid,
                    kind,
                    peer,
                    if group { "" } else { &uid },
                )?;
            }
            page.contacts.push(row);
        }
    }
    check(
        page.contacts.len() <= 10000 && page.messages.len() <= 10000,
        "SYNC_ROW_LIMIT",
    )?;
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_group_sequence_is_counted_without_inventing_sender_time_or_id() {
        let placeholder = |group| {
            [
                bytes(1, bytes(8, uint(1, group))),
                bytes(
                    2,
                    [uint(1, 82), uint(3, 1), uint(5, 123), uint(7, 1)].concat(),
                ),
                bytes(
                    3,
                    bytes(
                        1,
                        bytes(2, bytes(1, bytes(1, "synthetic unavailable message"))),
                    ),
                ),
            ]
            .concat()
        };
        let raw = placeholder(77);
        assert!(unavailable_group_message(&raw, 77).unwrap());
        assert_eq!(
            unavailable_group_message(&raw, 78).unwrap_err().code,
            "SYNC_MESSAGE_PEER_MISMATCH"
        );
        let frame = [
            uint(3, 4),
            uint(4, 19),
            bytes(6, [uint(1, 77), uint(8, 1000)].concat()),
            bytes(7, bytes(3, [uint(3, 77), bytes(6, raw)].concat())),
        ]
        .concat();
        let page = push(&frame, 19, 12345678, "u_owner").unwrap();
        assert!(page.complete);
        assert_eq!(page.contacts.len(), 1);
        assert_eq!(page.unsupported, 1);
        assert_eq!(page.skipped.unavailable_group_messages, 1);
        assert_eq!(page.skipped.non_qq_sessions, 0);
        assert!(page.messages.is_empty());
        assert!(
            !unavailable_group_message(
                &[bytes(1, bytes(8, uint(1, 77))), bytes(2, uint(1, 82))].concat(),
                77
            )
            .unwrap()
        );
        assert!(unavailable_group_message(&[0xff], 77).is_err());
    }

    #[test]
    fn info_sync_request_and_ack_bind_the_nonce_and_business_result() {
        let raw = request(0x12345678).unwrap();
        let fields = codec::decode(&raw, 64).unwrap();
        assert_eq!(codec::scalar(&fields, 1).unwrap(), Some(FLAGS));
        assert_eq!(codec::scalar(&fields, 2).unwrap(), Some(0x12345678));
        assert!(request(0).is_err());

        let ack = [uint(1, 0), bytes(2, []), uint(3, 0x12345678)].concat();
        assert!(acknowledgement(&ack, 0x12345678).is_ok());
        assert_eq!(
            acknowledgement(&ack, 0x12345679).unwrap_err().code,
            "SYNC_NONCE_MISMATCH"
        );
        let rejected = [uint(1, 7), bytes(2, "denied"), uint(3, 0x12345678)].concat();
        assert_eq!(
            acknowledgement(&rejected, 0x12345678).unwrap_err().code,
            "SYNC_REJECTED"
        );
    }

    #[test]
    fn first_view_push_keeps_group_and_private_identity_and_wide_sequences() {
        let nonce = 17u32;
        let group = [
            uint(1, 998877),
            uint(2, 9_007_199_254_740_993),
            uint(8, 1_800_000_000),
            bytes(9, "group name"),
        ]
        .concat();
        let private = [
            uint(1, 12345678),
            bytes(2, "u_12345678"),
            uint(5, 1_800_000_001),
            uint(6, 55),
        ]
        .concat();
        let push = [
            uint(1, 0),
            bytes(2, []),
            uint(3, 4),
            uint(4, u64::from(nonce)),
            uint(5, 0),
            bytes(6, group),
            bytes(8, bytes(4, private)),
        ]
        .concat();

        let page = super::push(&push, nonce, 12345678, "u_owner").unwrap();
        assert!(page.complete);
        assert_eq!(page.unsupported, 0);
        assert_eq!(page.contacts.len(), 2);
        assert_eq!(page.contacts[0].value["chatType"], 2);
        assert_eq!(page.contacts[0].value["peerUin"], "998877");
        assert_eq!(page.contacts[0].value["peerName"], "group name");
        assert_eq!(page.contacts[0].value["lastMsgSeq"], "9007199254740993");
        assert_eq!(page.contacts[1].value["chatType"], 1);
        assert_eq!(page.contacts[1].value["peerUin"], "12345678");
        assert_eq!(page.contacts[1].value["peerUid"], "u_12345678");
    }

    #[test]
    fn unsupported_guild_conversations_are_counted_instead_of_fabricated_as_qq_peers() {
        let nonce = 19u32;
        let guild = [
            uint(1, 998877),
            bytes(2, "guild-user"),
            uint(5, 1_800_000_001),
            uint(10, 1),
        ]
        .concat();
        let push = [
            uint(1, 0),
            bytes(2, []),
            uint(3, 4),
            uint(4, u64::from(nonce)),
            uint(5, 0),
            bytes(8, bytes(4, guild)),
        ]
        .concat();
        let page = super::push(&push, nonce, 12345678, "u_owner").unwrap();
        assert!(page.complete);
        assert_eq!(page.contacts.len(), 0);
        assert_eq!(page.unsupported, 1);
        assert_eq!(page.skipped.non_qq_sessions, 1);
        assert_eq!(page.skipped.unavailable_group_messages, 0);
    }

    #[test]
    fn notification_collection_can_include_group_uin_instead_of_nt_uid() {
        let frame = |uid: &str| {
            [
                uint(3, 4),
                uint(4, 20),
                bytes(
                    8,
                    bytes(4, [uint(1, 77), bytes(2, uid), uint(5, 1000)].concat()),
                ),
            ]
            .concat()
        };
        let page = push(&frame("77"), 20, 12345678, "u_owner").unwrap();
        assert_eq!(page.contacts[0].kind, "group");
        assert_eq!(page.contacts[0].value["chatType"], 2);
        assert!(page.contacts[0].value.get("peerUid").is_none());
        for uid in ["78", "077", ""] {
            assert_eq!(
                push(&frame(uid), 20, 12345678, "u_owner")
                    .err()
                    .unwrap()
                    .code,
                "SYNC_UID_INVALID"
            );
        }
    }

    #[test]
    fn malformed_peer_or_cursor_identity_fails_closed() {
        let nonce = 23u32;
        let invalid_group = [uint(1, 0), uint(8, 1)].concat();
        let push = [
            uint(1, 0),
            bytes(2, []),
            uint(3, 4),
            uint(4, u64::from(nonce)),
            uint(5, 0),
            bytes(6, invalid_group),
        ]
        .concat();
        assert_eq!(
            super::push(&push, nonce, 12345678, "u_owner")
                .err()
                .unwrap()
                .code,
            "SYNC_PEER_INVALID"
        );
        assert_eq!(
            super::push(&push, nonce + 1, 12345678, "u_owner")
                .err()
                .unwrap()
                .code,
            "SYNC_NONCE_MISMATCH"
        );
    }
}
