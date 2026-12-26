//! 本地观察到的联系人和媒体索引，不代表完整的好友或成员关系。
use super::*;
use crate::core::media::Resource;

const GROUP: &str = "SELECT event FROM messages WHERE kind='group' AND peer=?1
    AND json_type(event,'$.group_name')='text' ORDER BY timestamp DESC,id DESC LIMIT 1";
const MEMBER: &str = "SELECT event FROM messages WHERE kind='group' AND peer=?1
    AND json_extract(event,'$.user_id')=?2 ORDER BY timestamp DESC,id DESC LIMIT 1";
const USER: &str = "SELECT event FROM messages WHERE kind='private'
    AND json_extract(event,'$.user_id')=?1 AND json_type(event,'$.sender.nickname')='text'
    ORDER BY timestamp DESC,id DESC LIMIT 1";

#[derive(serde::Deserialize)]
struct ContactFields {
    #[serde(default)]
    sender: Value,
    #[serde(default)]
    group_name: Value,
}

pub fn observed(root: &Path, kind: &str, group: i64, user: i64) -> Result<Value> {
    let conn = open(root)?;
    let (sql, values): (_, &[i64]) = match kind {
        "group" => (GROUP, &[group]),
        "member" => (MEMBER, &[group, user]),
        "user" => (USER, &[user]),
        _ => {
            return Err(Error {
                code: "CONTACT_QUERY_UNAVAILABLE",
            });
        }
    };
    let mut stmt = conn.prepare_cached(sql).map_err(db_error)?;
    let mut rows = stmt
        .query(rusqlite::params_from_iter(values))
        .map_err(db_error)?;
    let row = rows.next().map_err(db_error)?.ok_or(Error {
        code: "CONTACT_NOT_OBSERVED",
    })?;
    // 借用当前行，跳过正文、引用和附件，不构建整条消息的 JSON 树。
    let raw = row
        .get_ref(0)
        .map_err(db_error)?
        .as_str()
        .map_err(|_| Error {
            code: "MESSAGE_INDEX_IO",
        })?;
    let fields: ContactFields = serde_json::from_str(raw).map_err(|_| Error {
        code: "MESSAGE_INDEX_INVALID",
    })?;
    let mut value = if kind == "group" {
        json!({"group_name":fields.group_name,"group_id":group})
    } else {
        fields.sender
    };
    if kind == "member" {
        value["group_id"] = group.into();
    }
    value["source"] = "local_message".into();
    value["partial"] = true.into();
    Ok(value)
}

const UID: &str = "SELECT CASE WHEN COUNT(*)=1 THEN MIN(uid) END
    FROM (SELECT uid FROM identities WHERE uin=?1 LIMIT 2)";

pub fn uid_for(root: &Path, uin: u32) -> Result<String> {
    open(root)?
        .prepare_cached(UID)
        .map_err(db_error)?
        .query_row([uin], |row| row.get::<_, Option<String>>(0))
        .map_err(db_error)?
        .ok_or(Error {
            code: "MENTION_UID_REQUIRED",
        })
}

const MEDIA_ID: &str = "SELECT resource FROM media WHERE id=?1 AND (?2 IS NULL OR kind=?2)";
const MEDIA_ALIAS: &str =
    "SELECT resource FROM media WHERE name=?1 OR md5=?1 COLLATE NOCASE LIMIT 2";
const MEDIA_ALIAS_KIND: &str = "SELECT resource FROM media
    WHERE (name=?1 OR md5=?1 COLLATE NOCASE) AND kind=?2 LIMIT 2";

pub fn resource(root: &Path, key: &str, kind: Option<&str>) -> Result<Resource> {
    // 两次查找必须使用同一快照，避免并发写入时别名抢占精确 ID。
    let mut conn = open(root)?;
    let tx = conn.transaction().map_err(db_error)?;
    let exact: Option<String> = tx
        .prepare_cached(MEDIA_ID)
        .map_err(db_error)?
        .query_row(params![key, kind], |row| row.get(0))
        .optional()
        .map_err(db_error)?;
    let raw = if let Some(raw) = exact {
        raw
    } else {
        // 用 OR 而非 UNION ALL，文件名和摘要同时命中同一行时只计一次。
        let sql = if kind.is_some() {
            MEDIA_ALIAS_KIND
        } else {
            MEDIA_ALIAS
        };
        let mut stmt = tx.prepare_cached(sql).map_err(db_error)?;
        let mut rows = match kind {
            Some(kind) => stmt.query([key, kind]),
            None => stmt.query([key]),
        }
        .map_err(db_error)?;
        let first = rows.next().map_err(db_error)?.ok_or(Error {
            code: "MEDIA_NOT_FOUND",
        })?;
        let raw = first.get(0).map_err(db_error)?;
        crate::core::check(
            rows.next().map_err(db_error)?.is_none(),
            "MEDIA_ID_AMBIGUOUS",
        )?;
        raw
    };
    tx.commit().map_err(db_error)?;
    serde_json::from_str(&raw).map_err(|_| Error {
        code: "MEDIA_INDEX_INVALID",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::StatementStatus;

    #[test]
    fn ambiguous_and_missing_lookups_stop_without_scanning_or_sorting() {
        let conn = Connection::open_in_memory().unwrap();
        initialize(&conn).unwrap();
        conn.execute_batch(
            "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<1000)
            INSERT INTO media SELECT x, 'image', 'same', 'abc', '{}' FROM n;
            INSERT INTO identities SELECT id, 1 FROM media;",
        )
        .unwrap();
        for (sql, values) in [
            (UID, vec!["1"]),
            (MEDIA_ID, vec!["999", "image"]),
            (MEDIA_ALIAS, vec!["same"]),
            (MEDIA_ALIAS, vec!["ABC"]),
            (MEDIA_ALIAS_KIND, vec!["same", "file"]),
            (MEDIA_ALIAS_KIND, vec!["ABC", "file"]),
        ] {
            let mut stmt = conn.prepare(sql).unwrap();
            let mut rows = stmt.query(rusqlite::params_from_iter(values)).unwrap();
            while rows.next().unwrap().is_some() {}
            drop(rows);
            assert_eq!(stmt.get_status(StatementStatus::FullscanStep), 0, "{sql}");
            assert_eq!(stmt.get_status(StatementStatus::Sort), 0, "{sql}");
            assert!(stmt.get_status(StatementStatus::VmStep) < 100, "{sql}");
        }
    }
}
