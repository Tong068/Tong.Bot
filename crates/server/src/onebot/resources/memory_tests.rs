use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::test]
async fn small_reads_drain_http_chunks_and_verify_the_complete_digest() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/file", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut header = Vec::new();
        while !header.ends_with(b"\r\n\r\n") {
            header.push(socket.read_u8().await.unwrap());
        }
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\n123456789",
            )
            .await
            .unwrap();
    });
    let expected = sha2::Sha256::digest(b"123456789").to_vec();
    let mut reader = Reader::remote(&url, None, Some(9), Some(expected))
        .await
        .unwrap();
    let mut all = Vec::new();
    while let Some(chunk) = reader.read(2).await.unwrap() {
        assert!(chunk.len() <= 2);
        all.extend_from_slice(&chunk);
    }
    assert_eq!(all, b"123456789");
    assert!(reader.pending.is_empty());
    assert_eq!(reader.received, 9);
    assert!(reader.read(2).await.unwrap().is_none());
    peer.await.unwrap();
}

#[tokio::test]
async fn memory_chunks_share_backing_storage_and_release_it_when_drained() {
    let input = Bytes::from(vec![7; 65536]);
    let ptr = input.as_ptr();
    let mut reader = Reader {
        input: Input::Memory(input),
        name: "fixture".into(),
        size: Some(65536),
        received: 0,
        pending: Bytes::new(),
        ended: false,
        expected: None,
        hash: Default::default(),
        fingerprint: None,
        md5: Default::default(),
        sha1: Default::default(),
    };
    let first = reader.read(32768).await.unwrap().unwrap();
    assert_eq!(first.as_ptr(), ptr);
    let second = reader.read(32768).await.unwrap().unwrap();
    assert_eq!(second.as_ptr(), ptr.wrapping_add(32768));
    assert!(reader.read(1).await.unwrap().is_none());
    let Input::Memory(remaining) = &reader.input else {
        panic!("memory input")
    };
    assert!(remaining.is_empty());
    assert_ne!(remaining.as_ptr(), ptr.wrapping_add(65536));
    assert!(first.iter().chain(second.iter()).all(|&byte| byte == 7));
}
