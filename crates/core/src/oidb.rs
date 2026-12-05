//! Shared OIDB envelope. Never confuse SSO success with a business acceptance.
use crate::{
    Result, check,
    codec::{self, Field, bytes, uint},
};

pub fn request(service: u32, method: u32, body: &[u8], uin_form: bool) -> Vec<u8> {
    [
        uint(1, service.into()),
        uint(2, method.into()),
        bytes(4, body),
        uint(12, u64::from(uin_form)),
    ]
    .concat()
}
pub fn response(data: &[u8], service: u32, method: u32, require_body: bool) -> Result<Vec<Field>> {
    let env = codec::decode(data, 128)?;
    check(
        codec::scalar(&env, 1)?.is_none_or(|v| v == u64::from(service))
            && codec::scalar(&env, 2)?.is_none_or(|v| v == u64::from(method)),
        "OIDB_RESPONSE_MISMATCH",
    )?;
    check(codec::scalar(&env, 3)?.unwrap_or(0) == 0, "OIDB_REJECTED")?;
    let body = codec::blob(&env, 4)?;
    check(!require_body || body.is_some(), "OIDB_BODY_MISSING")?;
    codec::decode(body.unwrap_or_default(), 65536)
}
