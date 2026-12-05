//! Legacy PTT metadata and download negotiation, verified against wrapper 54395.
//! This protocol is distinct from NTV2; a legacy key is not an NTV2 file index.
use super::*;

pub struct Metadata {
    pub uuid: Vec<u8>,
    pub file_id: u32,
    pub duration: Option<u64>,
    pub format: Option<u64>,
}
pub fn metadata(raw: &[u8], group: bool) -> Result<Metadata> {
    let f = codec::decode(raw, 128)?;
    let uuid = codec::blob(&f, if group { 18 } else { 3 })?.unwrap_or_default();
    check(
        !uuid.is_empty() && uuid.len() <= 1024,
        "PTT_METADATA_MISSING",
    )?;
    let mut duration = codec::scalar(&f, 19)?;
    let mut format = codec::scalar(&f, 29)?;
    if !group && (duration.is_none() || format.is_none()) {
        let reserve = codec::blob(&f, 7)?.unwrap_or_default();
        if !reserve.is_empty() && reserve[0] != 0 {
            let mut reader = codec::Reader::new(&reserve[1..]);
            let mut seen = std::collections::HashSet::new();
            while reader.remaining() > 0 {
                let tag = reader.u8()?;
                let length = reader.u16()? as usize;
                check(length <= 1024 && seen.insert(tag), "PTT_RESERVE_INVALID")?;
                let bytes = reader.bytes(length)?;
                if matches!(tag, 8 | 9) {
                    check(bytes.len() == 4, "PTT_RESERVE_INVALID")?;
                    let value = u32::from_be_bytes(bytes.try_into().unwrap()).into();
                    if tag == 8 {
                        format = format.or(Some(value));
                    } else {
                        duration = duration.or(Some(value));
                    }
                }
            }
        }
    }
    Ok(Metadata {
        uuid: uuid.to_vec(),
        file_id: scalar(&f, 8)?.try_into().map_err(|_| Error {
            code: "PTT_FILE_ID_INVALID",
        })?,
        duration,
        format,
    })
}
pub fn wire_uuid(resource: &Resource) -> Result<Vec<u8>> {
    if resource.index.is_empty() {
        Ok(metadata(&resource.info, resource.group.is_some())?.uuid)
    } else {
        Ok(resource.id.as_bytes().to_vec())
    }
}
pub fn download_request(resource: &Resource, owner: u32) -> Result<(&'static str, Vec<u8>)> {
    check(
        resource.kind == "record" && resource.index.is_empty() && owner > 0,
        "PTT_METADATA_INVALID",
    )?;
    let m = metadata(&resource.info, resource.group.is_some())?;
    if let Some(group) = resource.group {
        let md5 = hex::decode(&resource.md5).map_err(|_| Error {
            code: "MEDIA_HASH_INVALID",
        })?;
        check(group > 0 && md5.len() == 16, "PTT_METADATA_INVALID")?;
        // 54395: Linux platform 5 maps to download client type 6. Field 11
        // carries the original key, independently of numeric file ID field 3.
        let item = [
            u(1, group.into()),
            u(2, owner.into()),
            u(3, m.file_id.into()),
            b(4, md5),
            u(5, 2),
            u(6, 6),
            u(8, 4),
            b(9, "3.2.35"),
            u(10, 0),
            b(11, m.uuid),
            u(12, 1),
            u(14, 2),
        ]
        .concat();
        Ok((
            "PttStore.GroupPttDown",
            [u(1, 3), u(2, 4), b(6, item)].concat(),
        ))
    } else {
        let reserve = [
            u(1, 3),
            u(2, 0),
            u(90300, 1),
            u(90500, 3),
            u(90600, 1),
            u(90700, 0),
            u(91000, 2),
        ]
        .concat();
        Ok((
            "PttCenterSvr.pb_pttCenter_CMD_REQ_APPLY_DOWNLOAD-1200",
            [
                u(1, 1200),
                u(2, 0),
                b(14, [u(10, owner.into()), b(20, m.uuid), u(30, 2)].concat()),
                u(101, 17),
                u(102, 6),
                b(99999, reserve),
            ]
            .concat(),
        ))
    }
}
fn url(host: &str, port: u64, path: &str, https: bool) -> Result<String> {
    check(
        !host.is_empty()
            && host.len() <= 253
            && (host.parse::<std::net::IpAddr>().is_ok()
                || host
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c)))
            && port > 0
            && port <= 65535
            && !path.is_empty()
            && path.len() <= 8192
            && !path.contains(['\r', '\n', '\0', '#']),
        "MEDIA_URL_INVALID",
    )?;
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.into()
    };
    Ok(format!(
        "{}://{host}:{port}/{}",
        if https { "https" } else { "http" },
        path.trim_start_matches('/')
    ))
}
/// Return only authenticated server-provided addresses. Missing envelopes,
/// mismatched hashes and business errors never become a success with an empty URL.
pub fn download_response(raw: &[u8], resource: &Resource) -> Result<String> {
    let f = codec::decode(raw, 2048)?;
    if resource.group.is_some() {
        check(
            codec::scalar(&f, 2)? == Some(4),
            "PTT_DOWNLOAD_REPLY_MISMATCH",
        )?;
        let items = rows(&f, 6)?;
        check(items.len() == 1, "PTT_DOWNLOAD_REPLY_MISMATCH")?;
        let item = &items[0];
        success(item, 3)?;
        if let Some(hash) = codec::blob(item, 2)?.filter(|v| !v.is_empty()) {
            check(
                hex::encode(hash) == resource.md5.to_ascii_lowercase(),
                "MEDIA_IDENTITY_MISMATCH",
            )?;
        }
        let path = text(item, 9)?;
        let host = text(item, 8)?;
        let ips = codec::repeated_uint(item, 6)?;
        let ports = codec::repeated_uint(item, 7)?;
        check(ips.len() == ports.len(), "PTT_DOWNLOAD_ADDRESS_MISMATCH")?;
        if let Some(port) = ports.first() {
            let host = if host.is_empty() {
                let ip = u32::try_from(ips[0]).map_err(|_| Error {
                    code: "MEDIA_URL_INVALID",
                })?;
                std::net::Ipv4Addr::from(ip.to_le_bytes()).to_string()
            } else {
                host
            };
            return url(&host, *port, &path, scalar(item, 11)? != 0);
        }
        for ip in rows(item, 26)? {
            if let Some(bytes) = codec::blob(&ip, 1)? {
                let addr: [u8; 16] = bytes.try_into().map_err(|_| Error {
                    code: "MEDIA_URL_INVALID",
                })?;
                return url(
                    &std::net::Ipv6Addr::from(addr).to_string(),
                    scalar(&ip, 2)?,
                    &path,
                    scalar(item, 11)? != 0,
                );
            }
        }
        Err(Error {
            code: "PTT_DOWNLOAD_ADDRESS_MISSING",
        })
    } else {
        check(
            codec::blob(&f, 14)?.is_some() && codec::blob(&f, 99999)?.is_some(),
            "PTT_DOWNLOAD_REPLY_MISMATCH",
        )?;
        let item = nested(&f, 14)?;
        success(&item, 10)?;
        validate_url(&text(&nested(&item, 30)?, 50)?)
    }
}
pub(super) fn validate_url(target: &str) -> Result<String> {
    check(
        target.len() <= 16384 && !target.contains(['\r', '\n', '\0', '#']),
        "MEDIA_URL_INVALID",
    )?;
    let rest = target
        .strip_prefix("https://")
        .or_else(|| target.strip_prefix("http://"))
        .ok_or(Error {
            code: "MEDIA_URL_INVALID",
        })?;
    let (authority, path) = rest.split_once('/').ok_or(Error {
        code: "MEDIA_URL_INVALID",
    })?;
    let (host, port) = if let Some(end) = authority
        .strip_prefix('[')
        .and_then(|v| v.find(']').map(|i| i + 1))
    {
        check(
            authority[end + 1..].is_empty() || authority[end + 1..].starts_with(':'),
            "MEDIA_URL_INVALID",
        )?;
        (&authority[1..end], authority[end + 1..].strip_prefix(':'))
    } else if let Some((host, port)) = authority.rsplit_once(':') {
        (host, Some(port))
    } else {
        (authority, None)
    };
    let https = target.starts_with("https://");
    let port = port
        .map(str::parse::<u64>)
        .transpose()
        .map_err(|_| Error {
            code: "MEDIA_URL_INVALID",
        })?
        .unwrap_or(if https { 443 } else { 80 });
    url(host, port, path, https)
}
