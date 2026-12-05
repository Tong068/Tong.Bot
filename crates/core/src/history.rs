//! Bounded group history windows. Same message decoder as live pushes.
use crate::{
    Error, Result, check,
    codec::{self, bytes, uint},
    message,
};
pub const GROUP: &str = "trpc.msg.register_proxy.RegisterProxy.SsoGetGroupMsg";
pub const PRIVATE: &str = "trpc.msg.register_proxy.RegisterProxy.SsoGetC2cMsg";
pub const ROAM: &str = "trpc.msg.register_proxy.RegisterProxy.SsoGetRoamMsg";
pub fn private_request(uid: &str, start: u32, end: u32) -> Result<Vec<u8>> {
    check(
        start > 0 && end >= start && end - start < 30,
        "HISTORY_RANGE",
    )?;
    Ok([bytes(2, uid), uint(3, start.into()), uint(4, end.into())].concat())
}
pub fn roam_request(uid: &str, time: u32, random: u32, count: u32) -> Result<Vec<u8>> {
    check((1..=200).contains(&count), "HISTORY_RANGE")?;
    Ok([
        bytes(1, uid),
        uint(2, time.into()),
        uint(3, random.into()),
        uint(4, count.into()),
        uint(5, 1),
    ]
    .concat())
}
pub struct PrivatePage {
    pub messages: Vec<message::Message>,
    pub cursor: (u32, u32),
    pub complete: bool,
}
pub fn private_response(
    data: &[u8],
    owner: u32,
    peer: u32,
    uid: &str,
    range: Option<(u32, u32)>,
) -> Result<PrivatePage> {
    use crate::message_actions::{nested, scalar, text};
    check(data.len() <= 4 * 1024 * 1024, "HISTORY_LIMIT")?;
    let f = codec::decode(data, 512)?;
    let code = scalar(&f, 1)?;
    check(
        code == 0 || (range.is_none() && code == 100000301),
        "HISTORY_REJECTED",
    )?;
    let echo = text(&f, if range.is_some() { 4 } else { 3 })?;
    check(echo.is_empty() || echo == uid, "HISTORY_PEER_MISMATCH")?;
    if code == 100000301 {
        check(!f.iter().any(|f| f.number == 7), "HISTORY_FORMAT")?;
        return Ok(PrivatePage {
            messages: vec![],
            cursor: (0, 0),
            complete: true,
        });
    }
    let mut messages = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let rows: Vec<_> = f.iter().filter(|f| f.number == 7).collect();
    check(
        rows.len() <= if range.is_some() { 30 } else { 200 },
        "HISTORY_LIMIT",
    )?;
    for row in rows {
        let codec::Value::Bytes(raw) = &row.value else {
            return Err(Error {
                code: "HISTORY_FORMAT",
            });
        };
        let fields = codec::decode(raw, 2048)?;
        let head = nested(&fields, 2)?;
        if matches!(scalar(&head, 1)?, 141 | 166 | 167)
            && matches!(scalar(&head, 3)?, 1 | 73 | 75 | 129 | 131 | 133 | 135 | 192)
        {
            continue;
        }
        let m = message::decode(raw)?;
        let from = m.sender_uin.as_deref().and_then(|s| s.parse::<u32>().ok());
        let to = m
            .recipient_uin
            .as_deref()
            .and_then(|s| s.parse::<u32>().ok());
        check(
            m.kind == "private"
                && ((from == Some(owner) && to == Some(peer))
                    || (from == Some(peer) && to == Some(owner))),
            "HISTORY_PEER_MISMATCH",
        )?;
        let peer_uid = if from == Some(peer) {
            &m.sender_uid
        } else {
            &m.recipient_uid
        };
        check(
            peer_uid.as_deref().is_none_or(|s| s == uid),
            "HISTORY_PEER_MISMATCH",
        )?;
        let seq = m.nt_sequence.filter(|n| *n > 0).ok_or(Error {
            code: "HISTORY_NT_SEQUENCE_MISSING",
        })?;
        check(
            range.is_none_or(|(a, b)| (a..=b).contains(&seq)) && seen.insert(seq),
            "HISTORY_RANGE_MISMATCH",
        )?;
        messages.push(m);
    }
    messages.sort_by_key(|m| m.nt_sequence);
    let word = |tag| {
        u32::try_from(scalar(&f, tag)?).map_err(|_| Error {
            code: "HISTORY_FORMAT",
        })
    };
    let end = if range.is_none() { scalar(&f, 4)? } else { 0 };
    check(end <= 1, "HISTORY_END_INVALID")?;
    Ok(PrivatePage {
        messages,
        cursor: if range.is_none() {
            (word(5)?, word(6)?)
        } else {
            (0, 0)
        },
        complete: range.is_none() && end == 1,
    })
}
pub fn group_request(group: u32, start: u32, end: u32) -> Result<Vec<u8>> {
    check(
        group > 0 && start > 0 && end >= start && end - start < 30,
        "HISTORY_RANGE",
    )?;
    Ok([
        bytes(
            1,
            [
                uint(1, group.into()),
                uint(2, start.into()),
                uint(3, end.into()),
            ]
            .concat(),
        ),
        uint(2, 1),
    ]
    .concat())
}
pub fn group_response(
    data: &[u8],
    group: u32,
    start: u32,
    end: u32,
) -> Result<Vec<message::Message>> {
    check(data.len() <= 4 * 1024 * 1024, "HISTORY_LIMIT")?;
    let f = codec::decode(data, 128)?;
    check(codec::scalar(&f, 1)?.unwrap_or(0) == 0, "HISTORY_REJECTED")?;
    let f = codec::decode(
        codec::blob(&f, 3)?.ok_or(Error {
            code: "HISTORY_BODY_MISSING",
        })?,
        256,
    )?;
    check(
        codec::scalar(&f, 3)?.is_none_or(|n| n == u64::from(group)),
        "HISTORY_GROUP_MISMATCH",
    )?;
    for (tag, value) in [(4, start), (5, end)] {
        check(
            codec::scalar(&f, tag)?.is_none_or(|n| n == u64::from(value)),
            "HISTORY_RANGE_MISMATCH",
        )?;
    }
    let mut result = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let rows: Vec<_> = f.iter().filter(|f| f.number == 6).collect();
    check(rows.len() <= 30, "HISTORY_LIMIT")?;
    for row in rows {
        let codec::Value::Bytes(raw) = &row.value else {
            return Err(Error {
                code: "HISTORY_FORMAT",
            });
        };
        let fields = codec::decode(raw, 2048)?;
        let routing = codec::decode(
            codec::blob(&fields, 1)?.ok_or(Error {
                code: "HISTORY_FORMAT",
            })?,
            128,
        )?;
        let head = codec::decode(
            codec::blob(&fields, 2)?.ok_or(Error {
                code: "HISTORY_FORMAT",
            })?,
            128,
        )?;
        // QQ's kNull roam records may contain localized placeholder text.
        // Only absent sender AND timestamp constitute a structural null record.
        if codec::scalar(&routing, 1)?.unwrap_or(0) == 0
            && codec::scalar(&head, 6)?.unwrap_or(0) == 0
        {
            continue;
        }
        let msg = message::decode(raw)?;
        let seq = msg.sequence.parse::<u32>().map_err(|_| Error {
            code: "HISTORY_FORMAT",
        })?;
        check(
            msg.kind == "group" && msg.group_uin.as_deref() == Some(group.to_string().as_str()),
            "HISTORY_GROUP_MISMATCH",
        )?;
        check(
            (start..=end).contains(&seq) && seen.insert(seq),
            "HISTORY_RANGE_MISMATCH",
        )?;
        result.push(msg);
    }
    result.sort_by_key(|m| m.sequence.parse::<u32>().unwrap());
    Ok(result)
}
