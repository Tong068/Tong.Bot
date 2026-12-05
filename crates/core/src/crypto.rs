//! QQ TEA transport encryption. No signature generation.
use crate::{Result, check};

fn tea_transform(block: &[u8; 8], key: &[u8; 16], decrypt: bool) -> [u8; 8] {
    let k: [u32; 4] =
        std::array::from_fn(|i| u32::from_be_bytes(key[i * 4..i * 4 + 4].try_into().unwrap()));
    let mut l = u32::from_be_bytes(block[..4].try_into().unwrap());
    let mut r = u32::from_be_bytes(block[4..].try_into().unwrap());
    fn mix(v: u32, a: u32, b: u32, s: u32) -> u32 {
        (v << 4).wrapping_add(a) ^ v.wrapping_add(s) ^ (v >> 5).wrapping_add(b)
    }
    for i in 0..16 {
        let s = 0x9e3779b9u32.wrapping_mul(if decrypt { 16 - i } else { i + 1 });
        if decrypt {
            r = r.wrapping_sub(mix(l, k[2], k[3], s));
            l = l.wrapping_sub(mix(r, k[0], k[1], s));
        } else {
            l = l.wrapping_add(mix(r, k[0], k[1], s));
            r = r.wrapping_add(mix(l, k[2], k[3], s));
        }
    }
    let mut out = [0; 8];
    out[..4].copy_from_slice(&l.to_be_bytes());
    out[4..].copy_from_slice(&r.to_be_bytes());
    out
}
fn xor(a: &[u8; 8], b: &[u8; 8]) -> [u8; 8] {
    std::array::from_fn(|i| a[i] ^ b[i])
}
pub fn tea_encrypt(data: &[u8], key: &[u8; 16]) -> Result<Vec<u8>> {
    tea_encrypt_with(data, key, &crate::random::<10>()?)
}
/// Explicit entropy exists for offline comparison; production uses OS randomness.
pub fn tea_encrypt_with(data: &[u8], key: &[u8; 16], entropy: &[u8]) -> Result<Vec<u8>> {
    check(data.len() <= 16 * 1024 * 1024, "TEA_SIZE_LIMIT")?;
    let padding = (8 - (data.len() + 10) % 8) % 8;
    check(entropy.len() >= padding + 3, "ENTROPY_LENGTH")?;
    let mut p = entropy[..padding + 3].to_vec();
    p[0] = (p[0] & 0xf8) | padding as u8;
    p.extend_from_slice(data);
    p.extend_from_slice(&[0; 7]);
    let mut pc = [0; 8];
    let mut pm = [0; 8];
    for block in p.as_chunks_mut::<8>().0 {
        let m = xor(block.as_ref().try_into().unwrap(), &pc);
        let c = xor(&tea_transform(&m, key, false), &pm);
        block.copy_from_slice(&c);
        pc = c;
        pm = m;
    }
    Ok(p)
}
pub fn tea_decrypt(data: &[u8], key: &[u8; 16]) -> Result<Vec<u8>> {
    check(
        data.len() >= 16 && data.len().is_multiple_of(8) && data.len() <= 16 * 1024 * 1024,
        "TEA_LENGTH",
    )?;
    let mut out = data.to_vec();
    let mut pc = [0; 8];
    let mut pm = [0; 8];
    for b in out.as_chunks_mut::<8>().0 {
        let c: [u8; 8] = b.as_ref().try_into().unwrap();
        let m = tea_transform(&xor(&c, &pm), key, true);
        b.copy_from_slice(&xor(&m, &pc));
        pc = c;
        pm = m;
    }
    let start = (out[0] & 7) as usize + 3;
    let end = out.len() - 7;
    check(
        start <= end && out[end..].iter().all(|b| *b == 0),
        "TEA_PADDING",
    )?;
    Ok(out[start..end].to_vec())
}
