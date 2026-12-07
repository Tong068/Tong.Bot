use tong_core::{codec as p, message};
fn raw(name: &str, text: &str) -> Vec<u8> {
    [
        p::bytes(
            1,
            [
                p::uint(1, 12345679),
                p::bytes(
                    8,
                    [
                        p::uint(1, 123456),
                        p::bytes(4, "测试成员"),
                        p::bytes(7, name),
                    ]
                    .concat(),
                ),
            ]
            .concat(),
        ),
        p::bytes(
            2,
            [
                p::uint(1, 82),
                p::uint(4, 1),
                p::uint(5, 1),
                p::uint(6, 100),
            ]
            .concat(),
        ),
        p::bytes(3, p::bytes(1, p::bytes(2, p::bytes(1, p::bytes(1, text))))),
    ]
    .concat()
}
#[test]
fn readable_group_log_uses_packet_names_and_escapes_controls() {
    let m = message::decode(&raw("测试群", "2")).unwrap();
    assert_eq!(
        m.log_line(),
        "[Group: 测试群(123456), Member: 测试成员(12345679)] 2"
    );
    assert!(m.complete_text);
    let m = message::decode(&raw("群\n伪造日志", "\u{1b}[31m\r\ntext")).unwrap();
    assert!(!m.log_line().contains('\n'));
    assert!(!m.log_line().contains('\u{1b}'));
    let mut m = message::decode(&raw("测试群", "部分文字")).unwrap();
    m.complete_text = false;
    m.group_name = None;
    m.sender_name = None;
    assert_eq!(
        m.log_line(),
        "[Group: 未知群(123456), Member: 未知成员(12345679)] 部分文字[未解析消息]"
    );
}

#[test]
fn attachment_briefs_preserve_order_and_do_not_leak_resource_data() {
    use message::Segment::*;
    let mut m = message::decode(&raw("测试群", "看看")).unwrap();
    m.segments = vec![
        Text {
            text: "看看".into(),
        },
        Image {
            file: "private-token-url".into(),
        },
        Text {
            text: "收到".into(),
        },
        Face { id: "14".into() },
        Record {
            file: "secret".into(),
        },
        Video {
            file: "secret".into(),
        },
        File {
            file: "secret".into(),
        },
        Forward {
            id: "secret".into(),
            name: None,
        },
        Json {
            data: "secret".into(),
        },
        Source {
            sequence: 1,
            sender: 1,
            time: 1,
            content: None,
        },
    ];
    assert_eq!(
        m.log_summary(),
        "看看[图片]收到[表情:14][语音][视频][文件][合并转发][JSON消息][回复]"
    );
    assert!(
        m.log_line()
            .ends_with("看看{image}收到{face:14}{ptt}{video}{file}{forward}{json}{reply}")
    );
    assert!(!m.log_line().contains("secret"));
    m.text.clear();
    m.segments = vec![Image {
        file: "secret".into(),
    }];
    assert_eq!(m.log_summary(), "[图片]");
    assert_eq!(
        m.log_line(),
        "[Group: 测试群(123456), Member: 测试成员(12345679)] {image}"
    );
}

#[test]
fn outbound_media_uses_the_same_brief_labels() {
    use message::OutgoingSegment;
    for (business, expected) in [
        (10, "[图片]"),
        (20, "[图片]"),
        (11, "[视频]"),
        (21, "[视频]"),
        (12, "[语音]"),
        (22, "[语音]"),
    ] {
        let segment = OutgoingSegment::Media {
            info: vec![],
            compatibility: vec![],
            business,
        };
        assert_eq!(segment.log_summary(), expected);
    }
}

fn private_raw(name: Option<&str>, text: &str) -> Vec<u8> {
    let mut routing = [p::uint(1, 3457153885), p::uint(5, 12345679)].concat();
    if let Some(name) = name {
        routing.extend(p::bytes(7, p::bytes(6, name)));
    }
    [
        p::bytes(1, routing),
        p::bytes(
            2,
            [
                p::uint(1, 166),
                p::uint(4, 1),
                p::uint(5, 1),
                p::uint(6, 100),
            ]
            .concat(),
        ),
        p::bytes(3, p::bytes(1, p::bytes(2, p::bytes(1, p::bytes(1, text))))),
    ]
    .concat()
}

#[test]
fn private_log_without_nickname_uses_user_fallback() {
    for name in [None, Some("")] {
        let m = message::decode(&private_raw(name, "测试消息")).unwrap();
        assert_eq!(m.kind, "private");
        assert_eq!(m.log_line(), "[Private: 未知用户(3457153885)] 测试消息");
    }
}

#[test]
fn readable_private_log_uses_packet_nickname_and_escapes_controls() {
    let m = message::decode(&private_raw(Some("测试用户"), "你好")).unwrap();
    assert_eq!(m.log_line(), "[Private: 测试用户(3457153885)] 你好");
    let m = message::decode(&private_raw(Some("昵称\n伪造日志"), "\u{1b}[31m\r\ntext")).unwrap();
    assert_eq!(
        m.log_line(),
        "[Private: 昵称\\n伪造日志(3457153885)] \\u{1b}[31m\\r\\ntext"
    );
}
