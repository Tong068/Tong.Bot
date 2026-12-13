//! Mac response semantics from WtLogin.Parse / ParseCode2dPacket and TransEmpService.
//! Request headers and Linux reply restrictions are not response branch selectors.
use super::*;
use zeroize::Zeroizing;

pub(super) fn decrypt_oicq(
    cipher: &[u8],
    encryption: u8,
    state: u8,
    keys: &LoginKeys,
) -> Result<Vec<u8>> {
    match encryption {
        0 => tea_decrypt(
            cipher,
            if state == 180 {
                &keys.random_key
            } else {
                &keys.shared
            },
        ),
        4 => {
            let outer = Zeroizing::new(tea_decrypt(cipher, &keys.shared)?);
            let mut r = Reader::new(&outer);
            let peer = r.sized16()?;
            let key = Zeroizing::new(keys.shared_with(peer)?);
            tea_decrypt(r.bytes(r.remaining())?, &key)
        }
        // This client has no WtSessionTicketKey-based login entry. Never try a
        // different key until padding happens to validate.
        3 => Err(Error {
            code: "MAC_OICQ_SESSION_KEY_UNAVAILABLE",
        }),
        _ => Err(Error {
            code: "MAC_OICQ_ENCRYPTION_UNSUPPORTED",
        }),
    }
}

fn qr_body(data: &[u8], command: u16) -> Result<Reader<'_>> {
    let mut r = Reader::new(data);
    r.u8()?; // response metadata, not the request encryption selector
    check(r.u8()? == 0, "MAC_QR_ST_KEY_UNAVAILABLE")?;
    let len = r.u16()? as usize;
    r.u8()?; // opaque response metadata
    check(r.remaining() == len, "QR_LENGTH")?;
    let mut d = Reader::new(r.bytes(len)?);
    check(
        d.u8()? == 2 && d.u16()? as usize == len && d.u16()? == command,
        "QR_HEADER",
    )?;
    // The reference skips this opaque area and reads flag/retry/version/seq/uin
    // as response metadata. They are not required to echo request constants.
    d.bytes(21)?;
    d.u8()?;
    d.u16()?;
    d.u16()?;
    d.u32()?;
    d.u64()?;
    check(d.remaining() > 0, "QR_LENGTH")?;
    let body = d.bytes(d.remaining() - 1)?;
    check(d.u8()? == 3, "QR_MARKER")?;
    let mut b = Reader::new(body);
    b.u16()?;
    check(b.u32()? == Profile::Mac.app_id(), "QR_APP_ID")?;
    Ok(b)
}

pub(super) fn decode_qr(data: &[u8]) -> Result<Qr> {
    let mut r = qr_body(data, 0x31)?;
    check(r.u8()? == 0, "QR_FETCH_RESULT")?;
    let signature = r.sized16()?.to_vec();
    check(!signature.is_empty(), "QR_SIGNATURE_MISSING")?;
    // Mac TransEmpService consumes 0x17 and 0xD1; other length-delimited TLVs
    // are extensions. Duplicate tags, overruns and trailing bytes still fail.
    let fields = read_tlvs(&mut r, None, false)?;
    let image = required(&fields, 0x17)?.to_vec();
    check(
        image.starts_with(b"\x89PNG\r\n\x1a\n"),
        "QR_IMAGE_UNSUPPORTED",
    )?;
    let meta = crate::security::strict_fields(
        required(&fields, 0xd1)?,
        // Real 7.0.3-54395 QR replies also contain tag 8 (varint). The
        // reference QrExtInfo reader skips it. Preserve it as opaque metadata:
        // no invented enum/boolean meaning or Linux timing interpretation.
        &[(1, 2), (2, 2), (3, 2), (4, 2), (8, 0)],
    )?;
    if let Some(device) = codec::blob(&meta, 1)? {
        crate::security::strict_fields(device, &[(1, 2), (2, 2)])?;
    }
    check(
        codec::blob(&meta, 2)?.is_some_and(|b| !b.is_empty()),
        "QR_FIELDS_MISSING",
    )?;
    if let Some(gen_info) = codec::blob(&meta, 4)? {
        let gen_info = crate::security::strict_fields(gen_info, &[(1, 0), (2, 0), (3, 0), (6, 0)])?;
        for tag in [1, 2, 3, 6] {
            check(
                codec::scalar(&gen_info, tag)?.is_none_or(|n| n <= u32::MAX as u64),
                "QR_METADATA_RANGE",
            )?;
        }
    }
    // 2 s is the reference's polling cadence. 120 s is our bounded local scan
    // window, NOT a claimed server TTL; Mac does not consume Linux's TLV 0x1c.
    Ok(Qr {
        signature,
        image,
        expires: 120,
        interval: 2,
    })
}

/// Redacted structure only; never expose QR URLs, signatures or device values.
pub(super) fn qr_metadata_shape(data: &[u8]) -> Result<Vec<super::QrMetadataShape>> {
    let mut r = qr_body(data, 0x31)?;
    check(r.u8()? == 0, "QR_FETCH_RESULT")?;
    r.sized16()?;
    let tlvs = read_tlvs(&mut r, None, false)?;
    let meta = required(&tlvs, 0xd1)?;
    let mut out = Vec::new();
    fn shape(
        layer: &'static str,
        data: &[u8],
        out: &mut Vec<super::QrMetadataShape>,
    ) -> Result<Vec<codec::Field>> {
        check(data.len() <= 65536, "SECURITY_BYTES")?;
        let fields = codec::decode(data, 64)?;
        for f in &fields {
            let length = match &f.value {
                codec::Value::Bytes(b) => b.len(),
                codec::Value::UInt(n) => codec::varint(*n).len(),
                codec::Value::Fixed32(_) => 4,
                codec::Value::Fixed64(_) => 8,
            };
            out.push(super::QrMetadataShape {
                layer,
                number: f.number,
                wire: f.wire(),
                length,
            });
        }
        Ok(fields)
    }
    let fields = shape("qr.d1", meta, &mut out)?;
    for (tag, layer) in [(1, "qr.d1.device"), (4, "qr.d1.gen_info")] {
        if let Some(bytes) = codec::blob(&fields, tag)? {
            shape(layer, bytes, &mut out)?;
        }
    }
    Ok(out)
}

pub(super) fn decode_poll(data: &[u8]) -> Result<Poll> {
    let mut r = qr_body(data, 0x12)?;
    match r.u8()? {
        0 => {
            let uin = r.u64()?;
            r.u32()?; // retry metadata
            let tickets = read_tlvs(&mut r, None, false)?;
            if tickets.get(&0x3f).is_some_and(|t| !t.is_empty()) && !tickets.contains_key(&0x18) {
                return Err(Error {
                    code: "MAC_QR_SPECIAL_LOGIN_UNSUPPORTED",
                });
            }
            check(
                uin > 0 && uin <= u32::MAX as u64 && required(&tickets, 0x1e)?.len() == 16,
                "QR_CONFIRMATION_INVALID",
            )?;
            required(&tickets, 0x18)?;
            required(&tickets, 0x19)?;
            Ok(Poll::Confirmed {
                uin: uin as u32,
                tickets,
            })
        }
        // Non-confirmed bodies may carry optional state metadata. The Mac
        // reference selects the state without treating it as confirmed tickets.
        0x30 => Ok(Poll::Waiting),
        0x35 => Ok(Poll::Confirmation),
        0x11 => Ok(Poll::Expired),
        0x36 => Ok(Poll::Cancelled),
        0x90 => Err(Error {
            code: "MAC_QR_INVALID",
        }),
        _ => Err(Error {
            code: "QR_POLL_RESULT",
        }),
    }
}

pub(super) fn decode_device_poll(
    profile: Profile,
    data: &[u8],
    expected_uin: u32,
) -> Result<MacDevicePoll> {
    check(expected_uin > 0, "LOGIN_ACCOUNT_MISMATCH")?;
    let mut r = match profile {
        Profile::Linux => qr_response(profile, data, 0x12)?,
        Profile::Mac => qr_body(data, 0x12)?,
    };
    Ok(match r.u8()? {
        0 => {
            check(
                r.u64()? == u64::from(expected_uin),
                "LOGIN_ACCOUNT_MISMATCH",
            )?;
            r.u32()?;
            let tickets = read_tlvs(&mut r, None, false)?;
            // The authenticated challenge selects this branch. As in the
            // reference's isUnusual path, optional ordinary QR tickets are
            // never installed or substituted for the required proof.
            let proof = required(&tickets, 0x3f)?;
            check(
                !proof.is_empty() && proof.len() <= 32768,
                "MAC_DEVICE_PROOF_INVALID",
            )?;
            MacDevicePoll::Confirmed(Zeroizing::new(proof.to_vec()))
        }
        0x30 => MacDevicePoll::Waiting,
        0x35 => MacDevicePoll::Confirmation,
        0x11 => MacDevicePoll::Expired,
        0x36 => MacDevicePoll::Cancelled,
        0x90 => {
            return Err(Error {
                code: "MAC_QR_INVALID",
            });
        }
        _ => {
            return Err(Error {
                code: "QR_POLL_RESULT",
            });
        }
    })
}
