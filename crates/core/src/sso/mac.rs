//! Mac desktop registration and heartbeat, verified against the pinned PC adapter.
use crate::{
    Result, check,
    codec::{self, bytes as b, uint as u},
};
pub fn registration(guid: &str, name: &str, nonce: u32) -> Result<Vec<u8>> {
    check(
        crate::signing::valid_device(guid) && !name.is_empty() && nonce > 0,
        "SSO_INPUT_INVALID",
    )?;
    let registration = [
        b(1, guid.to_ascii_uppercase()),
        u(2, 0),
        b(3, "7.0.3-54395"),
        u(4, 1),
        u(5, 2052),
        b(
            6,
            [b(1, name), b(2, "22.6.0"), b(3, ""), b(4, ""), b(5, "mac")].concat(),
        ),
        u(7, 0),
        u(8, 6),
        u(9, 0),
        b(10, [u(1, 1), u(2, 1)].concat()),
        u(11, 0),
        u(12, 1),
    ]
    .concat();
    Ok([
        u(1, 735),
        u(2, nonce.into()),
        u(4, 2),
        u(5, 0),
        b(6, [b(1, u(1, 0)), u(2, 0), b(3, u(1, 0))].concat()),
        b(8, []),
        b(9, registration),
        b(10, [u(1, 0), u(2, 2)].concat()),
        b(11, [u(1, 0), u(2, 0), u(3, 0)].concat()),
    ]
    .concat())
}
pub fn registration_response(body: &[u8]) -> Result<()> {
    let f = codec::decode(body, 1000)?;
    let r = codec::blob(&f, 7)?.ok_or(crate::Error {
        code: "REGISTER_RESPONSE_EMPTY",
    })?;
    let fields = codec::decode(r, 100)?;
    // An incomplete response does not prove that saved tickets were rejected.
    // Keep it distinct so callers do not retry authentication on malformed data.
    let result = codec::blob(&fields, 2)?
        .filter(|result| !result.is_empty())
        .ok_or(crate::Error {
            code: "REGISTER_RESPONSE_EMPTY",
        })?;
    check(result == b"register success", "REGISTER_REJECTED")
}
pub fn heartbeat() -> Vec<u8> {
    u(1, 1)
}
