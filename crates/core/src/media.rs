//! NTV2 image negotiation and bounded Highway frames; no credentials in errors.
use crate::{
    Error, Result, check,
    codec::{self, Field, Value, bytes as b, uint as u},
    message_actions::{nested, rows, scalar, success, text},
};
use md5::{Digest, Md5};
mod image_metadata;
pub mod legacy_ptt;
pub mod legacy_video;
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Resource {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub size: u64,
    pub md5: String,
    pub sha1: String,
    pub index: Vec<u8>,
    pub info: Vec<u8>,
    pub group: Option<u32>,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<FileReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer: Option<u32>,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileReference {
    pub peer: u32,
    pub hash: String,
    pub bus: u32,
}
pub fn private_file(raw: &[u8]) -> Result<Resource> {
    let f = codec::decode(raw, 128)?;
    check(scalar(&f, 12)? != 2, "FILE_RECEIPT_ONLY")?;
    let id = text(&f, 3)?;
    let name = text(&f, 5)?;
    let hash = text(&f, 57)?;
    let md5 = codec::blob(&f, 4)?.unwrap_or_default();
    check(
        !id.is_empty() && id.len() <= 1024 && !name.is_empty() && md5.len() == 16,
        "FILE_METADATA_MISSING",
    )?;
    Ok(Resource {
        id,
        kind: "file".into(),
        name,
        size: scalar(&f, 6)?,
        md5: hex::encode(md5),
        sha1: String::new(),
        index: vec![],
        info: raw.to_vec(),
        group: None,
        url: String::new(),
        file: Some(FileReference {
            peer: 0,
            hash,
            bus: 0,
        }),
        peer: None,
    })
}
pub fn group_file(raw: &[u8], group: Option<u32>) -> Result<Resource> {
    let f = codec::decode(raw, 2048)?;
    check(scalar(&f, 1)? == 24, "MEDIA_KIND_UNSUPPORTED")?;
    let payload = codec::blob(&f, 2)?.ok_or(Error {
        code: "FILE_METADATA_MISSING",
    })?;
    check(
        payload.len() > 3 && payload[0] == 1,
        "FILE_METADATA_INVALID",
    )?;
    let len = u16::from_be_bytes([payload[1], payload[2]]) as usize;
    check(len == payload.len() - 3, "FILE_METADATA_INVALID")?;
    let info = nested(&nested(&codec::decode(&payload[3..], 2048)?, 7)?, 2)?;
    let id = text(&info, 2)?;
    let name = text(&info, 4)?;
    let bus = scalar(&info, 1)?;
    check(
        !id.is_empty() && id.len() <= 1024 && !name.is_empty() && matches!(bus, 102 | 104),
        "FILE_METADATA_MISSING",
    )?;
    // Real group-file pushes encode MD5 as ASCII hex; older definitions use
    // binary digests. Both carry the same identity and must be validated.
    let hash = |tag, length| -> Result<String> {
        let raw = codec::blob(&info, tag)?.unwrap_or_default();
        if raw.is_empty() {
            Ok(String::new())
        } else if raw.len() == length {
            Ok(hex::encode(raw))
        } else if raw.len() == length * 2 && raw.iter().all(u8::is_ascii_hexdigit) {
            Ok(std::str::from_utf8(raw).unwrap().to_ascii_lowercase())
        } else {
            Err(Error {
                code: "FILE_HASH_INVALID",
            })
        }
    };
    let md5 = hash(8, 16)?;
    let sha1 = hash(6, 20)?;
    Ok(Resource {
        id,
        kind: "file".into(),
        name,
        size: scalar(&info, 3)?,
        md5,
        sha1,
        index: vec![],
        info: raw.to_vec(),
        group,
        url: String::new(),
        file: Some(FileReference {
            peer: group.unwrap_or(0),
            hash: String::new(),
            bus: bus as u32,
        }),
        peer: group,
    })
}
pub fn legacy_voice(raw: &[u8], group: Option<u32>) -> Result<Resource> {
    let f = codec::decode(raw, 128)?;
    let metadata = legacy_ptt::metadata(raw, group.is_some())?;
    // Legacy UUIDs and group keys are arbitrary bytes. A local identifier must
    // never be used as a wire UUID, nor interpreted as a UTF-8 URL.
    let id = format!(
        "legacy-ptt-{}-{}",
        group.unwrap_or(0),
        hex::encode(sha2::Sha256::digest(&metadata.uuid))
    );
    let md5 = codec::blob(&f, 4)?.unwrap_or_default();
    check(md5.len() == 16, "PTT_METADATA_MISSING")?;
    Ok(Resource {
        id,
        kind: "record".into(),
        name: text(&f, 5)?,
        size: scalar(&f, 6)?,
        md5: hex::encode(md5),
        sha1: String::new(),
        index: vec![],
        info: raw.to_vec(),
        group,
        url: String::new(),
        file: None,
        peer: group,
    })
}
/// Legacy receive elements retain their original resource identity and hashes.
/// Thumbnail URLs are deliberately excluded from the main-image choice.
pub fn legacy_image(raw: &[u8], tag: u32, group: Option<u32>) -> Result<Resource> {
    check(matches!(tag, 4 | 8), "MEDIA_KIND_UNSUPPORTED")?;
    let fields = codec::decode(raw, 128)?;
    let group_image = tag == 8;
    let md5 = codec::blob(&fields, if group_image { 13 } else { 7 })?.unwrap_or_default();
    check(md5.len() == 16, "MEDIA_HASH_INVALID")?;
    let hash = hex::encode(md5);
    let name = text(&fields, if group_image { 2 } else { 1 })?;
    let id = if name.is_empty() {
        hash.clone()
    } else {
        name.clone()
    };
    check(id.len() <= 1024, "MEDIA_UUID_INVALID")?;
    let path = text(&fields, if group_image { 16 } else { 15 })?;
    let path = if path.is_empty() && !group_image {
        text(&fields, 14)?
    } else {
        path
    };
    check(
        !path.contains(['\r', '\n', '\0']) && path.len() <= 8192,
        "MEDIA_URL_INVALID",
    )?;
    let url = if path.is_empty() {
        format!(
            "https://gchat.qpic.cn/gchatpic_new/0/0-0-{}/0",
            hash.to_ascii_uppercase()
        )
    } else if path.starts_with("https://") || path.starts_with("http://") {
        path
    } else if path.starts_with('/') && !path.starts_with("//") {
        format!(
            "https://{}{path}",
            if path.contains("rkey=") || path.contains("fileid=") {
                "multimedia.nt.qq.com.cn"
            } else {
                "gchat.qpic.cn"
            }
        )
    } else {
        return Err(Error {
            code: "MEDIA_URL_INVALID",
        });
    };
    Ok(Resource {
        id,
        kind: "image".into(),
        name,
        size: scalar(&fields, if group_image { 25 } else { 2 })?,
        md5: hash,
        sha1: String::new(),
        index: vec![],
        info: raw.to_vec(),
        group,
        url,
        file: None,
        peer: group,
    })
}
pub fn legacy_video(raw: &[u8], group: Option<u32>) -> Result<Resource> {
    let fields = codec::decode(raw, 128)?;
    let id = text(&fields, 1)?;
    let md5 = codec::blob(&fields, 2)?.unwrap_or_default();
    check(
        !id.is_empty() && id.len() <= 1024 && md5.len() == 16,
        "VIDEO_METADATA_MISSING",
    )?;
    let name = text(&fields, 3)?;
    let size = scalar(&fields, 6)?;
    let md5 = hex::encode(md5);
    Ok(Resource {
        id,
        kind: "video".into(),
        name,
        size,
        md5,
        sha1: String::new(),
        index: vec![],
        info: raw.to_vec(),
        group,
        url: String::new(),
        file: None,
        peer: group,
    })
}
/// Keep the server's index bytes, including unknown fields, for subsequent URL refreshes.
pub fn resource(info: &[u8], business: u32, group: Option<u32>) -> Result<Resource> {
    let kind = match business {
        10 | 20 => "image",
        11 | 21 => "video",
        12 | 22 => "record",
        _ => {
            return Err(Error {
                code: "MEDIA_KIND_UNSUPPORTED",
            });
        }
    };
    let f = codec::decode(info, 1024)?;
    let bodies = rows(&f, 1)?;
    let body = bodies.first().ok_or(Error {
        code: "MEDIA_INDEX_MISSING",
    })?;
    let raw = codec::blob(body, 1)?.ok_or(Error {
        code: "MEDIA_INDEX_MISSING",
    })?;
    let index = codec::decode(raw, 128)?;
    let file = nested(&index, 1)?;
    let id = text(&index, 2)?;
    check(!id.is_empty() && id.len() <= 1024, "MEDIA_UUID_MISSING")?;
    let md5 = text(&file, 2)?;
    let sha1 = text(&file, 3)?;
    check(
        md5.len() == 32
            && md5.bytes().all(|c| c.is_ascii_hexdigit())
            && sha1.len() == 40
            && sha1.bytes().all(|c| c.is_ascii_hexdigit()),
        "MEDIA_HASH_INVALID",
    )?;
    Ok(Resource {
        id,
        kind: kind.into(),
        name: text(&file, 4)?,
        size: scalar(&file, 1)?,
        md5,
        sha1,
        index: raw.to_vec(),
        info: info.to_vec(),
        group,
        url: String::new(),
        file: None,
        peer: group,
    })
}
pub fn download_request(resource: &Resource, own_uid: &str) -> Result<(u32, Vec<u8>)> {
    let index = &resource.index;
    check(!index.is_empty(), "MEDIA_INDEX_MISSING")?;
    let (command, business, request_id, request_type) = match resource.kind.as_str() {
        "image" => (
            if resource.group.is_some() {
                0x11c4
            } else {
                0x11c5
            },
            1,
            1,
            2,
        ),
        "record" => (
            if resource.group.is_some() {
                0x126e
            } else {
                0x126d
            },
            3,
            4,
            1,
        ),
        "video" => (
            if resource.group.is_some() {
                0x11ea
            } else {
                0x11e9
            },
            2,
            1,
            2,
        ),
        _ => {
            return Err(Error {
                code: "MEDIA_KIND_UNSUPPORTED",
            });
        }
    };
    let scene = [
        u(101, request_type),
        u(102, business),
        u(200, if resource.group.is_some() { 2 } else { 1 }),
        resource.group.map_or_else(
            || b(201, [u(1, 2), b(2, own_uid)].concat()),
            |g| b(202, u(1, g.into())),
        ),
    ]
    .concat();
    Ok((
        command,
        [
            b(
                1,
                [
                    b(1, [u(1, request_id), u(2, 200)].concat()),
                    b(2, scene),
                    b(3, u(1, 2)),
                ]
                .concat(),
            ),
            b(
                3,
                [b(1, index), b(2, b(2, [u(1, 0), u(2, 0)].concat()))].concat(),
            ),
        ]
        .concat(),
    ))
}
pub fn download_response(fields: &[Field]) -> Result<String> {
    success(&nested(fields, 1)?, 2)?;
    let download = nested(fields, 3)?;
    let info = nested(&download, 3)?;
    let domain = text(&info, 1)?;
    let path = text(&info, 2)?;
    let key = text(&download, 1)?;
    check(
        !domain.is_empty()
            && domain
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
            && path.starts_with('/')
            && !path.contains(['\r', '\n'])
            && !key.contains(['\r', '\n']),
        "MEDIA_URL_INVALID",
    )?;
    let port = scalar(&info, 3)?;
    check(port <= 65535, "MEDIA_URL_INVALID")?;
    Ok(format!(
        "https://{domain}{}{path}{key}",
        if port == 0 || port == 443 {
            String::new()
        } else {
            format!(":{port}")
        }
    ))
}
pub struct Image {
    pub size: u32,
    pub md5: Vec<u8>,
    pub sha1: Vec<u8>,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub format: u32,
}
pub fn image(data: &[u8]) -> Result<Image> {
    check(
        !data.is_empty() && data.len() <= 8 * 1024 * 1024,
        "MEDIA_SIZE_LIMIT",
    )?;
    let (width, height, format, ext) =
        if data.starts_with(b"\x89PNG\r\n\x1a\n") && data.len() >= 24 && &data[12..16] == b"IHDR" {
            (
                u32::from_be_bytes(data[16..20].try_into().unwrap()),
                u32::from_be_bytes(data[20..24].try_into().unwrap()),
                1001,
                "png",
            )
        } else if (data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")) && data.len() >= 10 {
            (
                u16::from_le_bytes(data[6..8].try_into().unwrap()).into(),
                u16::from_le_bytes(data[8..10].try_into().unwrap()).into(),
                2000,
                "gif",
            )
        } else if data.starts_with(&[255, 216]) {
            let mut pos = 2;
            let mut dim = None;
            while pos + 4 <= data.len() {
                check(data[pos] == 255, "IMAGE_FORMAT")?;
                while pos < data.len() && data[pos] == 255 {
                    pos += 1;
                }
                check(pos + 3 <= data.len(), "IMAGE_FORMAT")?;
                let marker = data[pos];
                pos += 1;
                if marker == 0xda || marker == 0xd9 {
                    break;
                }
                let len = u16::from_be_bytes(data[pos..pos + 2].try_into().unwrap()) as usize;
                check(len >= 2 && pos + len <= data.len(), "IMAGE_FORMAT")?;
                if matches!(marker,0xc0..=0xc3|0xc5..=0xc7|0xc9..=0xcb|0xcd..=0xcf) {
                    check(len >= 7, "IMAGE_FORMAT")?;
                    dim = Some((
                        u16::from_be_bytes(data[pos + 5..pos + 7].try_into().unwrap()).into(),
                        u16::from_be_bytes(data[pos + 3..pos + 5].try_into().unwrap()).into(),
                        1000,
                        "jpg",
                    ));
                    break;
                }
                pos += len;
            }
            dim.ok_or(Error {
                code: "IMAGE_FORMAT",
            })?
        } else if let Some(metadata) = image_metadata::extended(data)? {
            metadata
        } else {
            return Err(Error {
                code: "IMAGE_FORMAT_UNSUPPORTED",
            });
        };
    check(
        width > 0 && height > 0 && width <= 65535 && height <= 65535,
        "IMAGE_DIMENSIONS",
    )?;
    let md5 = Md5::digest(data).to_vec();
    let sha1 = sha1::Sha1::digest(data).to_vec();
    Ok(Image {
        size: data.len() as u32,
        name: format!("{}.{}", hex::encode(&md5), ext),
        md5,
        sha1,
        width,
        height,
        format,
    })
}
pub fn picture(group: bool, subtype: u32, summary: &str) -> Vec<u8> {
    [
        u(1, subtype.into()),
        b(2, summary),
        if group {
            b(12, [u(1, subtype.into()), b(9, summary)].concat())
        } else {
            b(11, [u(1, subtype.into()), b(8, summary)].concat())
        },
    ]
    .concat()
}
pub fn temporary_request(body: &[u8], group: u32, uid: &str) -> Result<Vec<u8>> {
    let mut fields = codec::decode(body, 1024)?;
    let mut head = nested(&fields, 1)?;
    let mut scene = nested(&head, 2)?;
    let mut c2c = nested(&scene, 201)?;
    check(
        scalar(&scene, 200)? == 1 && text(&c2c, 2)? == uid && group > 0,
        "MEDIA_TEMP_CONTEXT",
    )?;
    c2c.retain(|f| f.number != 3);
    let routing = b(3, [u(3, group.into()), b(4, uid)].concat());
    scene.retain(|f| f.number != 201);
    let scene = [
        encode(&scene),
        b(201, [encode(&c2c), b(3, routing)].concat()),
    ]
    .concat();
    head.retain(|f| f.number != 2);
    let head = [encode(&head), b(2, scene)].concat();
    fields.retain(|f| f.number != 1);
    Ok([b(1, head), encode(&fields)].concat())
}
pub fn image_request(img: &Image, group: Option<u32>, uid: &str, pic: &[u8]) -> Result<Vec<u8>> {
    let file = [
        u(1, img.size.into()),
        b(2, hex::encode(&img.md5)),
        b(3, hex::encode(&img.sha1)),
        b(4, &img.name),
        b(5, [u(1, 1), u(2, img.format.into())].concat()),
        u(6, img.width.into()),
        u(7, img.height.into()),
        u(8, 0),
        u(9, 1),
    ]
    .concat();
    let ext = [
        b(1, pic),
        b(2, b(3, [])),
        b(3, [b(11, []), b(12, []), b(13, [])].concat()),
    ]
    .concat();
    let scene = [
        u(101, 2),
        u(102, 1),
        u(200, if group.is_some() { 2 } else { 1 }),
        if let Some(g) = group {
            b(202, u(1, g.into()))
        } else {
            b(201, [u(1, 2), b(2, uid)].concat())
        },
    ]
    .concat();
    Ok([
        b(
            1,
            [
                b(1, [u(1, 1), u(2, 100)].concat()),
                b(2, scene),
                b(3, u(1, 2)),
            ]
            .concat(),
        ),
        b(
            2,
            [
                b(1, [b(1, file), u(2, 0)].concat()),
                u(2, 1),
                u(3, 0),
                u(4, u64::from_be_bytes(crate::random()?) & i64::MAX as u64),
                u(5, if group.is_some() { 2 } else { 1 }),
                b(6, ext),
                u(7, 0),
                u(8, 0),
            ]
            .concat(),
        ),
    ]
    .concat())
}
pub fn voice(data: &[u8], duration: u32) -> Result<Image> {
    check(
        !data.is_empty() && data.len() <= 8 * 1024 * 1024 && duration > 0 && duration <= 600,
        "MEDIA_ARGUMENTS",
    )?;
    let md5 = Md5::digest(data).to_vec();
    Ok(Image {
        size: data.len() as u32,
        sha1: sha1::Sha1::digest(data).to_vec(),
        name: format!("{}.amr", hex::encode(&md5)),
        md5,
        width: 0,
        height: 0,
        format: 1,
    })
}
pub struct VideoHash {
    state: [u32; 5],
    tail: Vec<u8>,
    length: usize,
    blocks: Vec<Vec<u8>>,
}
impl Default for VideoHash {
    fn default() -> Self {
        Self {
            state: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0],
            tail: vec![],
            length: 0,
            blocks: vec![],
        }
    }
}
impl VideoHash {
    pub fn update(&mut self, data: &[u8]) {
        self.tail.extend_from_slice(data);
        let length = self.tail.len() / 64 * 64;
        for bytes in self.tail[..length].as_chunks::<64>().0 {
            let block: [u8; 64] = *bytes;
            sha1::compress(&mut self.state, &[block.into()]);
            self.length += 64;
            if self.length.is_multiple_of(1024 * 1024) {
                self.blocks
                    .push(self.state.iter().flat_map(|n| n.to_le_bytes()).collect());
            }
        }
        self.tail.drain(..length);
    }
    pub fn finish(mut self, sha1: &[u8]) -> Vec<Vec<u8>> {
        self.blocks.push(sha1.to_vec());
        self.blocks
    }
    /// Flash uses one state per slice, with a finalized digest in the last slot.
    pub fn finish_slices(mut self, sha1: &[u8]) -> Vec<Vec<u8>> {
        if self.tail.is_empty() && self.length.is_multiple_of(1024 * 1024) && self.length > 0 {
            self.blocks.pop();
        }
        self.blocks.push(sha1.to_vec());
        self.blocks
    }
}
pub fn video_request(
    video: &Image,
    thumb: &Image,
    duration: u32,
    group: Option<u32>,
    uid: &str,
) -> Result<Vec<u8>> {
    check(
        video.width > 0 && video.height > 0 && duration > 0,
        "VIDEO_METADATA_MISSING",
    )?;
    let file = |image: &Image, video_file: bool| {
        [
            u(1, image.size.into()),
            b(2, hex::encode(&image.md5)),
            b(3, hex::encode(&image.sha1)),
            b(4, if video_file { "video.mp4" } else { &image.name }),
            b(
                5,
                [
                    u(1, if video_file { 2 } else { 1 }),
                    u(2, if video_file { 0 } else { image.format.into() }),
                    u(3, 0),
                    u(4, 0),
                ]
                .concat(),
            ),
            u(
                6,
                if video_file && group.is_none() {
                    0
                } else {
                    image.width.into()
                },
            ),
            u(
                7,
                if video_file && group.is_none() {
                    0
                } else {
                    image.height.into()
                },
            ),
            u(8, if video_file { duration.into() } else { 0 }),
            u(9, 0),
        ]
        .concat()
    };
    let scene = [
        u(101, 2),
        u(102, 2),
        u(200, if group.is_some() { 2 } else { 1 }),
        group.map_or_else(
            || b(201, [u(1, 2), b(2, uid)].concat()),
            |g| b(202, u(1, g.into())),
        ),
    ]
    .concat();
    Ok([
        b(
            1,
            [
                b(1, [u(1, 3), u(2, 100)].concat()),
                b(2, scene),
                b(3, u(1, 2)),
            ]
            .concat(),
        ),
        b(
            2,
            [
                b(1, [b(1, file(video, true)), u(2, 0)].concat()),
                b(1, [b(1, file(thumb, false)), u(2, 100)].concat()),
                u(2, 1),
                u(3, 0),
                u(4, u64::from_be_bytes(crate::random()?) & i64::MAX as u64),
                u(5, 2),
                b(
                    6,
                    [
                        b(1, [u(1, 0), b(2, "[视频]")].concat()),
                        b(2, b(3, [0x80, 1, 0])),
                        b(3, [b(11, []), b(12, []), b(13, [])].concat()),
                    ]
                    .concat(),
                ),
                u(7, 0),
                u(8, 0),
            ]
            .concat(),
        ),
    ]
    .concat())
}
pub fn video_response(
    fields: &[Field],
    video: &Image,
    thumb: &Image,
    hashes: &[Vec<u8>],
    group: bool,
) -> Result<[Upload; 2]> {
    if codec::blob(fields, 1)?.is_some() {
        success(&nested(fields, 1)?, 2)?;
    }
    let upload = nested(fields, 2)?;
    let info = nested(&upload, 6)?;
    let bodies = rows(&info, 1)?;
    check(bodies.len() == 2, "MEDIA_IDENTITY_MISMATCH")?;
    let subs = rows(&upload, 10)?;
    check(subs.len() <= 1, "MEDIA_SUBFILES_INVALID")?;
    let mut out = Vec::new();
    for (i, file) in [video, thumb].into_iter().enumerate() {
        let (key, network) = if i == 0 {
            (text(&upload, 1)?, rows(&upload, 3)?)
        } else if let Some(sub) = subs.first() {
            check(scalar(sub, 1)? == 100, "MEDIA_SUBFILES_INVALID")?;
            (text(sub, 2)?, rows(sub, 4)?)
        } else {
            (String::new(), vec![])
        };
        let selected = [
            b(1, key),
            network
                .iter()
                .map(|n| b(3, encode(n)))
                .collect::<Vec<_>>()
                .concat(),
            b(6, b(1, encode(&bodies[i]))),
        ]
        .concat();
        let mut part = image_response(&codec::decode(&b(2, selected), 1024)?, file, &[], group)?;
        let mut extend = codec::decode(&part.extend, 1024)?;
        extend.retain(|f| f.number != 6 && f.number != 11);
        part.extend = [
            encode(&extend),
            bodies
                .iter()
                .map(|v| b(6, encode(v)))
                .collect::<Vec<_>>()
                .concat(),
            b(
                11,
                if i == 0 {
                    hashes.iter().map(|h| b(1, h)).collect::<Vec<_>>().concat()
                } else {
                    b(1, &file.sha1)
                },
            ),
        ]
        .concat();
        part.info = codec::blob(&upload, 6)?.unwrap().to_vec();
        out.push(part);
    }
    Ok(out.try_into().ok().unwrap())
}
pub fn voice_request(img: &Image, duration: u32, group: Option<u32>, uid: &str) -> Result<Vec<u8>> {
    let file = [
        u(1, img.size.into()),
        b(2, hex::encode(&img.md5)),
        b(3, hex::encode(&img.sha1)),
        b(4, &img.name),
        b(5, [u(1, 3), u(2, 0), u(3, 0), u(4, 1)].concat()),
        u(6, 0),
        u(7, 0),
        u(8, duration.into()),
        u(9, 0),
    ]
    .concat();
    let scene = [
        u(101, 2),
        u(102, 3),
        u(200, if group.is_some() { 2 } else { 1 }),
        group.map_or_else(
            || b(201, [u(1, 2), b(2, uid)].concat()),
            |g| b(202, u(1, g.into())),
        ),
    ]
    .concat();
    let ext = [
        b(1, b(2, "[语音]")),
        b(2, b(3, [])),
        b(3, [b(11, [8, 0, 56, 0]), b(12, [])].concat()),
    ]
    .concat();
    Ok([
        b(
            1,
            [
                b(
                    1,
                    [u(1, if group.is_some() { 1 } else { 4 }), u(2, 100)].concat(),
                ),
                b(2, scene),
                b(3, u(1, 2)),
            ]
            .concat(),
        ),
        b(
            2,
            [
                b(1, [b(1, file), u(2, 0)].concat()),
                u(2, 1),
                u(3, 0),
                u(4, u64::from_be_bytes(crate::random()?) & i64::MAX as u64),
                u(5, if group.is_some() { 2 } else { 1 }),
                b(6, ext),
                u(7, 0),
                u(8, 0),
            ]
            .concat(),
        ),
    ]
    .concat())
}
pub struct Upload {
    pub key: String,
    pub info: Vec<u8>,
    pub extend: Vec<u8>,
    pub url: String,
    pub compatibility: Vec<u8>,
}
fn ip(n: u32) -> String {
    std::net::Ipv4Addr::from(n.to_le_bytes()).to_string()
}
fn encode(fields: &[Field]) -> Vec<u8> {
    fields
        .iter()
        .flat_map(|f| match &f.value {
            Value::UInt(n) => u(f.number, *n),
            Value::Bytes(v) => b(f.number, v),
            Value::Fixed32(v) => {
                [codec::varint((u64::from(f.number) << 3) | 5), v.to_vec()].concat()
            }
            Value::Fixed64(v) => {
                [codec::varint((u64::from(f.number) << 3) | 1), v.to_vec()].concat()
            }
        })
        .collect()
}
pub fn image_response(f: &[Field], image: &Image, pic: &[u8], group: bool) -> Result<Upload> {
    if codec::blob(f, 1)?.is_some() {
        success(&nested(f, 1)?, 2)?;
    }
    let upload = nested(f, 2)?;
    let info = nested(&upload, 6)?;
    let bodies = rows(&info, 1)?;
    check(bodies.len() == 1, "MEDIA_IDENTITY_MISMATCH")?;
    let index = nested(&bodies[0], 1)?;
    let file = nested(&index, 1)?;
    check(
        scalar(&file, 1)? == u64::from(image.size)
            && text(&file, 2)?.eq_ignore_ascii_case(&hex::encode(&image.md5))
            && text(&file, 3)?.eq_ignore_ascii_case(&hex::encode(&image.sha1)),
        "MEDIA_IDENTITY_MISMATCH",
    )?;
    let uuid = text(&index, 2)?;
    check(!uuid.is_empty(), "MEDIA_UUID_MISSING")?;
    let key = text(&upload, 1)?;
    let network = rows(&upload, 3)?
        .iter()
        .map(|r| {
            let port = scalar(r, 2)?;
            let addr = u32::try_from(scalar(r, 1)?).map_err(|_| Error {
                code: "MEDIA_SERVER_INVALID",
            })?;
            check(
                addr != 0 && port > 0 && port <= 65535,
                "MEDIA_SERVER_INVALID",
            )?;
            Ok(b(
                1,
                [b(1, [u(1, 1), b(2, ip(addr))].concat()), u(2, port)].concat(),
            ))
        })
        .collect::<Result<Vec<_>>>()?
        .concat();
    let body = encode(&bodies[0]);
    let extend = [
        b(1, &uuid),
        b(2, &key),
        b(5, network),
        b(6, &body),
        u(10, 1024 * 1024),
        b(11, b(1, &image.sha1)),
    ]
    .concat();
    let picture = codec::blob(&bodies[0], 2)?
        .map(|b| codec::decode(b, 128))
        .transpose()?
        .unwrap_or_default();
    let path = text(&picture, 1)?;
    let domain = text(&picture, 3)?;
    check(
        (domain.is_empty() && path.is_empty())
            || (!domain.is_empty()
                && domain
                    .bytes()
                    .all(|v| v.is_ascii_alphanumeric() || b".-".contains(&v))
                && path.starts_with('/')
                && !path.contains(['\r', '\n'])),
        "MEDIA_URL_MISSING",
    )?;
    let ext = codec::blob(&picture, 2)?
        .map(|b| codec::decode(b, 64))
        .transpose()?
        .unwrap_or_default();
    let query = text(&ext, 1)?;
    let url = if domain.is_empty() {
        let encoded = uuid
            .bytes()
            .map(|v| {
                if v.is_ascii_alphanumeric() || b"-._~".contains(&v) {
                    (v as char).to_string()
                } else {
                    format!("%{v:02X}")
                }
            })
            .collect::<String>();
        format!(
            "https://multimedia.nt.qq.com.cn/download?appid={}&fileid={encoded}",
            if group { 1407 } else { 1406 }
        )
    } else {
        format!(
            "https://{domain}{path}{}",
            if query.is_empty() {
                String::new()
            } else if query.starts_with(['?', '&']) {
                query
            } else {
                format!("?{query}")
            }
        )
    };
    let mut ext = codec::blob(&info, 2)?
        .map(|b| codec::decode(b, 128))
        .transpose()?
        .unwrap_or_default();
    ext.retain(|f| f.number != 1);
    let info = if pic.is_empty() {
        codec::blob(&upload, 6)?
            .ok_or(Error {
                code: "MEDIA_INDEX_MISSING",
            })?
            .to_vec()
    } else {
        [b(1, body), b(2, [b(1, pic), encode(&ext)].concat())].concat()
    };
    Ok(Upload {
        key,
        info,
        extend,
        url,
        compatibility: codec::blob(&upload, 8)?.unwrap_or_default().to_vec(),
    })
}
pub fn session_request() -> Vec<u8> {
    b(
        0x501,
        [
            u(1, 0),
            u(2, 0),
            u(3, 16),
            u(4, 1),
            u(6, 3),
            u(7, 1),
            u(7, 5),
            u(7, 10),
            u(7, 21),
            u(9, 2),
            u(10, 9),
            u(11, 8),
            b(15, "1.0.1"),
        ]
        .concat(),
    )
}
pub struct Session {
    pub ticket: Vec<u8>,
    pub servers: Vec<(String, u16)>,
}
pub fn session_response(data: &[u8]) -> Result<Session> {
    let f = nested(&codec::decode(data, 128)?, 0x501)?;
    let ticket = codec::blob(&f, 1)?
        .filter(|t| !t.is_empty())
        .ok_or(Error {
            code: "HIGHWAY_TICKET_MISSING",
        })?
        .to_vec();
    let mut servers = Vec::new();
    for info in rows(&f, 3)? {
        if scalar(&info, 1)? != 1 {
            continue;
        }
        for addr in rows(&info, 2)? {
            let n = match codec::unique(&addr, 2)? {
                Some(Value::Fixed32(b)) => u32::from_le_bytes(*b),
                _ => {
                    return Err(Error {
                        code: "HIGHWAY_SERVER_INVALID",
                    });
                }
            };
            let port = scalar(&addr, 3)?;
            check(
                n != 0 && port > 0 && port <= 65535,
                "HIGHWAY_SERVER_INVALID",
            )?;
            servers.push((ip(n), port as u16));
        }
    }
    check(
        !servers.is_empty() && servers.len() <= 64,
        "HIGHWAY_SERVER_MISSING",
    )?;
    Ok(Session { ticket, servers })
}
pub struct FrameContext<'a> {
    pub uin: &'a str,
    pub command: u32,
    pub image: &'a Image,
    pub ticket: &'a [u8],
    pub extend: &'a [u8],
}
pub fn frame(context: &FrameContext<'_>, seq: u32, offset: usize, chunk: &[u8]) -> Vec<u8> {
    let FrameContext {
        uin,
        command: cmd,
        image,
        ticket,
        extend,
    } = context;
    let head = [
        b(
            1,
            [
                u(1, 1),
                b(2, uin),
                b(3, "PicUp.DataUp"),
                u(4, seq.into()),
                u(5, 0),
                u(6, 1600001604),
                u(7, 16),
                u(8, (*cmd).into()),
            ]
            .concat(),
        ),
        b(
            2,
            [
                u(1, 0),
                u(2, image.size.into()),
                u(3, offset as u64),
                u(4, chunk.len() as u64),
                u(5, 0),
                b(6, ticket),
                u(7, 0),
                b(8, Md5::digest(chunk)),
                b(9, &image.md5),
            ]
            .concat(),
        ),
        b(3, extend),
        u(4, 0),
        b(5, [u(1, 8), u(3, 1600001604)].concat()),
    ]
    .concat();
    let mut frame = Vec::with_capacity(head.len() + chunk.len() + 10);
    frame.push(0x28);
    frame.extend_from_slice(&(head.len() as u32).to_be_bytes());
    frame.extend_from_slice(&(chunk.len() as u32).to_be_bytes());
    frame.extend_from_slice(&head);
    frame.extend_from_slice(chunk);
    frame.push(0x29);
    frame
}
pub fn acknowledgment(data: &[u8], size: u32, offset: usize, len: usize, seq: u32) -> Result<()> {
    check(
        data.len() >= 10 && data[0] == 0x28 && data[data.len() - 1] == 0x29,
        "HIGHWAY_FRAME_INVALID",
    )?;
    let head = u32::from_be_bytes(data[1..5].try_into().unwrap()) as usize;
    let body = u32::from_be_bytes(data[5..9].try_into().unwrap()) as usize;
    check(head + body + 10 == data.len(), "HIGHWAY_FRAME_INVALID")?;
    let f = codec::decode(&data[9..9 + head], 128)?;
    success(&f, 3)?;
    let seg = nested(&f, 2)?;
    success(&seg, 5)?;
    for (tag, value) in [(2, u64::from(size)), (3, offset as u64), (4, len as u64)] {
        check(
            codec::scalar(&seg, tag)?.is_none_or(|v| v == value),
            "HIGHWAY_ACK_MISMATCH",
        )?;
    }
    if codec::blob(&f, 1)?.is_some() {
        check(
            codec::scalar(&nested(&f, 1)?, 4)?.is_none_or(|v| v == u64::from(seq)),
            "HIGHWAY_ACK_MISMATCH",
        )?;
    }
    Ok(())
}
