//! Header-only metadata for QQ's native WebP/BMP/TIFF upload formats.
//! Never decode or rewrite pixels: animation, pages, profiles and hashes survive.
use crate::{Error, Result, check};

fn invalid() -> Error {
    Error {
        code: "IMAGE_FORMAT",
    }
}
fn bytes<const N: usize>(data: &[u8], offset: usize) -> Result<[u8; N]> {
    data.get(offset..offset.checked_add(N).ok_or_else(invalid)?)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(invalid)
}
fn le32(data: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(bytes(data, offset)?))
}

pub(super) fn extended(data: &[u8]) -> Result<Option<(u32, u32, u32, &'static str)>> {
    let (size, format, extension) = if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP")
    {
        (webp(data)?, 1002, "webp")
    } else if data.starts_with(b"BM") {
        (bmp(data)?, 1005, "bmp")
    } else if data.starts_with(b"II\x2a\0") || data.starts_with(b"MM\0\x2a") {
        (tiff(data)?, 1006, "tiff")
    } else {
        return Ok(None);
    };
    Ok(Some((size.0, size.1, format, extension)))
}

fn webp(data: &[u8]) -> Result<(u32, u32)> {
    let length = u64::from(le32(data, 4)?) + 8;
    check(length >= 20 && length <= data.len() as u64, "IMAGE_FORMAT")?;
    let data = &data[..length as usize];
    let mut offset = 12;
    while offset < data.len() {
        let kind = bytes::<4>(data, offset)?;
        let length = le32(data, offset + 4)? as usize;
        offset += 8;
        let end = offset.checked_add(length).ok_or_else(invalid)?;
        let chunk = data.get(offset..end).ok_or_else(invalid)?;
        match &kind {
            b"VP8X" => {
                check(chunk.len() >= 10, "IMAGE_FORMAT")?;
                let uint24 = |i| u32::from_le_bytes([chunk[i], chunk[i + 1], chunk[i + 2], 0]);
                return Ok((uint24(4) + 1, uint24(7) + 1));
            }
            b"VP8L" => {
                check(chunk.first() == Some(&0x2f), "IMAGE_FORMAT")?;
                let bits = le32(chunk, 1)?;
                check(bits >> 29 == 0, "IMAGE_FORMAT")?;
                return Ok(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1));
            }
            b"VP8 " => {
                check(
                    chunk.len() >= 10 && chunk[0] & 1 == 0 && chunk[3..6] == [0x9d, 1, 0x2a],
                    "IMAGE_FORMAT",
                )?;
                return Ok((
                    u32::from(u16::from_le_bytes(bytes(chunk, 6)?) & 0x3fff),
                    u32::from(u16::from_le_bytes(bytes(chunk, 8)?) & 0x3fff),
                ));
            }
            _ => (),
        }
        offset = end.checked_add(length & 1).ok_or_else(invalid)?;
    }
    Err(invalid())
}

fn bmp(data: &[u8]) -> Result<(u32, u32)> {
    let dib = le32(data, 14)? as usize;
    check(dib <= data.len().saturating_sub(14), "IMAGE_FORMAT")?;
    if dib == 12 {
        check(u16::from_le_bytes(bytes(data, 22)?) == 1, "IMAGE_FORMAT")?;
        Ok((
            u16::from_le_bytes(bytes(data, 18)?).into(),
            u16::from_le_bytes(bytes(data, 20)?).into(),
        ))
    } else {
        check(
            dib >= 40 && u16::from_le_bytes(bytes(data, 26)?) == 1,
            "IMAGE_FORMAT",
        )?;
        let width = i32::from_le_bytes(bytes(data, 18)?);
        let height = i32::from_le_bytes(bytes(data, 22)?);
        check(width > 0, "IMAGE_DIMENSIONS")?;
        Ok((width as u32, height.unsigned_abs()))
    }
}

fn tiff(data: &[u8]) -> Result<(u32, u32)> {
    let big = data.starts_with(b"MM");
    let word = |offset| -> Result<u16> {
        let b = bytes(data, offset)?;
        Ok(if big {
            u16::from_be_bytes(b)
        } else {
            u16::from_le_bytes(b)
        })
    };
    let long = |offset| -> Result<u32> {
        let b = bytes(data, offset)?;
        Ok(if big {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        })
    };
    let offset = long(4)? as usize;
    check(
        offset >= 8 && offset <= data.len().saturating_sub(2),
        "IMAGE_FORMAT",
    )?;
    let count = usize::from(word(offset)?);
    let start = offset + 2;
    check(count * 12 + 4 <= data.len() - start, "IMAGE_FORMAT")?;
    let mut width = None;
    let mut height = None;
    for i in 0..count {
        let at = start + i * 12;
        let slot = match word(at)? {
            256 => &mut width,
            257 => &mut height,
            _ => continue,
        };
        check(slot.is_none() && long(at + 4)? == 1, "IMAGE_FORMAT")?;
        *slot = Some(match word(at + 2)? {
            3 => u32::from(word(at + 8)?),
            4 => long(at + 8)?,
            _ => return Err(invalid()),
        });
    }
    Ok((width.ok_or_else(invalid)?, height.ok_or_else(invalid)?))
}
