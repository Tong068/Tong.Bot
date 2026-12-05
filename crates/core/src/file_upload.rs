//! File preflight and Highway envelopes. Upload and chat publication are separate writes.
use crate::{
    Error, Result, check,
    codec::{self, Field, bytes as b, uint as u},
    media::Image,
    message_actions::{nested, rows, scalar, success, text},
};
pub const HEAD_MD5_BYTES: usize = 0x98a000;
pub fn group_request(file: &Image, group: u32, folder: &str, bus: u32) -> Vec<u8> {
    b(
        1,
        [
            u(1, group.into()),
            u(2, 4),
            u(3, bus.into()),
            u(4, 6),
            b(5, folder),
            b(6, &file.name),
            b(7, format!("/{}", file.name)),
            u(8, file.size.into()),
            b(9, &file.sha1),
            b(10, []),
            b(11, &file.md5),
            u(15, 1),
        ]
        .concat(),
    )
}
pub fn private_request(file: &Image, sender: &str, receiver: &str, head_md5: &[u8]) -> Vec<u8> {
    [
        u(1, 1700),
        u(2, 0),
        b(
            19,
            [
                b(10, sender),
                b(20, receiver),
                u(30, file.size.into()),
                b(40, &file.name),
                b(50, head_md5),
                b(60, &file.sha1),
                b(70, "/"),
                b(110, &file.md5),
                b(120, []),
            ]
            .concat(),
        ),
        u(101, 3),
        u(102, 1),
        u(200, 1),
    ]
    .concat()
}
pub struct Negotiation {
    pub id: String,
    pub hash: String,
    pub bus: u32,
    pub exists: bool,
    pub host: String,
    pub port: u16,
    pub key: Vec<u8>,
    pub check: Vec<u8>,
}
pub fn group_response(f: &[Field], requested_bus: u32) -> Result<Negotiation> {
    let f = nested(f, 1)?;
    success(&f, 1)?;
    let bus = scalar(&f, 6)?;
    let bus = if bus == 0 {
        requested_bus
    } else {
        u32::try_from(bus).map_err(|_| Error {
            code: "FILE_STORAGE_INVALID",
        })?
    };
    check(matches!(bus, 102 | 104), "FILE_STORAGE_INVALID")?;
    let host = text(&f, 4)?;
    let n = Negotiation {
        id: text(&f, 7)?,
        hash: String::new(),
        bus,
        exists: scalar(&f, 10)? != 0,
        host: if host.is_empty() { text(&f, 5)? } else { host },
        port: u16::try_from(scalar(&f, 14)?).map_err(|_| Error {
            code: "FILE_SERVER_INVALID",
        })?,
        key: codec::blob(&f, 9)?.unwrap_or_default().to_vec(),
        check: codec::blob(&f, 8)?.unwrap_or_default().to_vec(),
    };
    validate(&n)?;
    Ok(n)
}
pub fn private_response(f: &[Field]) -> Result<Negotiation> {
    let f = nested(f, 19)?;
    success(&f, 10)?;
    let mut host = String::new();
    let mut port = scalar(&f, 80)?;
    for ip in rows(&f, 210)? {
        let n = scalar(&ip, 3)? as u32;
        let p = scalar(&ip, 4)?;
        if n != 0 && p > 0 && p <= 65535 {
            host = std::net::Ipv4Addr::from(n.to_le_bytes()).to_string();
            port = p;
            break;
        }
    }
    if host.is_empty() {
        for tag in [60, 70, 150, 160] {
            let s = text(&f, tag)?;
            if !s.is_empty() {
                host = s;
                if tag == 150 {
                    port = scalar(&f, 140)?;
                }
                break;
            }
        }
    }
    let key = codec::blob(&f, 220)?
        .filter(|v| !v.is_empty())
        .or(codec::blob(&f, 100)?)
        .unwrap_or_default()
        .to_vec();
    let n = Negotiation {
        id: text(&f, 90)?,
        hash: text(&f, 200)?,
        bus: 0,
        exists: scalar(&f, 110)? != 0,
        host,
        port: u16::try_from(port).map_err(|_| Error {
            code: "FILE_SERVER_INVALID",
        })?,
        key,
        check: Vec::new(),
    };
    validate(&n)?;
    Ok(n)
}
fn validate(n: &Negotiation) -> Result<()> {
    check(!n.id.is_empty() && n.id.len() <= 1024, "FILE_ID_MISSING")?;
    if !n.exists {
        check(
            !n.host.is_empty()
                && n.host
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c))
                && n.port > 0
                && !n.key.is_empty(),
            "FILE_SERVER_INVALID",
        )?;
    }
    Ok(())
}
pub fn extend(file: &Image, n: &Negotiation, sender: u32, group: Option<u32>) -> Vec<u8> {
    let business = [
        group.map_or_else(Vec::new, |_| u(1, n.bus.into())),
        u(100, sender.into()),
        u(200, group.unwrap_or(0).into()),
        u(400, group.unwrap_or(0).into()),
    ]
    .concat();
    [
        u(1, 100),
        u(2, 1),
        if group.is_none() { u(3, 0) } else { vec![] },
        b(
            100,
            [
                b(100, business),
                b(
                    200,
                    [
                        u(100, file.size.into()),
                        b(200, &file.md5),
                        b(
                            300,
                            if group.is_some() {
                                &n.check
                            } else {
                                &file.sha1
                            },
                        ),
                        b(400, &file.md5),
                        b(600, &n.id),
                        b(700, &n.key),
                    ]
                    .concat(),
                ),
                b(
                    300,
                    [
                        u(100, 3),
                        b(200, "100"),
                        u(300, 3),
                        b(400, "1.1.1"),
                        u(600, 4),
                    ]
                    .concat(),
                ),
                b(400, b(100, &file.name)),
                b(
                    500,
                    b(
                        200,
                        [b(1, [u(1, 1), b(2, &n.host)].concat()), u(2, n.port.into())].concat(),
                    ),
                ),
            ]
            .concat(),
        ),
        u(200, if group.is_some() { 0 } else { 1 }),
    ]
    .concat()
}
pub fn publish(group: u32, n: &Negotiation) -> Result<Vec<u8>> {
    publish_file(group, &n.id, n.bus)
}
pub fn publish_file(group: u32, id: &str, bus: u32) -> Result<Vec<u8>> {
    check(
        group != 0 && !id.is_empty() && id.len() <= 1024 && matches!(bus, 102 | 104),
        "FILE_PUBLICATION_ARGUMENTS",
    )?;
    Ok(b(
        5,
        [
            u(1, group.into()),
            u(2, 2),
            b(
                3,
                [
                    u(1, bus.into()),
                    b(2, id),
                    u(3, u32::from_be_bytes(crate::random()?) as u64 & 0x7fffffff),
                    u(5, 1),
                ]
                .concat(),
            ),
        ]
        .concat(),
    ))
}
pub fn finalize(sender: &str, receiver: &str, n: &Negotiation) -> Vec<u8> {
    [
        u(1, 800),
        u(2, 0),
        b(
            10,
            [b(10, sender), b(20, receiver), b(30, &n.id), b(40, &n.hash)].concat(),
        ),
        u(101, 3),
        u(102, 1),
        u(200, 1),
    ]
    .concat()
}
pub fn private_extra(
    file: &Image,
    n: &Negotiation,
    sender: &str,
    receiver: &str,
    finalized: &[Field],
) -> Result<Vec<u8>> {
    let f = nested(finalized, 10)?;
    success(&f, 10)?;
    let meta = codec::decode(codec::blob(&f, 30)?.unwrap_or_default(), 128)?;
    let now = crate::clock_micros()? / 1_000_000;
    Ok([
        b(
            1,
            [
                u(1, 0),
                b(3, &n.id),
                b(4, &file.md5),
                b(5, &file.name),
                u(6, file.size.into()),
                u(9, 1),
                u(50, 0),
                u(55, now + 7 * 86400),
                b(57, &n.hash),
            ]
            .concat(),
        ),
        b(
            6,
            b(
                2,
                [
                    u(1, scalar(&meta, 110)?),
                    b(4, &n.id),
                    b(5, &file.name),
                    u(6, scalar(&meta, 3)?),
                    b(7, codec::blob(&meta, 101)?.unwrap_or_default()),
                    b(8, codec::blob(&meta, 100)?.unwrap_or_default()),
                    u(9, scalar(&meta, 130)?),
                    b(14, &n.hash),
                    b(15, sender),
                    b(16, receiver),
                ]
                .concat(),
            ),
        ),
    ]
    .concat())
}
pub fn group_forward(file: &crate::media::Resource) -> Result<Vec<u8>> {
    let storage = file.file.as_ref().ok_or(Error {
        code: "FILE_METADATA_MISSING",
    })?;
    let raw = [
        u(1, 6),
        b(2, &file.name),
        b(3, []),
        b(
            7,
            b(
                2,
                [
                    u(1, storage.bus.into()),
                    b(2, &file.id),
                    u(3, file.size),
                    b(4, &file.name),
                    u(5, 0),
                    b(
                        6,
                        hex::decode(&file.sha1).map_err(|_| Error {
                            code: "FILE_HASH_INVALID",
                        })?,
                    ),
                    b(7, []),
                    b(
                        8,
                        hex::decode(&file.md5).map_err(|_| Error {
                            code: "FILE_HASH_INVALID",
                        })?,
                    ),
                ]
                .concat(),
            ),
        ),
    ]
    .concat();
    check(raw.len() <= 65535, "FILE_METADATA_LIMIT")?;
    Ok(b(
        5,
        [
            u(1, 24),
            b(
                2,
                [vec![1], (raw.len() as u16).to_be_bytes().to_vec(), raw].concat(),
            ),
        ]
        .concat(),
    ))
}
