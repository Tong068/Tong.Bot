//! Fixed 54395 short-video URL services. The source video element is retained
//! instead of inventing an NTV2 index from an old UUID.
use super::*;
pub fn download_request(resource: &Resource, owner: u32) -> Result<(&'static str, Vec<u8>)> {
    check(
        resource.kind == "video" && resource.index.is_empty() && owner > 0,
        "VIDEO_METADATA_INVALID",
    )?;
    let peer = resource
        .group
        .or(resource.peer)
        .filter(|n| *n > 0)
        .ok_or(Error {
            code: "VIDEO_PEER_CONTEXT_MISSING",
        })?;
    let source = codec::decode(&resource.info, 128)?;
    let uuid = codec::blob(&source, 1)?
        .filter(|v| !v.is_empty() && v.len() <= 1024)
        .ok_or(Error {
            code: "VIDEO_METADATA_MISSING",
        })?;
    let md5 = codec::blob(&source, 2)?
        .filter(|v| v.len() == 16)
        .ok_or(Error {
            code: "MEDIA_HASH_INVALID",
        })?;
    check(
        hex::encode(md5) == resource.md5.to_ascii_lowercase(),
        "MEDIA_IDENTITY_MISMATCH",
    )?;
    let group = resource.group.is_some();
    let mut item = [
        u(1, owner.into()),
        u(2, peer.into()),
        u(3, u64::from(group)),
        u(4, 6),
        b(5, uuid),
        u(7, 0),
        b(8, md5),
        u(9, scalar(&source, 12)?),
        u(10, 2),
        u(11, 0),
        u(12, 0),
        u(13, 0),
        u(14, 2),
        u(15, 11),
        u(20, 1),
        u(30, 0),
        u(31, 0),
        u(33, 0),
    ]
    .concat();
    if group {
        item.extend(u(6, peer.into()));
    }
    Ok((
        if group {
            "PttCenterSvr.GroupShortVideoDownReq"
        } else {
            "PttCenterSvr.ShortVideoDownReq"
        },
        [
            u(1, 400),
            u(2, 0),
            b(4, item),
            b(100, u(1, scalar(&source, 18)?)),
        ]
        .concat(),
    ))
}
pub fn download_response(raw: &[u8], resource: &Resource) -> Result<String> {
    let f = codec::decode(raw, 2048)?;
    check(
        codec::scalar(&f, 1)? == Some(410),
        "VIDEO_DOWNLOAD_REPLY_MISMATCH",
    )?;
    let item = nested(&f, 4)?;
    success(&item, 1)?;
    if let Some(md5) = codec::blob(&item, 6)?.filter(|v| !v.is_empty()) {
        check(
            hex::encode(md5) == resource.md5.to_ascii_lowercase(),
            "MEDIA_IDENTITY_MISMATCH",
        )?;
    }
    let address = nested(&item, 9)?;
    let path = text(&address, 11)?;
    check(
        path.starts_with('/')
            && !path.starts_with("//")
            && path.len() <= 8192
            && !path.contains(['\r', '\n', '\0', '#']),
        "MEDIA_URL_INVALID",
    )?;
    // Official parser prefers the domain list, then IPv4/IPv6 bases. These are
    // server-returned complete bases, not thumbnail fields from VideoFile.
    for tag in [22, 10, 21] {
        for field in address.iter().filter(|v| v.number == tag) {
            let Value::Bytes(raw) = &field.value else {
                return Err(Error {
                    code: "MEDIA_URL_INVALID",
                });
            };
            let base = std::str::from_utf8(raw).map_err(|_| Error {
                code: "MEDIA_URL_INVALID",
            })?;
            if base.is_empty() {
                continue;
            }
            let target = format!(
                "{}{path}{}filename=1.mp4",
                base.trim_end_matches('/'),
                if path.contains('?') { "&" } else { "?" }
            );
            return legacy_ptt::validate_url(&target);
        }
    }
    Err(Error {
        code: "VIDEO_DOWNLOAD_ADDRESS_MISSING",
    })
}
