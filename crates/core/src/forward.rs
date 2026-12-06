use crate::{
    Error, Result, check,
    codec::{self, bytes, uint},
    message,
    message_actions::{nested, rows, text},
};
use std::io::{Read, Write};
pub const SEND: &str = "trpc.group.long_msg_interface.MsgService.SsoSendLongMsg";
pub const RECV: &str = "trpc.group.long_msg_interface.MsgService.SsoRecvLongMsg";
pub fn deflated(s: &str) -> Result<Vec<u8>> {
    check(s.len() <= 65536, "CARD_SIZE")?;
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(s.as_bytes()).map_err(|_| Error {
        code: "CARD_FORMAT",
    })?;
    Ok([
        vec![1],
        z.finish().map_err(|_| Error {
            code: "CARD_FORMAT",
        })?,
    ]
    .concat())
}
pub fn node(
    uid: &str,
    sender: u32,
    name: &str,
    time: u32,
    segments: &[message::OutgoingSegment],
) -> Result<Vec<u8>> {
    node_with_group(uid, sender, name, time, segments, None)
}
/// Media/file upload scope belongs to the node as well as the upload request.
/// Without this existing routing field, a recipient with no local resource
/// cache cannot distinguish a forwarded group file from a private resource.
pub fn node_with_group(
    uid: &str,
    sender: u32,
    name: &str,
    time: u32,
    segments: &[message::OutgoingSegment],
    group: Option<u32>,
) -> Result<Vec<u8>> {
    check(group.is_none_or(|value| value > 0), "FORWARD_GROUP_INVALID")?;
    let random = u32::from_le_bytes(crate::random()?).max(1);
    let seq = u32::from_le_bytes(crate::random()?).max(1);
    let private_files = segments
        .iter()
        .filter_map(|s| {
            if let message::OutgoingSegment::PrivateFile(raw) = s {
                Some(raw)
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    check(private_files.len() <= 1, "FILE_SEGMENT_COMBINATION")?;
    let mut body = Vec::new();
    // FileExtra belongs to body.msgContent, alongside any ordinary rich elements.
    let mut elems = Vec::new();
    for segment in segments {
        if matches!(segment, message::OutgoingSegment::PrivateFile(_)) {
            continue;
        }
        let encoded = message::encode_message(
            &message::Target::Group {
                group_uin: "1".into(),
            },
            std::slice::from_ref(segment),
            seq,
            random,
        )?;
        let f = codec::decode(&encoded, 32)?;
        let rich = nested(&nested(&f, 3)?, 1)?;
        for field in rich.iter().filter(|f| f.number == 2) {
            if let codec::Value::Bytes(raw) = &field.value {
                elems.extend(bytes(2, raw));
            }
        }
    }
    body.extend(bytes(1, elems));
    if let Some(raw) = private_files.first() {
        body.extend(bytes(2, raw));
    }
    let mut routing = [
        uint(1, sender.into()),
        bytes(6, uid),
        bytes(7, bytes(6, name)),
    ]
    .concat();
    if let Some(group) = group {
        routing.extend(bytes(8, [uint(1, group.into()), bytes(4, name)].concat()));
    }
    Ok([
        bytes(1, routing),
        bytes(
            2,
            [
                uint(1, 9),
                uint(2, 4),
                uint(4, random.into()),
                uint(5, seq.into()),
                uint(6, time.into()),
            ]
            .concat(),
        ),
        bytes(3, body),
    ]
    .concat())
}
pub fn upload(uid: &str, group: Option<u32>, nodes: &[Vec<u8>]) -> Result<Vec<u8>> {
    upload_with_actions(uid, group, nodes, &[])
}
pub fn upload_with_actions(
    uid: &str,
    group: Option<u32>,
    nodes: &[Vec<u8>],
    extra: &[(String, Vec<Vec<u8>>)],
) -> Result<Vec<u8>> {
    check(
        !nodes.is_empty() && nodes.len() <= 200,
        "FORWARD_NODE_LIMIT",
    )?;
    let mut payload = bytes(
        2,
        [
            bytes(1, "MultiMsg"),
            bytes(
                2,
                nodes.iter().flat_map(|n| bytes(1, n)).collect::<Vec<_>>(),
            ),
        ]
        .concat(),
    );
    let mut seen = std::collections::HashSet::from(["MultiMsg"]);
    let mut count = nodes.len();
    for (key, rows) in extra {
        count += rows.len();
        check(
            count <= 200 && !key.is_empty() && key.len() <= 128 && seen.insert(key),
            "FORWARD_NODE_LIMIT",
        )?;
        payload.extend(bytes(
            2,
            [
                bytes(1, key),
                bytes(2, rows.iter().flat_map(|n| bytes(1, n)).collect::<Vec<_>>()),
            ]
            .concat(),
        ));
    }
    check(payload.len() <= 8 * 1024 * 1024, "FORWARD_SIZE_LIMIT")?;
    let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&payload).map_err(|_| Error {
        code: "FORWARD_COMPRESSION",
    })?;
    let compressed = z.finish().map_err(|_| Error {
        code: "FORWARD_COMPRESSION",
    })?;
    check(compressed.len() < 900 * 1024, "FORWARD_SIZE_LIMIT")?;
    let address = group.map(|n| n.to_string()).unwrap_or(uid.into());
    Ok([
        bytes(
            2,
            [
                uint(1, if group.is_some() { 3 } else { 1 }),
                bytes(2, bytes(2, address)),
                group.map_or_else(Vec::new, |n| uint(3, n.into())),
                bytes(4, compressed),
            ]
            .concat(),
        ),
        bytes(
            15,
            [uint(1, 4), uint(2, 1), uint(3, 7), uint(4, 0)].concat(),
        ),
    ]
    .concat())
}
pub fn upload_response(data: &[u8]) -> Result<String> {
    let f = nested(&codec::decode(data, 128)?, 2)?;
    check(codec::scalar(&f, 1)?.unwrap_or(0) == 0, "BUSINESS_REJECTED")?;
    let id = text(&f, 3)?;
    check(
        !id.is_empty() && id.len() <= 1024,
        "FORWARD_RESOURCE_MISSING",
    )?;
    Ok(id)
}
pub fn download(uid: &str, id: &str) -> Vec<u8> {
    download_profile(crate::profile::Profile::Linux, uid, id)
}
pub fn download_profile(profile: crate::profile::Profile, uid: &str, id: &str) -> Vec<u8> {
    [
        bytes(
            1,
            [bytes(1, bytes(2, uid)), bytes(2, id), uint(3, 1)].concat(),
        ),
        bytes(
            15,
            [
                uint(1, 2),
                uint(
                    2,
                    if profile == crate::profile::Profile::Mac {
                        1
                    } else {
                        0
                    },
                ),
                uint(
                    3,
                    if profile == crate::profile::Profile::Mac {
                        7
                    } else {
                        0
                    },
                ),
                uint(4, 0),
            ]
            .concat(),
        ),
    ]
    .concat()
}
pub fn download_response(data: &[u8], id: &str) -> Result<Vec<message::Message>> {
    Ok(download_bundle(data, id)?
        .remove("MultiMsg")
        .expect("validated main"))
}
pub fn download_bundle(
    data: &[u8],
    id: &str,
) -> Result<std::collections::BTreeMap<String, Vec<message::Message>>> {
    let f = nested(&codec::decode(data, 128)?, 1)?;
    let echo = text(&f, 3)?;
    check(echo.is_empty() || echo == id, "FORWARD_RESOURCE_MISMATCH")?;
    let compressed = codec::blob(&f, 4)?.filter(|b| !b.is_empty()).ok_or(Error {
        code: "FORWARD_PAYLOAD_MISSING",
    })?;
    let mut data = Vec::new();
    flate2::read::GzDecoder::new(compressed)
        .take(8 * 1024 * 1024 + 1)
        .read_to_end(&mut data)
        .map_err(|_| Error {
            code: "FORWARD_COMPRESSION",
        })?;
    check(data.len() <= 8 * 1024 * 1024, "FORWARD_SIZE_LIMIT")?;
    let f = codec::decode(&data, 1024)?;
    let actions = rows(&f, 2)?;
    let mut result = std::collections::BTreeMap::new();
    let mut count = 0;
    for action in actions {
        let key = text(&action, 1)?;
        check(
            !key.is_empty() && key.len() <= 128,
            "FORWARD_ACTION_INVALID",
        )?;
        let content = nested(&action, 2)?;
        let raw: Vec<_> = content.iter().filter(|f| f.number == 1).collect();
        count += raw.len();
        check(count <= 200, "FORWARD_NODE_LIMIT")?;
        let messages = raw
            .iter()
            .map(|f| match &f.value {
                codec::Value::Bytes(b) => message::decode_forward(b),
                _ => Err(Error {
                    code: "FORWARD_FORMAT",
                }),
            })
            .collect::<Result<Vec<_>>>()?;
        check(
            result.insert(key, messages).is_none(),
            "FORWARD_ACTION_DUPLICATE",
        )?;
    }
    check(result.contains_key("MultiMsg"), "FORWARD_MAIN_MISSING")?;
    Ok(result)
}
pub fn preview(
    id: &str,
    uuid: &str,
    count: usize,
    source: &str,
    summary: &str,
    prompt: &str,
    news: &[String],
) -> String {
    let escape = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
    };
    let titles = news
        .iter()
        .map(|s| format!("<title color=\"#777777\" size=\"26\">{}</title>", escape(s)))
        .collect::<String>();
    format!(
        "<msg serviceID=\"35\" templateID=\"1\" action=\"viewMultiMsg\" brief=\"{}\" m_fileName=\"{}\" m_resid=\"{}\" tSum=\"{}\" flag=\"3\"><item layout=\"1\"><title color=\"#000000\" size=\"34\">{}</title>{}<hr/><summary color=\"#808080\">{}</summary></item><source name=\"{}\"/></msg>",
        escape(prompt),
        escape(uuid),
        escape(id),
        count,
        escape(source),
        titles,
        escape(summary),
        escape(source)
    )
}
