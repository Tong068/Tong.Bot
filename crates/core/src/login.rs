//! Fixed 54395 V1 login ECDH and QR/OICQ/A1 codecs.
pub mod easy;
mod mac;
pub mod password;
use crate::{
    Error, Result, check,
    codec::{self, Reader, sized16},
    crypto::{tea_decrypt, tea_encrypt},
};
use crypto_bigint::{
    Encoding, U192, impl_modulus,
    modular::constant_mod::{Residue, ResidueParams},
};
use md5::{Digest, Md5};
use std::collections::BTreeMap;
use subtle::{Choice, ConditionallySelectable, ConstantTimeEq};
use zeroize::Zeroize;
impl_modulus!(
    Prime,
    U192,
    "FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEFFFFEE37"
);
type F = Residue<Prime, { U192::LIMBS }>;
const ORDER: U192 = U192::from_be_hex("FFFFFFFFFFFFFFFFFFFFFFFE26F2FC170F69466A74DEFD8D");
#[derive(Clone, Copy)]
struct Point {
    x: F,
    y: F,
    z: F,
}
impl Point {
    fn infinity() -> Self {
        Self {
            x: F::ZERO,
            y: F::ONE,
            z: F::ZERO,
        }
    }
    fn select(a: &Self, b: &Self, c: Choice) -> Self {
        Self {
            x: F::conditional_select(&a.x, &b.x, c),
            y: F::conditional_select(&a.y, &b.y, c),
            z: F::conditional_select(&a.z, &b.z, c),
        }
    }
    fn double(self) -> Self {
        let a = self.x * self.x;
        let b = self.y * self.y;
        let c = b * b;
        let xb = self.x + b;
        let d = (xb * xb - a - c) + (xb * xb - a - c);
        let e = a + a + a;
        let f = e * e;
        let x = f - d - d;
        let eight_c = c + c + c + c + c + c + c + c;
        let y = e * (d - x) - eight_c;
        let z = (self.y * self.z) + (self.y * self.z);
        Self { x, y, z }
    }
    fn add(self, q: Self) -> Self {
        let z1 = self.z * self.z;
        let z2 = q.z * q.z;
        let u1 = self.x * z2;
        let u2 = q.x * z1;
        let s1 = self.y * q.z * z2;
        let s2 = q.y * self.z * z1;
        let h = u2 - u1;
        let r = s2 - s1;
        let hh = h * h;
        let hhh = hh * h;
        let uhh = u1 * hh;
        let x = r * r - hhh - uhh - uhh;
        let y = r * (uhh - x) - s1 * hhh;
        let z = h * self.z * q.z;
        let mut result = Self { x, y, z };
        let same_x = h.retrieve().ct_eq(&U192::ZERO);
        let same_y = r.retrieve().ct_eq(&U192::ZERO);
        result = Self::select(&result, &self.double(), same_x & same_y);
        result = Self::select(&result, &Self::infinity(), same_x & !same_y);
        result = Self::select(&result, &q, self.z.retrieve().ct_eq(&U192::ZERO));
        Self::select(&result, &self, q.z.retrieve().ct_eq(&U192::ZERO))
    }
    fn multiply(self, scalar: &[u8; 24]) -> Self {
        let mut out = Self::infinity();
        for byte in scalar {
            for bit in (0..8).rev() {
                out = out.double();
                let added = out.add(self);
                out = Self::select(&out, &added, Choice::from((byte >> bit) & 1));
            }
        }
        out
    }
    fn affine(self) -> Result<([u8; 24], [u8; 24])> {
        let (inv, valid) = self.z.invert();
        check(bool::from(Choice::from(valid)), "LOGIN_ECDH_POINT")?;
        let inv2 = inv * inv;
        Ok((
            (self.x * inv2).retrieve().to_be_bytes(),
            (self.y * inv2 * inv).retrieve().to_be_bytes(),
        ))
    }
}
fn point(x: &str, y: &str) -> Point {
    Point {
        x: F::new(&U192::from_be_hex(x)),
        y: F::new(&U192::from_be_hex(y)),
        z: F::ONE,
    }
}
pub struct LoginKeys {
    pub public: [u8; 25],
    pub shared: [u8; 16],
    scalar: [u8; 24],
    random_key: [u8; 16],
}
impl Drop for LoginKeys {
    fn drop(&mut self) {
        self.shared.zeroize();
        self.scalar.zeroize();
        self.random_key.zeroize();
    }
}
impl LoginKeys {
    /// Mac encryptType=4 returns a new SEC1 peer inside the shared-key layer.
    /// secp192k1 has cofactor 1; require canonical on-curve, non-infinity points.
    fn shared_with(&self, encoded: &[u8]) -> Result<[u8; 16]> {
        check(
            matches!(
                (encoded.first(), encoded.len()),
                (Some(2 | 3), 25) | (Some(4), 49)
            ),
            "LOGIN_ECDH_PEER_INVALID",
        )?;
        let x = U192::from_be_slice(&encoded[1..25]);
        check(x < Prime::MODULUS, "LOGIN_ECDH_PEER_INVALID")?;
        let x = F::new(&x);
        let rhs = x * x * x + F::new(&U192::from(3u8));
        let y = if encoded[0] == 4 {
            let y = U192::from_be_slice(&encoded[25..]);
            check(y < Prime::MODULUS, "LOGIN_ECDH_PEER_INVALID")?;
            F::new(&y)
        } else {
            // p = 3 mod 4, so sqrt(x^3 + 3) = (x^3 + 3)^((p + 1)/4).
            let mut y = rhs.pow(&Prime::MODULUS.wrapping_add(&U192::ONE).shr_vartime(2));
            if y.retrieve().to_be_bytes()[23] & 1 != encoded[0] & 1 {
                y = -y;
            }
            y
        };
        check(y * y == rhs, "LOGIN_ECDH_PEER_INVALID")?;
        let (mut shared, _) = Point { x, y, z: F::ONE }.multiply(&self.scalar).affine()?;
        let key = Md5::digest(shared).into();
        shared.zeroize();
        Ok(key)
    }
}
pub fn derive_keys(scalar: &[u8; 24]) -> Result<LoginKeys> {
    let value = U192::from_be_bytes(*scalar);
    check(value > U192::ZERO && value < ORDER, "LOGIN_ECDH_SCALAR")?;
    let generator = point(
        "DB4FF10EC057E9AE26B07D0280B7F4341DA5D1B1EAE06C7D",
        "9B2F2F6D9C5628A7844163D015BE86344082AA88D95E2F9D",
    );
    let peer = point(
        "928d8850673088b343264e0c6bacb8496d697799f37211de",
        "b25bb73906cb089fea9639b4e0260498b51a992d50813da8",
    );
    let (x, y) = generator.multiply(scalar).affine()?;
    let (mut shared, _) = peer.multiply(scalar).affine()?;
    let key: [u8; 16] = Md5::digest(shared).into();
    shared.zeroize();
    let mut public = [0; 25];
    public[0] = 2 | (y[23] & 1);
    public[1..].copy_from_slice(&x);
    Ok(LoginKeys {
        public,
        shared: key,
        scalar: *scalar,
        random_key: crate::random::<16>()?,
    })
}
pub fn fresh_keys() -> Result<LoginKeys> {
    for _ in 0..128 {
        let mut scalar = crate::random::<24>()?;
        let result = derive_keys(&scalar);
        scalar.zeroize();
        if result.is_ok() {
            return result;
        }
    }
    Err(Error {
        code: "LOGIN_ENTROPY_REJECTION_LIMIT",
    })
}
use crate::profile::Profile;
fn word(v: u16) -> Vec<u8> {
    v.to_be_bytes().to_vec()
}
fn dword(v: u32) -> Vec<u8> {
    v.to_be_bytes().to_vec()
}
fn tlv(n: u16, b: impl AsRef<[u8]>) -> Result<Vec<u8>> {
    Ok([word(n), sized16(b)?].concat())
}
fn tlvs(f: Vec<Vec<u8>>) -> Vec<u8> {
    [word(f.len() as u16), f.concat()].concat()
}
fn db(command: u16, body: &[u8], uin: u32) -> Result<Vec<u8>> {
    check(body.len() + 44 <= u16::MAX as usize, "QR_LENGTH")?;
    let mut h = vec![0; 43];
    h[0] = 2;
    h[1..3].copy_from_slice(&((body.len() + 44) as u16).to_be_bytes());
    h[3..5].copy_from_slice(&command.to_be_bytes());
    h[26] = 3;
    h[29..31].copy_from_slice(&50u16.to_be_bytes());
    h[35..43].copy_from_slice(&u64::from(uin).to_be_bytes());
    Ok([h, body.to_vec(), vec![3]].concat())
}
pub fn qr_fetch(guid: &[u8; 16], name: &str, sso_app: u32) -> Result<Vec<u8>> {
    qr_fetch_profile(Profile::Linux, guid, name, sso_app)
}
pub fn qr_fetch_profile(
    profile: Profile,
    guid: &[u8; 16],
    name: &str,
    sso_app: u32,
) -> Result<Vec<u8>> {
    qr_fetch_for_account(profile, guid, name, sso_app, 0)
}
/// Explicit QR renewal keeps the saved Mac owner's identity in the code2d,
/// OICQ and SSO envelopes, as WtLogin.BuildCode2dPacket does. Cold QR uses zero.
pub fn qr_fetch_for_account(
    profile: Profile,
    guid: &[u8; 16],
    name: &str,
    sso_app: u32,
    uin: u32,
) -> Result<Vec<u8>> {
    qr_fetch_inner(profile, guid, name, sso_app, uin, None)
}
pub fn mac_device_qr_fetch(
    guid: &[u8; 16],
    name: &str,
    uin: u32,
    challenge: &[u8],
) -> Result<Vec<u8>> {
    device_qr_fetch(Profile::Mac, guid, name, uin, challenge)
}
pub fn device_qr_fetch(
    profile: Profile,
    guid: &[u8; 16],
    name: &str,
    uin: u32,
    challenge: &[u8],
) -> Result<Vec<u8>> {
    check(
        uin > 0 && !challenge.is_empty() && challenge.len() <= 32768,
        "MAC_DEVICE_CHALLENGE_REQUIRED",
    )?;
    qr_fetch_inner(
        profile,
        guid,
        name,
        profile.sub_app_id(),
        uin,
        Some(challenge),
    )
}
fn qr_fetch_inner(
    profile: Profile,
    guid: &[u8; 16],
    name: &str,
    sso_app: u32,
    uin: u32,
    challenge: Option<&[u8]>,
) -> Result<Vec<u8>> {
    check(
        profile == Profile::Mac || uin == 0 || challenge.is_some(),
        "QR_ACCOUNT_PROFILE",
    )?;
    let app = profile.app_id();
    check(
        !name.is_empty() && name.len() <= 255 && !name.contains('\0'),
        "DEVICE_NAME_INVALID",
    )?;
    let device = [codec::bytes(1, profile.os()), codec::bytes(2, name)].concat();
    let mut f = vec![
        tlv(
            0x16,
            [
                dword(0),
                dword(app),
                dword(sso_app),
                guid.to_vec(),
                sized16("com.tencent.qq")?,
                sized16("2.0.0")?,
                sized16("com.tencent.qq")?,
            ]
            .concat(),
        )?,
        tlv(
            0x1b,
            [
                [0, 0, 3, 4, 72, 2, 2]
                    .into_iter()
                    .flat_map(u32::to_be_bytes)
                    .collect::<Vec<_>>(),
                word(0),
            ]
            .concat(),
        )?,
        tlv(0x1d, [vec![0], dword(32764), dword(0), vec![0]].concat())?,
        tlv(0x33, guid)?,
        tlv(0x35, dword(profile.sso_version()))?,
        tlv(0x66, dword(profile.sso_version()))?,
        tlv(
            0xd1,
            [codec::bytes(1, device), codec::bytes(4, codec::uint(6, 1))].concat(),
        )?,
    ];
    if let Some(challenge) = challenge {
        f.insert(0, tlv(0x11, challenge)?);
    }
    db(
        0x31,
        &[word(0), dword(app), vec![0; 8], vec![0], word(0), tlvs(f)].concat(),
        uin,
    )
}
pub fn qr_poll(signature: &[u8]) -> Result<Vec<u8>> {
    qr_poll_profile(Profile::Linux, signature)
}
pub fn qr_poll_profile(profile: Profile, signature: &[u8]) -> Result<Vec<u8>> {
    qr_poll_for_account(profile, signature, 0)
}
pub fn qr_poll_for_account(profile: Profile, signature: &[u8], uin: u32) -> Result<Vec<u8>> {
    check(profile == Profile::Mac || uin == 0, "QR_ACCOUNT_PROFILE")?;
    poll_request(profile, signature, uin)
}
pub fn device_qr_poll(profile: Profile, signature: &[u8], uin: u32) -> Result<Vec<u8>> {
    check(uin > 0, "LOGIN_ACCOUNT_MISMATCH")?;
    poll_request(profile, signature, uin)
}
fn poll_request(profile: Profile, signature: &[u8], uin: u32) -> Result<Vec<u8>> {
    check(!signature.is_empty(), "QR_SIGNATURE_MISSING")?;
    db(
        0x12,
        &[
            word(0),
            dword(profile.app_id()),
            sized16(signature)?,
            vec![0; 8],
            vec![0],
            word(0),
            word(0),
        ]
        .concat(),
        uin,
    )
}
pub fn qr_transport(body: &[u8], seconds: u32) -> Result<Vec<u8>> {
    qr_transport_profile(Profile::Linux, body, seconds)
}
pub fn qr_transport_profile(profile: Profile, body: &[u8], seconds: u32) -> Result<Vec<u8>> {
    check(body.len() + 4 <= u16::MAX as usize, "QR_LENGTH")?;
    Ok([
        vec![0],
        word((body.len() + 4) as u16),
        dword(profile.app_id()),
        dword(114),
        word(0),
        vec![0],
        dword(seconds),
        body.to_vec(),
    ]
    .concat())
}
pub fn oicq(body: &[u8], command: u16, seq: u16, uin: u32, keys: &LoginKeys) -> Result<Vec<u8>> {
    oicq_profile(Profile::Linux, body, command, seq, uin, keys)
}
pub fn oicq_profile(
    profile: Profile,
    body: &[u8],
    command: u16,
    seq: u16,
    uin: u32,
    keys: &LoginKeys,
) -> Result<Vec<u8>> {
    check(command == 0x812 || command == 0x810, "OICQ_COMMAND")?;
    let cipher = tea_encrypt(body, &keys.shared)?;
    let (inner_seq, profile_header) = match profile {
        Profile::Linux => (
            seq,
            [
                vec![3, 135, 0],
                dword(profile.sso_version()),
                dword(u32::from(profile.app_client_version())),
                dword(0),
            ]
            .concat(),
        ),
        // The Mac WtLogin builder uses sequence zero and a separate 0/2/0
        // envelope here. SsoVersion=5 belongs to the QR/login TLVs, not this
        // outer OICQ header.
        Profile::Mac => (
            0,
            [
                vec![3, 135],
                dword(0),
                vec![2],
                word(0),
                word(profile.app_client_version()),
                dword(0),
            ]
            .concat(),
        ),
    };
    let len = 13 + profile_header.len() + 47 + cipher.len() + 1;
    check(len <= 65535, "OICQ_LENGTH")?;
    Ok([
        vec![2],
        word(len as u16),
        word(8001),
        word(command),
        word(inner_seq),
        dword(uin),
        profile_header,
        vec![1, 1],
        if profile == Profile::Mac {
            keys.random_key.to_vec()
        } else {
            crate::random::<16>()?.to_vec()
        },
        word(0x102),
        word(25),
        keys.public.to_vec(),
        cipher,
        vec![3],
    ]
    .concat())
}
pub fn decode_oicq(
    body: &[u8],
    command: u16,
    seq: u16,
    uin: u32,
    keys: &LoginKeys,
) -> Result<Vec<u8>> {
    decode_oicq_profile(Profile::Linux, body, command, seq, uin, keys)
}
pub fn decode_oicq_profile(
    profile: Profile,
    body: &[u8],
    command: u16,
    seq: u16,
    uin: u32,
    keys: &LoginKeys,
) -> Result<Vec<u8>> {
    let mut r = Reader::new(body);
    check(
        r.u8()? == 2 && r.u16()? as usize == body.len() && r.u16()? == 8001,
        "OICQ_HEADER",
    )?;
    check(
        r.u16()? == command
            && r.u16()? == if profile == Profile::Mac { 0 } else { seq }
            && r.u32()? == uin,
        "OICQ_CORRELATION",
    )?;
    let flag = r.u8()?;
    let encryption = r.u8()?;
    let state = r.u8()?;
    if profile == Profile::Linux {
        check(
            flag == 0 && encryption == 0 && state == 0,
            "OICQ_RESPONSE_BRANCH",
        )?;
    }
    check(r.remaining() > 0, "OICQ_LENGTH")?;
    let cipher = r.bytes(r.remaining() - 1)?;
    check(r.u8()? == 3, "OICQ_MARKER")?;
    if profile == Profile::Mac {
        mac::decrypt_oicq(cipher, encryption, state, keys)
    } else {
        tea_decrypt(cipher, &keys.shared)
    }
}
fn qr_response(profile: Profile, data: &[u8], command: u16) -> Result<Reader<'_>> {
    let mut r = Reader::new(data);
    check(r.u8()? == 0 && r.u8()? == 0, "QR_TRANSPORT_BRANCH")?;
    let len = r.u16()? as usize;
    check(r.u8()? == 0 && r.remaining() == len, "QR_LENGTH")?;
    let mut d = Reader::new(r.bytes(len)?);
    check(
        d.u8()? == 2 && d.u16()? as usize == len && d.u16()? == command,
        "QR_HEADER",
    )?;
    check(
        d.bytes(21)?.iter().all(|b| *b == 0)
            && d.u8()? == 3
            && d.u16()? == 0
            && d.u16()? == 50
            && d.u32()? == 0
            && d.bytes(8)?.iter().all(|b| *b == 0),
        "QR_HEADER_BRANCH",
    )?;
    check(d.remaining() > 0, "QR_LENGTH")?;
    let body = d.bytes(d.remaining() - 1)?;
    check(d.u8()? == 3, "QR_MARKER")?;
    let mut b = Reader::new(body);
    check(b.u16()? == 0 && b.u32()? == profile.app_id(), "QR_APP_ID")?;
    Ok(b)
}
fn read_tlvs(
    r: &mut Reader<'_>,
    allow: Option<&[u16]>,
    duplicate_138: bool,
) -> Result<BTreeMap<u16, Vec<u8>>> {
    let n = r.u16()?;
    check(n <= 1024, "TLV_LIMIT")?;
    let mut map = BTreeMap::new();
    for _ in 0..n {
        let tag = r.u16()?;
        let b = r.sized16()?.to_vec();
        check(allow.is_none_or(|a| a.contains(&tag)), "QR_TLV_UNSUPPORTED")?;
        if map.contains_key(&tag) {
            if duplicate_138 && tag == 0x138 {
                continue;
            }
            return Err(Error {
                code: "TLV_DUPLICATE",
            });
        }
        map.insert(tag, b);
    }
    r.end()?;
    Ok(map)
}
fn required(map: &BTreeMap<u16, Vec<u8>>, n: u16) -> Result<&[u8]> {
    map.get(&n)
        .filter(|b| !b.is_empty())
        .map(Vec::as_slice)
        .ok_or(Error {
            code: "LOGIN_TICKET_MISSING",
        })
}
pub struct Qr {
    pub signature: Vec<u8>,
    pub image: Vec<u8>,
    pub expires: u32,
    pub interval: u16,
}
pub fn decode_qr(data: &[u8]) -> Result<Qr> {
    decode_qr_profile(Profile::Linux, data)
}
pub struct QrMetadataShape {
    pub layer: &'static str,
    pub number: u32,
    pub wire: u8,
    pub length: usize,
}
pub fn mac_qr_metadata_shape(data: &[u8]) -> Result<Vec<QrMetadataShape>> {
    mac::qr_metadata_shape(data)
}
pub fn decode_qr_profile(profile: Profile, data: &[u8]) -> Result<Qr> {
    if profile == Profile::Mac {
        return mac::decode_qr(data);
    }
    let mut r = qr_response(profile, data, 0x31)?;
    check(r.u8()? == 0, "QR_FETCH_RESULT")?;
    let signature = r.sized16()?.to_vec();
    check(!signature.is_empty(), "QR_SIGNATURE_MISSING")?;
    let fields = read_tlvs(&mut r, Some(&[0x17, 0x1c, 0xd1]), false)?;
    let image = required(&fields, 0x17)?.to_vec();
    check(
        image.starts_with(b"\x89PNG\r\n\x1a\n"),
        "QR_IMAGE_UNSUPPORTED",
    )?;
    let mut t = Reader::new(required(&fields, 0x1c)?);
    let expires = t.u32()?;
    let interval = t.u16()?;
    t.end()?;
    check(
        (1..=3600).contains(&expires) && interval > 0 && u32::from(interval) <= expires,
        "QR_TIMING_UNSUPPORTED",
    )?;
    let meta = crate::security::strict_fields(
        required(&fields, 0xd1)?,
        &[(1, 2), (2, 2), (3, 2), (6, 2), (8, 0)],
    )?;
    if let Some(device) = codec::blob(&meta, 1)? {
        crate::security::strict_fields(device, &[(1, 2), (2, 2)])?;
    }
    check(
        codec::scalar(&meta, 8)?.is_none_or(|v| v <= u32::MAX as u64),
        "QR_METADATA_RANGE",
    )?;
    check(
        codec::blob(&meta, 2)?.is_some_and(|b| !b.is_empty()),
        "QR_FIELDS_MISSING",
    )?;
    Ok(Qr {
        signature,
        image,
        expires,
        interval,
    })
}
pub enum Poll {
    Waiting,
    Confirmation,
    Expired,
    Cancelled,
    Confirmed {
        uin: u32,
        tickets: BTreeMap<u16, Vec<u8>>,
    },
}
/// Dedicated to an outstanding authenticated EasyLogin device challenge.
/// Ordinary QR login deliberately continues to reject proof-only responses.
pub enum MacDevicePoll {
    Waiting,
    Confirmation,
    Expired,
    Cancelled,
    Confirmed(zeroize::Zeroizing<Vec<u8>>),
}
pub fn decode_mac_device_poll(data: &[u8], expected_uin: u32) -> Result<MacDevicePoll> {
    decode_device_poll(Profile::Mac, data, expected_uin)
}
pub fn decode_device_poll(
    profile: Profile,
    data: &[u8],
    expected_uin: u32,
) -> Result<MacDevicePoll> {
    mac::decode_device_poll(profile, data, expected_uin)
}
pub fn decode_poll(data: &[u8]) -> Result<Poll> {
    decode_poll_profile(Profile::Linux, data)
}
pub fn decode_poll_profile(profile: Profile, data: &[u8]) -> Result<Poll> {
    if profile == Profile::Mac {
        return mac::decode_poll(data);
    }
    let mut r = qr_response(profile, data, 0x12)?;
    let result = r.u8()?;
    check(
        [0, 0x11, 0x30, 0x35, 0x36].contains(&result),
        "QR_POLL_RESULT",
    )?;
    // Waiting and scanned-pending replies carry the state byte only; the uin and
    // ticket TLVs below belong to the confirmed layout.
    if result == 0x30 {
        return Ok(Poll::Waiting);
    }
    if result == 0x35 {
        return Ok(Poll::Confirmation);
    }
    let mut uin = 0;
    let fields = if r.remaining() > 0 || result == 0 {
        uin = r.u64()?;
        r.u32()?;
        // Linux servers keep extending the ticket set (0x15 observed) and send
        // tag 7 as 24 bytes instead of 4, so poll replies are parsed
        // structurally: unknown tags are kept, duplicates still fail.
        read_tlvs(&mut r, None, false)?
    } else {
        BTreeMap::new()
    };
    if let Some(info) = fields.get(&0x12d) {
        let general = crate::security::strict_fields(info, &[(1, 0), (2, 2)])?;
        check(
            matches!(codec::scalar(&general, 1)?, Some(0 | 1)),
            "QR_TICKET_INFO",
        )?;
        if let Some(tips) = codec::blob(&general, 2)? {
            let tips = crate::security::strict_fields(tips, &[(1, 0), (2, 2), (3, 2)])?;
            check(
                codec::scalar(&tips, 1)?.is_none_or(|v| v <= u32::MAX as u64),
                "QR_TICKET_INFO",
            )?;
        }
    }
    Ok(match result {
        0 => {
            check(
                uin > 0 && uin <= u32::MAX as u64 && required(&fields, 0x1e)?.len() == 16,
                "QR_CONFIRMATION_INVALID",
            )?;
            required(&fields, 0x18)?;
            Poll::Confirmed {
                uin: uin as u32,
                tickets: fields,
            }
        }
        0x30 => Poll::Waiting,
        0x35 => Poll::Confirmation,
        0x11 => Poll::Expired,
        _ => Poll::Cancelled,
    })
}
pub fn a1(
    uin: u32,
    app: u32,
    guid: &[u8; 16],
    name: &str,
    t: &BTreeMap<u16, Vec<u8>>,
) -> Result<Vec<u8>> {
    a1_profile(Profile::Linux, uin, app, guid, name, t)
}
pub fn a1_profile(
    profile: Profile,
    uin: u32,
    app: u32,
    guid: &[u8; 16],
    name: &str,
    t: &BTreeMap<u16, Vec<u8>>,
) -> Result<Vec<u8>> {
    check(
        uin != 0 && app != 0 && !name.is_empty() && name.len() <= 255 && !name.contains('\0'),
        "A1_REQUEST_INVALID",
    )?;
    let key: &[u8; 16] = required(t, 0x1e)?.try_into().map_err(|_| Error {
        code: "A1_KEY_LENGTH",
    })?;
    let inner = tlvs(vec![
        tlv(0x16e, name)?,
        tlv(
            0x147,
            [
                dword(profile.app_id()),
                sized16("2.0.0")?,
                sized16("com.tencent.qq")?,
            ]
            .concat(),
        )?,
        tlv(
            0x128,
            [vec![0; 9], sized16(profile.os())?, sized16(guid)?, word(0)].concat(),
        )?,
        tlv(0x124, [0; 12])?,
    ]);
    let f = vec![
        tlv(0x106, required(t, 0x18)?)?,
        tlv(0x144, tea_encrypt(&inner, key)?)?,
        tlv(
            0x116,
            [vec![0], dword(12058620), dword(0), vec![0]].concat(),
        )?,
        tlv(0x142, [word(0), sized16("com.tencent.qq")?].concat())?,
        tlv(0x145, guid)?,
        tlv(
            0x18,
            [
                word(0),
                dword(5),
                dword(0),
                dword(8001),
                dword(uin),
                word(0),
                word(0),
            ]
            .concat(),
        )?,
        tlv(
            0x141,
            [word(0), sized16("Unknown")?, word(0), word(0)].concat(),
        )?,
        tlv(
            0x177,
            [vec![1], dword(0), sized16("nt.wtlogin.0.0.1")?].concat(),
        )?,
        tlv(0x191, [0])?,
        tlv(
            0x100,
            [
                word(0),
                dword(5),
                dword(profile.app_id()),
                dword(app),
                dword(13172),
                dword(169742560),
            ]
            .concat(),
        )?,
        tlv(0x107, [0, 1, 13, 0, 0, 1])?,
        tlv(0x318, t.get(&0x65).map_or(&[][..], Vec::as_slice))?,
        tlv(0x16a, t.get(&0x19).map_or(&[][..], Vec::as_slice))?,
        tlv(0x166, [5])?,
        tlv(0x521, [dword(19), sized16("basicim")?].concat())?,
    ];
    Ok([word(9), tlvs(f)].concat())
}
pub struct Issued {
    pub outer: BTreeMap<u16, Vec<u8>>,
    pub tickets: BTreeMap<u16, Vec<u8>>,
}
pub fn decode_a1(data: &[u8], key: &[u8; 16]) -> Result<Issued> {
    let mut r = Reader::new(data);
    check(r.u16()? == 9 && r.u8()? == 0, "WTLOGIN_RESULT_UNSUPPORTED")?;
    let outer = read_tlvs(&mut r, None, true)?;
    let plain = tea_decrypt(required(&outer, 0x119)?, key)?;
    let tickets = read_tlvs(&mut Reader::new(&plain), None, true)?;
    required(&tickets, 0x143)?;
    required(&tickets, 0x10a)?;
    check(
        required(&tickets, 0x305)?.len() == 16,
        "WTLOGIN_TICKETS_MISSING",
    )?;
    Ok(Issued { outer, tickets })
}
