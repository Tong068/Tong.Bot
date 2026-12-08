use tong_core::{
    codec::{self, bytes as b, uint as u},
    interactions, media, message,
};
fn packet(elements: Vec<u8>) -> Vec<u8> {
    [
        b(1, [u(1, 12345679), b(8, u(1, 34567890))].concat()),
        b(2, [u(1, 82), u(4, 1), u(5, 1), u(6, 1700000000)].concat()),
        b(3, b(1, elements)),
    ]
    .concat()
}
#[test]
fn image_metadata_does_not_add_an_unparsed_message() {
    let hash = [7; 16];
    let legacy = b(8, [b(2, "picture.jpg"), b(13, hash)].concat());
    let info = b(
        1,
        b(
            1,
            [
                b(
                    1,
                    [
                        u(1, 4096),
                        b(2, hex::encode(hash)),
                        b(3, "ab".repeat(20)),
                        b(4, "picture.jpg"),
                    ]
                    .concat(),
                ),
                b(2, "nt-image"),
            ]
            .concat(),
        ),
    );
    let nt = b(53, [u(1, 48), b(2, info), u(3, 20)].concat());
    let metadata = [
        b(9, [u(1, 0), u(2, 0), u(3, 0)].concat()),
        b(16, b(1, "sender info")),
        b(21, b(3, "anonymous name")),
        b(37, [u(6, 0), b(19, b(53, u(1, 4)))].concat()),
    ]
    .concat();
    for image in [legacy.clone(), nt.clone(), [legacy, nt].concat()] {
        // Same structure as the live Mac image: flag=2 and a 64-byte resid.
        for general in [vec![], b(37, [u(6, 2), b(7, "r".repeat(64))].concat())] {
            let metadata = [metadata.clone(), general].concat();
            for grouped in [false, true] {
                let elements = if grouped {
                    b(2, [&image[..], &metadata[..]].concat())
                } else {
                    [b(2, image.clone()), b(2, metadata.clone())].concat()
                };
                let msg = message::decode(&packet(elements)).unwrap();
                assert!(msg.complete_text, "{:?}", msg.unsupported_fields);
                assert!(msg.unsupported_fields.is_empty());
                assert_eq!(msg.segments.len(), 1);
                assert_eq!(msg.log_summary(), "[图片]");
                assert_eq!(
                    msg.log_content(),
                    format!("{{image:{}}}", hex::encode_upper(hash))
                );
            }
        }
    }
}

#[test]
fn image_logs_keep_unknown_content_and_long_message_references_visible() {
    let image = b(2, b(8, [b(2, "picture.jpg"), b(13, [7; 16])].concat()));
    for (extra, tag) in [
        (b(2, b(99, u(1, 1))), 99),
        (b(2, b(9, [0xff])), 9),
        (b(2, u(9, 1)), 9),
        (b(2, b(16, [0xff])), 16),
        (b(2, u(21, 1)), 21),
        (
            b(2, b(37, [u(6, 1), b(7, "long-message-resource")].concat())),
            37,
        ),
        (b(2, b(37, u(6, 1))), 37),
        (
            b(2, b(37, [u(6, 3), b(7, "unknown-resource")].concat())),
            37,
        ),
        (b(2, b(37, [u(6, 2), u(7, 1)].concat())), 37),
        (b(2, b(37, [u(6, 2), u(6, 2)].concat())), 37),
        (b(2, b(37, b(7, "long-message-resource"))), 37),
    ] {
        let msg = message::decode(&packet([image.clone(), extra].concat())).unwrap();
        assert!(!msg.complete_text);
        assert_eq!(msg.unsupported_fields, vec![tag]);
        assert_eq!(msg.log_summary(), "[图片][未解析消息]");
    }
    let empty = message::decode(&packet(b(2, b(16, b(1, "sender info"))))).unwrap();
    assert!(!empty.complete_text);
    assert_eq!(empty.log_summary(), "[未解析消息]");
}

#[test]
fn unsupported_extension_and_quote_diagnostics_exclude_content() {
    let extension = b(
        53,
        [u(1, 999), b(2, b(1, "private-resource")), u(3, 7)].concat(),
    );
    let msg = message::decode(&packet(b(2, &extension))).unwrap();
    assert_eq!(msg.unsupported_fields, vec![53]);
    assert_eq!(msg.unsupported_details[0]["serviceType"], 999);
    assert_eq!(msg.unsupported_details[0]["businessType"], 7);
    assert_eq!(
        msg.unsupported_details[0]["code"],
        "MESSAGE_ELEMENT_UNSUPPORTED"
    );
    assert!(
        !serde_json::to_string(&msg.unsupported_details)
            .unwrap()
            .contains("private-resource")
    );
    let quoted = b(
        45,
        [u(1, 9), u(2, 12345679), u(3, 1700000000), b(5, extension)].concat(),
    );
    let msg = message::decode(&packet(b(2, quoted))).unwrap();
    assert_eq!(msg.unsupported_fields, vec![45]);
    assert_eq!(
        msg.unsupported_details[0]["quotedUnsupportedFields"],
        serde_json::json!([53])
    );
    assert_eq!(
        msg.unsupported_details[0]["quotedUnsupportedDetails"][0]["serviceType"],
        999
    );
    assert!(
        !serde_json::to_string(&msg.unsupported_details)
            .unwrap()
            .contains("private-resource")
    );
}

#[test]
fn legacy_main_images_and_nt_copies_preserve_one_resource() {
    let hash = [7; 16];
    let raw = [
        b(2, "old.jpg"),
        b(13, hash),
        b(15, "/thumbnail"),
        b(16, "/original"),
        u(25, 4096),
    ]
    .concat();
    let resource = media::legacy_image(&raw, 8, Some(34567890)).unwrap();
    assert_eq!(resource.url, "https://gchat.qpic.cn/original");
    assert_eq!(resource.size, 4096);
    let msg = message::decode(&packet(b(2, b(8, &raw)))).unwrap();
    assert_eq!(msg.resources.len(), 1);
    assert_eq!(msg.segments[0].cq(), "[CQ:image,file=old.jpg]");
    assert_eq!(msg.log_summary(), "[图片]");
    assert_eq!(
        msg.log_content(),
        format!("{{image:{}}}", hex::encode_upper(hash))
    );
    assert!(!msg.log_content().contains("https://"));
    let info = b(
        1,
        b(
            1,
            [
                b(
                    1,
                    [
                        u(1, 4096),
                        b(2, hex::encode(hash)),
                        b(3, "ab".repeat(20)),
                        b(4, "new.jpg"),
                    ]
                    .concat(),
                ),
                b(2, "nt-uuid"),
            ]
            .concat(),
        ),
    );
    let nt = b(2, b(53, [u(1, 48), b(2, info), u(3, 20)].concat()));
    let msg = message::decode(&packet([b(2, b(8, raw)), nt].concat())).unwrap();
    assert_eq!(msg.resources.len(), 1);
    assert_eq!(msg.segments.len(), 1);
    assert_eq!(msg.resources[0].id, "nt-uuid");
    assert_eq!(msg.log_summary(), "[图片]");
    assert_eq!(
        msg.log_content(),
        format!("{{image:{}}}", hex::encode_upper(hash))
    );
    for path in ["//evil.test/file", "file:///a", "/a\r\nCookie: bad"] {
        assert!(media::legacy_image(&[b(13, hash), b(16, path)].concat(), 8, None).is_err());
    }
    assert!(media::legacy_image(&b(13, [1; 15]), 8, None).is_err());
    let private = media::legacy_image(
        &[
            b(1, "private.jpg"),
            b(7, hash),
            b(13, "/thumb"),
            b(14, "/big"),
            b(15, "/orig"),
            u(2, 20),
        ]
        .concat(),
        4,
        None,
    )
    .unwrap();
    assert_eq!(private.url, "https://gchat.qpic.cn/orig");
}
#[test]
fn legacy_video_keeps_original_identity_and_main_file_hash() {
    let raw = [
        b(1, "legacy-video-uuid"),
        b(2, [8; 16]),
        b(3, "video.mp4"),
        u(4, 3),
        u(5, 10),
        u(6, 512),
        b(9, [9; 16]),
        u(12, 4601),
        u(16, 640),
        u(17, 360),
    ]
    .concat();
    let resource = media::legacy_video(&raw, Some(34567890)).unwrap();
    assert_eq!(resource.id, "legacy-video-uuid");
    assert_eq!(resource.md5, hex::encode([8; 16]));
    assert_eq!(resource.size, 512);
    assert!(resource.index.is_empty());
    assert!(media::download_request(&resource, "u_owner").is_err());
    let (command, request) = media::legacy_video::download_request(&resource, 12345678).unwrap();
    assert_eq!(command, "PttCenterSvr.GroupShortVideoDownReq");
    let item =
        tong_core::message_actions::nested(&codec::decode(&request, 64).unwrap(), 4).unwrap();
    for (tag, want) in [
        (1, 12345678),
        (2, 34567890),
        (3, 1),
        (4, 6),
        (6, 34567890),
        (9, 4601),
        (10, 2),
    ] {
        assert_eq!(codec::scalar(&item, tag).unwrap(), Some(want));
    }
    assert_eq!(codec::blob(&item, 8).unwrap().unwrap(), [8; 16]);
    let response = [
        u(1, 410),
        b(
            4,
            [
                u(1, 0),
                b(6, [8; 16]),
                b(
                    9,
                    [
                        b(11, "/main?key=issued"),
                        b(22, "https://video.example.test"),
                    ]
                    .concat(),
                ),
            ]
            .concat(),
        ),
    ]
    .concat();
    assert_eq!(
        media::legacy_video::download_response(&response, &resource).unwrap(),
        "https://video.example.test:443/main?key=issued&filename=1.mp4"
    );
    for response in [
        vec![],
        [u(1, 410), b(4, u(1, 9))].concat(),
        [u(1, 410), b(4, b(6, [9; 16]))].concat(),
        [u(1, 410), b(4, b(9, b(11, "/thumb")))].concat(),
    ] {
        assert!(media::legacy_video::download_response(&response, &resource).is_err());
    }
    let mut private = resource.clone();
    private.group = None;
    private.peer = None;
    assert_eq!(
        media::legacy_video::download_request(&private, 12345678)
            .unwrap_err()
            .code,
        "VIDEO_PEER_CONTEXT_MISSING"
    );
    private.peer = Some(98765432);
    assert_eq!(
        media::legacy_video::download_request(&private, 12345678)
            .unwrap()
            .0,
        "PttCenterSvr.ShortVideoDownReq"
    );
    let msg = message::decode(&packet(b(2, b(19, raw)))).unwrap();
    assert_eq!(msg.resources.len(), 1);
    assert_eq!(msg.resources[0].kind, "video");
    assert!(media::legacy_video(&b(1, "uuid"), None).is_err());
}
#[test]
fn flash_receive_preserves_fileset_and_never_uses_cover_as_main_file() {
    let ext = [
        b(1, "fileset-real"),
        b(2, "file.bin"),
        u(3, 0x100000001),
        b(4, b(2, b(2, "https://qfile.qq.com/cover"))),
        u(6, 1800000000),
    ]
    .concat();
    let element = |kind, ext: &[u8]| {
        b(
            2,
            b(
                53,
                [u(1, 45), b(2, [u(6, kind), b(7, ext)].concat()), u(3, 3)].concat(),
            ),
        )
    };
    let msg = message::decode(&packet(element(1, &ext))).unwrap();
    assert!(msg.resources.is_empty());
    assert!(msg.complete_text);
    assert!(
        matches!(&msg.segments[0],message::Segment::FlashFile{fileset_id,file_size,thumb_url,..} if fileset_id=="fileset-real" && *file_size==0x100000001 && thumb_url=="https://qfile.qq.com/cover")
    );
    assert!(
        !message::decode(&packet(element(2, &ext)))
            .unwrap()
            .complete_text
    );
    assert!(
        !message::decode(&packet(element(1, &b(2, "missing-id"))))
            .unwrap()
            .complete_text
    );
}

#[test]
fn group_file_push_accepts_binary_and_ascii_digests_without_accepting_invalid_hashes() {
    for (md5, sha1, valid) in [
        (vec![7; 16], vec![8; 20], true),
        (b"07".repeat(16), b"08".repeat(20), true),
        (b"GG".repeat(16), vec![], false),
    ] {
        let payload = b(
            7,
            b(
                2,
                [
                    u(1, 102),
                    b(2, "server-file"),
                    u(3, 81),
                    b(4, "test.txt"),
                    b(6, sha1),
                    b(8, md5),
                ]
                .concat(),
            ),
        );
        let framed = [
            vec![1],
            (payload.len() as u16).to_be_bytes().to_vec(),
            payload,
        ]
        .concat();
        let result = media::group_file(&[u(1, 24), b(2, framed)].concat(), Some(34567890));
        if valid {
            let resource = result.unwrap();
            assert_eq!(resource.md5, "07".repeat(16));
            assert_eq!(resource.sha1, "08".repeat(20));
        } else {
            assert!(result.is_err());
        }
    }
}

#[test]
fn legacy_ptt_uses_binary_identity_file_id_and_private_reserve_without_fabricated_nt_index() {
    use tong_core::message_actions::{nested, scalar};
    for group in [Some(34567890), None] {
        let uuid = [255, 0, 128, 1];
        let raw = [
            u(2, 98765432),
            b(if group.is_some() { 18 } else { 3 }, uuid),
            b(4, [7; 16]),
            b(5, "voice.silk"),
            u(6, 42),
            u(8, 4321),
            u(10, 443),
            b(7, [1, 8, 0, 4, 0, 0, 0, 1, 9, 0, 4, 0, 0, 0, 2]),
            if group.is_some() {
                [u(19, 2), u(29, 1)].concat()
            } else {
                vec![]
            },
        ]
        .concat();
        let resource = media::legacy_voice(&raw, group).unwrap();
        assert_eq!(media::legacy_ptt::wire_uuid(&resource).unwrap(), uuid);
        assert!(resource.index.is_empty());
        assert!(media::download_request(&resource, "u_owner").is_err());
        let (_, trans) = interactions::transcribe(&interactions::Transcription {
            id: 0x1_0000_0001,
            sender: 98765432,
            receiver: group.unwrap_or(12345678),
            group: group.is_some(),
            resource: &resource,
        })
        .unwrap();
        let trans = nested(
            &codec::decode(&trans, 64).unwrap(),
            if group.is_some() { 2 } else { 3 },
        )
        .unwrap();
        assert_eq!(
            codec::blob(&trans, if group.is_some() { 9 } else { 4 })
                .unwrap()
                .unwrap(),
            uuid
        );
        assert_eq!(
            scalar(&trans, if group.is_some() { 6 } else { 5 }).unwrap(),
            2
        );
        if group.is_some() {
            assert_eq!(scalar(&trans, 4).unwrap(), 4321);
        }
        let (command, request) = media::legacy_ptt::download_request(&resource, 12345678).unwrap();
        let request = codec::decode(&request, 64).unwrap();
        let reply = if group.is_some() {
            assert_eq!(command, "PttStore.GroupPttDown");
            let item = nested(&request, 6).unwrap();
            assert_eq!(scalar(&item, 1).unwrap(), 34567890);
            assert_eq!(scalar(&item, 2).unwrap(), 12345678);
            assert_eq!(scalar(&item, 3).unwrap(), 4321);
            assert_eq!(codec::blob(&item, 11).unwrap().unwrap(), uuid);
            [
                u(2, 4),
                b(
                    6,
                    [
                        b(2, [7; 16]),
                        u(3, 0),
                        u(6, 0x0100007f),
                        u(7, 443),
                        b(8, "media.example.test"),
                        b(9, "/voice?key=issued"),
                        u(11, 1),
                    ]
                    .concat(),
                ),
            ]
            .concat()
        } else {
            assert_eq!(
                command,
                "PttCenterSvr.pb_pttCenter_CMD_REQ_APPLY_DOWNLOAD-1200"
            );
            let item = nested(&request, 14).unwrap();
            assert_eq!(scalar(&item, 10).unwrap(), 12345678);
            assert_eq!(codec::blob(&item, 20).unwrap().unwrap(), uuid);
            [
                b(
                    14,
                    [
                        u(10, 0),
                        b(30, b(50, "https://media.example.test:443/voice?key=issued")),
                    ]
                    .concat(),
                ),
                b(99999, u(1, 1)),
            ]
            .concat()
        };
        assert_eq!(
            media::legacy_ptt::download_response(&reply, &resource).unwrap(),
            "https://media.example.test:443/voice?key=issued"
        );
        assert!(media::legacy_ptt::download_response(&[], &resource).is_err());
        let rejection = if group.is_some() {
            [u(2, 4), b(6, u(3, 9))].concat()
        } else {
            [b(14, u(10, 9)), b(99999, [])].concat()
        };
        assert_eq!(
            media::legacy_ptt::download_response(&rejection, &resource)
                .unwrap_err()
                .code,
            "BUSINESS_REJECTED"
        );
    }
    let missing_key = [
        u(2, 123),
        b(3, "c2c-uuid"),
        b(4, [0; 16]),
        u(8, 42),
        u(10, 443),
    ]
    .concat();
    assert!(media::legacy_voice(&missing_key, Some(34567890)).is_err());
    let truncated_reserve = [b(3, "uuid"), b(4, [0; 16]), b(7, [1, 9, 0, 4, 0])].concat();
    assert!(media::legacy_voice(&truncated_reserve, None).is_err());
}

#[test]
fn legacy_ptt_download_validates_addresses_hashes_and_scope_fields() {
    let raw = [b(18, [255, 0, 1]), b(4, [7; 16]), u(6, 42)].concat();
    let mut resource = media::legacy_voice(&raw, Some(34567890)).unwrap();
    let reply = |extra: Vec<u8>| {
        [
            u(2, 4),
            b(
                6,
                [
                    u(3, 0),
                    u(6, 0x0100007f),
                    u(7, 80),
                    b(9, "voice?key=issued"),
                    extra,
                ]
                .concat(),
            ),
        ]
        .concat()
    };
    assert_eq!(
        media::legacy_ptt::download_response(&reply(vec![]), &resource).unwrap(),
        "http://127.0.0.1:80/voice?key=issued"
    );
    for extra in [b(2, [8; 16]), b(8, "bad@host"), b(8, "bad\r\nhost")] {
        assert!(media::legacy_ptt::download_response(&reply(extra), &resource).is_err());
    }
    let ipv6 = [
        u(2, 4),
        b(
            6,
            [
                u(3, 0),
                b(9, "voice"),
                b(
                    26,
                    [b(1, std::net::Ipv6Addr::LOCALHOST.octets()), u(2, 443)].concat(),
                ),
                u(11, 1),
            ]
            .concat(),
        ),
    ]
    .concat();
    assert_eq!(
        media::legacy_ptt::download_response(&ipv6, &resource).unwrap(),
        "https://[::1]:443/voice"
    );
    resource.group = None;
    for target in [
        "file:///private",
        "https://host@evil.test/path",
        "https://host/path\r\nCookie:x",
        "https://host/path#fragment",
    ] {
        let reply = [b(14, b(30, b(50, target))), b(99999, [])].concat();
        assert!(media::legacy_ptt::download_response(&reply, &resource).is_err());
    }
    let reply = [b(14, b(30, b(50, "https://[::1]:443/voice"))), b(99999, [])].concat();
    assert_eq!(
        media::legacy_ptt::download_response(&reply, &resource).unwrap(),
        "https://[::1]:443/voice"
    );
}
