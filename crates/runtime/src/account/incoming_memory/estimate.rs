//! Admission charges follow the expanded object, including compressed cards
//! and nested quotes. Wire length alone cannot account for those allocations.
use crate::core::{
    media::{FileReference, Resource},
    message::{Message, Segment},
};
use std::mem::size_of;

/// Reserve for the retained message plus event projection, CQ/JSON escaping,
/// storage serialization and transient copies. This is a conservative estimate,
/// not an allocator/RSS measurement. A message exceeding the shared budget
/// takes the whole budget rather than being rejected or truncated.
pub(super) fn estimate(message: &Message, raw_len: usize) -> usize {
    let retained = message_heap(message).saturating_add(size_of::<Message>());
    raw_len
        .saturating_mul(8)
        .max(retained.saturating_mul(6).saturating_add(raw_len))
        .saturating_add(4096)
        .min(super::BUDGET)
}

// Include allocator bookkeeping/alignment slack for each nonempty allocation.
fn allocation(bytes: usize) -> usize {
    if bytes == 0 {
        0
    } else {
        bytes.saturating_add(32)
    }
}

fn total(values: impl IntoIterator<Item = usize>) -> usize {
    values.into_iter().fold(0, usize::saturating_add)
}

fn string(value: &String) -> usize {
    allocation(value.capacity())
}

fn optional(value: &Option<String>) -> usize {
    value.as_ref().map_or(0, string)
}

fn vector<T>(value: &Vec<T>) -> usize {
    allocation(value.capacity().saturating_mul(size_of::<T>()))
}

fn message_heap(message: &Message) -> usize {
    // Exhaustive destructuring makes newly added owning fields require an
    // explicit accounting decision instead of silently undercharging them.
    let Message {
        event_id,
        kind: _,
        sender_uin,
        sender_uid,
        sub_app_id: _,
        recipient_uin,
        recipient_uid,
        group_uin,
        temporary_group_uin,
        group_name,
        sender_name,
        sender_nickname,
        sender_role: _,
        message_id,
        message_uid,
        sequence,
        client_sequence: _,
        nt_sequence: _,
        random: _,
        time_seconds,
        text,
        segments,
        resources,
        complete_text: _,
        unsupported_fields,
        unsupported_details,
    } = message;
    total([
        string(event_id),
        total(
            [
                sender_uin,
                sender_uid,
                recipient_uin,
                recipient_uid,
                group_uin,
                temporary_group_uin,
                group_name,
                sender_name,
                sender_nickname,
                message_uid,
            ]
            .into_iter()
            .map(optional),
        ),
        total(
            [message_id, sequence, time_seconds, text]
                .into_iter()
                .map(string),
        ),
        vector(segments),
        total(segments.iter().map(segment_heap)),
        vector(resources),
        total(resources.iter().map(resource_heap)),
        vector(unsupported_fields),
        vector(unsupported_details),
        total(unsupported_details.iter().map(crate::memory::json_heap)),
    ])
}

fn segment_heap(segment: &Segment) -> usize {
    match segment {
        Segment::Text { text } => string(text),
        Segment::At { qq } => string(qq),
        Segment::Face { id } => string(id),
        Segment::Image { file }
        | Segment::Video { file }
        | Segment::Record { file }
        | Segment::File { file } => string(file),
        Segment::FlashFile {
            fileset_id,
            file_name,
            file_size: _,
            expire_time: _,
            thumb_url,
        } => total([fileset_id, file_name, thumb_url].into_iter().map(string)),
        Segment::Forward { id, name } => string(id).saturating_add(optional(name)),
        Segment::Xml { data } | Segment::Json { data } => string(data),
        Segment::Source {
            sequence: _,
            sender: _,
            time: _,
            content,
        } => content.as_ref().map_or(0, |quoted| {
            allocation(size_of::<Message>()).saturating_add(message_heap(quoted))
        }),
    }
}

fn resource_heap(resource: &Resource) -> usize {
    let Resource {
        id,
        kind,
        name,
        size: _,
        md5,
        sha1,
        index,
        info,
        group: _,
        url,
        file,
        peer: _,
    } = resource;
    total([
        total([id, kind, name, md5, sha1, url].into_iter().map(string)),
        vector(index),
        vector(info),
        file.as_ref().map_or(
            0,
            |FileReference {
                 peer: _,
                 hash,
                 bus: _,
             }| string(hash),
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::codec::{bytes as b, uint as u};
    use std::io::Write;

    fn packet(elements: Vec<u8>) -> Vec<u8> {
        [
            b(1, [u(1, 23456789), u(5, 12345678)].concat()),
            b(2, [u(1, 166), u(4, 1), u(5, 1), u(6, 100)].concat()),
            b(3, b(1, elements)),
        ]
        .concat()
    }

    fn card(tag: u32, text: &str) -> Vec<u8> {
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        encoder.write_all(text.as_bytes()).unwrap();
        let payload = [vec![1], encoder.finish().unwrap()].concat();
        b(2, b(tag, b(1, payload)))
    }

    #[test]
    fn compressed_json_and_xml_reserve_for_the_complete_expanded_cards() {
        let json = format!("{{\"content\":\"{}\"}}", "x".repeat(60000));
        let xml = format!("<msg><title>{}</title></msg>", "y".repeat(60000));
        let raw = packet([card(51, &json), card(12, &xml)].concat());
        assert!(raw.len() < 2048);
        let message = crate::core::message::decode(&raw).unwrap();
        assert!(message.complete_text);
        assert!(matches!(&message.segments[0], Segment::Json { data } if data == &json));
        assert!(matches!(&message.segments[1], Segment::Xml { data } if data == &xml));
        let charge = estimate(&message, raw.len());
        assert!(charge >= (json.len() + xml.len()) * 6);
        assert!(charge > (raw.len() * 8 + 4096) * 16);
        assert!(charge < super::super::BUDGET);
    }

    #[test]
    fn quote_resource_spare_capacity_and_diagnostics_are_included() {
        let raw = packet(b(2, b(1, b(1, "short"))));
        let mut message = crate::core::message::decode(&raw).unwrap();
        let initial = estimate(&message, raw.len());
        let mut quote = message.clone();
        quote.text.reserve(32768);
        quote.resources.push(Resource {
            id: "id".into(),
            kind: "file".into(),
            name: "name".into(),
            size: 1,
            md5: String::new(),
            sha1: String::new(),
            index: Vec::with_capacity(8192),
            info: vec![7; 16384],
            group: None,
            url: String::new(),
            file: Some(FileReference {
                peer: 23456789,
                hash: "h".repeat(2048),
                bus: 0,
            }),
            peer: None,
        });
        quote
            .unsupported_details
            .push(serde_json::json!({"nested":[{"shape":"z".repeat(4096)}]}));
        message.segments.push(Segment::Source {
            sequence: 1,
            sender: 23456789,
            time: 100,
            content: Some(Box::new(quote)),
        });
        assert!(
            estimate(&message, raw.len()) >= initial + 6 * (32768 + 8192 + 16384 + 2048 + 4096)
        );

        // This models a future expanded payload larger than today's decoder
        // limits; admission remains possible and exclusively holds the budget.
        message.text.reserve(super::super::BUDGET);
        assert_eq!(estimate(&message, raw.len()), super::super::BUDGET);
        assert_eq!(estimate(&message, usize::MAX), super::super::BUDGET);
    }
}
