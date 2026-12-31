//! Pinned QQ notification metadata. These values are never guessed from TCP sequence numbers.
use crate::{
    Error, Result, check,
    codec::{self, Field, bytes as b, uint as u},
    message_actions::{nested, rows, scalar, text},
};

#[derive(Clone, Debug)]
pub struct PttResult {
    pub id: u64,
    pub text: String,
    pub sender: u64,
    pub receiver: u64,
    pub uuid: Vec<u8>,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Poke {
    pub group: bool,
    pub peer: u32,
    pub actor: String,
    pub target: String,
    pub from: u32,
    pub from_uid: String,
    pub to: u32,
    pub to_uid: String,
    pub sequence: u64,
    pub timestamp: u64,
    pub message_uid: u64,
    pub business: u64,
    pub tips: u64,
    pub recallable: bool,
    pub action: String,
    // Display metadata is not part of a persisted recall reference.
    #[serde(skip)]
    pub action_img_url: String,
    pub suffix: String,
}
#[derive(Clone, Debug)]
pub struct Reaction {
    pub group: u32,
    pub sequence: u32,
    pub code: String,
    pub count: u32,
    pub operator: String,
    pub add: bool,
    pub timestamp: u64,
}
pub enum Notice {
    Ptt(PttResult),
    Poke(Poke),
    Reaction(Reaction),
}
fn word(f: &[Field], tag: u32) -> Result<u32> {
    u32::try_from(scalar(f, tag)?).map_err(|_| Error {
        code: "NOTICE_FORMAT",
    })
}
fn required(f: &[Field], tag: u32) -> Result<Vec<Field>> {
    codec::decode(
        codec::blob(f, tag)?.ok_or(Error {
            code: "NOTICE_FORMAT",
        })?,
        2048,
    )
}
fn unwrap_group(data: &[u8]) -> Result<(u32, &[u8])> {
    check(data.len() > 7, "NOTICE_FORMAT")?;
    let group = u32::from_be_bytes(data[..4].try_into().unwrap());
    let payload = &data[7..];
    let len = [data[5], data[6]];
    let be = usize::from(u16::from_be_bytes(len));
    let le = usize::from(u16::from_le_bytes(len));
    let size = if be == 0 || le == payload.len() {
        payload.len()
    } else if be <= payload.len() {
        be
    } else {
        le
    };
    check(size <= payload.len(), "NOTICE_FORMAT")?;
    Ok((group, &payload[..size]))
}
pub fn decode(raw: &[u8], owner: u32) -> Result<Option<Notice>> {
    let outer = codec::decode(raw, 2048)?;
    let head = required(&outer, 2)?;
    let typ = scalar(&head, 1)?;
    let sub = scalar(&head, 2)?;
    if !matches!((typ, sub), (0x210, 61 | 290) | (0x2dc, 16 | 20)) {
        return Ok(None);
    }
    let body = required(&outer, 3)?;
    let raw = codec::blob(&body, 2)?.ok_or(Error {
        code: "NOTICE_FORMAT",
    })?;
    if (typ, sub) == (0x210, 61) {
        let f = required(&codec::decode(raw, 2048)?, 2)?;
        let v = PttResult {
            id: scalar(&f, 1)?,
            text: text(&f, 8)?,
            sender: scalar(&f, 9)?,
            receiver: scalar(&f, 10)?,
            uuid: codec::blob(&f, 13)?.unwrap_or_default().to_vec(),
        };
        check(
            v.id > 0 && v.text.len() <= 65536 && v.uuid.len() <= 1024,
            "PTT_RESULT_INVALID",
        )?;
        return Ok(Some(Notice::Ptt(v)));
    }
    // A group gray tip may only carry its group number in the frame.
    let routing = if (typ, sub) == (0x2dc, 20) && codec::blob(&outer, 1)?.is_none() {
        Vec::new()
    } else {
        required(&outer, 1)?
    };
    let routed_group = if codec::blob(&routing, 8)?.is_some() {
        word(&nested(&routing, 8)?, 1)?
    } else {
        0
    };
    let timestamp = scalar(&head, 6)?;
    if (typ, sub) == (0x2dc, 16) {
        check(raw.len() > 7, "NOTICE_FORMAT")?;
        let f = codec::decode(&raw[7..], 2048)?;
        if scalar(&f, 13)? != 35 {
            return Ok(None);
        }
        let group = word(&f, 4)?;
        check(
            group > 0 && (routed_group == 0 || routed_group == group),
            "NOTICE_GROUP_MISMATCH",
        )?;
        let info = required(&required(&required(&f, 44)?, 1)?, 1)?;
        let sequence = word(&required(&info, 2)?, 1)?;
        let item = required(&info, 3)?;
        let code = text(&item, 1)?;
        let change = scalar(&item, 5)?;
        check(
            sequence > 0
                && !code.is_empty()
                && code.len() <= 64
                && code.bytes().all(|b| b.is_ascii_digit())
                && matches!(change, 1 | 2),
            "REACTION_INVALID",
        )?;
        return Ok(Some(Notice::Reaction(Reaction {
            group,
            sequence,
            code,
            count: word(&item, 3)?,
            operator: text(&item, 4)?,
            add: change == 1,
            timestamp,
        })));
    }
    let group = typ == 0x2dc;
    let (framed_group, payload) = if group { unwrap_group(raw)? } else { (0, raw) };
    let wrapper = codec::decode(payload, 2048)?;
    let tip = if group {
        // 0x2dc/20 also carries unrelated gray tips.
        if !matches!(scalar(&wrapper, 13)?, 0 | 19) || codec::blob(&wrapper, 26)?.is_none() {
            return Ok(None);
        }
        nested(&wrapper, 26)?
    } else {
        wrapper.clone()
    };
    let business = scalar(&tip, 2)?;
    let tips = scalar(&tip, 10)?;
    let kind = scalar(&tip, 1)?;
    let mut recallable = matches!((kind, business), (12, 1061) | (16, 19439));
    if kind != 12 && !recallable {
        return Ok(None);
    }
    let mut templates = std::collections::BTreeMap::new();
    for row in rows(&tip, 7)? {
        let key = text(&row, 1)?;
        let value = text(&row, 2)?;
        check(
            key.len() <= 128 && value.len() <= 4096 && templates.insert(key, value).is_none(),
            "POKE_TEMPLATE_INVALID",
        )?;
    }
    let take = |key: &str| templates.get(key).cloned().unwrap_or_default();
    let from = word(&routing, 1)?;
    let to = word(&routing, 5)?;
    let peer = if group {
        // Both group identifiers refer to the same conversation when present.
        let body_group = word(&wrapper, 4)?;
        check(
            framed_group == 0 || body_group == 0 || framed_group == body_group,
            "NOTICE_GROUP_MISMATCH",
        )?;
        if body_group == 0 {
            framed_group
        } else {
            body_group
        }
    } else if from == owner {
        to
    } else {
        from
    };
    check(
        peer > 0 && (!group || routed_group == 0 || routed_group == peer),
        "POKE_PEER_INVALID",
    )?;
    let mut sequence = if group { scalar(&wrapper, 37)? } else { 0 };
    if group {
        recallable &= scalar(&wrapper, 1)? == 20 && scalar(&wrapper, 13)? == 19;
    }
    if !group
        && scalar(&tip, 5)? != 129
        && let Some(raw) = codec::blob(&tip, 100)?
    {
        match codec::decode(raw, 100) {
            Ok(reserve) => {
                sequence = scalar(&reserve, 6)?;
                let echo = scalar(&reserve, 8)?;
                recallable &= echo == 0 || echo == u64::from(peer);
            }
            Err(_) => recallable = false,
        }
    }
    if sequence == 0 {
        sequence = scalar(&head, 5)?;
    }
    let message_uid = if group {
        scalar(&head, 12)?
    } else {
        u64::from(peer)
    };
    recallable &= sequence > 0 && message_uid > 0 && timestamp > 0 && tips > 0;
    Ok(Some(Notice::Poke(Poke {
        group,
        peer,
        actor: take("uin_str1"),
        target: take("uin_str2"),
        from,
        from_uid: text(&routing, 2)?,
        to,
        to_uid: text(&routing, 6)?,
        sequence,
        timestamp,
        message_uid,
        business,
        tips,
        recallable,
        action: templates
            .get("action_str")
            .filter(|action| !action.is_empty())
            .cloned()
            .unwrap_or_else(|| take("alt_str1")),
        action_img_url: take("action_img_url"),
        suffix: take("suffix_str"),
    })))
}
pub fn recall(p: &Poke, fallback: bool) -> Result<Vec<u8>> {
    check(p.recallable, "POKE_RECALL_UNAVAILABLE")?;
    check(!p.group || fallback, "POKE_GROUP_UID_FALLBACK_REQUIRED")?;
    let mut msg = [
        u(1, p.peer.into()),
        u(2, 5),
        u(3, p.sequence),
        u(4, p.timestamp),
        u(5, p.message_uid),
    ]
    .concat();
    if p.group {
        msg.extend(u(6, p.message_uid));
    }
    Ok([
        b(if p.group { 2 } else { 1 }, msg),
        b(3, [u(1, p.business), u(2, p.tips)].concat()),
    ]
    .concat())
}

/// The request ID is an owner-local correlation nonce, as in the native worker's cache.
pub struct Transcription<'a> {
    pub id: u64,
    pub sender: u32,
    pub receiver: u32,
    pub group: bool,
    pub resource: &'a crate::media::Resource,
}
pub fn transcribe(p: &Transcription<'_>) -> Result<(&'static str, Vec<u8>)> {
    let r = p.resource;
    check(
        r.kind == "record" && r.size <= u32::MAX.into(),
        "PTT_METADATA_MISSING",
    )?;
    check(
        p.id > 0 && p.sender > 0 && p.receiver > 0,
        "PTT_IDENTITY_INVALID",
    )?;
    check(
        r.group.is_none_or(|group| p.group && group == p.receiver),
        "PTT_MEDIA_CONTEXT_MISMATCH",
    )?;
    let (duration, format, file_id) = if r.index.is_empty() {
        let m = crate::media::legacy_ptt::metadata(&r.info, p.group)?;
        (m.duration, m.format, u64::from(m.file_id))
    } else {
        let info = nested(&codec::decode(&r.index, 128)?, 1)?;
        (
            codec::scalar(&info, 8)?,
            codec::scalar(&nested(&info, 5)?, 4)?,
            0,
        )
    };
    check(file_id <= u32::MAX.into(), "PTT_FILE_ID_INVALID")?;
    let duration = duration.filter(|n| *n > 0).ok_or(Error {
        code: "PTT_DURATION_MISSING",
    })?;
    let format = format.ok_or(Error {
        code: "PTT_FORMAT_MISSING",
    })?;
    let uuid = crate::media::legacy_ptt::wire_uuid(r)?;
    let item = if p.group {
        [
            u(1, p.id),
            u(2, p.sender.into()),
            u(3, p.receiver.into()),
            u(4, file_id),
            b(5, r.md5.to_lowercase()),
            u(6, duration),
            u(7, r.size),
            u(8, format),
            b(9, &uuid),
            u(10, 0),
        ]
        .concat()
    } else {
        [
            u(1, p.id),
            u(2, p.sender.into()),
            u(3, p.receiver.into()),
            b(4, &uuid),
            u(5, duration),
            u(6, r.size),
            u(7, format),
            u(8, 0),
            b(9, r.md5.to_lowercase()),
        ]
        .concat()
    };
    Ok((
        if p.group {
            "pttTrans.TransGroupPttReq"
        } else {
            "pttTrans.TransC2CPttReq"
        },
        [
            u(1, if p.group { 1 } else { 2 }),
            b(if p.group { 2 } else { 3 }, item),
        ]
        .concat(),
    ))
}
pub fn transcription_reply(raw: &[u8], group: bool, nonce: u64) -> Result<(i32, Option<String>)> {
    let f = codec::decode(raw, 2048)?;
    check(
        codec::scalar(&f, 1)? == Some(if group { 1 } else { 2 }),
        "PTT_SCENE_MISMATCH",
    )?;
    let item = required(&f, if group { 2 } else { 3 })?;
    check(
        codec::scalar(&item, 1)?.is_none_or(|id| id == nonce),
        "PTT_REQUEST_MISMATCH",
    )?;
    // errCode is an optional protobuf uint32: omitted zero is a queued
    // acknowledgement, not a completed transcription. The matching scene and
    // result envelope above are mandatory; a missing text still awaits push.
    let code = codec::scalar(&item, 2)?.unwrap_or(0);
    check(code <= u32::MAX.into(), "PTT_ACK_INVALID")?;
    let code = code as u32 as i32;
    if code != 0 {
        return Ok((code, None));
    }
    let result = text(&item, if group { 9 } else { 8 })?;
    check(result.len() <= 65536, "PTT_RESULT_INVALID")?;
    Ok((0, (!result.is_empty()).then_some(result)))
}
