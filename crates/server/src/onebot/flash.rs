//! Flash metadata and state changes use ordinary account SSO, without file uploads.
use super::*;
use operations::{business_error, oidb_form};
use tong_runtime::core::{
    codec::{self, Field, bytes as b, uint as u},
    message_actions::{nested, rows, scalar, text},
};
fn optional(f: &[Field], tag: u32) -> core::Result<Vec<Field>> {
    codec::decode(codec::blob(f, tag)?.unwrap_or_default(), 2048)
}
fn share_receipt(f: &[Field], kind: u64, tag: u32, peer: &[u8]) -> Result<Value, Value> {
    (|| -> core::Result<()> {
        let echo = nested(&nested(f, 1)?, 3)?;
        core::check(
            scalar(&echo, 1)? == kind && codec::blob(&echo, tag)? == Some(peer),
            "FLASH_TARGET_MISMATCH",
        )
    })()
    .map_err(business_error)?;
    Ok(json!({"message_id":0,"message_id_available":false,"delivery":"server-accepted"}))
}
pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    let all = name == "list_filesets";
    if all {
        return list_all(app, r).await;
    }
    let set = if all {
        ""
    } else {
        web::param(p, "fileset_id")?
    };
    if matches!(name, "delete_flash_file" | "rename_flash_file") {
        let (cmd, body, form) = if name == "delete_flash_file" {
            ((0x9407, 1), [b(1, set), b(2, []), u(3, 7)].concat(), false)
        } else {
            let name = web::param(p, "new_name")?;
            (
                (0x9427, 0),
                [
                    b(1, set),
                    b(2, [b(1, name), b(2, name)].concat()),
                    b(3, u(1, 0)),
                ]
                .concat(),
                true,
            )
        };
        oidb_form(app, r, cmd, body, false, form).await?;
        return Ok(Value::Null);
    }
    if name == "send_flash_msg" {
        if p.get("group_id").is_some() == p.get("user_id").is_some() {
            return Err(bad());
        }
        let (kind, tag, peer) = if p.get("group_id").is_some() {
            (2, 3, u(1, id(p, "group_id")? as u64))
        } else {
            (
                1,
                2,
                b(1, operations::uid(app, r, id(p, "user_id")? as u32).await?),
            )
        };
        let target = [u(1, kind), b(tag, &peer)].concat();
        let f = oidb_form(
            app,
            r,
            (0x93d7, 1),
            [b(1, &target), b(2, set)].concat(),
            true,
            false,
        )
        .await?;
        // This service returns no traditional message ID. Zero is the reference
        // sentinel, never inserted into the message index or accepted by get_msg.
        return share_receipt(&f, kind, tag, &peer);
    }
    let f = oidb_form(
        app,
        r,
        (if all { 0x93d2 } else { 0x93d3 }, 1),
        if all {
            [u(1, 3), b(2, []), u(3, 10)].concat()
        } else {
            [b(1, set), u(2, 7)].concat()
        },
        true,
        false,
    )
    .await?;
    (||->core::Result<Value>{
        let mut result=Vec::new();
        for row in rows(&f,1)?{
            let id=text(&row,1)?;core::check(!id.is_empty()&&(all||id==set),"FLASH_IDENTITY_MISMATCH")?;
            let size=scalar(&row,5)?;core::check(size<=9007199254740991,"FLASH_SIZE_LIMIT")?;
            let url=text(&optional(&row,8)?,1)?;let info=optional(&row,9)?;
            result.push(json!({"fileset_id":id,"file_name":text(&row,2)?,"orig_name":text(&row,3)?,"size":size,"share_url":url,"file_id":text(&info,1)?,"download_url":text(&optional(&info,2)?,2)?}));
        }
        Ok(match name{
            "get_fileset_info"=>json!({"fileset_id":set,"file_list":result}),
            "get_share_link"=>json!(result.iter().find_map(|v|v["share_url"].as_str().filter(|s|!s.is_empty())).ok_or(Error{code:"FLASH_SHARE_UNAVAILABLE"})?),
            _=>json!(result),
        })
    })().map_err(business_error)
}

async fn list_all(app: &App, r: &Record) -> Result<Value, Value> {
    let account = app
        .manager
        .as_ref()
        .unwrap()
        .account(Some(r.id))
        .await
        .map_err(from_error)?;
    let epoch = account.status().await.generation;
    let mut cursor = Vec::new();
    let mut cursors = std::collections::HashSet::new();
    let mut ids = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut total = None;
    for _ in 0..100 {
        if account.status().await.generation != epoch {
            return Err(failed(100, "FLASH_CONNECTION_CHANGED"));
        }
        let f = oidb_form(
            app,
            r,
            (0x93d2, 1),
            [u(1, 3), b(2, &cursor), u(3, 100)].concat(),
            true,
            false,
        )
        .await?;
        let page=(||->core::Result<Vec<Value>>{
            let rows=rows(&f,1)?;core::check(rows.len()<=100,"FLASH_PAGE_LIMIT")?;
            let mut page=Vec::new();
            for row in rows {
                let id=text(&row,1)?;core::check(!id.is_empty()&&ids.insert(id.clone()),"FLASH_DUPLICATE_ID")?;
                let size=scalar(&row,5)?;core::check(size<=9007199254740991,"FLASH_SIZE_LIMIT")?;let info=optional(&row,9)?;
                page.push(json!({"fileset_id":id,"file_name":text(&row,2)?,"orig_name":text(&row,3)?,"size":size,"share_url":text(&optional(&row,8)?,1)?,"file_id":text(&info,1)?,"download_url":text(&optional(&info,2)?,2)?}));
            }Ok(page)
        })().map_err(business_error)?;
        out.extend(page);
        if let Some(n) = codec::scalar(&f, 2).map_err(business_error)? {
            if total.is_some_and(|old| old != n) {
                return Err(failed(100, "FLASH_LIST_CHANGED"));
            }
            total = Some(n);
        }
        if out.len() > 10000 || total.is_some_and(|n| n > 10000) {
            return Err(failed(100, "FLASH_LIST_LIMIT"));
        }
        let end = codec::scalar(&f, 3).map_err(business_error)?;
        if end.is_some_and(|n| n > 1) {
            return Err(failed(100, "FLASH_PAGE_INVALID"));
        }
        if end == Some(1) || total == Some(out.len() as u64) {
            if total.is_some_and(|n| n != out.len() as u64) {
                return Err(failed(100, "FLASH_TOTAL_MISMATCH"));
            }
            return Ok(out.into());
        }
        cursor = codec::blob(&f, 4)
            .map_err(business_error)?
            .unwrap_or_default()
            .to_vec();
        if cursor.is_empty() || cursor.len() > 4096 || !cursors.insert(cursor.clone()) {
            return Err(failed(100, "FLASH_CURSOR_STALLED"));
        }
    }
    Err(failed(100, "FLASH_PAGE_LIMIT"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepted_flash_share_requires_the_exact_destination_and_never_invents_id() {
        let peer = u(1, 42);
        let f = codec::decode(&b(1, b(3, [u(1, 2), b(3, &peer)].concat())), 128).unwrap();
        let result = share_receipt(&f, 2, 3, &peer).unwrap();
        assert_eq!(result["message_id_available"], false);
        assert_eq!(result["message_id"], 0);
        assert_eq!(
            share_receipt(&f, 2, 3, &u(1, 43)).unwrap_err()["delivery"],
            "unknown"
        );
        assert!(share_receipt(&f, 1, 2, &peer).is_err());
        assert!(share_receipt(&[], 2, 3, &peer).is_err());
        let private = b(1, "u_fixture");
        let f = codec::decode(&b(1, b(3, [u(1, 1), b(2, &private)].concat())), 128).unwrap();
        let result = share_receipt(&f, 1, 2, &private).unwrap();
        assert_eq!(result["delivery"], "server-accepted");
        assert_eq!(result["message_id"], 0);
        assert_eq!(result["message_id_available"], false);
        assert!(share_receipt(&f, 1, 2, &b(1, "u_other")).is_err());
        assert!(share_receipt(&f, 2, 3, &peer).is_err());
    }
}
