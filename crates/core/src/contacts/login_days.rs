//! Login-day lookup used by the optional `get_stranger_info.login_days` field.
use crate::{Error, Result, check, codec};
use serde_json::{Value, json};

pub const LOGIN_DAYS: &str = "MQUpdateSvc_com_qq_ti.web.OidbSvc.0xdef_1";

/// Build the protobuf wrapper used by the reference client for the login-day
/// endpoint. This is a read-only request and callers must not retry it after
/// an unknown transport result.
pub fn login_days_request(uin: u32) -> Result<Vec<u8>> {
    check(uin > 0, "LOGIN_DAYS_UIN_INVALID")?;
    let query = json!({
        "msg_req_basic_info": {"uint64_request_uin": [uin]},
        "uint32_req_login_info": 1
    })
    .to_string();
    Ok([codec::uint(2, 0), codec::bytes(3, query)].concat())
}

fn response_error() -> crate::Error {
    Error {
        code: "LOGIN_DAYS_RESPONSE_INVALID",
    }
}

fn uin(value: &Value) -> Option<u32> {
    match value {
        Value::Number(number) => u32::try_from(number.as_u64()?).ok(),
        Value::String(value) => value.parse().ok(),
        _ => None,
    }
}

/// Parse only the row matching the requested UIN. A missing row or field is
/// not converted into zero, because that would report a fabricated value.
pub fn login_days_response(data: &[u8], expected_uin: u32) -> Result<u32> {
    check(expected_uin > 0, "LOGIN_DAYS_UIN_INVALID")?;
    let fields = codec::decode(data, 128)?;
    let json = codec::blob(&fields, 4)?.ok_or_else(response_error)?;
    check(json.len() <= 1024 * 1024, "LOGIN_DAYS_RESPONSE_INVALID")?;
    let value: Value = serde_json::from_slice(json).map_err(|_| response_error())?;
    let rows = value
        .get("msg_rsp_basic_info")
        .and_then(|value| value.get("rpt_msg_basic_info"))
        .and_then(Value::as_array)
        .ok_or_else(response_error)?;
    let mut matching = None;
    for row in rows {
        let Some(row_uin) = row.get("uint64_uin").and_then(uin) else {
            continue;
        };
        if row_uin != expected_uin {
            continue;
        }
        check(matching.is_none(), "LOGIN_DAYS_DUPLICATE_USER")?;
        let days = row
            .get("uint32_login_days")
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .ok_or_else(response_error)?;
        matching = Some(days);
    }
    matching.ok_or(Error {
        code: "LOGIN_DAYS_USER_MISSING",
    })
}
