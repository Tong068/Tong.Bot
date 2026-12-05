use tong_core::{
    codec::{self, bytes as b, uint as u},
    forward, media,
    message::{self, OutgoingSegment},
};
#[test]
fn forward_roundtrip_binds_resource_and_preserves_nodes() {
    let node = forward::node(
        "u_owner",
        123,
        "name & <",
        456,
        &[OutgoingSegment::Text("hello".into())],
    )
    .unwrap();
    let encoded = forward::upload("u_owner", Some(100), &[node]).unwrap();
    let f = codec::decode(&encoded, 32).unwrap();
    let info = codec::decode(codec::blob(&f, 2).unwrap().unwrap(), 32).unwrap();
    let rsp = b(
        1,
        [
            b(3, "resource"),
            b(4, codec::blob(&info, 4).unwrap().unwrap()),
        ]
        .concat(),
    );
    let messages = forward::download_response(&rsp, "resource").unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].sender_uin.as_deref(), Some("123"));
    assert_eq!(messages[0].segments[0].cq(), "hello");
    assert!(forward::download_response(&rsp, "wrong").is_err());
    assert!(message::decode(&[]).is_err());
    assert!(forward::upload_response(&[]).is_err());
    assert!(forward::download_response(&b(1, b(4, "not gzip")), "resource").is_err());
    let xml = forward::preview("a&b", "a\"", 1, "<title>", "x", "y", &[]);
    assert!(xml.contains("a&amp;b"));
    assert!(xml.contains("&lt;title&gt;"));
    use std::io::Write;
    let mut compressor = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    compressor.write_all(&vec![0; 8 * 1024 * 1024 + 1]).unwrap();
    assert_eq!(
        forward::download_response(&b(1, b(4, compressor.finish().unwrap())), "resource")
            .err()
            .unwrap()
            .code,
        "FORWARD_SIZE_LIMIT"
    );
}

#[test]
fn forward_quote_decodes_embedded_media_and_caps_recursive_sources() {
    let video = [
        b(1, "quoted-video"),
        b(2, [7; 16]),
        b(3, "old.mp4"),
        u(6, 100),
    ]
    .concat();
    let quote = [u(1, 42), u(2, 123), u(3, 456), b(5, b(19, video))].concat();
    let node = |quote: Vec<u8>| {
        [
            b(1, [u(1, 123), b(8, u(1, 456))].concat()),
            b(2, [u(1, 9), u(4, 1), u(5, 2), u(6, 456)].concat()),
            b(3, b(1, b(2, b(45, quote)))),
        ]
        .concat()
    };
    let decoded = message::decode_forward(&node(quote)).unwrap();
    assert!(decoded.complete_text);
    assert_eq!(decoded.resources[0].id, "quoted-video");
    assert_eq!(decoded.resources[0].group, Some(456));
    let mut raw = forward::node(
        "u_owner",
        123,
        "fixture",
        456,
        &[OutgoingSegment::Text("leaf".into())],
    )
    .unwrap();
    for depth in 0..10 {
        let inner = message::decode_forward(&raw).unwrap();
        raw = node(
            [
                u(1, inner.sequence.parse().unwrap()),
                u(2, 123),
                u(3, 456),
                b(9, raw),
            ]
            .concat(),
        );
        assert_eq!(
            message::decode_forward(&raw).unwrap().complete_text,
            depth < 8
        );
    }
    assert!(
        !message::decode_forward(&raw).unwrap().complete_text,
        "quote depth cannot overflow or silently appear complete"
    );
}
#[test]
fn quoted_private_media_uses_source_participants_instead_of_forward_sender() {
    let video = [
        b(1, "quoted-private"),
        b(2, [7; 16]),
        b(3, "old.mp4"),
        u(6, 100),
    ]
    .concat();
    let source = |sender, recipient| {
        [
            b(1, [u(1, sender), u(5, recipient)].concat()),
            b(2, [u(1, 9), u(4, 1), u(5, 42), u(6, 456)].concat()),
            b(3, b(1, b(2, b(19, &video)))),
        ]
        .concat()
    };
    for (sender, recipient, expected) in [(12, 999, Some(12)), (999, 12, Some(12)), (12, 34, None)]
    {
        let outer = [
            b(1, [u(1, 77), u(5, 999)].concat()),
            b(2, [u(1, 9), u(4, 9), u(5, 10), u(6, 789)].concat()),
            b(
                3,
                b(
                    1,
                    b(
                        2,
                        b(
                            45,
                            [
                                u(1, 42),
                                u(2, sender),
                                u(3, 456),
                                b(9, source(sender, recipient)),
                            ]
                            .concat(),
                        ),
                    ),
                ),
            ),
        ]
        .concat();
        let decoded = message::decode_forward(&outer).unwrap();
        let resources = decoded.resources_for_owner(999);
        assert_eq!(resources.len(), 1);
        assert_eq!(resources[0].id, "quoted-private");
        assert_eq!(resources[0].peer, expected);
    }
    for (author, expected) in [(77, Some(77)), (999, Some(77)), (12, None)] {
        let raw = [
            b(1, [u(1, 77), u(5, 999)].concat()),
            b(2, [u(1, 9), u(4, 9), u(5, 10), u(6, 789)].concat()),
            b(
                3,
                b(
                    1,
                    b(
                        2,
                        b(
                            45,
                            [u(1, 42), u(2, author), u(3, 456), b(5, b(19, &video))].concat(),
                        ),
                    ),
                ),
            ),
        ]
        .concat();
        let decoded = message::decode_forward(&raw).unwrap();
        let resources = decoded.resources_for_owner(999);
        assert_eq!(resources[0].peer, expected);
        let message::Segment::Source {
            content: Some(quote),
            ..
        } = &decoded.segments[0]
        else {
            panic!("quote")
        };
        assert_eq!(
            quote.sender_uin.as_deref(),
            Some(author.to_string().as_str())
        );
    }
}

#[test]
fn forwarded_legacy_media_keeps_explicit_source_group() {
    let video = [b(1, "old-video"), b(2, [7; 16]), b(3, "old.mp4"), u(6, 100)].concat();
    let raw = [
        b(1, [u(1, 123), b(8, u(1, 456))].concat()),
        b(2, [u(1, 9), u(4, 1), u(5, 2), u(6, 1700000000)].concat()),
        b(3, b(1, b(2, b(19, video)))),
    ]
    .concat();
    let decoded = message::decode_forward(&raw).unwrap();
    assert_eq!(decoded.kind, "group");
    assert_eq!(decoded.group_uin.as_deref(), Some("456"));
    assert_eq!(decoded.resources[0].group, Some(456));
    assert_eq!(
        media::legacy_video::download_request(&decoded.resources[0], 789)
            .unwrap()
            .0,
        "PttCenterSvr.GroupShortVideoDownReq"
    );
    assert!(message::decode(&raw).is_err());
}
#[test]
fn group_forward_nodes_carry_file_and_all_media_context_without_recipient_cache() {
    fn nt(id: &str, business: u32) -> OutgoingSegment {
        OutgoingSegment::Media {
            business,
            compatibility: vec![],
            info: b(
                1,
                b(
                    1,
                    [
                        b(
                            1,
                            [
                                u(1, 10),
                                b(2, "11".repeat(16)),
                                b(3, "22".repeat(20)),
                                b(4, "fixture"),
                            ]
                            .concat(),
                        ),
                        b(2, id),
                    ]
                    .concat(),
                ),
            ),
        }
    }
    fn file(id: &str, bus: u32) -> OutgoingSegment {
        let resource = media::Resource {
            id: id.into(),
            kind: "file".into(),
            name: "fixture.bin".into(),
            size: 10,
            md5: "11".repeat(16),
            sha1: "22".repeat(20),
            index: vec![],
            info: vec![],
            group: Some(456),
            url: String::new(),
            file: Some(media::FileReference {
                peer: 456,
                hash: String::new(),
                bus,
            }),
            peer: Some(456),
        };
        OutgoingSegment::ForwardFile(tong_core::file_upload::group_forward(&resource).unwrap())
    }
    let parts = vec![
        OutgoingSegment::Text("before".into()),
        file("file-102", 102),
        nt("image", 20),
        file("file-104", 104),
        nt("voice", 22),
        nt("video", 21),
        OutgoingSegment::Text("after".into()),
    ];
    let node = forward::node_with_group("u_owner", 123, "original sender", 456, &parts, Some(456))
        .unwrap();
    let decoded = message::decode_forward(&node).unwrap();
    assert_eq!(decoded.group_uin.as_deref(), Some("456"));
    assert_eq!(decoded.sender_uin.as_deref(), Some("123"));
    assert_eq!(decoded.sender_name.as_deref(), Some("original sender"));
    assert_eq!(decoded.time_seconds, "456");
    assert_eq!(
        decoded.segments.iter().map(|s| s.cq()).collect::<Vec<_>>(),
        [
            "before",
            "[CQ:file,file=file-102]",
            "[CQ:image,file=image]",
            "[CQ:file,file=file-104]",
            "[CQ:record,file=voice]",
            "[CQ:video,file=video]",
            "after"
        ]
    );
    assert_eq!(decoded.resources.len(), 5);
    assert!(decoded.resources.iter().all(|r| r.group == Some(456)));
    for r in &decoded.resources {
        if r.kind != "file" {
            let (command, _) = media::download_request(r, "u_recipient").unwrap();
            assert_eq!(
                command,
                match r.kind.as_str() {
                    "image" => 0x11c4,
                    "record" => 0x126e,
                    _ => 0x11ea,
                }
            );
        } else {
            assert_eq!(r.file.as_ref().unwrap().peer, 456);
        }
    }
    assert!(forward::node_with_group("u_owner", 123, "name", 456, &parts, Some(0)).is_err());
}
#[test]
fn image_metadata_and_highway_ack_are_bounded_and_bound() {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x01\0\0\0\x02".to_vec();
    let img = media::image(&png).unwrap();
    assert_eq!((img.width, img.height), (1, 2));
    png[19] = 0;
    assert!(media::image(&png).is_err());
    assert!(media::image(&[]).is_err());
    let frame = |offset, result| {
        let h = [
            b(1, u(4, 7)),
            b(2, [u(2, 24), u(3, offset), u(4, 12), u(5, result)].concat()),
        ]
        .concat();
        [
            vec![0x28],
            (h.len() as u32).to_be_bytes().to_vec(),
            vec![0; 4],
            h,
            vec![0x29],
        ]
        .concat()
    };
    assert!(media::acknowledgment(&frame(0, 0), 24, 0, 12, 7).is_ok());
    assert!(media::acknowledgment(&frame(1, 0), 24, 0, 12, 7).is_err());
    assert!(media::acknowledgment(&frame(0, 7), 24, 0, 12, 7).is_err());
    assert!(media::acknowledgment(&frame(0, 0), 24, 0, 12, 8).is_err());
    let file = [
        u(1, img.size.into()),
        b(2, hex::encode(&img.md5)),
        b(3, hex::encode(&img.sha1)),
    ]
    .concat();
    let rsp = codec::decode(
        &b(2, b(6, b(1, b(1, [b(1, file), b(2, "id&x")].concat())))),
        128,
    )
    .unwrap();
    let result = media::image_response(&rsp, &img, &[], true).unwrap();
    assert!(result.url.ends_with("appid=1407&fileid=id%26x"));
    let wrong = media::image(b"GIF89a\x01\0\x01\0").unwrap();
    assert!(media::image_response(&rsp, &wrong, &[], true).is_err());
}

#[test]
fn private_forward_single_file_preserves_every_rich_element_and_rejects_a_second_file() {
    let file = || {
        OutgoingSegment::PrivateFile(b(
            1,
            [
                b(3, "file-id"),
                b(4, [0x11; 16]),
                b(5, "fixture.bin"),
                u(6, 10),
                b(57, "hash"),
            ]
            .concat(),
        ))
    };
    let nt = |id: &str, business| OutgoingSegment::Media {
        business,
        compatibility: vec![],
        info: b(
            1,
            b(
                1,
                [
                    b(
                        1,
                        [
                            u(1, 10),
                            b(2, "11".repeat(16)),
                            b(3, "22".repeat(20)),
                            b(4, "fixture"),
                        ]
                        .concat(),
                    ),
                    b(2, id),
                ]
                .concat(),
            ),
        ),
    };
    let parts = vec![
        OutgoingSegment::Text("before".into()),
        file(),
        nt("image", 10),
        nt("voice", 12),
        nt("video", 11),
        OutgoingSegment::Text("after".into()),
    ];
    let raw = forward::node_with_group("u_owner", 42, "sender", 123, &parts, None).unwrap();
    let decoded = message::decode_forward(&raw).unwrap();
    assert!(decoded.complete_text);
    assert_eq!(decoded.sender_uin.as_deref(), Some("42"));
    assert_eq!(decoded.time_seconds, "123");
    // FileExtra has one independent slot; it is not a second rich element.
    assert_eq!(decoded.resources.len(), 4);
    for id in ["file-id", "image", "voice", "video"] {
        assert!(decoded.resources.iter().any(|r| r.id == id));
    }
    assert_eq!(
        decoded
            .segments
            .iter()
            .filter_map(|s| match s {
                message::Segment::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>(),
        ["before", "after"]
    );
    assert!(
        forward::node_with_group("u_owner", 42, "sender", 123, &[file(), file()], None).is_err()
    );
}
