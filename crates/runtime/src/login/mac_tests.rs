//! Actual QR/A1 driver against strict HTTP and loopback QQ peers, using synthetic keys/tickets.
use super::*;
use crate::core::{
    codec::{Reader, bytes as b, sized32},
    crypto,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
#[path = "../../tests/support/macos.rs"]
mod fixture;
fn word(n: u16) -> Vec<u8> {
    n.to_be_bytes().to_vec()
}
fn tlv(n: u16, v: impl AsRef<[u8]>) -> Vec<u8> {
    let v = v.as_ref();
    [word(n), word(v.len() as u16), v.to_vec()].concat()
}
fn tlvs(rows: Vec<Vec<u8>>) -> Vec<u8> {
    [word(rows.len() as u16), rows.concat()].concat()
}
fn qr_response(command: u16, tail: Vec<u8>) -> Vec<u8> {
    let body = [word(0), 1600001602u32.to_be_bytes().to_vec(), tail].concat();
    let n = 44 + body.len();
    let mut packet = vec![0; n];
    packet[0] = 2;
    packet[1..3].copy_from_slice(&(n as u16).to_be_bytes());
    packet[3..5].copy_from_slice(&command.to_be_bytes());
    packet[26] = 3;
    packet[29..31].copy_from_slice(&50u16.to_be_bytes());
    packet[43..n - 1].copy_from_slice(&body);
    packet[n - 1] = 3;
    [vec![0, 0], word(n as u16), vec![0], packet].concat()
}
pub(crate) async fn request(peer: &mut tokio::net::TcpStream) -> (u32, String, Vec<u8>) {
    let mut prefix = [0; 4];
    peer.read_exact(&mut prefix).await.unwrap();
    let n = u32::from_be_bytes(prefix) as usize;
    assert!(n < 1024 * 1024);
    let mut wire = vec![0; n - 4];
    peer.read_exact(&mut wire).await.unwrap();
    let mut r = Reader::new(&wire);
    let protocol = r.u32().unwrap();
    let encryption = r.u8().unwrap();
    if protocol == 13 {
        assert_eq!(encryption, 0);
        let seq = r.u32().unwrap();
        r.u8().unwrap();
        r.sized32().unwrap();
        let mut h = Reader::new(r.sized32().unwrap());
        let cmd = String::from_utf8(h.sized32().unwrap().to_vec()).unwrap();
        return (seq, cmd, r.sized32().unwrap().to_vec());
    }
    assert_eq!(protocol, 12);
    assert_eq!(encryption, 2);
    assert!(r.sized32().unwrap().is_empty());
    r.u8().unwrap();
    let outer_uin = String::from_utf8(r.sized32().unwrap().to_vec()).unwrap();
    let plain = crypto::tea_decrypt(r.bytes(r.remaining()).unwrap(), &[0; 16]).unwrap();
    let mut r = Reader::new(&plain);
    let mut h = Reader::new(r.sized32().unwrap());
    let seq = h.u32().unwrap();
    assert_eq!(h.u32().unwrap(), 537403747);
    assert_eq!(h.u32().unwrap(), 2052);
    assert_eq!(h.bytes(12).unwrap(), &[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    h.sized32().unwrap();
    let command = String::from_utf8(h.sized32().unwrap().to_vec()).unwrap();
    h.sized32().unwrap();
    assert_eq!(h.sized32().unwrap(), fixture::GUID.as_bytes());
    h.sized32().unwrap();
    let version = h.u16().unwrap() as usize;
    assert_eq!(h.bytes(version - 2).unwrap(), b"7.0.3-54395");
    let reserve = core::codec::decode(h.sized32().unwrap(), 128).unwrap();
    let security =
        core::codec::decode(core::codec::blob(&reserve, 24).unwrap().unwrap(), 32).unwrap();
    assert_eq!(core::codec::blob(&security, 1).unwrap().unwrap().len(), 96);
    h.end().unwrap();
    let body = r.sized32().unwrap().to_vec();
    r.end().unwrap();
    if command.starts_with("wtlogin.") {
        assert_eq!(
            outer_uin,
            u32::from_be_bytes(body[9..13].try_into().unwrap()).to_string(),
            "SSO identity must match the QR/A1 OICQ account"
        );
    }
    (seq, command, body)
}
pub(crate) fn response(seq: u32, command: &str, uin: u32, body: Vec<u8>) -> Vec<u8> {
    let head = [
        seq.to_be_bytes().to_vec(),
        vec![0; 4],
        sized32([]),
        sized32(command),
        sized32([]),
        vec![0; 4],
        sized32([]),
    ]
    .concat();
    let encrypted =
        crypto::tea_encrypt(&[sized32(head), sized32(body)].concat(), &[0; 16]).unwrap();
    sized32(
        [
            12u32.to_be_bytes().to_vec(),
            vec![2, 0],
            sized32(uin.to_string()),
            encrypted,
        ]
        .concat(),
    )
}
fn oicq_response(command: u16, seq: u16, uin: u32, body: Vec<u8>) -> Vec<u8> {
    let key = login::derive_keys(&[1; 24]).unwrap();
    let cipher = crypto::tea_encrypt(&body, &key.shared).unwrap();
    let n = 17 + cipher.len();
    let mut packet = vec![0; n];
    packet[0] = 2;
    packet[1..3].copy_from_slice(&(n as u16).to_be_bytes());
    packet[3..5].copy_from_slice(&8001u16.to_be_bytes());
    packet[5..7].copy_from_slice(&command.to_be_bytes());
    packet[7..9].copy_from_slice(&seq.to_be_bytes());
    packet[9..13].copy_from_slice(&uin.to_be_bytes());
    packet[13] = 1; // flag is metadata, not a required zero byte
    packet[16..n - 1].copy_from_slice(&cipher);
    packet[n - 1] = 3;
    packet
}

#[derive(Clone, Default)]
struct LogBuffer(Arc<std::sync::Mutex<Vec<u8>>>);
impl std::io::Write for LogBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

async fn silent_login_stage(command: &'static str, code: &'static str) {
    use tracing::instrument::WithSubscriber;
    let f = fixture::fixture().await;
    let endpoint = crate::remote::Endpoint::new_tong(&f.url, "fixture").unwrap();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::acquire(&temp.path().join(".private/account")).unwrap();
    let device =
        crate::device::Device::generate_profile(core::profile::Profile::Mac, "fixture").unwrap();
    store
        .write("device.json", &serde_json::to_vec(&device).unwrap())
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let peer = tokio::spawn(async move {
        let (mut peer, _) = listener.accept().await.unwrap();
        loop {
            let (seq, name, _) = request(&mut peer).await;
            if name == command {
                // Keep the socket open, withhold only this matching response.
                // Any retry of a QQ packet fails; owner shutdown must close TCP.
                let mut byte = [0];
                let n = tokio::time::timeout(Duration::from_secs(20), peer.read(&mut byte))
                    .await
                    .unwrap();
                assert!(
                    matches!(n, Ok(0)) || n.is_err(),
                    "unknown QQ request must not be resent"
                );
                return;
            }
            if name == sso::ALIVE {
                let head = [
                    seq.to_be_bytes().to_vec(),
                    vec![0; 4],
                    sized32([]),
                    sized32(sso::ALIVE),
                    sized32([]),
                    vec![0; 4],
                    sized32([]),
                ]
                .concat();
                peer.write_all(&sized32(
                    [
                        13u32.to_be_bytes().to_vec(),
                        vec![0, 0],
                        sized32("0"),
                        sized32(head),
                        sized32(4u32.to_be_bytes()),
                    ]
                    .concat(),
                ))
                .await
                .unwrap();
            } else {
                assert_eq!(name, core::security::ESTABLISH);
                peer.write_all(&response(seq, &name, 0, vec![1, 2, 3]))
                    .await
                    .unwrap();
            }
        }
    });
    let logs = LogBuffer::default();
    let sink = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_writer(move || sink.clone())
        .finish();
    let qr = Arc::new(Mutex::new(None));
    let result = perform_on(
        &store,
        &endpoint,
        "0",
        &CancellationToken::new(),
        qr.clone(),
        crate::Events::new(),
        Arc::new(std::sync::Mutex::new(crate::account::Status::default())),
        &address,
        || login::derive_keys(&[1; 24]),
    )
    .with_subscriber(subscriber)
    .await;
    assert_eq!(result.err().unwrap().code, code);
    peer.await.unwrap();
    assert!(qr.lock().await.is_none());
    assert!(store.read("session-state.json").unwrap().is_none());
    assert!(store.read("qrcode.png").unwrap().is_none());
    let state = f.state.lock().unwrap();
    assert!(state.closed);
    assert_eq!(
        state
            .calls
            .iter()
            .filter(|(_, v, _)| v["op"] == "close")
            .count(),
        1
    );
    if command == core::security::ESTABLISH {
        let unknown: Vec<_> = state
            .calls
            .iter()
            .filter(|(_, v, _)| v["op"] == "security_failed")
            .collect();
        assert_eq!(unknown.len(), 1);
        assert_eq!(unknown[0].1["outcome"], json!({"kind":"unknown"}));
        assert!(!state.token);
    }
    assert_eq!(
        state
            .calls
            .iter()
            .filter(|(p, _, _)| p == "/api/sign/request")
            .count(),
        usize::from(command == "wtlogin.trans_emp")
    );
    let text = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(
        text.contains(code) && text.contains("Unknown") && text.contains("connection_generation")
    );
    for secret in [
        fixture::GUID,
        "Authorization",
        "Bearer",
        "synthetic-A1",
        fixture::signature().as_str(),
    ] {
        assert!(!text.contains(secret), "sensitive value in diagnostic logs");
    }
}
#[tokio::test]
async fn mac_alive_timeout_is_distinct_and_does_not_start_security() {
    silent_login_stage(sso::ALIVE, "MAC_ALIVE_TIMEOUT").await;
}
#[tokio::test]
async fn mac_security_timeout_retires_unknown_once_and_never_fetches_qr() {
    silent_login_stage(core::security::ESTABLISH, "MAC_SECURITY_TIMEOUT").await;
}
#[tokio::test]
async fn mac_qr_timeout_has_safe_stage_logs_no_resend_or_session() {
    silent_login_stage("wtlogin.trans_emp", "MAC_QR_FETCH_TIMEOUT").await;
}
#[tokio::test]
async fn actual_mac_qr_a1_driver_binds_sdk_guid_and_saves_only_decrypted_tickets() {
    mac_qr_a1_driver(false, false, false).await;
}
#[tokio::test]
async fn actual_mac_qr_a1_driver_accepts_real_d1_tag8_shape() {
    mac_qr_a1_driver(true, false, false).await;
}
#[tokio::test]
async fn explicit_mac_qr_renewal_keeps_saved_owner_in_sdk_and_all_envelopes() {
    mac_qr_a1_driver(true, true, false).await;
}
#[tokio::test]
async fn confirmed_qq_conflict_closes_signer_before_a1_and_keeps_saved_instances() {
    mac_qr_a1_driver(true, false, true).await;
}
async fn mac_qr_a1_driver(tag8_shape: bool, renew: bool, blocked: bool) {
    let f = fixture::fixture().await;
    f.state.lock().unwrap().reports = 1;
    let endpoint = crate::remote::Endpoint::new_tong(&f.url, "fixture").unwrap();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::acquire(&temp.path().join(".private/account")).unwrap();
    let mut device =
        crate::device::Device::generate_profile(core::profile::Profile::Mac, "fixture").unwrap();
    store
        .write("device.json", &serde_json::to_vec(&device).unwrap())
        .unwrap();
    let manager = crate::manager::Manager::open(
        &temp.path().join(".private/manager"),
        crate::Events::new(),
        false,
    )
    .unwrap();
    let owner_id = manager
        .add_pending_profile("owner".into(), "fixture", None, core::profile::Profile::Mac)
        .await
        .unwrap();
    let scan_id = manager
        .add_pending_profile("scan".into(), "fixture", None, core::profile::Profile::Mac)
        .await
        .unwrap();
    // 扫码发起在先，确认回包晚于另一实例的新登录。
    let scan = manager
        .begin_login_locked(scan_id, None, false)
        .await
        .unwrap();
    let occupied = if blocked {
        Some(
            manager
                .claim_login(owner_id, &fixture::UIN.to_string())
                .await
                .unwrap(),
        )
    } else {
        None
    };
    if renew {
        device.bind_sdk_guid(&store, fixture::GUID).unwrap();
        let key = hex::encode([9; 16]);
        let uid = hex::encode(b(9, b(11, b(1, "u_synthetic"))));
        let saved = json!({"schema":1,"format":"Tong/session/v1","profile":fixture::PROFILE,"phase":"tickets-issued","deviceId":fixture::GUID,"deviceName":device.device_name,"ssoAppId":537403747,"uin":fixture::UIN.to_string(),"authenticated":false,"registered":false,"d2":"01","d2Key":key,"tgt":"02","ticketTlvs":{"262":"03","323":"01","773":key,"266":"02","1347":uid},"outerTlvs":{},"signingMode":2});
        store
            .write("session-state.json", &serde_json::to_vec(&saved).unwrap())
            .unwrap();
    }
    let qr_uin = if renew { fixture::UIN } else { 0 };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let peer = tokio::spawn(async move {
        let mut commands = Vec::new();
        for stage in 0..2 {
            let (mut peer, _) = listener.accept().await.unwrap();
            loop {
                let (seq, command, body) = request(&mut peer).await;
                commands.push(command.clone());
                if command == sso::ALIVE {
                    peer.write_all(&sized32(
                        [
                            13u32.to_be_bytes().to_vec(),
                            vec![0, 0],
                            sized32(""),
                            sized32(
                                [
                                    seq.to_be_bytes().to_vec(),
                                    vec![0; 4],
                                    sized32([]),
                                    sized32(sso::ALIVE),
                                    sized32([]),
                                    vec![0; 4],
                                    sized32([]),
                                ]
                                .concat(),
                            ),
                            sized32(4u32.to_be_bytes()),
                        ]
                        .concat(),
                    ))
                    .await
                    .unwrap();
                    continue;
                }
                if command == core::security::ESTABLISH {
                    peer.write_all(&response(
                        seq,
                        &command,
                        if stage == 0 { qr_uin } else { fixture::UIN },
                        vec![1, 2, 3],
                    ))
                    .await
                    .unwrap();
                    continue;
                }
                if command == core::security::REPORT {
                    assert_eq!(stage, 0, "anonymous report before account identity change");
                    assert_eq!(body, [0, 255], "original SDK report body");
                    assert_eq!(
                        commands
                            .iter()
                            .filter(|c| c.as_str() == "wtlogin.trans_emp")
                            .count(),
                        1,
                        "report progresses after QR fetch while waiting for scan"
                    );
                    peer.write_all(&response(seq, &command, qr_uin, vec![4, 5, 6]))
                        .await
                        .unwrap();
                    continue;
                }
                assert!(matches!(
                    command.as_str(),
                    "wtlogin.trans_emp" | "wtlogin.login"
                ));
                let oc = u16::from_be_bytes(body[5..7].try_into().unwrap());
                let oq = u16::from_be_bytes(body[7..9].try_into().unwrap());
                let uin = u32::from_be_bytes(body[9..13].try_into().unwrap());
                assert_eq!(oq, 0);
                assert_eq!(
                    &body[13..28],
                    &[3, 135, 0, 0, 0, 0, 2, 0, 0, 0x33, 0x74, 0, 0, 0, 0]
                );
                let key = login::derive_keys(&[1; 24]).unwrap();
                let plain = crypto::tea_decrypt(&body[75..body.len() - 1], &key.shared).unwrap();
                let reply = if command == "wtlogin.trans_emp" {
                    assert_eq!(stage, 0);
                    assert_eq!(uin, qr_uin);
                    assert_eq!(&plain[53..61], &u64::from(qr_uin).to_be_bytes());
                    assert_eq!(&plain[3..7], &1600001602u32.to_be_bytes());
                    let qcmd = u16::from_be_bytes(plain[21..23].try_into().unwrap());
                    match qcmd {
                        0x31 => {
                            // Exercise the actual driver with a reply accepted by
                            // Lagrange's real parsers: nonzero metadata, nested
                            // ECDH, GenInfo and no Linux timing TLV.
                            let vectors: std::collections::BTreeMap<String, String> =
                                serde_json::from_str(include_str!(
                                    "../../../core/tests/fixtures/mac-lagrange-responses.json"
                                ))
                                .unwrap();
                            let reply = if tag8_shape {
                                oicq_response(
                                    0x812,
                                    0,
                                    qr_uin,
                                    hex::decode(&vectors["response_qr_tag8_plain"]).unwrap(),
                                )
                            } else {
                                hex::decode(&vectors["response_ecdh_compressed"]).unwrap()
                            };
                            peer.write_all(&response(seq, &command, qr_uin, reply))
                                .await
                                .unwrap();
                            continue;
                        }
                        0x12 => qr_response(
                            0x12,
                            [
                                vec![0],
                                (fixture::UIN as u64).to_be_bytes().to_vec(),
                                vec![0; 4],
                                tlvs(vec![
                                    tlv(0x18, b"synthetic-A1"),
                                    tlv(0x19, b"synthetic-no-pic"),
                                    tlv(0x1e, [7; 16]),
                                ]),
                            ]
                            .concat(),
                        ),
                        _ => panic!("unknown QR operation {qcmd:x}"),
                    }
                } else {
                    assert_eq!(stage, 1);
                    assert_eq!(uin, fixture::UIN);
                    let mut fields = Reader::new(&plain);
                    assert_eq!(fields.u16().unwrap(), 9);
                    let n = fields.u16().unwrap();
                    let mut encrypted = None;
                    for _ in 0..n {
                        let tag = fields.u16().unwrap();
                        let value = fields.sized16().unwrap();
                        if tag == 0x144 {
                            encrypted = Some(value.to_vec());
                        }
                    }
                    let inner = crypto::tea_decrypt(&encrypted.unwrap(), &[7; 16]).unwrap();
                    assert!(inner.windows(3).any(|b| b == b"Mac"));
                    let tickets = tlvs(vec![
                        tlv(0x143, b"synthetic-D2"),
                        tlv(0x305, [9; 16]),
                        tlv(0x10a, b"synthetic-TGT"),
                        tlv(0x106, b"synthetic-restorable-A1"),
                        tlv(0x543, b(9, b(11, b(1, "u_synthetic")))),
                    ]);
                    [
                        word(9),
                        vec![0],
                        tlvs(vec![tlv(
                            0x119,
                            crypto::tea_encrypt(&tickets, &[7; 16]).unwrap(),
                        )]),
                    ]
                    .concat()
                };
                peer.write_all(&response(
                    seq,
                    &command,
                    uin,
                    oicq_response(oc, oq, uin, reply),
                ))
                .await
                .unwrap();
                if stage == 0
                    && commands
                        .iter()
                        .filter(|s| s.as_str() == "wtlogin.trans_emp")
                        .count()
                        == 2
                {
                    if blocked {
                        return commands;
                    }
                    break;
                }
                if stage == 1 && command == "wtlogin.login" {
                    break;
                }
            }
        }
        commands
    });
    let result = tokio::time::timeout(
        Duration::from_secs(8),
        perform_inner(
            &store,
            &endpoint,
            "0",
            &CancellationToken::new(),
            Arc::new(Mutex::new(None)),
            crate::Events::new(),
            Arc::new(std::sync::Mutex::new(crate::account::Status::default())),
            &address,
            || login::derive_keys(&[1; 24]),
            Some(scan),
        ),
    )
    .await
    .unwrap();
    if blocked {
        assert_eq!(result.err().unwrap().code, "ABORTED");
        assert!(store.read("session-state.json").unwrap().is_none());
        assert!(f.state.lock().unwrap().closed);
        let commands = peer.await.unwrap();
        assert!(!commands.iter().any(|command| command == "wtlogin.login"));
        assert_eq!(manager.records().await.len(), 2);
        drop(occupied);
        drop(
            manager
                .claim_login(scan_id, &fixture::UIN.to_string())
                .await
                .unwrap(),
        );
        manager.close().await.unwrap();
        return;
    }
    let (session, mut signer, _) = result.unwrap();
    assert_eq!(session.profile, fixture::PROFILE);
    assert_eq!(session.device_id, fixture::GUID);
    assert_eq!(session.sso_app_id, 537403747);
    assert!(!session.authenticated && !session.registered);
    assert_eq!(session.uid().unwrap(), "u_synthetic");
    assert_eq!(
        crate::device::Device::load(&store).unwrap().device_id,
        fixture::GUID
    );
    assert!(Session::parse(&store.read("session-state.json").unwrap().unwrap()).is_ok());
    assert!(
        store
            .read("qrcode.png")
            .unwrap()
            .unwrap()
            .starts_with(b"\x89PNG\r\n\x1a\n")
    );
    signer.as_mut().unwrap().close().await;
    assert!(f.state.lock().unwrap().closed);
    {
        let state = f.state.lock().unwrap();
        let reports: Vec<_> = state
            .calls
            .iter()
            .filter(|(_, v, _)| v["op"] == "report_complete")
            .collect();
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].1["outcome"]["response"], "040506");
        assert_eq!(reports[0].1["outcome"]["kind"], "response");
        drop(state);
    }
    let commands = peer.await.unwrap();
    assert_eq!(
        commands
            .iter()
            .filter(|s| s.as_str() == "wtlogin.trans_emp")
            .count(),
        2
    );
    assert_eq!(
        commands
            .iter()
            .filter(|s| s.as_str() == core::security::ESTABLISH)
            .count(),
        if renew { 2 } else { 4 }
    );
}
#[tokio::test]
async fn actual_mac_easy_driver_rekeys_and_replaces_tickets_after_verified_response() {
    easy_driver_case(0).await;
}
#[tokio::test]
async fn mac_device_confirmation_stays_on_same_key_connection_and_rejects_wrong_or_missing_proof() {
    for case in 1..=5 {
        easy_driver_case(case).await;
    }
}
async fn easy_driver_case(device_case: u8) {
    use crate::core::codec::{self, uint as u};
    use p256::{PublicKey, SecretKey, elliptic_curve::sec1::ToEncodedPoint};
    let f = fixture::fixture().await;
    let endpoint = crate::remote::Endpoint::new_tong(&f.url, "fixture").unwrap();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::acquire(&temp.path().join(".private/account")).unwrap();
    let mut device =
        crate::device::Device::generate_profile(core::profile::Profile::Mac, "fixture").unwrap();
    device.bind_sdk_guid(&store, fixture::GUID).unwrap();
    let uid = hex::encode(b(9, b(11, b(1, "u_synthetic"))));
    let key = hex::encode([8; 16]);
    let saved = json!({"schema":1,"format":"Tong/session/v1","profile":fixture::PROFILE,"phase":"tickets-issued","deviceId":fixture::GUID,"deviceName":device.device_name,"ssoAppId":537403747,"uin":fixture::UIN.to_string(),"authenticated":false,"registered":false,"d2":"01","d2Key":key,"tgt":"02","ticketTlvs":{"262":hex::encode("synthetic-local-A1"),"323":"01","773":key,"266":"02","1347":uid},"outerTlvs":{},"signingMode":2});
    store
        .write("session-state.json", &serde_json::to_vec(&saved).unwrap())
        .unwrap();
    let session = Session::parse(&serde_json::to_vec(&saved).unwrap()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let peer = tokio::spawn(async move {
        let (mut peer, _) = listener.accept().await.unwrap();
        let mut commands = Vec::new();
        let mut qr_fetched = false;
        loop {
            let (seq, command, body) = request(&mut peer).await;
            commands.push(command.clone());
            if command == sso::ALIVE {
                let head = [
                    seq.to_be_bytes().to_vec(),
                    vec![0; 4],
                    sized32([]),
                    sized32(sso::ALIVE),
                    sized32([]),
                    vec![0; 4],
                    sized32([]),
                ]
                .concat();
                let wire = sized32(
                    [
                        13u32.to_be_bytes().to_vec(),
                        vec![0, 0],
                        sized32(""),
                        sized32(head),
                        sized32(4u32.to_be_bytes()),
                    ]
                    .concat(),
                );
                peer.write_all(&wire).await.unwrap();
                continue;
            }
            if command == core::security::ESTABLISH {
                peer.write_all(&response(seq, &command, fixture::UIN, vec![1, 2, 3]))
                    .await
                    .unwrap();
                continue;
            }
            let reply = if command == "wtlogin.trans_emp" {
                assert!(device_case > 0);
                let keys = login::derive_keys(&[1; 24]).unwrap();
                let plain = crypto::tea_decrypt(&body[75..body.len() - 1], &keys.shared).unwrap();
                let reply = if !qr_fetched {
                    qr_fetched = true;
                    let challenge = tlv(0x11, b"synthetic-device-challenge");
                    assert!(plain.windows(challenge.len()).any(|v| v == challenge));
                    qr_response(
                        0x31,
                        [
                            vec![0],
                            word(3),
                            b"sig".to_vec(),
                            tlvs(vec![
                                tlv(0x17, b"\x89PNG\r\n\x1a\nsynthetic"),
                                tlv(0xd1, b(2, "https://example.invalid/device")),
                            ]),
                        ]
                        .concat(),
                    )
                } else if device_case == 3 {
                    qr_response(0x12, vec![0x36])
                } else {
                    qr_response(
                        0x12,
                        [
                            vec![0],
                            u64::from(if device_case == 2 {
                                87654321
                            } else {
                                fixture::UIN
                            })
                            .to_be_bytes()
                            .to_vec(),
                            vec![0; 4],
                            tlvs(vec![tlv(
                                0x3f,
                                if device_case == 4 {
                                    b"".as_slice()
                                } else {
                                    b"synthetic-device-proof".as_slice()
                                },
                            )]),
                        ]
                        .concat(),
                    )
                };
                oicq_response(0x812, 0, fixture::UIN, reply)
            } else if command == core::login::easy::KEY_EXCHANGE {
                let fields = codec::decode(&body, 64).unwrap();
                let public =
                    PublicKey::from_sec1_bytes(codec::blob(&fields, 1).unwrap().unwrap()).unwrap();
                let secret = SecretKey::from_slice(&[7; 32]).unwrap();
                let shared =
                    p256::ecdh::diffie_hellman(secret.to_nonzero_scalar(), public.as_affine());
                let key: [u8; 32] = (*shared.raw_secret_bytes()).into();
                [
                    b(
                        1,
                        core::security::encrypt(
                            &key,
                            &[1; 12],
                            &[b(1, [9; 32]), b(2, "synthetic-session-ticket"), u(3, 600)].concat(),
                        )
                        .unwrap(),
                    ),
                    b(3, secret.public_key().to_encoded_point(false).as_bytes()),
                ]
                .concat()
            } else {
                assert!(
                    command == core::login::easy::EASY_LOGIN
                        || (device_case == 1 && command == core::login::easy::UNUSUAL_LOGIN)
                );
                let fields = codec::decode(&body, 64).unwrap();
                assert_eq!(
                    codec::blob(&fields, 1).unwrap().unwrap(),
                    b"synthetic-session-ticket"
                );
                let plain =
                    core::security::decrypt(&[9; 32], codec::blob(&fields, 3).unwrap().unwrap())
                        .unwrap();
                let fields = codec::decode(&plain, 64).unwrap();
                let head = codec::decode(codec::blob(&fields, 1).unwrap().unwrap(), 64).unwrap();
                let client = codec::decode(codec::blob(&head, 2).unwrap().unwrap(), 32).unwrap();
                assert_eq!(codec::blob(&client, 1).unwrap().unwrap(), b"Mac");
                assert_eq!(codec::scalar(&client, 3).unwrap(), Some(5));
                let app = codec::decode(codec::blob(&head, 3).unwrap().unwrap(), 32).unwrap();
                assert_eq!(codec::blob(&app, 1).unwrap().unwrap(), b"22.6.0");
                assert_eq!(codec::scalar(&app, 2).unwrap(), Some(1600001602));
                let tickets = codec::decode(codec::blob(&fields, 2).unwrap().unwrap(), 32).unwrap();
                assert_eq!(
                    codec::blob(&tickets, 1).unwrap().unwrap(),
                    b"synthetic-local-A1"
                );
                if command == core::login::easy::UNUSUAL_LOGIN {
                    assert!(qr_fetched);
                    assert_eq!(
                        codec::blob(&tickets, 2).unwrap().unwrap(),
                        b"synthetic-device-proof"
                    );
                }
                let plain = if device_case > 0 && command == core::login::easy::EASY_LOGIN {
                    [
                        b(
                            1,
                            [
                                b(1, b(1, fixture::UIN.to_string())),
                                b(4, u(1, core::login::easy::UNUSUAL_DEVICE)),
                            ]
                            .concat(),
                        ),
                        b(
                            2,
                            b(
                                3,
                                b(
                                    2,
                                    if device_case == 5 {
                                        b"".as_slice()
                                    } else {
                                        b"synthetic-device-challenge".as_slice()
                                    },
                                ),
                            ),
                        ),
                    ]
                    .concat()
                } else {
                    [
                        b(1, b(1, b(1, fixture::UIN.to_string()))),
                        b(
                            2,
                            b(
                                1,
                                [
                                    b(3, "new-A1"),
                                    b(4, "new-A2"),
                                    b(5, "new-D2"),
                                    b(6, [5; 16]),
                                ]
                                .concat(),
                            ),
                        ),
                    ]
                    .concat()
                };
                b(
                    3,
                    core::security::encrypt(&[9; 32], &[2; 12], &plain).unwrap(),
                )
            };
            let mut wire = response(seq, &command, fixture::UIN, reply);
            let successful_login = device_case == 0 && command == core::login::easy::EASY_LOGIN
                || command == core::login::easy::UNUSUAL_LOGIN;
            if successful_login {
                // The first D2 push may be in the same TCP read as EasyLogin.
                let head = [
                    999u32.to_be_bytes().to_vec(),
                    vec![0; 4],
                    sized32([]),
                    sized32(sso::sync::PUSH),
                    sized32([]),
                    vec![0; 4],
                    sized32([]),
                ]
                .concat();
                let encrypted = crypto::tea_encrypt(
                    &[sized32(head), sized32(b"new-key-push")].concat(),
                    &[5; 16],
                )
                .unwrap();
                wire.extend(sized32(
                    [
                        12u32.to_be_bytes().to_vec(),
                        vec![1, 0],
                        sized32(fixture::UIN.to_string()),
                        encrypted,
                    ]
                    .concat(),
                ));
            }
            peer.write_all(&wire).await.unwrap();
            if successful_login {
                // Only explicit close ends the test socket, not the login reply.
                assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
            }
            if (device_case == 0 || device_case == 5) && command == core::login::easy::EASY_LOGIN
                || command == core::login::easy::UNUSUAL_LOGIN
                || (2..=4).contains(&device_case)
                    && command == "wtlogin.trans_emp"
                    && u16::from_be_bytes(body[5..7].try_into().unwrap()) == 0x812
                    && commands
                        .iter()
                        .filter(|c| c.as_str() == "wtlogin.trans_emp")
                        .count()
                        == 2
            {
                break;
            }
        }
        commands
    });
    let qr = Arc::new(Mutex::new(None));
    let result = tokio::time::timeout(
        Duration::from_secs(8),
        easy::resume_inner(
            &store,
            &endpoint,
            session,
            &CancellationToken::new(),
            &address,
            (device_case > 0).then(|| easy::DeviceUi {
                qr: qr.clone(),
                events: crate::Events::new(),
                status: Arc::new(std::sync::Mutex::new(crate::account::Status::default())),
            }),
            || login::derive_keys(&[1; 24]),
            7,
        ),
    )
    .await
    .unwrap();
    assert!(qr.lock().await.is_none());
    if device_case >= 2 {
        let expected = match device_case {
            2 => "LOGIN_ACCOUNT_MISMATCH",
            3 => "QR_CANCELLED",
            4 => "LOGIN_TICKET_MISSING",
            5 => "EASY_LOGIN_FIELD_MISSING",
            _ => unreachable!(),
        };
        assert_eq!(result.err().unwrap().code, expected);
        assert_eq!(
            store.read("session-state.json").unwrap().unwrap(),
            serde_json::to_vec(&saved).unwrap()
        );
        assert!(f.state.lock().unwrap().closed);
        let commands = peer.await.unwrap();
        assert!(
            !commands
                .iter()
                .any(|c| c == core::login::easy::UNUSUAL_LOGIN)
        );
        return;
    }
    let (session, mut signer, ready) = result.unwrap();
    assert_eq!(ready.conn.generation(), 7);
    assert!(!ready.conn.cancelled().is_cancelled());
    assert_eq!(session.d2, hex::encode("new-D2"));
    assert_eq!(session.ticket_tlvs["262"], hex::encode("new-A1"));
    assert_eq!(session.profile, fixture::PROFILE);
    assert!(!session.authenticated && !session.registered);
    assert_eq!(
        Session::parse(&store.read("session-state.json").unwrap().unwrap())
            .unwrap()
            .d2,
        session.d2
    );
    ready.conn.resume_after_reply();
    let push = tokio::time::timeout(Duration::from_secs(1), ready.conn.next_push())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(push.body, b"new-key-push");
    assert_eq!(push.uin, fixture::UIN.to_string());
    assert_eq!(push.encryption, 1);
    assert!(
        !f.state
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|(_, input, _)| input["op"] == "connection_reset")
    );
    signer.as_mut().unwrap().close().await;
    ready.conn.close().await;
    let commands = peer.await.unwrap();
    assert_eq!(
        commands
            .iter()
            .filter(|s| s.as_str() == core::security::ESTABLISH)
            .count(),
        2
    );
}
