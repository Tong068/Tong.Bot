use crate::{
    Error, Result, check,
    codec::borrowed::{self as codec, Field, Value},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
pub mod recall;
mod sync_notice;
fn fields(b: &[u8]) -> Result<Vec<Field<'_>>> {
    check(b.len() <= 1024 * 1024, "MESSAGE_SIZE_LIMIT")?;
    codec::decode(b, 2048)
}
fn required<'a>(f: &[Field<'a>], n: u32) -> Result<&'a [u8]> {
    codec::blob(f, n)?.ok_or(Error {
        code: "MESSAGE_FORMAT",
    })
}
fn required_u(f: &[Field<'_>], n: u32) -> Result<u64> {
    codec::scalar(f, n)?.ok_or(Error {
        code: "MESSAGE_FORMAT",
    })
}
fn uin(f: &[Field<'_>], n: u32) -> Result<Option<String>> {
    match codec::scalar(f, n)? {
        None | Some(0) => Ok(None),
        Some(v) => {
            check(v <= u32::MAX as u64, "MESSAGE_FORMAT")?;
            Ok(Some(v.to_string()))
        }
    }
}
fn uid(f: &[Field<'_>], n: u32) -> Result<Option<String>> {
    match codec::blob(f, n)? {
        None => Ok(None),
        Some(b) => {
            let s = std::str::from_utf8(b).map_err(|_| Error {
                code: "MESSAGE_FORMAT",
            })?;
            check(
                s.starts_with("u_")
                    && (3..=128).contains(&s.len())
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
                "MESSAGE_FORMAT",
            )?;
            Ok(Some(s.into()))
        }
    }
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub event_id: String,
    pub kind: &'static str,
    pub sender_uin: Option<String>,
    pub sender_uid: Option<String>,
    /// Sender's client ID on this message. Some history responses omit it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sub_app_id: Option<u32>,
    pub recipient_uin: Option<String>,
    pub recipient_uid: Option<String>,
    pub group_uin: Option<String>,
    /// A private group-temp message carries a source group, not a group-chat
    /// destination. Keep that route separate from group media/download scope.
    pub temporary_group_uin: Option<String>,
    pub group_name: Option<String>,
    pub sender_name: Option<String>,
    /// Group pushes only carry the displayed group card. The QQ nickname is
    /// filled from the owner's member roster so `sender.nickname` and
    /// `sender.card` stay distinct as OneBot 11 requires.
    pub sender_nickname: Option<String>,
    /// OneBot 11 `sender.role` for group messages: `owner`, `admin` or
    /// `member`. Stays `None` when the roster could not be read; a wrong role
    /// must never be invented for a stored event.
    pub sender_role: Option<&'static str>,
    pub message_id: String,
    pub message_uid: Option<String>,
    pub sequence: String,
    pub client_sequence: u32,
    pub nt_sequence: Option<u32>,
    pub random: u32,
    pub time_seconds: String,
    pub text: String,
    pub segments: Vec<Segment>,
    #[serde(skip)]
    pub resources: Vec<crate::media::Resource>,
    pub complete_text: bool,
    pub unsupported_fields: Vec<u32>,
    /// Only numeric shape information; never resource IDs, tickets or content.
    pub unsupported_details: Vec<serde_json::Value>,
}
impl Message {
    /// Flatten media for storage while deriving legacy private access context
    /// from each quoted message's participants, never the enclosing forward.
    pub fn resources_for_owner(&self, owner: u32) -> Vec<crate::media::Resource> {
        let quotes: Vec<_> = self
            .segments
            .iter()
            .filter_map(|s| match s {
                Segment::Source {
                    content: Some(m), ..
                } => Some(m.as_ref()),
                _ => None,
            })
            .collect();
        let sender = self
            .sender_uin
            .as_deref()
            .and_then(|s| s.parse::<u32>().ok());
        let recipient = self
            .recipient_uin
            .as_deref()
            .and_then(|s| s.parse::<u32>().ok());
        let peer = if sender == Some(owner) {
            recipient
        } else if recipient == Some(owner) {
            sender
        } else {
            None
        }
        .filter(|n| *n > 0);
        let mut out = Vec::new();
        for resource in &self.resources {
            if quotes.iter().any(|q| q.resources.contains(resource)) {
                continue;
            }
            let mut resource = resource.clone();
            if resource.group.is_none() {
                if resource.index.is_empty() && resource.kind == "video" {
                    resource.peer = peer;
                }
                if resource.kind == "file"
                    && let Some(file) = resource.file.as_mut()
                {
                    file.peer = peer.unwrap_or(0);
                }
            }
            out.push(resource);
        }
        for quote in quotes {
            out.extend(quote.resources_for_owner(owner));
        }
        out
    }
}
#[derive(Clone, Serialize)]
#[serde(tag = "type", content = "data", rename_all = "lowercase")]
pub enum Segment {
    Text {
        text: String,
    },
    At {
        qq: String,
    },
    Face {
        id: String,
    },
    Image {
        file: String,
    },
    Video {
        file: String,
    },
    Record {
        file: String,
    },
    File {
        file: String,
    },
    #[serde(rename = "flash_file")]
    FlashFile {
        fileset_id: String,
        file_name: String,
        file_size: u64,
        expire_time: u64,
        #[serde(skip_serializing_if = "String::is_empty")]
        thumb_url: String,
    },
    Forward {
        id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    Xml {
        data: String,
    },
    Json {
        data: String,
    },
    Source {
        sequence: u32,
        sender: u32,
        time: u32,
        #[serde(skip)]
        content: Option<Box<Message>>,
    },
}

impl Segment {
    pub fn cq(&self) -> String {
        fn escape(value: &str) -> String {
            value
                .replace('&', "&amp;")
                .replace('[', "&#91;")
                .replace(']', "&#93;")
        }
        let (kind, key, value) = match self {
            Self::Text { text } => return escape(text),
            Self::Face { id } => ("face", "id", id),
            Self::At { qq } => ("at", "qq", qq),
            Self::Video { file } => ("video", "file", file),
            Self::Record { file } => ("record", "file", file),
            Self::File { file } => ("file", "file", file),
            Self::FlashFile { fileset_id, .. } => ("flash_file", "fileset_id", fileset_id),
            Self::Forward { id, .. } => ("forward", "id", id),
            Self::Xml { data } => ("xml", "data", data),
            Self::Json { data } => ("json", "data", data),
            Self::Source { .. } => return String::new(),
            Self::Image { file } => ("image", "file", file),
        };
        format!("[CQ:{kind},{key}={}]", escape(value).replace(',', "&#44;"))
    }
}

fn card_data(bytes: &[u8]) -> Result<String> {
    use std::io::Read;
    let (flag, payload) = bytes.split_first().ok_or(Error {
        code: "CARD_FORMAT",
    })?;
    let data = match *flag {
        0 if payload.len() <= 65536 => payload.to_vec(),
        1 => {
            let mut data = Vec::new();
            flate2::read::ZlibDecoder::new(payload)
                .take(65537)
                .read_to_end(&mut data)
                .map_err(|_| Error {
                    code: "CARD_FORMAT",
                })?;
            check(data.len() <= 65536, "CARD_SIZE")?;
            data
        }
        _ => {
            return Err(Error {
                code: "CARD_FORMAT",
            });
        }
    };
    String::from_utf8(data).map_err(|_| Error {
        code: "CARD_FORMAT",
    })
}
fn media_name(f: &[Field<'_>], tag: u32) -> Result<String> {
    display_name(f, tag)?.ok_or(Error {
        code: "MEDIA_NAME_MISSING",
    })
}
fn source_seq(f: &[Field<'_>]) -> Result<u32> {
    // Readers accept the packed and unpacked protobuf forms for a single source.
    let n = match codec::scalar(f, 1) {
        Ok(Some(n)) => n,
        _ => {
            let bytes = required(f, 1)?;
            check(bytes.len() <= 5, "MESSAGE_FORMAT")?;
            let packed = [vec![8], bytes.to_vec()].concat();
            let single = codec::decode(&packed, 1)?;
            required_u(&single, 1)?
        }
    };
    u32::try_from(n).map_err(|_| Error {
        code: "MESSAGE_FORMAT",
    })
}
fn element(field: &Field<'_>, text: &mut String) -> Result<(Segment, bool)> {
    let Value::Bytes(bytes) = &field.value else {
        return Err(Error {
            code: "MESSAGE_FORMAT",
        });
    };
    let part = fields(bytes)?;
    match field.number {
        1 => {
            let s = std::str::from_utf8(required(&part, 1)?).map_err(|_| Error {
                code: "MESSAGE_FORMAT",
            })?;
            let mention = codec::blob(&part, 12)?
                .and_then(|b| fields(b).ok())
                .and_then(|f| match codec::scalar(&f, 3).ok()? {
                    Some(1) => Some("all".into()),
                    Some(2) => uin(&f, 4).ok().flatten(),
                    _ => None,
                })
                .or_else(|| {
                    let attr = codec::blob(&part, 3).ok()??;
                    let id = u32::from_be_bytes(attr.get(7..11)?.try_into().ok()?);
                    Some(if id == 0 {
                        "all".into()
                    } else {
                        id.to_string()
                    })
                });
            text.push_str(s);
            if let Some(qq) = mention {
                Ok((Segment::At { qq }, true))
            } else {
                Ok((
                    Segment::Text { text: s.into() },
                    part.iter().all(|f| matches!(f.number, 1 | 2)),
                ))
            }
        }
        2 => Ok((
            Segment::Face {
                id: required_u(&part, 1)?.to_string(),
            },
            true,
        )),
        12 => {
            let data = card_data(required(&part, 1)?)?;
            let xml = roxmltree::Document::parse(&data).map_err(|_| Error {
                code: "CARD_FORMAT",
            })?;
            let root = xml.root_element();
            if root.has_tag_name("msg")
                && (root.attribute("serviceID") == Some("35")
                    || codec::scalar(&part, 2)? == Some(35))
                && let Some(id) = root
                    .attribute("m_resid")
                    .filter(|v| !v.is_empty())
                    .or_else(|| root.attribute("m_fileName").filter(|v| !v.is_empty()))
            {
                return Ok((
                    Segment::Forward {
                        id: id.into(),
                        name: root
                            .attribute("m_fileName")
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned),
                    },
                    true,
                ));
            }
            Ok((Segment::Xml { data }, true))
        }
        51 => {
            let data = card_data(required(&part, 1)?)?;
            let value: serde_json::Value = serde_json::from_str(&data).map_err(|_| Error {
                code: "CARD_FORMAT",
            })?;
            if value["app"] == "com.tencent.multimsg"
                && let Some(id) = value["meta"]["detail"]["resid"]
                    .as_str()
                    .filter(|s| !s.is_empty() && s.len() <= 1024)
            {
                return Ok((
                    Segment::Forward {
                        id: id.into(),
                        name: value["meta"]["detail"]["uniseq"]
                            .as_str()
                            .map(str::to_owned),
                    },
                    true,
                ));
            }
            Ok((Segment::Json { data }, true))
        }
        53 if codec::scalar(&part, 1)? == Some(45) && codec::scalar(&part, 3)? == Some(3) => {
            let markdown = fields(required(&part, 2)?)?;
            check(
                codec::scalar(&markdown, 6)? == Some(1),
                "FLASH_MARKDOWN_EXTENSION_MISSING",
            )?;
            let ext = fields(required(&markdown, 7)?)?;
            let fileset_id = display_name(&ext, 1)?
                .filter(|s| !s.is_empty() && s.len() <= 1024)
                .ok_or(Error {
                    code: "FLASH_FILESET_MISSING",
                })?;
            let file_name = display_name(&ext, 2)?.unwrap_or_default();
            let thumb_url = codec::blob(&ext, 4)?
                .map(|b| -> Result<String> {
                    let thumb = fields(b)?;
                    let Some(raw) = codec::blob(&thumb, 2)? else {
                        return Ok(String::new());
                    };
                    Ok(display_name(&fields(raw)?, 2)?.unwrap_or_default())
                })
                .transpose()?
                .unwrap_or_default();
            Ok((
                Segment::FlashFile {
                    fileset_id,
                    file_name,
                    file_size: codec::scalar(&ext, 3)?.unwrap_or(0),
                    expire_time: codec::scalar(&ext, 6)?.unwrap_or(0),
                    thumb_url,
                },
                true,
            ))
        }
        53 if codec::scalar(&part, 1)? == Some(48) => {
            let resource =
                crate::media::resource(required(&part, 2)?, required_u(&part, 3)? as u32, None)?;
            let file = resource.id;
            Ok((
                match resource.kind.as_str() {
                    "image" => Segment::Image { file },
                    "record" => Segment::Record { file },
                    _ => Segment::Video { file },
                },
                true,
            ))
        }
        13 => Ok((
            Segment::File {
                file: media_name(&part, 1)?,
            },
            true,
        )),
        19 => Ok((
            Segment::Video {
                file: media_name(&part, 3)?,
            },
            true,
        )),
        45 => {
            let sender = u32::try_from(required_u(&part, 2)?).map_err(|_| Error {
                code: "MESSAGE_FORMAT",
            })?;
            let time = u32::try_from(required_u(&part, 3)?).map_err(|_| Error {
                code: "MESSAGE_FORMAT",
            })?;
            Ok((
                Segment::Source {
                    sequence: source_seq(&part)?,
                    sender,
                    time,
                    content: None,
                },
                true,
            ))
        }
        4 | 8 => {
            let file =
                display_name(&part, if field.number == 4 { 1 } else { 2 })?.ok_or(Error {
                    code: "IMAGE_ID_MISSING",
                })?;
            Ok((Segment::Image { file }, true))
        }
        _ => Err(Error {
            code: "MESSAGE_ELEMENT_UNSUPPORTED",
        }),
    }
}
// ElemFlags2 (9) contains sender/client capability flags, not message content.
// ICQQ separates ExtraInfo (16) and anonymous sender metadata (21) from
// content. MacQQ 54395 multi_msg_codec::DecodeSvrMsg (0xee974c) expands
// GeneralFlags (37) only when field 6 is 1. Flag 2 can carry a resource ID
// beside complete image content; it is metadata, not an unexpanded message.
// Do not hide unknown fields, malformed metadata, or an unexpanded long message.
fn is_message_metadata(field: &Field<'_>) -> bool {
    if !matches!(field.number, 9 | 16 | 21 | 37) {
        return false;
    }
    let Value::Bytes(raw) = &field.value else {
        return false;
    };
    let Ok(part) = fields(raw) else {
        return false;
    };
    if field.number != 37 {
        return true;
    }
    matches!(
        (codec::scalar(&part, 6), codec::blob(&part, 7)),
        (Ok(None | Some(0)), Ok(None | Some([]))) | (Ok(Some(2)), Ok(_))
    )
}
fn element_diagnostics(field: &Field<'_>) -> serde_json::Value {
    let mut detail = serde_json::json!({"field":field.number,"wire":field.wire()});
    if let Value::Bytes(raw) = &field.value {
        detail["length"] = raw.len().into();
        if let Ok(part) = fields(raw) {
            detail["children"] = serde_json::json!(
                part.iter()
                    .take(32)
                    .map(|f| serde_json::json!({"field":f.number,"wire":f.wire()}))
                    .collect::<Vec<_>>()
            );
            if field.number == 37 {
                if let Ok(Some(flag)) = codec::scalar(&part, 6) {
                    detail["longTextFlag"] = flag.into();
                }
                if let Ok(Some(id)) = codec::blob(&part, 7) {
                    detail["residLength"] = id.len().into();
                }
            } else if field.number == 53 {
                for (tag, name) in [(1, "serviceType"), (3, "businessType")] {
                    if let Ok(Some(value)) = codec::scalar(&part, tag) {
                        detail[name] = value.into();
                    }
                }
                if let Ok(Some(payload)) = codec::blob(&part, 2)
                    && let Ok(payload) = fields(payload)
                {
                    detail["payloadFields"] = serde_json::json!(
                        payload
                            .iter()
                            .take(32)
                            .map(|f| serde_json::json!({"field":f.number,"wire":f.wire()}))
                            .collect::<Vec<_>>()
                    );
                }
            }
        }
    }
    detail
}
fn display_name(f: &[Field<'_>], n: u32) -> Result<Option<String>> {
    codec::blob(f, n)?
        .filter(|b| !b.is_empty())
        .map(|b| {
            check(b.len() <= 1024, "MESSAGE_NAME_LIMIT")?;
            std::str::from_utf8(b).map(String::from).map_err(|_| Error {
                code: "MESSAGE_NAME_INVALID",
            })
        })
        .transpose()
}
/// One physical log line, with terminal/control characters escaped.
pub fn safe_log_text(s: &str) -> String {
    s.chars()
        .flat_map(|c| match c {
            '\n' => "\\n".chars().collect::<Vec<_>>(),
            '\r' => "\\r".chars().collect(),
            c if c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}') => {
                format!("\\u{{{:x}}}", c as u32).chars().collect()
            }
            c => vec![c],
        })
        .collect()
}
impl Message {
    /// ICQQ-style brief: preserve segment order without exposing media URLs,
    /// resource credentials or card payloads. `text` alone omits attachments.
    pub fn log_summary(&self) -> String {
        let mut brief = String::new();
        if self.segments.is_empty() {
            brief.push_str(&self.text);
        } else {
            for segment in &self.segments {
                let part = match segment {
                    Segment::Text { text } => text.chars().take(1001).collect(),
                    Segment::At { qq } if qq == "all" || qq == "0" => "@全体成员".into(),
                    Segment::At { qq } => format!("@{qq}"),
                    Segment::Face { id } => format!("[表情:{id}]"),
                    Segment::Image { .. } => "[图片]".into(),
                    Segment::Video { .. } => "[视频]".into(),
                    Segment::Record { .. } => "[语音]".into(),
                    Segment::File { .. } => "[文件]".into(),
                    Segment::FlashFile { file_name, .. } => format!(
                        "[闪传文件]{}",
                        file_name.chars().take(100).collect::<String>()
                    ),
                    Segment::Forward { .. } => "[合并转发]".into(),
                    Segment::Xml { .. } => "[XML消息]".into(),
                    Segment::Json { .. } => "[JSON消息]".into(),
                    Segment::Source { .. } => "[回复]".into(),
                };
                brief.push_str(&part);
                if brief.len() > 4000 {
                    break;
                }
            }
        }
        if !self.complete_text {
            brief.push_str("[未解析消息]");
        }
        if brief.is_empty() {
            brief.push_str("[空消息]");
        }
        let mut bounded: String = brief.chars().take(1000).collect();
        if brief.chars().count() > 1000 {
            bounded.push('…');
        }
        safe_log_text(&bounded)
    }
    pub fn log_line(&self) -> String {
        let fallback_name = if self.kind == "group" {
            "未知成员"
        } else {
            "未知用户"
        };
        let name = safe_log_text(self.sender_name.as_deref().unwrap_or(fallback_name));
        let who = self
            .sender_uin
            .as_deref()
            .or(self.sender_uid.as_deref())
            .unwrap_or("未知");
        let prefix = if self.kind == "group" {
            format!(
                "[Group: {}({}), Member: {}({})]",
                safe_log_text(self.group_name.as_deref().unwrap_or("未知群")),
                self.group_uin.as_deref().unwrap_or("未知"),
                name,
                who
            )
        } else {
            format!("[Private: {name}({who})]")
        };
        format!("{prefix} {}", self.log_content())
    }
    /// ICQQ's terminal representation uses typed tokens, e.g. {image:MD5}.
    /// Only validated media hashes are included; never URLs or opaque tickets.
    pub fn log_content(&self) -> String {
        let mut content = String::new();
        if self.segments.is_empty() {
            content.push_str(&self.text);
        }
        for segment in &self.segments {
            let media = |kind: &str, file: &str| {
                let hash = self
                    .resources
                    .iter()
                    .find(|r| r.id == file)
                    .map(|r| r.md5.as_str())
                    .filter(|md5| md5.len() == 32 && md5.bytes().all(|c| c.is_ascii_hexdigit()));
                match hash {
                    Some(hash) => format!("{{{kind}:{}}}", hash.to_ascii_uppercase()),
                    None => format!("{{{kind}}}"),
                }
            };
            let part = match segment {
                Segment::Text { text } => text.chars().take(1001).collect(),
                Segment::At { qq } => format!("{{at:{qq}}}"),
                Segment::Face { id } => format!("{{face:{id}}}"),
                Segment::Image { file } => media("image", file),
                Segment::Record { file } => media("ptt", file),
                Segment::Video { file } => media("video", file),
                Segment::File { .. } => "{file}".into(),
                Segment::FlashFile { .. } => "{flash_file}".into(),
                Segment::Forward { .. } => "{forward}".into(),
                Segment::Source { .. } => "{reply}".into(),
                Segment::Json { .. } => "{json}".into(),
                Segment::Xml { .. } => "{xml}".into(),
            };
            content.push_str(&part);
            if content.len() > 4000 {
                break;
            }
        }
        if !self.complete_text {
            content.push_str("[未解析消息]");
        }
        if content.is_empty() {
            content.push_str("[空消息]");
        }
        let mut bounded: String = content.chars().take(1000).collect();
        if content.chars().count() > 1000 {
            bounded.push('…');
        }
        safe_log_text(&bounded)
    }
}
pub type PushParts = (Option<Vec<u8>>, Option<Vec<u8>>);
pub fn envelope(body: &[u8]) -> Result<PushParts> {
    let f = fields(body)?;
    let need = codec::scalar(&f, 3)?.unwrap_or(0);
    check(need <= u32::MAX as u64, "MESSAGE_FORMAT")?;
    let cookie = codec::blob(&f, 4)?;
    check(
        cookie.is_none_or(|b| b.len() <= 4096) && (need == 0 || cookie.is_some()),
        "MESSAGE_FORMAT",
    )?;
    Ok((
        if need == 0 {
            None
        } else {
            cookie.map(Vec::from)
        },
        codec::blob(&f, 1)?.map(Vec::from),
    ))
}
pub fn decode(raw: &[u8]) -> Result<Message> {
    decode_kind(raw, false)
}
/// Numeric routing metadata only; never expose message bodies or identities in
/// diagnostics for unsupported/control pushes.
pub fn push_diagnostics(raw: &[u8]) -> serde_json::Value {
    let mut out = serde_json::json!({});
    if let Ok(outer) = fields(raw)
        && let Ok(Some(head)) = codec::blob(&outer, 2)
        && let Ok(head) = fields(head)
    {
        for (tag, name) in [(1, "messageType"), (2, "messageSubType"), (3, "c2cCommand")] {
            if let Ok(Some(value)) = codec::scalar(&head, tag) {
                out[name] = value.into();
            }
        }
    }
    if let Ok(operations) = sync_notice::operations(raw) {
        out["noticeOperations"] = serde_json::json!(operations);
    }
    if out["messageType"] == 732 && out["messageSubType"] == 17 {
        // Record field layout only for recall failures; UID/text/sequence
        // values are deliberately excluded. This distinguishes absent routing
        // from a different notification payload without dumping chat data.
        let shape = |f: &[Field<'_>]| {
            f.iter()
                .take(32)
                .map(|f| format!("{}/{}", f.number, f.wire()))
                .collect::<Vec<_>>()
                .join(",")
        };
        if let Ok(outer) = fields(raw) {
            let mut detail = format!("outer=[{}]", shape(&outer));
            if let Ok(Some(routing)) = codec::blob(&outer, 1)
                && let Ok(routing) = fields(routing)
            {
                detail.push_str(&format!(" route=[{}]", shape(&routing)));
                if let Ok(Some(group)) = codec::blob(&routing, 8)
                    && let Ok(group) = fields(group)
                {
                    detail.push_str(&format!(" routeGroup=[{}]", shape(&group)));
                }
            }
            if let Ok(Some(head)) = codec::blob(&outer, 2)
                && let Ok(head) = fields(head)
            {
                detail.push_str(&format!(" head=[{}]", shape(&head)));
            }
            if let Ok(Some(body)) = codec::blob(&outer, 3)
                && let Ok(body) = fields(body)
            {
                detail.push_str(&format!(" body=[{}]", shape(&body)));
                if let Ok(Some(content)) = codec::blob(&body, 2)
                    && content.len() >= 7
                {
                    detail.push_str(&format!(
                        " contentLength={} prefixLength={}",
                        content.len(),
                        u16::from_be_bytes([content[5], content[6]])
                    ));
                    if let Ok(notify) = fields(&content[7..]) {
                        detail.push_str(&format!(" notify=[{}]", shape(&notify)));
                        if let Ok(Some(info)) = codec::blob(&notify, 11)
                            && let Ok(info) = fields(info)
                        {
                            detail.push_str(&format!(" recall=[{}]", shape(&info)));
                            if let Some(Field {
                                value: Value::Bytes(row),
                                ..
                            }) = info.iter().find(|f| f.number == 3)
                                && let Ok(row) = fields(row)
                            {
                                detail.push_str(&format!(" item=[{}]", shape(&row)));
                            }
                        }
                    }
                }
            }
            out["pushShape"] = detail.chars().take(1024).collect::<String>().into();
        }
    }
    out
}
pub fn decode_forward(raw: &[u8]) -> Result<Message> {
    decode_kind(raw, true)
}
fn decode_kind(raw: &[u8], forward: bool) -> Result<Message> {
    decode_kind_depth(raw, forward, 0)
}
fn decode_kind_depth(raw: &[u8], forward: bool, depth: usize) -> Result<Message> {
    check(depth <= 8, "MESSAGE_QUOTE_DEPTH")?;
    let msg = fields(raw)?;
    let head = fields(required(&msg, 2)?)?;
    let typ = required_u(&head, 1)?;
    check(
        (matches!(typ, 82 | 141 | 166 | 208 | 529) || (forward && typ == 9))
            && !(typ == 141
                && matches!(
                    codec::scalar(&head, 3)?.unwrap_or(0),
                    1 | 73 | 75 | 129 | 131 | 133 | 135 | 192
                ))
            && codec::scalar(&head, 7)?.unwrap_or(1) <= 1
            && codec::scalar(&head, 8)?.unwrap_or(0) == 0,
        "MESSAGE_TYPE_UNSUPPORTED",
    )?;
    // Control pushes need not carry chat routing fields. Classify their type
    // first so the notification decoder gets a chance to handle them.
    let routing = fields(required(&msg, 1)?)?;
    let sender_uin = uin(&routing, 1)?;
    let sender_uid = uid(&routing, 2)?;
    // MsgPush 1.1.4 is optional. An unrecognised representation must not
    // drop a valid message or be confused with content head 4 (random).
    let sub_app_id = match codec::unique(&routing, 4) {
        Ok(Some(Value::UInt(n))) => u32::try_from(*n).ok(),
        Ok(Some(Value::Fixed32(bytes))) => Some(u32::from_le_bytes(*bytes)),
        _ => None,
    }
    .filter(|&n| n != 0);
    let recipient_uin = uin(&routing, 5)?;
    let recipient_uid = uid(&routing, 6)?;
    let group = codec::blob(&routing, 8)?.map(fields).transpose()?;
    let mut group_uin = if let Some(f) = &group {
        uin(f, 1)?
    } else {
        None
    };
    let temporary_group_uin = if typ == 141 {
        let source = codec::blob(&routing, 7)?
            .map(fields)
            .transpose()?
            .map(|f| uin(&f, 5))
            .transpose()?
            .flatten();
        check(
            source
                .as_ref()
                .zip(group_uin.as_ref())
                .is_none_or(|(a, b)| a == b),
            "MESSAGE_TEMP_GROUP_MISMATCH",
        )?;
        let source = source.or_else(|| group_uin.take());
        check(source.is_some(), "MESSAGE_TEMP_GROUP_MISSING")?;
        group_uin = None;
        source
    } else {
        None
    };
    // Two read-only protocol definitions agree on these optional fields:
    // SnowLuma proto-defs/message.ts and diana packet/message/push.ts.
    let group_name = group
        .as_ref()
        .map(|f| display_name(f, 7))
        .transpose()?
        .flatten();
    let sender_name = if let Some(f) = &group {
        display_name(f, 4)?
    } else if let Some(b) = codec::blob(&routing, 7)? {
        display_name(&fields(b)?, 6)?
    } else {
        None
    };
    check(
        (sender_uid.is_some() || sender_uin.is_some())
            && (typ != 82 || group_uin.is_some())
            && (typ == 82 || (forward && typ == 9) || group_uin.is_none()),
        "MESSAGE_FORMAT",
    )?;
    let body = fields(required(&msg, 3)?)?;
    let mut rich = fields(codec::blob(&body, 1)?.unwrap_or_default())?;
    if let Some(raw) = codec::blob(&body, 2)?
        && let Ok(extra) = fields(raw)
        && let Some(file) = codec::blob(&extra, 1)?
    {
        // msgContent owns the authoritative C2C file; avoid duplicating a legacy copy.
        rich.retain(|f| f.number != 3);
        rich.push(Field {
            number: 3,
            value: Value::Bytes(file),
        });
    }
    let nt_voice = rich.iter().filter(|f| f.number == 2).any(|f| {
        let Value::Bytes(raw) = &f.value else {
            return false;
        };
        fields(raw).ok().is_some_and(|f| {
            codec::blob(&f, 53)
                .ok()
                .flatten()
                .and_then(|b| fields(b).ok())
                .is_some_and(|f| {
                    codec::scalar(&f, 1).ok() == Some(Some(48))
                        && matches!(codec::scalar(&f, 3).ok(), Some(Some(12 | 22)))
                })
        })
    });
    let nt_media: std::collections::HashSet<_> = rich
        .iter()
        .filter(|f| f.number == 2)
        .filter_map(|f| {
            let Value::Bytes(raw) = &f.value else {
                return None;
            };
            let elems = fields(raw).ok()?;
            let common = fields(codec::blob(&elems, 53).ok()??).ok()?;
            if codec::scalar(&common, 1).ok() != Some(Some(48)) {
                return None;
            }
            let resource = crate::media::resource(
                codec::blob(&common, 2).ok()??,
                codec::scalar(&common, 3).ok()?? as u32,
                None,
            )
            .ok()?;
            Some((resource.kind, resource.md5.to_ascii_lowercase()))
        })
        .collect();
    let mut text = String::new();
    let mut segments = Vec::new();
    let mut resources = Vec::new();
    let mut unsupported_fields = Vec::new();
    let mut unsupported_details = Vec::new();
    let mut count = 0;
    let mut card_bytes = 0;
    for elem in &rich {
        if elem.number == 1 {
            continue;
        }
        count += 1;
        check(count <= 256, "MESSAGE_ELEMENT_LIMIT")?;
        if elem.number != 2 {
            if elem.number == 4 && nt_voice {
                continue;
            }
            if let Value::Bytes(raw) = &elem.value {
                let parsed = if elem.number == 3 {
                    crate::media::private_file(raw)
                } else if elem.number == 4 {
                    crate::media::legacy_voice(
                        raw,
                        group_uin.as_deref().and_then(|s| s.parse().ok()),
                    )
                } else {
                    Err(Error {
                        code: "MEDIA_KIND_UNSUPPORTED",
                    })
                };
                if let Ok(resource) = parsed {
                    segments.push(if elem.number == 3 {
                        Segment::File {
                            file: resource.id.clone(),
                        }
                    } else {
                        Segment::Record {
                            file: resource.id.clone(),
                        }
                    });
                    resources.push(resource);
                    continue;
                }
            }
            let media = (|| -> Result<Segment> {
                let Value::Bytes(b) = &elem.value else {
                    return Err(Error {
                        code: "MESSAGE_FORMAT",
                    });
                };
                let f = fields(b)?;
                match elem.number {
                    3 if codec::scalar(&f, 12)? != Some(2) => Ok(Segment::File {
                        file: media_name(&f, 5)?,
                    }),
                    4 => Ok(Segment::Record {
                        file: media_name(&f, 5)?,
                    }),
                    _ => Err(Error {
                        code: "MESSAGE_ELEMENT_UNSUPPORTED",
                    }),
                }
            })();
            match media {
                Ok(s) => segments.push(s),
                Err(_) => unsupported_fields.push(elem.number),
            }
            continue;
        }
        let Value::Bytes(b) = &elem.value else {
            return Err(Error {
                code: "MESSAGE_FORMAT",
            });
        };
        let Ok(inner) = fields(b) else {
            unsupported_fields.push(elem.number);
            continue;
        };
        for field in &inner {
            if is_message_metadata(field) {
                continue;
            }
            if matches!(field.number, 4 | 8 | 19)
                && let Value::Bytes(raw) = &field.value
            {
                let parsed = if field.number == 19 {
                    crate::media::legacy_video(
                        raw,
                        group_uin.as_deref().and_then(|s| s.parse().ok()),
                    )
                } else {
                    crate::media::legacy_image(
                        raw,
                        field.number,
                        group_uin.as_deref().and_then(|s| s.parse().ok()),
                    )
                };
                if let Ok(resource) = parsed {
                    if nt_media
                        .contains(&(resource.kind.clone(), resource.md5.to_ascii_lowercase()))
                    {
                        continue;
                    }
                    segments.push(if field.number == 19 {
                        Segment::Video {
                            file: resource.id.clone(),
                        }
                    } else {
                        Segment::Image {
                            file: resource.id.clone(),
                        }
                    });
                    resources.push(resource);
                    continue;
                }
            }
            if field.number == 5
                && let Value::Bytes(raw) = &field.value
                && let Ok(resource) =
                    crate::media::group_file(raw, group_uin.as_deref().and_then(|s| s.parse().ok()))
            {
                segments.push(Segment::File {
                    file: resource.id.clone(),
                });
                resources.push(resource);
                continue;
            }
            if field.number == 53
                && let Value::Bytes(raw) = &field.value
            {
                let parsed = (|| -> Result<crate::media::Resource> {
                    let part = fields(raw)?;
                    check(
                        codec::scalar(&part, 1)? == Some(48),
                        "MEDIA_KIND_UNSUPPORTED",
                    )?;
                    crate::media::resource(
                        required(&part, 2)?,
                        required_u(&part, 3)? as u32,
                        group_uin.as_deref().and_then(|s| s.parse().ok()),
                    )
                })();
                if let Ok(resource) = parsed {
                    resources.push(resource);
                }
            }
            let mut diagnostic = None;
            match element(field, &mut text) {
                Ok((mut segment, mut complete)) => {
                    if let Segment::Source { content, .. } = &mut segment {
                        let quote = fields(required(&inner, 45)?)?;
                        let mut elements = Vec::new();
                        for f in quote.iter().filter(|f| f.number == 5) {
                            if let Value::Bytes(raw) = &f.value {
                                elements.extend(codec::bytes(2, raw));
                            } else {
                                complete = false;
                            }
                        }
                        let source = codec::blob(&quote, 9)?;
                        let quoted = if !elements.is_empty() {
                            let author = required_u(&quote, 2)?;
                            let mut quote_route = codec::uint(1, author);
                            if let Some(group) = group_uin.as_deref() {
                                quote_route.extend(codec::bytes(
                                    8,
                                    codec::uint(
                                        1,
                                        group.parse::<u64>().map_err(|_| Error {
                                            code: "MESSAGE_FORMAT",
                                        })?,
                                    ),
                                ));
                            } else {
                                let author = author.to_string();
                                let other = if sender_uin.as_deref() == Some(author.as_str()) {
                                    recipient_uin.as_deref()
                                } else if recipient_uin.as_deref() == Some(author.as_str()) {
                                    sender_uin.as_deref()
                                } else {
                                    None
                                };
                                if let Some(other) = other {
                                    quote_route.extend(codec::uint(
                                        5,
                                        other.parse::<u64>().map_err(|_| Error {
                                            code: "MESSAGE_FORMAT",
                                        })?,
                                    ));
                                }
                            }
                            Some(
                                [
                                    codec::bytes(1, quote_route),
                                    codec::bytes(
                                        2,
                                        [
                                            codec::uint(
                                                1,
                                                if group_uin.is_some() { 82 } else { 9 },
                                            ),
                                            codec::uint(4, 0),
                                            codec::uint(5, source_seq(&quote)?.into()),
                                            codec::uint(6, required_u(&quote, 3)?),
                                        ]
                                        .concat(),
                                    ),
                                    codec::bytes(3, codec::bytes(1, elements)),
                                ]
                                .concat(),
                            )
                        } else {
                            source.map(Vec::from)
                        };
                        if let Some(quoted) = quoted {
                            match decode_kind_depth(&quoted, true, depth + 1) {
                                Ok(decoded) => {
                                    if decoded.sender_uin.as_deref()
                                        != Some(required_u(&quote, 2)?.to_string().as_str())
                                        || decoded.sequence != source_seq(&quote)?.to_string()
                                        || decoded.time_seconds
                                            != required_u(&quote, 3)?.to_string()
                                    {
                                        complete = false;
                                    } else {
                                        complete &= decoded.complete_text;
                                        if !decoded.complete_text {
                                            let mut detail = element_diagnostics(field);
                                            detail["quotedUnsupportedFields"] = serde_json::json!(
                                                decoded
                                                    .unsupported_fields
                                                    .iter()
                                                    .take(32)
                                                    .collect::<Vec<_>>()
                                            );
                                            // Keep only the immediate quote's bounded numeric
                                            // details; never recursively duplicate quote trees.
                                            detail["quotedUnsupportedDetails"] = serde_json::json!(
                                                decoded
                                                    .unsupported_details
                                                    .iter()
                                                    .take(8)
                                                    .map(|d| {
                                                        let mut d = d.clone();
                                                        if let Some(o) = d.as_object_mut() {
                                                            o.remove("quotedUnsupportedDetails");
                                                        }
                                                        d
                                                    })
                                                    .collect::<Vec<_>>()
                                            );
                                            diagnostic = Some(detail);
                                        }
                                        resources.extend(decoded.resources.iter().cloned());
                                        *content = Some(Box::new(decoded));
                                    }
                                }
                                Err(_) => complete = false,
                            }
                        }
                    }
                    if let Segment::Xml { data } | Segment::Json { data } = &segment {
                        card_bytes += data.len();
                        if card_bytes > 128 * 1024 {
                            unsupported_fields.push(field.number);
                            if unsupported_details.len() < 32 {
                                let mut detail = element_diagnostics(field);
                                detail["code"] = "CARD_BYTES_LIMIT".into();
                                unsupported_details.push(detail);
                            }
                            continue;
                        }
                    }
                    segments.push(segment);
                    if !complete {
                        unsupported_fields.push(field.number);
                        diagnostic.get_or_insert_with(|| element_diagnostics(field));
                    }
                }
                Err(e) => {
                    unsupported_fields.push(field.number);
                    let mut detail = element_diagnostics(field);
                    detail["code"] = e.code.into();
                    diagnostic = Some(detail);
                }
            }
            if let Some(detail) = diagnostic
                && unsupported_details.len() < 32
            {
                unsupported_details.push(detail);
            }
            check(
                segments.len() + unsupported_fields.len() <= 512,
                "MESSAGE_ELEMENT_LIMIT",
            )?;
            check(text.len() <= 65536, "MESSAGE_TEXT_LIMIT")?;
        }
        if inner.is_empty() {
            unsupported_fields.push(0);
        }
    }
    if segments.is_empty() && unsupported_fields.is_empty() {
        unsupported_fields.push(0);
    }
    Ok(Message {
        event_id: hex::encode(Sha256::digest(raw)),
        kind: if group_uin.is_some() {
            "group"
        } else {
            "private"
        },
        sender_uin,
        sender_uid,
        sub_app_id,
        recipient_uin,
        recipient_uid,
        group_uin,
        temporary_group_uin,
        group_name,
        sender_name,
        sender_nickname: None,
        sender_role: None,
        message_id: required_u(&head, 4)?.to_string(),
        message_uid: codec::scalar(&head, 12)?
            .filter(|v| *v != 0)
            .map(|v| v.to_string()),
        sequence: required_u(&head, 5)?.to_string(),
        client_sequence: u32::try_from(required_u(&head, 5)?).map_err(|_| Error {
            code: "MESSAGE_FORMAT",
        })?,
        nt_sequence: codec::scalar(&head, 11)?
            .map(u32::try_from)
            .transpose()
            .map_err(|_| Error {
                code: "MESSAGE_FORMAT",
            })?,
        random: required_u(&head, 4)? as u32,
        time_seconds: required_u(&head, 6)?.to_string(),
        text,
        segments,
        resources,
        complete_text: unsupported_fields.is_empty(),
        unsupported_fields,
        unsupported_details,
    })
}
/// Notifications carry UIDs. Only the owning account may resolve those to OneBot IDs.
pub struct Notification {
    pub identity: String,
    pub time: u64,
    pub group: u32,
    pub member: String,
    pub operator: Option<String>,
    pub kind: &'static str,
    pub subtype: &'static str,
}

#[derive(Clone, Debug, Serialize)]
pub struct OnlineDevice {
    pub app_id: u32,
    pub device_name: String,
    pub device_kind: &'static str,
}
pub(crate) fn device_kind(client: u32) -> &'static str {
    match client & 0xff {
        1 | 5 | 15 => "电脑",
        2 | 3 | 4 | 6 | 7 | 12 => "手机",
        8 | 9 | 10 | 11 | 13 => "Pad",
        _ => "未知设备",
    }
}

pub enum PushNotification {
    Group(Notification),
    OnlineDevices(Vec<OnlineDevice>),
    FriendRequest(FriendRequest),
    Recall(Vec<recall::Recall>),
    RosterChanged(Vec<u32>),
    GroupAppUpdate,
}
pub struct FriendRequest {
    pub identity: String,
    pub time: u64,
    pub source_uid: String,
    pub source_uin: Option<u32>,
    pub comment: String,
}

fn online_devices(content: &[Field<'_>]) -> Result<Vec<OnlineDevice>> {
    let mut devices = Vec::<OnlineDevice>::new();
    for entry in content.iter().filter(|f| f.number == 5) {
        let Value::Bytes(raw) = &entry.value else {
            return Err(Error {
                code: "ONLINE_DEVICE_INVALID",
            });
        };
        let item = fields(raw)?;
        let positive = |tag| {
            u32::try_from(required_u(&item, tag)?)
                .ok()
                .filter(|n| *n > 0)
                .ok_or(Error {
                    code: "ONLINE_DEVICE_INVALID",
                })
        };
        // MacQQ MsgSyncMgr::OnRecvSysMsg maps instance ID (2), not the
        // application's global ID (1), to the public online-device app_id.
        let app_id = u32::try_from(required_u(&item, 2)?).map_err(|_| Error {
            code: "ONLINE_DEVICE_INVALID",
        })?;
        let device_kind = device_kind(positive(3)?);
        let device_name = display_name(&item, 5)?.unwrap_or_default();
        if !devices.iter().any(|d| d.device_kind == device_kind) {
            devices.push(OnlineDevice {
                app_id,
                device_name,
                device_kind,
            });
        }
    }
    Ok(devices)
}

pub fn notification(raw: &[u8]) -> Result<Option<PushNotification>> {
    if let Some(notices) = recall::decode(raw)? {
        return Ok(Some(PushNotification::Recall(notices)));
    }
    if let Some(operations) = sync_notice::decode(raw)? {
        return Ok(Some(PushNotification::RosterChanged(operations)));
    }
    let outer = fields(raw)?;
    let head = fields(required(&outer, 2)?)?;
    let typ = required_u(&head, 1)?;
    if typ == 0x210 {
        let subtype = codec::scalar(&head, 2)?;
        if subtype == Some(38) {
            // submsgtype0x26 updates group-application unread counts/lists.
            // This has no OneBot v11 chat/notice equivalent.
            let body = fields(required(&outer, 3)?)?;
            check(!fields(required(&body, 2)?)?.is_empty(), "APP_SYNC_FORMAT")?;
            return Ok(Some(PushNotification::GroupAppUpdate));
        }
        if !matches!(subtype, Some(35 | 349)) {
            return Ok(None);
        }
        let body = fields(required(&outer, 3)?)?;
        let content = fields(required(&body, 2)?)?;
        if subtype == Some(349) {
            return Ok(Some(PushNotification::OnlineDevices(online_devices(
                &content,
            )?)));
        }
        let info = fields(required(&content, 1)?)?;
        let source_uid = match codec::blob(&info, 5)? {
            Some(b) if !b.is_empty() => uid(&info, 5)?,
            _ => uid(&info, 2)?,
        }
        .ok_or(Error {
            code: "NOTICE_IDENTITY_MISSING",
        })?;
        let routing = fields(required(&outer, 1)?)?;
        let source_uin = if uid(&routing, 2)?.as_deref() == Some(&source_uid) {
            uin(&routing, 1)?.and_then(|v| v.parse().ok())
        } else {
            None
        };
        let bytes = codec::blob(&info, 10)?.unwrap_or_default();
        check(bytes.len() <= 65536, "MESSAGE_TEXT_LIMIT")?;
        let comment = std::str::from_utf8(bytes)
            .map_err(|_| Error {
                code: "MESSAGE_FORMAT",
            })?
            .to_owned();
        return Ok(Some(PushNotification::FriendRequest(FriendRequest {
            identity: hex::encode(Sha256::digest(raw)),
            time: required_u(&head, 6)?,
            source_uid,
            source_uin,
            comment,
        })));
    }
    if !matches!(typ, 33 | 34 | 44 | 84 | 87) {
        return Ok(None);
    }
    let body = fields(required(&outer, 3)?)?;
    let content = fields(required(&body, 2)?)?;
    let group = u32::try_from(required_u(&content, 1)?).map_err(|_| Error {
        code: "NOTICE_GROUP_INVALID",
    })?;
    check(group != 0, "NOTICE_GROUP_INVALID")?;
    let missing = Error {
        code: "NOTICE_IDENTITY_MISSING",
    };
    let (kind, subtype, member, operator) = match typ {
        33 | 34 => {
            let member = uid(&content, 3)?.ok_or(missing)?;
            let code = required_u(&content, 4)?;
            let sub = match (typ, code) {
                (33, 130) => "approve",
                (33, 131) => "invite",
                (34, 3) => "kick_me",
                (34, 130) => "leave",
                (34, 131) => "kick",
                _ => return Ok(None),
            };
            // Group increase carries the operator as a direct UTF-8 UID;
            // group kick uses OperatorInfo { 1: { 1: uid } }. They share a
            // bytes field but not its encoding (Lagrange GroupChange handlers).
            let operator = if sub == "leave" {
                Some(member.clone())
            } else {
                match codec::blob(&content, 5)? {
                    None | Some([]) => None,
                    Some(_) if typ == 33 => uid(&content, 5)?,
                    Some(b) => {
                        let op = fields(b)?;
                        uid(&fields(required(&op, 1)?)?, 1)?
                    }
                }
            };
            (
                if typ == 33 {
                    "group_increase"
                } else {
                    "group_decrease"
                },
                sub,
                member,
                operator,
            )
        }
        44 => {
            let action = fields(required(&content, 4)?)?;
            let (sub, b) = if let Some(b) = codec::blob(&action, 2)? {
                ("set", b)
            } else {
                ("unset", required(&action, 1)?)
            };
            (
                "group_admin",
                sub,
                uid(&fields(b)?, 1)?.ok_or(missing)?,
                None,
            )
        }
        84 => (
            "group_request",
            "add",
            uid(&content, 3)?.ok_or(missing)?,
            None,
        ),
        _ => (
            "group_request",
            "invite",
            uid(&content, 5)?.ok_or(missing)?,
            None,
        ),
    };
    Ok(Some(PushNotification::Group(Notification {
        identity: hex::encode(Sha256::digest(raw)),
        time: required_u(&head, 6)?,
        group,
        member,
        operator,
        kind,
        subtype,
    })))
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Target {
    Group {
        #[serde(rename = "groupUin")]
        group_uin: String,
    },
    Private {
        uid: String,
        #[serde(default)]
        uin: Option<u32>,
    },
    Temporary {
        group_uin: u32,
        uid: String,
        uin: u32,
    },
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendText {
    pub target: Target,
    pub text: String,
}
pub fn encode_text(r: &SendText, seq: u32, random: u32) -> Result<Vec<u8>> {
    encode_message(
        &r.target,
        &[OutgoingSegment::Text(r.text.clone())],
        seq,
        random,
    )
}
pub enum QuotePart {
    Text(String),
    Reply {
        sequence: u32,
        sender: u32,
        time: u32,
        content: Vec<QuotePart>,
    },
}
fn quote_element(part: &QuotePart, depth: usize, count: &mut usize) -> Result<Vec<u8>> {
    *count += 1;
    check(depth <= 8 && *count <= 256, "MESSAGE_QUOTE_LIMIT")?;
    match part {
        QuotePart::Text(text) => {
            check(
                !text.is_empty() && text.len() <= 65536 && !text.contains('\0'),
                "MESSAGE_ARGUMENTS",
            )?;
            Ok(codec::bytes(1, codec::bytes(1, text)))
        }
        QuotePart::Reply {
            sequence,
            sender,
            time,
            content,
        } => {
            check(*sequence > 0 && *sender > 0, "MESSAGE_ARGUMENTS")?;
            let mut body = [
                codec::uint(1, (*sequence).into()),
                codec::uint(2, (*sender).into()),
                codec::uint(3, (*time).into()),
            ]
            .concat();
            for part in content {
                body.extend(codec::bytes(5, quote_element(part, depth + 1, count)?));
                check(body.len() <= 128 * 1024, "MESSAGE_QUOTE_LIMIT")?;
            }
            Ok(codec::bytes(45, body))
        }
    }
}
pub enum OutgoingSegment {
    PrivateFile(Vec<u8>),
    ForwardFile(Vec<u8>),
    Media {
        info: Vec<u8>,
        business: u32,
        compatibility: Vec<u8>,
    },
    Json(String),
    Xml {
        data: String,
        service: u32,
    },
    Text(String),
    Face(u32),
    At {
        uin: u32,
        uid: String,
    },
    Reply {
        sequence: u32,
        sender: u32,
        time: u32,
    },
    QuotedReply {
        sequence: u32,
        sender: u32,
        time: u32,
        text: String,
    },
    NestedReply(QuotePart),
}
impl OutgoingSegment {
    pub fn log_summary(&self) -> String {
        match self {
            Self::Text(text) => safe_log_text(&text.chars().take(1000).collect::<String>()),
            Self::Face(id) => format!("[表情:{id}]"),
            Self::At { uin: 0, .. } => "@全体成员".into(),
            Self::At { uin, .. } => format!("@{uin}"),
            Self::Media {
                business: 10 | 20, ..
            } => "[图片]".into(),
            Self::Media {
                business: 11 | 21, ..
            } => "[视频]".into(),
            Self::Media {
                business: 12 | 22, ..
            } => "[语音]".into(),
            Self::Media { .. } => "[媒体]".into(),
            Self::PrivateFile(_) => "[文件]".into(),
            Self::ForwardFile(_) => "[合并转发]".into(),
            Self::Json(_) => "[JSON消息]".into(),
            Self::Xml { .. } => "[XML消息]".into(),
            Self::Reply { .. } | Self::QuotedReply { .. } | Self::NestedReply(_) => "[回复]".into(),
        }
    }
}
pub fn encode_message(
    target: &Target,
    segments: &[OutgoingSegment],
    seq: u32,
    random: u32,
) -> Result<Vec<u8>> {
    check(
        !segments.is_empty() && segments.len() <= 256 && seq != 0 && random != 0,
        "MESSAGE_ARGUMENTS",
    )?;
    if let [OutgoingSegment::PrivateFile(extra)] = segments {
        let Target::Private { uid, .. } = target else {
            return Err(Error {
                code: "FILE_TARGET_INVALID",
            });
        };
        check(
            uid.starts_with("u_") && uid.len() <= 128 && extra.len() <= 65536,
            "FILE_ARGUMENTS",
        )?;
        return Ok([
            codec::bytes(
                1,
                codec::bytes(15, [codec::uint(2, 4), codec::bytes(8, uid)].concat()),
            ),
            codec::bytes(2, [codec::uint(1, 1), codec::uint(2, 0)].concat()),
            codec::bytes(3, codec::bytes(2, extra)),
            codec::uint(4, seq.into()),
            codec::uint(5, random.into()),
            codec::bytes(6, []),
            codec::uint(8, 0),
            codec::uint(9, 0),
            codec::bytes(12, codec::uint(1, crate::clock_micros()? / 1_000_000)),
            codec::uint(14, 0),
        ]
        .concat());
    }
    let mut elems = Vec::new();
    for segment in segments {
        let field = match segment {
            OutgoingSegment::NestedReply(quote) => {
                check(
                    matches!(quote, QuotePart::Reply { .. }),
                    "MESSAGE_ARGUMENTS",
                )?;
                quote_element(quote, 0, &mut 0)?
            }
            OutgoingSegment::ForwardFile(raw) => {
                check(raw.len() <= 65536, "FILE_METADATA_LIMIT")?;
                raw.clone()
            }
            OutgoingSegment::PrivateFile(_) => {
                return Err(Error {
                    code: "FILE_SEGMENT_COMBINATION",
                });
            }
            OutgoingSegment::Media { info, business, .. } => {
                check(
                    info.len() <= 65536 && matches!(business, 10 | 20 | 12 | 22 | 11 | 21),
                    "MEDIA_ARGUMENTS",
                )?;
                codec::bytes(
                    53,
                    [
                        codec::uint(1, 48),
                        codec::bytes(2, info),
                        codec::uint(3, (*business).into()),
                    ]
                    .concat(),
                )
            }
            OutgoingSegment::Json(data) => {
                check(
                    serde_json::from_str::<serde_json::Value>(data).is_ok(),
                    "CARD_FORMAT",
                )?;
                codec::bytes(51, codec::bytes(1, crate::forward::deflated(data)?))
            }
            OutgoingSegment::Xml { data, service } => {
                check(roxmltree::Document::parse(data).is_ok(), "CARD_FORMAT")?;
                codec::bytes(
                    12,
                    [
                        codec::bytes(1, crate::forward::deflated(data)?),
                        codec::uint(2, (*service).into()),
                    ]
                    .concat(),
                )
            }
            OutgoingSegment::Text(text) => {
                check(
                    !text.is_empty() && text.len() <= 65536 && !text.contains('\0'),
                    "MESSAGE_ARGUMENTS",
                )?;
                codec::bytes(1, codec::bytes(1, text))
            }
            OutgoingSegment::Face(id) => {
                check(*id < 260, "FACE_CATALOG_REQUIRED")?;
                codec::bytes(2, codec::uint(1, (*id).into()))
            }
            OutgoingSegment::At { uin, uid } => {
                check(
                    (*uin == 0 && uid == "all") || (*uin > 0 && uid.starts_with("u_")),
                    "MENTION_UID_REQUIRED",
                )?;
                let reserve = [
                    codec::uint(3, if *uin == 0 { 1 } else { 2 }),
                    codec::uint(4, (*uin).into()),
                    codec::uint(5, 0),
                    codec::bytes(9, uid),
                ]
                .concat();
                let text = if *uin == 0 {
                    "@全体成员 ".to_owned()
                } else {
                    format!("@{uin} ")
                };
                codec::bytes(
                    1,
                    [codec::bytes(1, text), codec::bytes(12, reserve)].concat(),
                )
            }
            OutgoingSegment::Reply {
                sequence,
                sender,
                time,
            } => codec::bytes(
                45,
                [
                    codec::uint(1, (*sequence).into()),
                    codec::uint(2, (*sender).into()),
                    codec::uint(3, (*time).into()),
                ]
                .concat(),
            ),
            OutgoingSegment::QuotedReply {
                sequence,
                sender,
                time,
                text,
            } => {
                check(
                    *sequence > 0
                        && *sender > 0
                        && !text.is_empty()
                        && text.len() <= 65536
                        && !text.contains('\0'),
                    "MESSAGE_ARGUMENTS",
                )?;
                codec::bytes(
                    45,
                    [
                        codec::uint(1, (*sequence).into()),
                        codec::uint(2, (*sender).into()),
                        codec::uint(3, (*time).into()),
                        codec::bytes(5, codec::bytes(1, codec::bytes(1, text))),
                    ]
                    .concat(),
                )
            }
        };
        elems.extend(codec::bytes(2, field));
        check(elems.len() <= 128 * 1024, "MESSAGE_ARGUMENTS")?;
    }
    let route = match target {
        Target::Private { uid, uin } => {
            check(
                (uid.is_empty() && uin.is_some())
                    || (uid.starts_with("u_")
                        && uid.len() <= 128
                        && uid
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))),
                "MESSAGE_ARGUMENTS",
            )?;
            check(uin.is_none_or(|n| n > 0), "MESSAGE_ARGUMENTS")?;
            check(
                segments.iter().all(|s| {
                    matches!(
                        s,
                        OutgoingSegment::Text(_)
                            | OutgoingSegment::Face(_)
                            | OutgoingSegment::Json(_)
                            | OutgoingSegment::Xml { .. }
                            | OutgoingSegment::Media { .. }
                            | OutgoingSegment::Reply { .. }
                            | OutgoingSegment::QuotedReply { .. }
                            | OutgoingSegment::NestedReply(_)
                    )
                }),
                "PRIVATE_SEGMENT_UNSUPPORTED",
            )?;
            codec::bytes(
                1,
                [
                    uin.map_or_else(Vec::new, |n| codec::uint(1, n.into())),
                    if uid.is_empty() {
                        vec![]
                    } else {
                        codec::bytes(2, uid)
                    },
                ]
                .concat(),
            )
        }
        Target::Group { group_uin } => {
            let n = group_uin.parse::<u32>().map_err(|_| Error {
                code: "MESSAGE_ARGUMENTS",
            })?;
            check(n > 0 && n.to_string() == *group_uin, "MESSAGE_ARGUMENTS")?;
            codec::bytes(2, codec::uint(1, n as u64))
        }
        Target::Temporary {
            group_uin,
            uid,
            uin,
        } => {
            check(
                *group_uin > 0
                    && *uin > 0
                    && uid.starts_with("u_")
                    && uid.len() <= 128
                    && uid
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
                "MESSAGE_ARGUMENTS",
            )?;
            codec::bytes(
                3,
                [codec::uint(3, (*group_uin).into()), codec::bytes(4, uid)].concat(),
            )
        }
    };
    let private = !matches!(target, Target::Group { .. });
    // A single direct-private voice may include server-issued RichText playback
    // data. Keep unknown playback extensions byte-for-byte, never synthesize it.
    if matches!(target, Target::Private { .. }) {
        let voices: Vec<_> = segments
            .iter()
            .filter_map(|s| match s {
                OutgoingSegment::Media {
                    business: 12,
                    compatibility,
                    ..
                } => Some(compatibility),
                _ => None,
            })
            .collect();
        if let [compatibility] = voices.as_slice()
            && !compatibility.is_empty()
        {
            check(compatibility.len() <= 65536, "VOICE_COMPATIBILITY_INVALID")?;
            let fields = codec::decode(compatibility, 128)?;
            check(
                codec::blob(&fields, 4)?.is_some_and(|b| !b.is_empty())
                    && fields.iter().all(|f| f.number != 2),
                "VOICE_COMPATIBILITY_INVALID",
            )?;
            elems.extend_from_slice(compatibility);
        }
    }
    let mut body = [
        codec::bytes(1, route),
        codec::bytes(
            2,
            [
                codec::uint(1, 1),
                codec::uint(2, 0),
                codec::uint(3, if private { 11 } else { 0 }),
            ]
            .concat(),
        ),
        codec::bytes(3, codec::bytes(1, elems)),
        codec::uint(4, seq as u64),
        codec::uint(5, random as u64),
    ]
    .concat();
    if private {
        body.extend(codec::bytes(6, []));
        body.extend(codec::bytes(
            12,
            codec::uint(1, crate::clock_micros()? / 1_000_000),
        ));
    }
    Ok(body)
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendResult {
    pub delivery: &'static str,
    pub reason: &'static str,
    pub business_code: Option<u32>,
    pub message_sequence: Option<String>,
    pub time_seconds: Option<u32>,
    #[serde(skip)]
    pub client_sequence: Option<u32>,
    #[serde(skip)]
    pub random: Option<u32>,
}
/// A successful business receipt proves server acceptance, not recipient display.
/// Extra fields are compatibility data and must not override an otherwise valid receipt.
pub fn send_result(r: &crate::sso::Response, uin: &str, sequence: u32) -> Result<SendResult> {
    send_result_for(r, uin, sequence, false)
}
pub fn send_result_for(
    r: &crate::sso::Response,
    uin: &str,
    sequence: u32,
    private: bool,
) -> Result<SendResult> {
    check(
        r.command == crate::sso::SEND && r.sequence == sequence,
        "SEND_RESPONSE_MISMATCH",
    )?;
    check(
        r.encryption == 1 && r.uin == uin,
        "SEND_AUTHENTICATION_MISMATCH",
    )?;
    let mut out = SendResult {
        delivery: "unknown",
        reason: "sso-rejected",
        business_code: None,
        message_sequence: None,
        time_seconds: None,
        client_sequence: None,
        random: None,
    };
    if r.return_code != 0 {
        return Ok(out);
    }
    let f = fields(&r.body)?;
    let word = |f: &[Field<'_>], n| -> Result<Option<u32>> {
        let v = codec::scalar(f, n)?;
        check(
            v.is_none_or(|v| v <= u32::MAX as u64),
            "SEND_RESPONSE_FORMAT",
        )?;
        Ok(v.map(|v| v as u32))
    };
    let blob = |f: &[Field<'_>], n| -> Result<()> {
        if let Some(b) = codec::blob(f, n)? {
            check(b.len() <= 65536, "SEND_RESPONSE_LIMIT")?;
        }
        Ok(())
    };
    for n in [2, 7, 13, 16] {
        blob(&f, n)?;
    }
    if let Some(b) = codec::blob(&f, 2)? {
        check(std::str::from_utf8(b).is_ok(), "SEND_RESPONSE_FORMAT")?;
    }
    let code = word(&f, 1)?.unwrap_or(0);
    let six = word(&f, 6)?.unwrap_or(0);
    let time = word(&f, 3)?;
    let seq = word(&f, if private { 14 } else { 11 })?;
    codec::scalar(&f, 14)?;
    codec::scalar(&f, 15)?;
    out.business_code = Some(code);
    out.time_seconds = time;
    out.message_sequence = seq.map(|v| v.to_string());
    let mut detail_type = 0;
    let mut detail_code = 0i32;
    if let Some(b) = codec::blob(&f, 7)? {
        let d = fields(b)?;
        detail_type = word(&d, 1)?.unwrap_or(0);
        let v = codec::scalar(&d, 2)?.unwrap_or(0);
        check(
            v <= u32::MAX as u64 || v >= 0xffffffff80000000,
            "SEND_RESPONSE_FORMAT",
        )?;
        detail_code = v as i32;
        for n in [3, 4] {
            blob(&d, n)?;
        }
        if let Some(b) = codec::blob(&d, 3)? {
            check(std::str::from_utf8(b).is_ok(), "SEND_RESPONSE_FORMAT")?;
        }
    }
    let special = code == 241 || (code == 46 && six == 77);
    let (delivery, reason) = if code != 0 && !special {
        ("server-rejected", "business-rejected")
    } else if detail_type == 2 && detail_code != 0 {
        ("server-rejected", "server-dropped")
    } else if special {
        ("unknown", "special-result")
    } else if seq.unwrap_or(0) == 0 {
        ("unknown", "missing-message-identity")
    } else {
        ("server-accepted", "normal-response")
    };
    out.delivery = delivery;
    out.reason = reason;
    Ok(out)
}
