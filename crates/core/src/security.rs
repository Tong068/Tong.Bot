//! QQ login encryption and strict protobuf decoding; O3 payloads come from the signing API.
use crate::{
    Error, Result, check,
    codec::{self, Field},
};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce, aead::Aead};

pub const ESTABLISH: &str = "trpc.o3.ecdh_access.EcdhAccess.SsoEstablishShareKey";
pub const ACCESS: &str = "trpc.o3.ecdh_access.EcdhAccess.SsoSecureAccess";
pub const A2_ESTABLISH: &str = "trpc.o3.ecdh_access.EcdhAccess.SsoSecureA2Establish";
pub const A2_ACCESS: &str = "trpc.o3.ecdh_access.EcdhAccess.SsoSecureA2Access";
pub const REPORT: &str = "trpc.o3.report.Report.SsoReport";
pub fn mac_channel_command(command: &str) -> bool {
    matches!(command, ESTABLISH | ACCESS | A2_ESTABLISH | A2_ACCESS)
}
pub fn encrypt(key: &[u8; 32], nonce: &[u8; 12], plain: &[u8]) -> Result<Vec<u8>> {
    check(plain.len() <= 65536, "SECURITY_BYTES")?;
    let c = Aes256Gcm::new_from_slice(key).unwrap();
    let encrypted = c.encrypt(&Nonce::from(*nonce), plain).map_err(|_| Error {
        code: "SECURITY_GCM_ENCRYPT",
    })?;
    Ok([nonce.as_slice(), &encrypted].concat())
}
pub fn decrypt(key: &[u8; 32], envelope: &[u8]) -> Result<Vec<u8>> {
    check(
        envelope.len() > 28 && envelope.len() <= 65536,
        "SECURITY_ENVELOPE",
    )?;
    Aes256Gcm::new_from_slice(key)
        .unwrap()
        .decrypt(
            &Nonce::from(<[u8; 12]>::try_from(&envelope[..12]).unwrap()),
            &envelope[12..],
        )
        .map_err(|_| Error {
            code: "SECURITY_GCM_REJECTED",
        })
}
pub fn strict_fields(data: &[u8], schema: &[(u32, u8)]) -> Result<Vec<Field>> {
    check(data.len() <= 65536, "SECURITY_BYTES")?;
    let f = codec::decode(data, 64)?;
    let mut canonical = Vec::new();
    for item in &f {
        check(
            schema.contains(&(item.number, item.wire())),
            "SECURITY_PROTO_FIELDS",
        )?;
        codec::unique(&f, item.number)?;
        match &item.value {
            codec::Value::UInt(v) => canonical.extend(codec::uint(item.number, *v)),
            codec::Value::Bytes(b) => canonical.extend(codec::bytes(item.number, b)),
            _ => {
                return Err(Error {
                    code: "SECURITY_PROTO_FIELDS",
                });
            }
        }
    }
    check(canonical == data, "SECURITY_PROTO_CANONICAL")?;
    Ok(f)
}
