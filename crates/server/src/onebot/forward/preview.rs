use super::*;

/// Human-readable card text is distinct from OneBot's CQ-escaped raw_message.
pub(super) fn message(parts: &[Value]) -> String {
    let mut text = String::new();
    let mut remaining = 40;
    for part in parts {
        let data = &part["data"];
        let value = match part["type"].as_str() {
            Some("text") => data["text"].as_str().unwrap_or("").to_owned(),
            Some("image") => data["summary"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(if integer(&data["sub_type"]) == Some(1) {
                    "[动画表情]"
                } else {
                    "[图片]"
                })
                .to_owned(),
            Some("video") => "[视频]".into(),
            Some("record") => "[语音]".into(),
            Some("file" | "flash_file") => "[文件]".into(),
            Some("face" | "mface") => "[表情]".into(),
            Some("reply") => "[回复]".into(),
            Some("node" | "forward") => data["prompt"].as_str().unwrap_or("[聊天记录]").to_owned(),
            Some("json" | "xml") => "[卡片]".into(),
            Some("markdown") => "[Markdown]".into(),
            Some("at") if data["qq"] == "all" => "@全体成员".into(),
            Some("at") => match &data["qq"] {
                Value::String(qq) => format!("@{qq}"),
                Value::Number(qq) => format!("@{qq}"),
                _ => "@成员".into(),
            },
            _ => "[消息]".into(),
        };
        for ch in value.chars().take(remaining) {
            text.push(ch);
            remaining -= 1;
        }
        if remaining == 0 {
            break;
        }
    }
    text
}

pub(in crate::onebot) struct Card<'a> {
    pub source: &'a str,
    pub summary: String,
    pub prompt: &'a str,
    count: usize,
}
impl<'a> Card<'a> {
    pub(in crate::onebot) fn new(
        value: &'a Value,
        group: bool,
        count: Option<usize>,
    ) -> Result<Self, Value> {
        let default_source = if group {
            "群聊的聊天记录"
        } else {
            "聊天记录"
        };
        let default_summary =
            count.map_or_else(|| "查看转发消息".into(), |n| format!("查看{n}条转发消息"));
        Ok(Self {
            source: string(
                value,
                "source",
                value["title"].as_str().or(Some(default_source)),
            )?,
            summary: string(value, "summary", Some(&default_summary))?.to_owned(),
            prompt: string(value, "prompt", Some("[聊天记录]"))?,
            count: count.unwrap_or(1),
        })
    }
    pub(in crate::onebot) fn xml(&self, resource: &str, key: &str, news: &[String]) -> String {
        core::forward::preview(
            resource,
            key,
            self.count,
            self.source,
            &self.summary,
            self.prompt,
            news,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_news_uses_readable_labels_without_resource_ids_or_cq_escaping() {
        let previews = [
            json!({"type":"image","data":{"file":"private-image-id","url":"https://private.invalid/image"}}),
            json!({"type":"video","data":{"file":"private-video-id"}}),
            json!({"type":"image","data":{"file":"private-other-image-id","summary":"[图片]"}}),
        ].map(|part| format!("Autumn_Wing: {}", message(&[part])));
        assert_eq!(
            previews,
            [
                "Autumn_Wing: [图片]",
                "Autumn_Wing: [视频]",
                "Autumn_Wing: [图片]"
            ]
        );
        let xml = Card::new(&Value::Null, true, Some(3))
            .unwrap()
            .xml("resource", "key", &previews);
        assert!(xml.contains("群聊的聊天记录"));
        assert!(xml.contains("查看3条转发消息"));
        assert!(xml.contains("tSum=\"3\""));
        assert!(!xml.contains("[CQ:") && !xml.contains("private-"));
        let parts = segments(&json!({"message":"文字 &amp; &#91;原文&#93;[CQ:image,file=private-id][CQ:video,file=other-id]"})).unwrap();
        assert_eq!(message(&parts), "文字 & [原文][图片][视频]");
        assert_eq!(
            message(&[json!({"type":"text","data":{"text":"[CQ:image,file=literal]"}})]),
            "[CQ:image,file=literal]"
        );
    }

    #[test]
    fn preview_preserves_media_summaries_unicode_and_other_segment_labels() {
        assert_eq!(
            message(&[json!({"type":"image","data":{"summary":"自定义图片摘要"}})]),
            "自定义图片摘要"
        );
        for subtype in [json!(1), json!("1")] {
            assert_eq!(
                message(&[json!({"type":"image","data":{"sub_type":subtype}})]),
                "[动画表情]"
            );
        }
        for (kind, label) in [
            ("record", "[语音]"),
            ("file", "[文件]"),
            ("face", "[表情]"),
            ("reply", "[回复]"),
            ("forward", "[聊天记录]"),
            ("json", "[卡片]"),
            ("xml", "[卡片]"),
        ] {
            assert_eq!(
                message(&[
                    json!({"type":kind,"data":{"file":"private-id","data":"private-payload"}})
                ]),
                label
            );
        }
        assert_eq!(
            message(&segments(&json!({"message":"[CQ:at,qq=all][CQ:at,qq=42]你好"})).unwrap()),
            "@全体成员@42你好"
        );
        assert_eq!(
            message(&[json!({"type":"text","data":{"text":"😀汉".repeat(30)}})]),
            "😀汉".repeat(20)
        );
    }

    #[test]
    fn card_defaults_count_all_nodes_and_keep_explicit_overrides() {
        for group in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let parts = [
                json!({"type":"forward","data":{"id":"resource","count":12,"news":["first","second","third","fourth"]}}),
            ];
            let encoded = outgoing(root.path(), 42, &parts, !group).unwrap();
            let core::message::OutgoingSegment::Xml { data, service } = &encoded[0] else {
                panic!("forward card missing");
            };
            assert_eq!(*service, 35);
            assert!(data.contains("查看12条转发消息"));
            assert!(data.contains("tSum=\"12\""));
            assert!(data.contains(if group {
                "<source name=\"群聊的聊天记录\""
            } else {
                "<source name=\"聊天记录\""
            }));
        }
        let custom = json!({"source":"自定义 & 标题","title":"备用标题","summary":"自定义摘要","prompt":"自定义提示","news":[{"text":"自定义预览"}]});
        let card = Card::new(&custom, true, Some(7)).unwrap();
        let xml = card.xml("resource", "key", &preview_news(&custom).unwrap().unwrap());
        assert!(
            xml.contains("自定义 &amp; 标题")
                && xml.contains("自定义摘要")
                && xml.contains("自定义提示")
                && xml.contains("自定义预览")
        );
        assert_eq!(
            Card::new(&json!({"title":"嵌套标题"}), true, Some(2))
                .unwrap()
                .source,
            "嵌套标题"
        );
        assert_eq!(
            Card::new(&Value::Null, false, None).unwrap().summary,
            "查看转发消息"
        );
    }
}
