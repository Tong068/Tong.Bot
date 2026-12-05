use tong_core::media::VideoHash;
#[test]
fn highway_video_sha1_state_uses_little_endian_and_arbitrary_input_chunks() {
    // Independent vector from the pinned reference's Sha1Stream, one MiB of zeroes.
    let data = vec![0; 1024 * 1024 + 13];
    let mut hash = VideoHash::default();
    for part in data.chunks(12345) {
        hash.update(part);
    }
    let hashes = hash.finish(&[0xab; 20]);
    assert_eq!(hashes.len(), 2);
    assert_eq!(
        hex::encode(&hashes[0]),
        "99c460eef9b1336489cc206bcde3f3a58b5a6466"
    );
    assert_eq!(hashes[1], [0xab; 20]);
}
