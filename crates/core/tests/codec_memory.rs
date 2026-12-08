use tong_core::codec::{self, borrowed};

#[test]
fn highway_frame_preserves_payload_boundaries_and_upload_identity() {
    use md5::{Digest, Md5};
    use tong_core::media::{self, FrameContext, Image};
    let chunk = vec![9; 1024 * 1024];
    let image = Image {
        size: 2 * 1024 * 1024,
        md5: vec![1; 16],
        sha1: vec![2; 20],
        name: "fixture".into(),
        width: 0,
        height: 0,
        format: 0,
    };
    let frame = media::frame(
        &FrameContext {
            uin: "123",
            command: 100,
            image: &image,
            ticket: b"ticket",
            extend: b"extend",
        },
        2,
        chunk.len(),
        &chunk,
    );
    assert_eq!(frame[0], 0x28);
    assert_eq!(*frame.last().unwrap(), 0x29);
    let header_len = u32::from_be_bytes(frame[1..5].try_into().unwrap()) as usize;
    assert_eq!(
        u32::from_be_bytes(frame[5..9].try_into().unwrap()) as usize,
        chunk.len()
    );
    assert_eq!(&frame[9 + header_len..frame.len() - 1], chunk.as_slice());
    let header = borrowed::decode(&frame[9..9 + header_len], 16).unwrap();
    let body = borrowed::decode(borrowed::blob(&header, 2).unwrap().unwrap(), 16).unwrap();
    assert_eq!(borrowed::scalar(&body, 2).unwrap(), Some(image.size.into()));
    assert_eq!(
        borrowed::scalar(&body, 3).unwrap(),
        Some(chunk.len() as u64)
    );
    assert_eq!(
        borrowed::blob(&body, 8).unwrap().unwrap(),
        &Md5::digest(&chunk)[..]
    );
}

#[test]
fn nested_views_reference_the_original_packet() {
    let packet = codec::bytes(1, codec::bytes(2, vec![42; 65536]));
    let outer = borrowed::decode(&packet, 1).unwrap();
    let inner = borrowed::decode(borrowed::blob(&outer, 1).unwrap().unwrap(), 1).unwrap();
    let payload = borrowed::blob(&inner, 2).unwrap().unwrap();
    assert_eq!(payload.len(), 65536);
    assert_eq!(payload.as_ptr(), packet[packet.len() - 65536..].as_ptr());
    // A child borrows the packet, not the temporary descriptor array.
    drop(outer);
    drop(inner);
    assert!(payload.iter().all(|&v| v == 42));
}

#[test]
fn owned_and_borrowed_decoders_enforce_identical_limits_and_errors() {
    for packet in [
        vec![0],
        vec![8, 128],
        vec![10, 5, 0],
        vec![11],
        vec![8, 255, 255, 255, 255, 255, 255, 255, 255, 255, 2],
        [
            codec::uint(1, 42),
            codec::bytes(2, b"hello"),
            vec![29, 1, 2, 3, 4],
        ]
        .concat(),
    ] {
        for limit in [0, 1, 8] {
            let owned = codec::decode(&packet, limit);
            let view = borrowed::decode(&packet, limit);
            assert_eq!(
                owned.as_ref().err().map(|e| e.code),
                view.as_ref().err().map(|e| e.code)
            );
            if let (Ok(owned), Ok(view)) = (owned, view) {
                assert_eq!(owned.len(), view.len());
                for (a, b) in owned.iter().zip(&view) {
                    assert_eq!((a.number, a.wire()), (b.number, b.wire()));
                    match (&a.value, &b.value) {
                        (codec::Value::UInt(a), borrowed::Value::UInt(b)) => assert_eq!(a, b),
                        (codec::Value::Bytes(a), borrowed::Value::Bytes(b)) => {
                            assert_eq!(a.as_slice(), *b)
                        }
                        (codec::Value::Fixed32(a), borrowed::Value::Fixed32(b)) => assert_eq!(a, b),
                        _ => panic!("unexpected fixture value"),
                    }
                }
            }
        }
    }
}

#[test]
fn single_allocation_encoding_preserves_varint_boundaries() {
    for tag in [1, 15, 16, 2048, 0x1fffffff] {
        for value in [0, 127, 128, 16383, 16384, u32::MAX as u64, u64::MAX] {
            let data = codec::uint(tag, value);
            assert_eq!(
                codec::scalar(&codec::decode(&data, 1).unwrap(), tag).unwrap(),
                Some(value)
            );
            assert_eq!(data.len(), data.capacity());
        }
        for size in [0, 127, 128, 16384] {
            let data = codec::bytes(tag, vec![5; size]);
            assert_eq!(
                borrowed::blob(&borrowed::decode(&data, 1).unwrap(), tag)
                    .unwrap()
                    .unwrap()
                    .len(),
                size
            );
            assert_eq!(data.len(), data.capacity());
        }
    }
}
