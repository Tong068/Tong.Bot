//! Synthetic replies built independently from the production request encoders.
use tong_core::{codec, crypto, login, sso};
fn word(n: u16) -> Vec<u8> {
    n.to_be_bytes().to_vec()
}
fn tlv(n: u16, b: impl AsRef<[u8]>) -> Vec<u8> {
    [word(n), word(b.as_ref().len() as u16), b.as_ref().to_vec()].concat()
}
fn fields(rows: Vec<Vec<u8>>) -> Vec<u8> {
    [word(rows.len() as u16), rows.concat()].concat()
}
fn qr(command: u16, tail: Vec<u8>) -> Vec<u8> {
    let payload = [word(0), 1600001615u32.to_be_bytes().to_vec(), tail].concat();
    let mut db = vec![0; 44 + payload.len()];
    let n = db.len();
    db[0] = 2;
    db[1..3].copy_from_slice(&(n as u16).to_be_bytes());
    db[3..5].copy_from_slice(&command.to_be_bytes());
    db[26] = 3;
    db[29..31].copy_from_slice(&50u16.to_be_bytes());
    db[43..n - 1].copy_from_slice(&payload);
    db[n - 1] = 3;
    [vec![0, 0], word(n as u16), vec![0], db].concat()
}
fn fetch() -> Vec<u8> {
    qr(
        0x31,
        [
            vec![0],
            word(3),
            b"id!".to_vec(),
            fields(vec![
                tlv(0x17, b"\x89PNG\r\n\x1a\nsynthetic"),
                tlv(0x1c, [120u32.to_be_bytes().to_vec(), word(2)].concat()),
                tlv(0xd1, codec::bytes(2, "synthetic-qr-reference")),
            ]),
        ]
        .concat(),
    )
}
#[test]
fn qr_fetch_truncation_duplicates_and_unknown_branches_fail() {
    let data = fetch();
    let q = login::decode_qr(&data).unwrap();
    assert_eq!(q.expires, 120);
    assert_eq!(q.interval, 2);
    assert_eq!(q.signature, b"id!");
    for n in 0..data.len() {
        assert!(login::decode_qr(&data[..n]).is_err(), "offset {n}");
    }
    let mut bad = data.clone();
    bad[31] = 4;
    assert!(login::decode_qr(&bad).is_err());
    for rows in [
        vec![tlv(0x17, b"x"), tlv(0x17, b"x")],
        vec![tlv(0x999, b"x")],
    ] {
        assert!(
            login::decode_qr(&qr(
                0x31,
                [vec![0], word(1), vec![1], fields(rows)].concat()
            ))
            .is_err()
        );
    }
}
#[test]
fn poll_terminal_states_and_confirmed_key_are_distinct() {
    assert!(matches!(
        login::decode_poll(&qr(0x12, vec![0x30])).unwrap(),
        login::Poll::Waiting
    ));
    assert!(matches!(
        login::decode_poll(&qr(0x12, vec![0x35])).unwrap(),
        login::Poll::Confirmation
    ));
    assert!(matches!(
        login::decode_poll(&qr(0x12, vec![0x11])).unwrap(),
        login::Poll::Expired
    ));
    assert!(matches!(
        login::decode_poll(&qr(0x12, vec![0x36])).unwrap(),
        login::Poll::Cancelled
    ));
    let tail = [
        vec![0],
        12345678u64.to_be_bytes().to_vec(),
        vec![0; 4],
        fields(vec![tlv(0x18, b"synthetic-A1"), tlv(0x1e, [7; 16])]),
    ]
    .concat();
    match login::decode_poll(&qr(0x12, tail.clone())).unwrap() {
        login::Poll::Confirmed { uin, tickets } => {
            assert_eq!(uin, 12345678);
            assert_eq!(tickets[&0x1e], [7; 16]);
        }
        _ => panic!("wrong state"),
    }
    for n in 1..tail.len() {
        assert!(login::decode_poll(&qr(0x12, tail[..n].to_vec())).is_err());
    }
    assert!(login::decode_poll(&qr(0x12, vec![0x37])).is_err());
    let bad = [
        vec![0x11],
        vec![0; 12],
        fields(vec![tlv(0x12d, codec::uint(1, 2))]),
    ]
    .concat();
    assert!(login::decode_poll(&qr(0x12, bad)).is_err());
}
#[test]
fn poll_state_replies_ignore_trailing_payload() {
    // The state byte is authoritative: these replies must not be parsed with the
    // confirmed layout even when payload bytes follow it.
    let mut waiting = vec![0x30];
    waiting.extend([0u8; 12]);
    assert!(matches!(
        login::decode_poll(&qr(0x12, waiting)).unwrap(),
        login::Poll::Waiting
    ));
    let mut scanned = vec![0x35];
    scanned.extend([0u8; 12]);
    assert!(matches!(
        login::decode_poll(&qr(0x12, scanned)).unwrap(),
        login::Poll::Confirmation
    ));
}
#[test]
fn poll_confirmed_accepts_linux_ticket_tags() {
    // Observed on Linux: the confirmed reply carries tag 0x15 outside the
    // original allowlist and reports tag 7 as 24 bytes instead of 4.
    let tail = [
        vec![0],
        3410586885u64.to_be_bytes().to_vec(),
        vec![0; 4],
        fields(vec![
            tlv(0x18, b"synthetic-A1"),
            tlv(0x15, vec![9u8; 4]),
            tlv(0x1e, [7; 16]),
            tlv(7, vec![0u8; 24]),
        ]),
    ]
    .concat();
    match login::decode_poll(&qr(0x12, tail)).unwrap() {
        login::Poll::Confirmed { uin, tickets } => {
            assert_eq!(uin, 3410586885);
            assert_eq!(tickets[&0x15], vec![9u8; 4]);
            assert_eq!(tickets[&7].len(), 24);
        }
        _ => panic!("wrong state"),
    }
}
#[test]
fn a1_requires_own_key_and_complete_ticket_set() {
    let tickets = fields(vec![
        tlv(0x143, b"synthetic-d2"),
        tlv(0x305, [9; 16]),
        tlv(0x10a, b"synthetic-tgt"),
        tlv(0x138, b"first"),
        tlv(0x138, b"second"),
    ]);
    let enc = crypto::tea_encrypt_with(&tickets, &[7; 16], &[3; 10]).unwrap();
    let reply = [word(9), vec![0], fields(vec![tlv(0x119, enc)])].concat();
    let issued = login::decode_a1(&reply, &[7; 16]).unwrap();
    assert_eq!(issued.tickets[&0x138], b"first");
    assert_eq!(issued.tickets[&0x305], [9; 16]);
    for n in 0..reply.len() {
        assert!(login::decode_a1(&reply[..n], &[7; 16]).is_err());
    }
    assert!(login::decode_a1(&reply, &[8; 16]).is_err());
    let mut rejected = reply.clone();
    rejected[2] = 0xb4;
    assert!(login::decode_a1(&rejected, &[7; 16]).is_err());
}
#[test]
fn oicq_matches_command_sequence_and_account_before_decryption() {
    let keys = login::derive_keys(&[1; 24]).unwrap();
    let cipher = crypto::tea_encrypt_with(b"synthetic", &keys.shared, &[2; 10]).unwrap();
    let mut packet = vec![0; 17 + cipher.len()];
    let len = packet.len();
    packet[0] = 2;
    packet[1..3].copy_from_slice(&(len as u16).to_be_bytes());
    packet[3..5].copy_from_slice(&8001u16.to_be_bytes());
    packet[5..7].copy_from_slice(&0x810u16.to_be_bytes());
    packet[7..9].copy_from_slice(&12u16.to_be_bytes());
    packet[9..13].copy_from_slice(&12345678u32.to_be_bytes());
    packet[16..len - 1].copy_from_slice(&cipher);
    packet[len - 1] = 3;
    assert_eq!(
        login::decode_oicq(&packet, 0x810, 12, 12345678, &keys).unwrap(),
        b"synthetic"
    );
    for (cmd, seq, uin) in [
        (0x812, 12, 12345678),
        (0x810, 13, 12345678),
        (0x810, 12, 12345679),
    ] {
        assert!(login::decode_oicq(&packet, cmd, seq, uin, &keys).is_err());
    }
    for n in 0..packet.len() {
        assert!(login::decode_oicq(&packet[..n], 0x810, 12, 12345678, &keys).is_err());
    }
}
#[test]
fn registration_validates_known_fields_and_never_authenticates_empty_reply() {
    assert_eq!(
        sso::registration_interval(&codec::uint(4, 700)).unwrap(),
        500
    );
    for b in [
        vec![],
        codec::uint(9, 1),
        codec::bytes(1, "wrong wire"),
        [codec::uint(1, 0), codec::uint(1, 0)].concat(),
        codec::uint(5, u64::MAX),
        codec::uint(1, 1),
    ] {
        assert!(sso::registration_interval(&b).is_err());
    }
}
