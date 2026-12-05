//! Message mutations: business acknowledgments are separate from SSO success.
use crate::{
    Error, Result, check,
    codec::{self, Field, bytes, uint},
};
pub const GROUP_RECALL: &str = "trpc.msg.msg_svc.MsgService.SsoGroupRecallMsg";
pub const PRIVATE_RECALL: &str = "trpc.msg.msg_svc.MsgService.SsoC2CRecallMsg";
pub const READ: &str = "trpc.msg.msg_svc.MsgService.SsoReadedReport";
pub fn group_recall(group: u32, sequence: u32) -> Vec<u8> {
    [
        uint(1, 1),
        uint(2, group.into()),
        bytes(
            3,
            [uint(1, sequence.into()), uint(2, 0), uint(3, 0)].concat(),
        ),
        bytes(4, uint(1, 0)),
    ]
    .concat()
}
pub fn private_recall(uid: &str, client: u32, sequence: u32, random: u32, time: u32) -> Vec<u8> {
    [
        uint(1, 1),
        bytes(3, uid),
        bytes(
            4,
            [
                uint(1, client.into()),
                uint(2, random.into()),
                uint(3, (0x01000000u64 << 32) | u64::from(random)),
                uint(4, time.into()),
                uint(5, 0),
                uint(6, sequence.into()),
            ]
            .concat(),
        ),
        bytes(5, [uint(1, 0), uint(2, 0)].concat()),
        uint(6, 0),
    ]
    .concat()
}
pub fn nested(f: &[Field], tag: u32) -> Result<Vec<Field>> {
    codec::decode(
        codec::blob(f, tag)?.ok_or(Error {
            code: "BUSINESS_BODY_MISSING",
        })?,
        2048,
    )
}
pub fn rows(f: &[Field], tag: u32) -> Result<Vec<Vec<Field>>> {
    f.iter()
        .filter(|f| f.number == tag)
        .map(|f| match &f.value {
            codec::Value::Bytes(b) => codec::decode(b, 2048),
            _ => Err(Error {
                code: "BUSINESS_FORMAT",
            }),
        })
        .collect()
}
pub fn scalar(f: &[Field], tag: u32) -> Result<u64> {
    Ok(codec::scalar(f, tag)?.unwrap_or(0))
}
pub fn text(f: &[Field], tag: u32) -> Result<String> {
    String::from_utf8(codec::blob(f, tag)?.unwrap_or_default().to_vec()).map_err(|_| Error {
        code: "BUSINESS_UTF8",
    })
}
pub fn success(f: &[Field], tag: u32) -> Result<()> {
    check(scalar(f, tag)? == 0, "BUSINESS_REJECTED")
}
/// Fixed wrapper OnRecallMsgsRsp + DecodeRecallRsp: group repeated tag4,
/// info1/seq1/result2; private repeated tag5, info3/NTseq6/result1.
pub fn recall_response(body: &[u8], private: bool, sequence: u32) -> Result<()> {
    recall_response_for(body, private, sequence, None)
}
pub fn recall_response_for(
    body: &[u8],
    private: bool,
    sequence: u32,
    group: Option<u32>,
) -> Result<()> {
    let f = codec::decode(body, 256)?;
    success(&f, 1)?;
    if !private && let Some(group) = group {
        check(
            codec::scalar(&f, 3)?.is_none_or(|n| n == u64::from(group)),
            "RECALL_GROUP_MISMATCH",
        )?;
    }
    let rows = rows(&f, if private { 5 } else { 4 })?;
    // The fixed native callback treats the per-message map as optional. A total
    // success applies to this matched SSO request; echoed group IDs are checked
    // above when present. Require a business result, never accept an empty body.
    if rows.is_empty() {
        check(
            codec::scalar(&f, 1)? == Some(0) || text(&f, 2)? == "Success",
            "RECALL_CONFIRMATION_MISSING",
        )?;
        return Ok(());
    }
    check(rows.len() == 1, "RECALL_CONFIRMATION_MISSING")?;
    let row = &rows[0];
    let info = nested(row, if private { 3 } else { 1 })?;
    check(
        scalar(&info, if private { 6 } else { 1 })? == u64::from(sequence),
        "RECALL_SEQUENCE_MISMATCH",
    )?;
    success(row, if private { 1 } else { 2 })
}
#[derive(Clone, Debug)]
pub struct ReadTarget {
    pub group: bool,
    pub id: u32,
    pub uid: String,
    pub read: u64,
    pub latest: u64,
    pub time: u64,
}
pub fn read_request(targets: &[ReadTarget], advance: bool) -> Vec<u8> {
    targets
        .iter()
        .flat_map(|t| {
            if t.group {
                bytes(
                    1,
                    [
                        uint(1, t.id.into()),
                        if advance { uint(2, t.latest) } else { vec![] },
                    ]
                    .concat(),
                )
            } else {
                bytes(
                    2,
                    [
                        bytes(2, &t.uid),
                        if advance {
                            [uint(3, t.time), uint(4, t.latest)].concat()
                        } else {
                            vec![]
                        },
                    ]
                    .concat(),
                )
            }
        })
        .collect()
}
pub fn read_response(
    body: &[u8],
    targets: &[ReadTarget],
    confirm: bool,
) -> Result<Vec<ReadTarget>> {
    let f = codec::decode(body, 1024)?;
    success(&f, 1)?;
    let groups = rows(&f, 3)?;
    let private = rows(&f, 4)?;
    check(
        groups.len() == targets.iter().filter(|t| t.group).count()
            && private.len() == targets.iter().filter(|t| !t.group).count(),
        "READ_TARGET_MISMATCH",
    )?;
    let mut out = Vec::new();
    for t in targets {
        let matches: Vec<_> = if t.group {
            groups
                .iter()
                .filter(|r| scalar(r, 3) == Ok(t.id.into()))
                .collect()
        } else {
            private
                .iter()
                .filter(|r| text(r, 4) == Ok(t.uid.clone()))
                .collect()
        };
        check(matches.len() == 1, "READ_TARGET_MISMATCH")?;
        let r = matches[0];
        success(r, 1)?;
        if !t.group {
            check(
                codec::scalar(r, 3)?.is_none_or(|id| id == 0 || id == u64::from(t.id)),
                "READ_TARGET_MISMATCH",
            )?;
        }
        let read = scalar(r, if t.group { 4 } else { 5 })?;
        let latest = scalar(r, if t.group { 5 } else { 6 })?;
        let time = if t.group { 0 } else { scalar(r, 7)? };
        check(
            latest >= read && (!confirm || read >= t.latest),
            "READ_NOT_CONFIRMED",
        )?;
        check(t.group || read == latest || time > 0, "READ_TIME_MISSING")?;
        out.push(ReadTarget {
            read,
            latest,
            time,
            ..t.clone()
        });
    }
    Ok(out)
}
