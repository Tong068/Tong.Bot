//! Negotiated, field-local binary encoding. The request is encoded once per key.
use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD as B64};
use flate2::{Compression, read::ZlibEncoder};
use serde_json::Value;
use std::io::Read;
use zeroize::Zeroizing;

const LIMIT: usize = 512 * 1024;

fn pack(value: &mut Value) {
    let Some(text) = value.as_str() else { return };
    if !(12..=LIMIT * 2).contains(&text.len()) || text.bytes().any(|b| b.is_ascii_uppercase()) {
        return;
    }
    let Ok(bytes) = hex::decode(text) else { return };
    let raw = Zeroizing::new(bytes);
    if raw.len() >= 2048 {
        let mut reduced = Zeroizing::new(Vec::new());
        if ZlibEncoder::new(raw.as_slice(), Compression::fast())
            .read_to_end(&mut reduced)
            .is_ok()
            && reduced.len() * 8 <= raw.len() * 7
        {
            *value = Value::String(format!("!{}", B64.encode(reduced.as_slice())));
            return;
        }
    }
    *value = Value::String(format!("~{}", B64.encode(raw.as_slice())));
}

fn unpack(value: &mut Value) -> Option<()> {
    let Some(text) = value.as_str() else {
        return Some(());
    };
    if !text.starts_with(['~', '!']) {
        return Some(());
    }
    if text.len() > 1 + LIMIT.div_ceil(3) * 4 {
        return None;
    }
    let bytes = Zeroizing::new(B64.decode(&text[1..]).ok()?);
    if bytes.len() > LIMIT {
        return None;
    }
    *value = if text.starts_with('!') {
        let mut decoder = flate2::Decompress::new(true);
        let mut raw = Zeroizing::new(Vec::with_capacity(LIMIT + 1));
        let status = decoder
            .decompress_vec(&bytes, &mut raw, flate2::FlushDecompress::Finish)
            .ok()?;
        if status != flate2::Status::StreamEnd
            || decoder.total_in() != bytes.len() as u64
            || raw.len() > LIMIT
        {
            return None;
        }
        Value::String(hex::encode(raw.as_slice()))
    } else {
        Value::String(hex::encode(bytes.as_slice()))
    };
    Some(())
}

pub(super) fn encode(value: &mut Value) {
    for path in [
        "/body",
        "/response",
        "/outcome/response",
        "/action/response",
        "/action/body",
    ] {
        if let Some(field) = value.pointer_mut(path) {
            pack(field);
        }
    }
}
pub(super) fn decode(value: &mut Value) -> Option<()> {
    for path in [
        "/sign",
        "/token",
        "/extra",
        "/body",
        "/request/body",
        "/request/sign",
        "/request/token",
        "/request/extra",
        "/request/signature/sec_sign",
        "/request/signature/sec_token",
        "/request/signature/sec_extra",
    ] {
        if let Some(field) = value.pointer_mut(path) {
            unpack(field)?;
        }
    }
    Some(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_round_trip_and_bounded_inflate() {
        for n in [0, 1, 5, 6, 255, 2047, 2048, LIMIT] {
            let original = Value::String(hex::encode((0..n).map(|i| i as u8).collect::<Vec<_>>()));
            let mut field = original.clone();
            pack(&mut field);
            let first = field.as_str().unwrap().chars().next();
            if n >= 2048 {
                assert_eq!(first, Some('!'));
            } else if n >= 6 {
                assert_eq!(first, Some('~'));
            }
            unpack(&mut field).unwrap();
            assert_eq!(field, original);
        }
        let mut packed = Value::String(hex::encode(vec![1; 4096]));
        pack(&mut packed);
        let body = packed.as_str().unwrap();
        assert!(unpack(&mut Value::String(body[..body.len() - 3].to_owned())).is_none());
        assert!(unpack(&mut Value::String("~?".into())).is_none());
        let raw = vec![0; LIMIT + 1];
        let mut compressed = vec![];
        ZlibEncoder::new(raw.as_slice(), Compression::fast())
            .read_to_end(&mut compressed)
            .unwrap();
        assert!(unpack(&mut Value::String(format!("!{}", B64.encode(compressed)))).is_none());
    }
}
