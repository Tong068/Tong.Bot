//! 0x2dc/17 group and 0x210/138,139 private recall notifications.
//! Field layout matches the pinned Mac-capable Lagrange notification processors.
use super::*;

#[derive(Debug, Clone)]
pub struct Recall {
    pub identity: String,
    pub time: u64,
    pub group: Option<u32>,
    pub author: String,
    pub operator: Option<String>,
    pub recipient: Option<String>,
    pub sequence: u32,
    pub message_time: Option<u64>,
    pub random: Option<u32>,
}
fn word(f: &[Field], tag: u32) -> Result<u32> {
    u32::try_from(required_u(f, tag)?).map_err(|_| Error {
        code: "RECALL_FORMAT",
    })
}
fn user(f: &[Field], tag: u32) -> Result<String> {
    uid(f, tag)
        .map_err(|_| Error {
            code: "RECALL_AUTHOR_FORMAT",
        })?
        .ok_or(Error {
            code: "NOTICE_IDENTITY_MISSING",
        })
}
pub fn decode(raw: &[u8]) -> Result<Option<Vec<Recall>>> {
    let outer = fields(raw)?;
    let head = fields(required(&outer, 2)?)?;
    let typ = required_u(&head, 1)?;
    let sub = codec::scalar(&head, 2)?.unwrap_or(0);
    if !matches!((typ, sub), (0x2dc, 17) | (0x210, 138 | 139)) {
        return Ok(None);
    }
    let body = fields(required(&outer, 3)?)?;
    let content = required(&body, 2)?;
    let time = codec::scalar(&head, 6)?.unwrap_or(0);
    let identity = hex::encode(Sha256::digest(raw));
    if typ == 0x210 {
        let info = fields(required(&fields(content)?, 1)?)?;
        let author = user(&info, 1)?;
        let sequence = word(&info, 20)?;
        check(sequence > 0, "RECALL_FORMAT")?;
        return Ok(Some(vec![Recall {
            identity,
            time,
            group: None,
            operator: Some(author.clone()),
            author,
            recipient: Some(user(&info, 2)?),
            sequence,
            message_time: None,
            random: None,
        }]));
    }
    check(content.len() >= 7, "RECALL_FORMAT")?;
    let prefix = u32::from_be_bytes(content[..4].try_into().unwrap());
    let len = u16::from_be_bytes(content[5..7].try_into().unwrap()) as usize;
    check(len > 0 && len == content.len() - 7, "RECALL_FORMAT")?;
    let notify = fields(&content[7..])?;
    let group = word(&notify, 4)?;
    check(group > 0 && group == prefix, "NOTICE_GROUP_MISMATCH")?;
    let routing = fields(codec::blob(&outer, 1)?.unwrap_or_default())?;
    if let Some(route) = codec::blob(&routing, 8)? {
        // Control routing may contain an empty Group struct. The framed
        // notify body already binds the group twice; check routing if present.
        if let Some(routed) = uin(&fields(route)?, 1)? {
            check(
                routed.parse::<u32>().ok() == Some(group),
                "NOTICE_GROUP_MISMATCH",
            )?;
        }
    }
    let info = fields(required(&notify, 11)?)?;
    let optional_user = |fields: &[Field], tag| -> Result<Option<String>> {
        match codec::blob(fields, tag)? {
            None | Some([]) => Ok(None),
            Some(_) => uid(fields, tag).map_err(|_| Error {
                code: "RECALL_OPERATOR_FORMAT",
            }),
        }
    };
    let operator = match optional_user(&info, 1)? {
        Some(operator) => Some(operator),
        None => optional_user(&notify, 21)?,
    };
    let mut notices = Vec::new();
    for entry in info.iter().filter(|f| f.number == 3) {
        check(notices.len() < 128, "RECALL_LIMIT")?;
        let Value::Bytes(raw) = &entry.value else {
            return Err(Error {
                code: "RECALL_FORMAT",
            });
        };
        let item = fields(raw)?;
        let sequence = word(&item, 1)?;
        check(sequence > 0, "RECALL_FORMAT")?;
        notices.push(Recall {
            identity: format!("{identity}:{sequence}"),
            time,
            group: Some(group),
            author: user(&item, 6)?,
            operator: operator.clone(),
            recipient: None,
            sequence,
            message_time: codec::scalar(&item, 2)?,
            random: codec::scalar(&item, 3)?
                .map(u32::try_from)
                .transpose()
                .map_err(|_| Error {
                    code: "RECALL_FORMAT",
                })?,
        });
    }
    check(!notices.is_empty(), "RECALL_FORMAT")?;
    Ok(Some(notices))
}
