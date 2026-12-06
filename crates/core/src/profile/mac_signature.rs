use crate::{Result, check};
// Envelope validation, not token authentication. Reference: TongMacSignature.cs.
pub fn validate(sign: &[u8], expected: usize) -> Result<()> {
    check(sign.len() == expected, "MAC_SIGNATURE_LENGTH")?;
    match expected {
        28 => {
            let first = [&[0xd4, 0xcc, 0x7a, 0x3d][..], &sign[..24]].concat();
            let second = [
                &[0xbe, 0xa6, 0x10, 0x57][..],
                &xxhash(&first, 0).to_le_bytes(),
            ]
            .concat();
            check(
                sign[12] == sign[0] && sign[24..] == xxhash(&second, 0x279537a4).to_le_bytes(),
                "MAC_SIGNATURE_STRUCTURE",
            )
        }
        96 => {
            let mut decoded = [0; 96];
            let mut previous = 0;
            for left in (0..48).rev() {
                decoded[left] = sign[left] ^ previous;
                previous = sign[left];
                let right = 95 - left;
                decoded[right] = sign[right] ^ previous;
                previous = sign[right];
            }
            let a = u64::from_be_bytes(decoded[80..88].try_into().unwrap());
            let b = u64::from_be_bytes(decoded[88..].try_into().unwrap());
            check(
                a > 0 && a < 0x653595dc947fc1fd && b > 0 && b < 0x74f3c7b3ac515ad9,
                "MAC_SIGNATURE_STRUCTURE",
            )
        }
        _ => check(false, "MAC_SIGNATURE_LENGTH"),
    }
}
fn xxhash(data: &[u8], seed: u32) -> u32 {
    const P1: u32 = 0x9e3779b1;
    const P2: u32 = 0x85ebca77;
    const P3: u32 = 0xc2b2ae3d;
    const P4: u32 = 0x27d4eb2f;
    const P5: u32 = 0x165667b1;
    let mut cursor = 0;
    let mut value = if data.len() >= 16 {
        let mut v = [
            seed.wrapping_add(P1).wrapping_add(P2),
            seed.wrapping_add(P2),
            seed,
            seed.wrapping_sub(P1),
        ];
        while cursor + 16 <= data.len() {
            for (i, n) in v.iter_mut().enumerate() {
                let p = cursor + i * 4;
                *n = n
                    .wrapping_add(
                        u32::from_le_bytes(data[p..p + 4].try_into().unwrap()).wrapping_mul(P2),
                    )
                    .rotate_left(13)
                    .wrapping_mul(P1);
            }
            cursor += 16;
        }
        v[0].rotate_left(1)
            .wrapping_add(v[1].rotate_left(7))
            .wrapping_add(v[2].rotate_left(12))
            .wrapping_add(v[3].rotate_left(18))
    } else {
        seed.wrapping_add(P5)
    };
    value = value.wrapping_add(data.len() as u32);
    while cursor + 4 <= data.len() {
        value = value
            .wrapping_add(
                u32::from_le_bytes(data[cursor..cursor + 4].try_into().unwrap()).wrapping_mul(P3),
            )
            .rotate_left(17)
            .wrapping_mul(P4);
        cursor += 4;
    }
    while cursor < data.len() {
        value = value
            .wrapping_add((data[cursor] as u32).wrapping_mul(P5))
            .rotate_left(11)
            .wrapping_mul(P1);
        cursor += 1;
    }
    value ^= value >> 15;
    value = value.wrapping_mul(P2);
    value ^= value >> 13;
    value = value.wrapping_mul(P3);
    value ^ (value >> 16)
}
