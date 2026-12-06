use super::*;
use crate::core::codec::{Reader, sized32};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
#[path = "../../tests/support/macos.rs"]
mod fixture;
const KEY: [u8; 16] = [9; 16];
async fn request(peer: &mut tokio::net::TcpStream) -> (u32, String, Vec<u8>) {
    let n = peer.read_u32().await.unwrap() as usize;
    let mut raw = vec![0; n - 4];
    peer.read_exact(&mut raw).await.unwrap();
    let mut r = Reader::new(&raw);
    let protocol = r.u32().unwrap();
    let encryption = r.u8().unwrap();
    if protocol == 13 {
        let seq = r.u32().unwrap();
        r.u8().unwrap();
        r.sized32().unwrap();
        let mut h = Reader::new(r.sized32().unwrap());
        return (
            seq,
            String::from_utf8(h.sized32().unwrap().to_vec()).unwrap(),
            vec![],
        );
    }
    assert_eq!(protocol, 12);
    r.sized32().unwrap();
    r.u8().unwrap();
    assert_eq!(r.sized32().unwrap(), fixture::UIN.to_string().as_bytes());
    let plain = core::crypto::tea_decrypt(
        r.bytes(r.remaining()).unwrap(),
        if encryption == 1 { &KEY } else { &[0; 16] },
    )
    .unwrap();
    let mut r = Reader::new(&plain);
    let mut h = Reader::new(r.sized32().unwrap());
    let seq = h.u32().unwrap();
    assert_eq!(h.u32().unwrap(), 537403747);
    h.bytes(16).unwrap();
    h.sized32().unwrap();
    let command = String::from_utf8(h.sized32().unwrap().to_vec()).unwrap();
    h.sized32().unwrap();
    assert_eq!(h.sized32().unwrap(), fixture::GUID.as_bytes());
    h.sized32().unwrap();
    let n = h.u16().unwrap() as usize;
    assert_eq!(h.bytes(n - 2).unwrap(), b"7.0.3-54395");
    let reserve = codec::decode(h.sized32().unwrap(), 128).unwrap();
    if command == sso::SEND {
        let sig = codec::decode(codec::blob(&reserve, 24).unwrap().unwrap(), 32).unwrap();
        assert_eq!(codec::blob(&sig, 1).unwrap().unwrap().len(), 96);
        assert_eq!(codec::blob(&sig, 2).unwrap().unwrap(), &[0xaa, 0xbb]);
    }
    h.end().unwrap();
    (seq, command, r.sized32().unwrap().to_vec())
}
fn response(seq: u32, command: &str, body: Vec<u8>) -> Vec<u8> {
    let alive = command == sso::ALIVE;
    let security = command == core::security::ESTABLISH;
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
    let plain = [sized32(head), sized32(body)].concat();
    let encrypted = if alive {
        plain
    } else {
        core::crypto::tea_encrypt(&plain, if security { &[0; 16] } else { &KEY }).unwrap()
    };
    sized32(
        [
            if alive { 13u32 } else { 12u32 }.to_be_bytes().to_vec(),
            vec![
                if alive {
                    0
                } else if security {
                    2
                } else {
                    1
                },
                0,
            ],
            sized32(if alive {
                String::new()
            } else {
                fixture::UIN.to_string()
            }),
            encrypted,
        ]
        .concat(),
    )
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_mac_account_register_heartbeat_and_signed_business_use_bound_sdk_and_d2() {
    mac_account_send(false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mac_push_during_pending_sign_does_not_stall_send_or_heartbeat() {
    mac_account_send(true).await;
}
async fn mac_account_send(push_during_sign: bool) {
    let f = fixture::fixture().await;
    let endpoint = crate::remote::Endpoint::new_tong(&f.url, "fixture").unwrap();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/mac");
    let store = Store::acquire(&root).unwrap();
    let mut device =
        crate::device::Device::generate_profile(core::profile::Profile::Mac, "fixture").unwrap();
    device.bind_sdk_guid(&store, fixture::GUID).unwrap();
    let key = hex::encode(KEY);
    let uid = hex::encode(codec::bytes(
        9,
        codec::bytes(11, codec::bytes(1, "u_synthetic")),
    ));
    let value = json!({"schema":1,"format":"Tong/session/v1","profile":fixture::PROFILE,"phase":"tickets-issued","deviceId":fixture::GUID,"deviceName":device.device_name,"ssoAppId":537403747,"uin":fixture::UIN.to_string(),"authenticated":false,"registered":false,"d2":"01","d2Key":key,"tgt":"02","ticketTlvs":{"262":"03","323":"01","773":key,"266":"02","1347":uid},"outerTlvs":{},"signingMode":2});
    let session = Session::parse(&serde_json::to_vec(&value).unwrap()).unwrap();
    store
        .write("session-state.json", &serde_json::to_vec(&session).unwrap())
        .unwrap();
    let signer = endpoint.open_easy(&device, fixture::UIN).await.unwrap();
    drop(store);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut account = Account::for_profile(
        Account::with_remote(
            root,
            Events::new(),
            false,
            endpoint,
            fixture::UIN.to_string(),
        ),
        core::profile::Profile::Mac,
    );
    Arc::get_mut(&mut account).unwrap().address = listener.local_addr().unwrap().to_string();
    let sign_state = f.state.clone();
    let peer = tokio::spawn(async move {
        let (mut peer, _) = listener.accept().await.unwrap();
        for expected in [
            sso::ALIVE,
            core::security::ESTABLISH,
            core::security::ESTABLISH,
            sso::sync::REQUEST,
            sso::D2_HEARTBEAT,
            sso::SEND,
        ] {
            if expected == sso::SEND && push_during_sign {
                tokio::time::timeout(Duration::from_secs(2), async {
                    while !sign_state
                        .lock()
                        .unwrap()
                        .calls
                        .iter()
                        .any(|(path, _, _)| path == "/api/sign/request")
                    {
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                })
                .await
                .unwrap();
                // The account loop must keep polling the pending sign future
                // when an independent QQ push wins its select branch.
                peer.write_all(&response(90, sso::sync::PUSH, vec![]))
                    .await
                    .unwrap();
            }
            let (seq, command, body) = request(&mut peer).await;
            assert_eq!(command, expected);
            let body = match command.as_str() {
                sso::ALIVE => 4u32.to_be_bytes().to_vec(),
                core::security::ESTABLISH => vec![1, 2, 3],
                sso::sync::REQUEST => {
                    let fields = codec::decode(&body, 128).unwrap();
                    assert_eq!(codec::scalar(&fields, 1).unwrap(), Some(735));
                    codec::bytes(7, codec::bytes(2, "register success"))
                }
                sso::D2_HEARTBEAT => {
                    assert_eq!(body, codec::uint(1, 1));
                    codec::uint(3, 120)
                }
                sso::SEND => [codec::uint(1, 0), codec::uint(3, 123), codec::uint(11, 77)].concat(),
                _ => unreachable!(),
            };
            peer.write_all(&response(seq, &command, body))
                .await
                .unwrap();
        }
        let mut b = [0];
        let _ = peer.read(&mut b).await;
    });
    let stop = CancellationToken::new();
    let cancel = stop.clone();
    let this = account.clone();
    let running = tokio::spawn(async move {
        let store = Store::acquire(&this.root).unwrap();
        this.status.lock().await.running = true;
        let result = this.run(session, &store, &cancel, Some(signer)).await;
        this.status.lock().await.running = false;
        result
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !account.status().await.online {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(account.status().await.registered);
    assert!(account.status().await.token_ready);
    if push_during_sign {
        f.state.lock().unwrap().delay = Some("sign".into());
    }
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        account.send(
            core::message::SendText {
                target: core::message::Target::Group {
                    group_uin: "123456".into(),
                },
                text: "synthetic local peer only".into(),
            },
            "synthetic".into(),
        ),
    )
    .await
    .expect("the send future must continue polling after a push")
    .unwrap();
    assert_eq!(result.delivery, "server-accepted");
    assert_eq!(result.message_sequence.as_deref(), Some("77"));
    stop.cancel();
    running.await.unwrap().unwrap();
    peer.await.unwrap();
    assert!(f.state.lock().unwrap().closed);
    assert!(!account.status().await.online);
}
