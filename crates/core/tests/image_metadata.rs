use sha2::Digest;
use tong_core::{
    codec, media,
    message_actions::{nested, rows, scalar, text},
};

#[test]
fn native_images_keep_original_hashes_dimensions_and_wire_formats() {
    for (bytes, format, ext) in [
        (
            include_bytes!("fixtures/media/still.png").as_slice(),
            1001,
            "png",
        ),
        (
            include_bytes!("fixtures/media/still.jpg").as_slice(),
            1000,
            "jpg",
        ),
        (
            include_bytes!("fixtures/media/animated.gif").as_slice(),
            2000,
            "gif",
        ),
        (
            include_bytes!("fixtures/media/lossy.webp").as_slice(),
            1002,
            "webp",
        ),
        (
            include_bytes!("fixtures/media/lossless.webp").as_slice(),
            1002,
            "webp",
        ),
        (
            include_bytes!("fixtures/media/animated.webp").as_slice(),
            1002,
            "webp",
        ),
        (
            include_bytes!("fixtures/media/still.bmp").as_slice(),
            1005,
            "bmp",
        ),
        (
            include_bytes!("fixtures/media/still.tiff").as_slice(),
            1006,
            "tiff",
        ),
        (
            include_bytes!("fixtures/media/pages.tiff").as_slice(),
            1006,
            "tiff",
        ),
    ] {
        let image = media::image(bytes).unwrap();
        assert_eq!((image.width, image.height, image.format), (16, 12, format));
        assert_eq!(image.md5, md5::Md5::digest(bytes).to_vec());
        assert_eq!(image.sha1, sha1::Sha1::digest(bytes).to_vec());
        assert_eq!(image.size as usize, bytes.len());
        assert!(image.name.ends_with(&format!(".{ext}")));
        for group in [None, Some(42)] {
            let body = media::image_request(
                &image,
                group,
                "u_peer",
                &media::picture(group.is_some(), 0, "[图片]"),
            )
            .unwrap();
            let upload = nested(&codec::decode(&body, 256).unwrap(), 2).unwrap();
            let info = nested(&rows(&upload, 1).unwrap()[0], 1).unwrap();
            assert_eq!(
                scalar(&nested(&info, 5).unwrap(), 2).unwrap(),
                u64::from(format)
            );
            assert_eq!(text(&info, 2).unwrap(), hex::encode(&image.md5));
            assert_eq!(scalar(&info, 1).unwrap(), bytes.len() as u64);
            let body = media::video_request(&image, &image, 1, group, "u_peer").unwrap();
            let upload = nested(&codec::decode(&body, 256).unwrap(), 2).unwrap();
            let files = rows(&upload, 1).unwrap();
            let cover = nested(&files[1], 1).unwrap();
            assert_eq!(text(&cover, 4).unwrap(), image.name);
            assert_eq!(
                scalar(&nested(&cover, 5).unwrap(), 2).unwrap(),
                u64::from(format)
            );
        }
    }
}

#[test]
fn bitmap_headers_support_top_down_and_os2_dimensions() {
    let mut bytes = include_bytes!("fixtures/media/still.bmp").to_vec();
    bytes[22..26].copy_from_slice(&(-12i32).to_le_bytes());
    assert_eq!(media::image(&bytes).unwrap().height, 12);
    bytes[18..22].copy_from_slice(&(-16i32).to_le_bytes());
    assert_eq!(media::image(&bytes).err().unwrap().code, "IMAGE_DIMENSIONS");
    let mut os2 = vec![0; 26];
    os2[..2].copy_from_slice(b"BM");
    os2[14..18].copy_from_slice(&12u32.to_le_bytes());
    os2[18..20].copy_from_slice(&16u16.to_le_bytes());
    os2[20..22].copy_from_slice(&12u16.to_le_bytes());
    os2[22..24].copy_from_slice(&1u16.to_le_bytes());
    let image = media::image(&os2).unwrap();
    assert_eq!((image.width, image.height), (16, 12));
}

#[test]
fn tiff_uses_ifd_offsets_endianness_and_short_or_long_tags() {
    for big in [false, true] {
        for kind in [3u16, 4] {
            let word = |v: u16| {
                if big {
                    v.to_be_bytes()
                } else {
                    v.to_le_bytes()
                }
            };
            let long = |v: u32| {
                if big {
                    v.to_be_bytes()
                } else {
                    v.to_le_bytes()
                }
            };
            let mut bytes = if big { b"MM\0\x2a" } else { b"II\x2a\0" }.to_vec();
            bytes.extend(long(24));
            bytes.resize(24, 0);
            bytes.extend(word(2));
            // Reversed tag order and a non-default IFD offset.
            for (tag, value) in [(257u16, 12u32), (256, 16)] {
                bytes.extend(word(tag));
                bytes.extend(word(kind));
                bytes.extend(long(1));
                if kind == 3 {
                    bytes.extend(word(value as u16));
                    bytes.extend([0, 0]);
                } else {
                    bytes.extend(long(value));
                }
            }
            bytes.extend(long(0));
            let image = media::image(&bytes).unwrap();
            assert_eq!((image.width, image.height), (16, 12));
            bytes[4..8].copy_from_slice(&long(u32::MAX));
            assert!(media::image(&bytes).is_err());
        }
    }
}

#[test]
fn truncated_extended_headers_and_out_of_bounds_dimensions_are_rejected() {
    for bytes in [
        include_bytes!("fixtures/media/lossless.webp").as_slice(),
        include_bytes!("fixtures/media/animated.webp").as_slice(),
        include_bytes!("fixtures/media/still.bmp").as_slice(),
    ] {
        for length in 0..30.min(bytes.len()) {
            assert!(
                media::image(&bytes[..length]).is_err(),
                "accepted {length} bytes"
            );
        }
    }
    let mut webp = include_bytes!("fixtures/media/animated.webp").to_vec();
    webp[24..27].copy_from_slice(&[0xff, 0xff, 0xff]);
    assert_eq!(media::image(&webp).err().unwrap().code, "IMAGE_DIMENSIONS");
    let tiff = include_bytes!("fixtures/media/still.tiff");
    let offset = u32::from_le_bytes(tiff[4..8].try_into().unwrap()) as usize;
    for length in 0..offset + 2 {
        assert!(media::image(&tiff[..length]).is_err());
    }
}
