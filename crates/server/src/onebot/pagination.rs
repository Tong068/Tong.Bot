//! Caller-held continuation state, scoped to the current account and query.
//! No credentials, response bodies or trusted author data are stored in cursors.
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

#[derive(serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    version: u8,
    owner: Uuid,
    action: String,
    scope: Value,
    position: Value,
}
pub(super) fn read(
    r: &Record,
    action: &str,
    scope: &Value,
    p: &Value,
) -> Result<Option<Value>, Value> {
    let Some(cursor) = p.get("cursor") else {
        return Ok(None);
    };
    let text = cursor
        .as_str()
        .filter(|s| s.len() <= 32768)
        .ok_or_else(bad)?;
    let bytes = URL_SAFE_NO_PAD.decode(text).map_err(|_| bad())?;
    let cursor: Cursor = serde_json::from_slice(&bytes).map_err(|_| bad())?;
    if cursor.version != 1
        || cursor.owner != r.id
        || cursor.action != action
        || cursor.scope != *scope
    {
        return Err(failed(1400, "PAGINATION_CURSOR_SCOPE_MISMATCH"));
    }
    Ok(Some(cursor.position))
}
pub(super) fn next(r: &Record, action: &str, scope: Value, position: Value) -> Value {
    URL_SAFE_NO_PAD
        .encode(
            serde_json::to_vec(&Cursor {
                version: 1,
                owner: r.id,
                action: action.into(),
                scope,
                position,
            })
            .unwrap(),
        )
        .into()
}
