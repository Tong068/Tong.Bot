//! 0x210/0x27 contains contact/profile synchronization, not chat content.
use super::*;

pub(super) fn operations(raw: &[u8]) -> Result<Vec<u32>> {
    let outer = fields(raw)?;
    let head = fields(required(&outer, 2)?)?;
    check(
        required_u(&head, 1)? == 0x210 && codec::scalar(&head, 2)? == Some(0x27),
        "SYNC_NOTICE_FORMAT",
    )?;
    let body = fields(required(&outer, 3)?)?;
    let content = fields(required(&body, 2)?)?;
    content
        .iter()
        .filter(|f| f.number == 1)
        .take(128)
        .map(|f| {
            let Value::Bytes(raw) = &f.value else {
                return Err(Error {
                    code: "SYNC_NOTICE_FORMAT",
                });
            };
            u32::try_from(required_u(&fields(raw)?, 2)?).map_err(|_| Error {
                code: "SYNC_NOTICE_FORMAT",
            })
        })
        .collect()
}

pub(super) fn decode(raw: &[u8]) -> Result<Option<Vec<u32>>> {
    let outer = fields(raw)?;
    let head = fields(required(&outer, 2)?)?;
    if required_u(&head, 1)? != 0x210 || codec::scalar(&head, 2)? != Some(0x27) {
        return Ok(None);
    }
    let body = fields(required(&outer, 3)?)?;
    let content = fields(required(&body, 2)?)?;
    let mut operations = Vec::new();
    for entry in content.iter().filter(|f| f.number == 1) {
        check(operations.len() < 128, "SYNC_NOTICE_LIMIT")?;
        let Value::Bytes(raw) = &entry.value else {
            return Err(Error {
                code: "SYNC_NOTICE_FORMAT",
            });
        };
        let entry = fields(raw)?;
        let operation = u32::try_from(required_u(&entry, 2)?).map_err(|_| Error {
            code: "SYNC_NOTICE_FORMAT",
        })?;
        // MacQQ 54395 OnRecvSysMsg (0x162ab48) leaves 214 unimplemented.
        // Live pushes follow _set_model_show; record it as an optional sync
        // update, not a failed chat message. Do not invent a OneBot event.
        if operation == 214 {
            operations.push(operation);
            continue;
        }
        // Verified ICQQ 0x27 routes. Invalidate the owner-local cache; the next
        // normal query retrieves authoritative data instead of guessing UIDs.
        let payload = match operation {
            5 => 14,
            20 => 8,
            21 => 11,
            40 => 9,
            60 => 10,
            80 => 12,
            _ => {
                return Err(Error {
                    code: "SYNC_NOTICE_UNSUPPORTED",
                });
            }
        };
        check(
            !fields(required(&entry, payload)?)?.is_empty(),
            "SYNC_NOTICE_FORMAT",
        )?;
        operations.push(operation);
    }
    check(!operations.is_empty(), "SYNC_NOTICE_FORMAT")?;
    Ok(Some(operations))
}
