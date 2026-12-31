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
    response_as(seq, command, body, fixture::UIN, 0)
}
fn response_as(seq: u32, command: &str, body: Vec<u8>, uin: u32, code: i32) -> Vec<u8> {
    let alive = command == sso::ALIVE;
    let security = matches!(
        command,
        core::security::ESTABLISH
            | core::security::ACCESS
            | core::security::A2_ESTABLISH
            | core::security::REPORT
            | core::login::easy::KEY_EXCHANGE
            | core::login::easy::EASY_LOGIN
            | core::login::password::PASSWORD
            | core::login::password::NEW_DEVICE
            | core::login::password::SALT_LIST
            | core::login::password::AUTH_NEW_DEVICE
    );
    let head = [
        seq.to_be_bytes().to_vec(),
        code.to_be_bytes().to_vec(),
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
                uin.to_string()
            }),
            encrypted,
        ]
        .concat(),
    )
}
#[cfg(not(feature = "synthetic-peer"))]
#[tokio::test]
async fn mac_password_login_binds_sdk_device_and_requires_heartbeat() {
    mac_password_login(None, false).await;
}

#[cfg(not(feature = "synthetic-peer"))]
#[tokio::test]
async fn mac_password_sms_requires_manual_confirmation_and_authenticated_login() {
    mac_password_login(Some(140022010), true).await;
    mac_password_login(Some(140022007), true).await;
}

#[cfg(not(feature = "synthetic-peer"))]
#[tokio::test]
async fn mac_password_challenge_without_sms_capability_stops_without_qr() {
    mac_password_login(Some(140022010), false).await;
}

#[cfg(not(feature = "synthetic-peer"))]
async fn mac_password_login(challenge: Option<u64>, sms: bool) {
    use crate::core::codec::{bytes, uint};
    use crate::core::login::{
        easy::KEY_EXCHANGE,
        password::{NEW_DEVICE, PASSWORD},
    };
    timeout(Duration::from_secs(12), async {
        let signer = fixture::fixture().await;
        signer.state.lock().unwrap().login_sms = sms;
        signer.state.lock().unwrap().login_sms_nt = sms;
        let endpoint = crate::remote::Endpoint::new_tong(&signer.url, "fixture").unwrap();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(".private/mac");
        let store = Store::acquire(&root).unwrap();
        let profile = core::profile::Profile::Mac;
        let device = crate::device::Device::generate_profile(profile, "fixture").unwrap();
        store
            .write("device.json", &serde_json::to_vec(&device).unwrap())
            .unwrap();
        drop(store);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut account = Account::for_profile(
            Account::with_remote_pending(root, Events::new(), false, endpoint),
            profile,
        );
        Arc::get_mut(&mut account).unwrap().address = listener.local_addr().unwrap().to_string();
        account
            .start_mode(StartMode::Password(crate::login::Credentials {
                uin: fixture::UIN,
                password: zeroize::Zeroizing::new("local-test".into()),
            }))
            .await
            .unwrap();
        let (mut peer, _) = listener.accept().await.unwrap();
        let mut verified = false;
        let mut exchanges = 0;
        loop {
            let (seq, command, request_body) = request(&mut peer).await;
            assert!(!account.status().await.online);
            let body = match command.as_str() {
                sso::ALIVE => 4u32.to_be_bytes().to_vec(),
                core::security::ESTABLISH | core::security::A2_ESTABLISH => vec![1, 2, 3],
                KEY_EXCHANGE => {
                    exchanges += 1;
                    super::linux_saved_tests::key_exchange(&request_body)
                }
                PASSWORD if challenge.is_some() && !verified => {
                    let code = challenge.unwrap();
                    let mut error = uint(1, code);
                    if code == 140022007 {
                        error.extend(bytes(
                            5,
                            "https://accounts.qq.com/safe/verify?uin=12345678&sig=mobile",
                        ));
                    }
                    let header = [
                        bytes(1, bytes(1, fixture::UIN.to_string())),
                        bytes(4, error),
                        bytes(5, bytes(1, "challenge-cookie")),
                    ]
                    .concat();
                    let plain =
                        [bytes(1, header), bytes(2, bytes(3, bytes(1, "desktop")))].concat();
                    let reply = bytes(
                        3,
                        core::security::encrypt(&[9; 32], &[3; 12], &plain).unwrap(),
                    );
                    peer.write_all(&response(seq, &command, reply))
                        .await
                        .unwrap();
                    if !sms {
                        while account.status().await.running {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                        assert_eq!(account.status().await.code, "LOGIN_SMS_SIGNER_UNAVAILABLE");
                        assert!(account.verification().unwrap().is_none());
                        assert!(account.qr().await.is_err());
                        assert!(
                            crate::store::read_private(&account.root, "session-state.json")
                                .unwrap()
                                .is_none()
                        );
                        account.stop().await.unwrap();
                        return;
                    }
                    mac_verify_sms(&mut peer, &account, code == 140022010).await;
                    verified = true;
                    continue;
                }
                PASSWORD | NEW_DEVICE => {
                    assert_eq!(verified, challenge.is_some());
                    let desktop = challenge == Some(140022010);
                    assert_eq!(command == NEW_DEVICE, desktop);
                    assert_eq!(exchanges, if challenge == Some(140022007) { 2 } else { 1 });
                    if desktop {
                        let envelope = codec::decode(&request_body, 32).unwrap();
                        let plain = core::security::decrypt(
                            &[9; 32],
                            codec::blob(&envelope, 3).unwrap().unwrap(),
                        )
                        .unwrap();
                        let fields = codec::decode(&plain, 32).unwrap();
                        assert_eq!(
                            codec::blob(&fields, 2).unwrap().unwrap(),
                            bytes(1, "fixture-proof")
                        );
                    }
                    let tickets = [
                        bytes(3, "A1"),
                        bytes(4, "A2"),
                        bytes(5, "D2"),
                        bytes(6, KEY),
                    ]
                    .concat();
                    let owner = [uint(1, fixture::UIN.into()), bytes(2, "u_synthetic")].concat();
                    let plain = [
                        bytes(1, bytes(1, bytes(1, fixture::UIN.to_string()))),
                        bytes(
                            2,
                            [bytes(1, tickets), bytes(if desktop { 3 } else { 4 }, owner)].concat(),
                        ),
                    ]
                    .concat();
                    bytes(
                        3,
                        core::security::encrypt(&[9; 32], &[2; 12], &plain).unwrap(),
                    )
                }
                sso::sync::REQUEST => {
                    assert!(signer.state.lock().unwrap().logged_in);
                    bytes(7, bytes(2, "register success"))
                }
                sso::D2_HEARTBEAT => uint(3, 120),
                _ => panic!("unexpected command {command}"),
            };
            peer.write_all(&response(seq, &command, body))
                .await
                .unwrap();
            if command == sso::D2_HEARTBEAT {
                break;
            }
        }
        while !account.status().await.online {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        account.stop().await.unwrap();
        let saved = crate::store::read_private(&account.root, "session-state.json")
            .unwrap()
            .unwrap();
        assert_eq!(Session::parse(&saved).unwrap().device_id, fixture::GUID);
        assert_eq!(challenge.is_some(), verified);
    })
    .await
    .unwrap();
}

#[cfg(not(feature = "synthetic-peer"))]
async fn mac_verify_sms(peer: &mut tokio::net::TcpStream, account: &Account, desktop: bool) {
    use crate::login::Answer;
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mut channel = sms_tests::Channel::default();
    let mut steps = if desktop {
        vec![
            (
                "QueryVerifyMethod",
                json!({"ret_code":0,"data":{
                    "verify_list":[4],"verify_url":"https://accounts.qq.com/safe/nt/verify?uin=12345678&sig=nt"
                }}),
            ),
            (
                "CheckVerifyType",
                json!({"result":{"state":1},"sms_phone":{"sign":"type-sign"}}),
            ),
        ]
    } else {
        vec![(
            "QueryVerifyList",
            json!({"result":{"state":1},"verify_list":[4],"sms_phone":{"sign":"type-sign"}}),
        )]
    };
    steps.extend([
        ("GetSMS", json!({"result":{"state":1},"sign":"check-sign"})),
        (
            "CheckSMS",
            json!({"result":{"state":1},"verify_sign":STANDARD.encode("fixture-proof")}),
        ),
    ]);
    for (method, reply) in steps {
        if matches!(method, "GetSMS" | "CheckSMS") {
            let prompt = loop {
                if let Some(prompt) = account.verification().unwrap() {
                    break prompt;
                }
                let status = account.status().await;
                assert!(status.running, "login stopped: {}", status.code);
                tokio::time::sleep(Duration::from_millis(5)).await;
            };
            assert!(account.qr().await.is_err());
            assert!(json!(prompt).get("url").is_none());
            let answer = if method == "GetSMS" {
                assert_eq!(json!(prompt)["kind"], "sms_request");
                Answer::SendSms
            } else {
                assert_eq!(json!(prompt)["kind"], "sms");
                Answer::Sms {
                    code: "000123".into(),
                }
            };
            account.verify(prompt.id, answer).unwrap();
        }
        let (seq, command, wire) = request(peer).await;
        let (input, body) = channel.reply(&command, &wire, method, reply);
        assert_eq!(input["scene_type"], if desktop { 3 } else { 9 });
        match method {
            "GetSMS" => assert_eq!(input["sign"], "type-sign"),
            "CheckSMS" => assert_eq!(input["code"], "000123"),
            "QueryVerifyMethod" => assert_eq!(input["login_sig"]["sig"], "desktop"),
            "QueryVerifyList" => assert_eq!(input["login_sig"]["sig"], "mobile"),
            _ => {}
        }
        peer.write_all(&response(seq, &command, body))
            .await
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_mac_account_register_heartbeat_and_signed_business_use_bound_sdk_and_d2() {
    mac_account_send(false, false, false, false, false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mac_push_during_pending_sign_does_not_stall_send_or_heartbeat() {
    mac_account_send(true, false, false, false, false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reused_login_socket_registers_without_another_alive_or_owner_reset() {
    mac_account_send(false, true, false, false, false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saved_mac_start_skips_easy_even_without_a1_and_can_send_signed_business() {
    mac_account_send(false, false, true, false, false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saved_mac_start_with_cached_token_refreshes_after_verified_login() {
    mac_account_send(false, false, true, true, false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn online_mac_recovers_after_signer_restart_without_bot_restart() {
    mac_account_send(false, false, true, false, true).await;
}
async fn mac_account_send(
    push_during_sign: bool,
    reuse: bool,
    saved_start: bool,
    cached_token: bool,
    restart: bool,
) {
    let f = fixture::fixture().await;
    if cached_token {
        f.state.lock().unwrap().cached_uin = Some(fixture::UIN.to_string());
    }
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
    let mut value = json!({"schema":1,"format":"Tong/session/v1","profile":fixture::PROFILE,"phase":"tickets-issued","deviceId":fixture::GUID,"deviceName":device.device_name,"ssoAppId":537403747,"uin":fixture::UIN.to_string(),"authenticated":false,"registered":false,"d2":"01","d2Key":key,"tgt":"02","ticketTlvs":{"262":"03","323":"01","773":key,"266":"02","1347":uid},"outerTlvs":{},"signingMode":2});
    if saved_start {
        value["ticketTlvs"].as_object_mut().unwrap().remove("262");
    }
    let session = Session::parse(&serde_json::to_vec(&value).unwrap()).unwrap();
    store
        .write("session-state.json", &serde_json::to_vec(&session).unwrap())
        .unwrap();
    let original = store.read("session-state.json").unwrap().unwrap();
    let mut signer = if saved_start {
        None
    } else {
        Some(endpoint.open_easy(&device, fixture::UIN).await.unwrap())
    };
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
    let mut notices = account.events.onebot_events(&fixture::UIN.to_string());
    let sign_state = f.state.clone();
    let online_state = account.clone();
    let peer = tokio::spawn(async move {
        let (mut peer, _) = listener.accept().await.unwrap();
        for cycle in 0..if restart { 2 } else { 1 } {
            if cycle > 0 {
                assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
                peer = listener.accept().await.unwrap().0;
            }
            for expected in [
                sso::ALIVE,
                core::security::ESTABLISH,
                core::security::ESTABLISH,
                sso::sync::REQUEST,
                sso::D2_HEARTBEAT,
                core::security::A2_ESTABLISH,
                sso::SEND,
            ] {
                if cached_token && expected == core::security::ESTABLISH {
                    continue;
                }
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
                    let raw = super::group_sender_tests::group_poke(41, 123456);
                    peer.write_all(&response(93, sso::PUSH, codec::bytes(1, raw)))
                        .await
                        .unwrap();
                }
                let (seq, command, body) = request(&mut peer).await;
                assert_eq!(command, expected);
                let body = match command.as_str() {
                    sso::ALIVE => 4u32.to_be_bytes().to_vec(),
                    core::security::ESTABLISH => vec![1, 2, 3],
                    core::security::A2_ESTABLISH => {
                        let state = sign_state.lock().unwrap();
                        assert!(state.logged_in);
                        vec![1, 2, 3]
                    }
                    sso::sync::REQUEST => {
                        let fields = codec::decode(&body, 128).unwrap();
                        assert_eq!(codec::scalar(&fields, 1).unwrap(), Some(735));
                        // PushParams can precede the registration response. It
                        // must survive transport routing and initialize clients.
                        let params = [
                            // Real Mac PushParams may omit seq entirely.
                            codec::uint(1, 0),
                            codec::bytes(
                                4,
                                [
                                    codec::uint(1, 50),
                                    codec::uint(2, 5),
                                    codec::uint(3, 1),
                                    codec::bytes(11, "Synthetic Mac"),
                                ]
                                .concat(),
                            ),
                        ]
                        .concat();
                        peer.write_all(&response(91, sso::sync::PARAMS, params))
                            .await
                            .unwrap();
                        // A rejected optional snapshot must neither erase the
                        // valid list nor disconnect this authenticated owner.
                        peer.write_all(&response(
                            92,
                            sso::sync::PARAMS,
                            [codec::uint(1, 1), codec::uint(3, 2)].concat(),
                        ))
                        .await
                        .unwrap();
                        codec::bytes(7, codec::bytes(2, "register success"))
                    }
                    sso::D2_HEARTBEAT => {
                        assert!(!sign_state.lock().unwrap().logged_in);
                        assert!(online_state.status().await.registered);
                        assert!(
                            !online_state.status().await.online,
                            "registration alone cannot mark an account online"
                        );
                        assert_eq!(body, codec::uint(1, 1));
                        codec::uint(3, 120)
                    }
                    sso::SEND => {
                        [codec::uint(1, 0), codec::uint(3, 123), codec::uint(11, 77)].concat()
                    }
                    _ => unreachable!(),
                };
                peer.write_all(&response(seq, &command, body))
                    .await
                    .unwrap();
            }
        }
        let mut b = [0];
        let _ = peer.read(&mut b).await;
    });
    let stop = CancellationToken::new();
    let ready = if reuse {
        let conn = Connection::connect(&account.address, 1, None, &stop)
            .await
            .unwrap();
        signer.as_mut().unwrap().connected(&conn).await.unwrap();
        let started = core::clock_micros().unwrap() / 1_000_000;
        let seq = conn.sequence().unwrap();
        conn.pause_after(seq);
        let wire = sso::alive_mac(seq, &device.device_id, started, None, fixture::UIN).unwrap();
        let reply = conn
            .exchange(seq, sso::ALIVE, wire, Duration::from_secs(2), &stop)
            .await
            .unwrap();
        sso::check_alive_mac(&reply, fixture::UIN).unwrap();
        // Model the authenticated decoder handing its socket to the account;
        // actual EasyLogin cryptography is covered by login::mac_tests.
        conn.install_login_key(KEY).unwrap();
        Some(crate::login::ReadyConnection {
            conn,
            started,
            family: 1,
        })
    } else {
        None
    };
    let cancel = stop.clone();
    let this = account.clone();
    let running = if saved_start {
        account.start().await.unwrap();
        None
    } else {
        Some(tokio::spawn(async move {
            let store = Store::acquire(&this.root).unwrap();
            this.status.lock().unwrap().running = true;
            let result = this.run(session, &store, &cancel, signer, ready).await;
            this.status.lock().unwrap().running = false;
            result
        }))
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        while !account.status().await.online {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(account.status().await.registered);
    assert!(account.status().await.token_ready);
    timeout(Duration::from_secs(2), async {
        while account.status().await.online_devices.is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let devices = account.online_clients(false).await.unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].app_id, 50);
    if reuse || saved_start {
        assert!(
            !f.state
                .lock()
                .unwrap()
                .calls
                .iter()
                .any(|(_, input, _)| input["op"] == "connection_reset")
        );
    }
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
    if push_during_sign {
        let event = timeout(Duration::from_secs(2), notices.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event["sub_type"], "poke");
        assert_eq!(event["self_id"], fixture::UIN);
        assert_eq!(event["group_id"], 123456);
        assert_eq!(event["user_id"], 2339890945u32);
        assert_eq!(event["target_id"], 2339890947u32);
    }
    if restart {
        f.state.lock().unwrap().restart();
        assert!(
            account
                .request(sso::SEND.into(), codec::uint(1, 1))
                .await
                .is_err()
        );
        timeout(Duration::from_secs(10), async {
            loop {
                let status = account.status().await;
                assert!(status.running, "{}", status.code);
                if status.online && status.generation > 1 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        account
            .request(sso::SEND.into(), codec::uint(1, 1))
            .await
            .unwrap();
    }
    stop.cancel();
    if let Some(running) = running {
        running.await.unwrap().unwrap();
    } else {
        account.stop().await.unwrap();
    }
    peer.await.unwrap();
    assert!(f.state.lock().unwrap().closed);
    assert!(!account.status().await.online);
    {
        let state = f.state.lock().unwrap();
        let reports = state
            .calls
            .iter()
            .filter(|(path, _, _)| path == "/api/tong/v1/presence")
            .collect::<Vec<_>>();
        assert_eq!(reports.len(), if restart { 2 } else { 1 });
        for (_, body, key) in reports {
            assert_eq!(key, "1");
            assert_eq!(body["cmd"], sso::D2_HEARTBEAT);
            assert_eq!(body["outcome"], "success");
            assert_eq!(body["generation"], 2);
            assert_eq!(body["connection_generation"], 1);
        }
    }
    if saved_start {
        let store = Store::acquire(&account.root).unwrap();
        assert_eq!(store.read("session-state.json").unwrap().unwrap(), original);
        let state = f.state.lock().unwrap();
        assert_eq!(
            state
                .calls
                .iter()
                .filter(|(p, _, _)| p == "/api/tong/macos/v1/contexts")
                .count(),
            if restart { 2 } else { 1 }
        );
        assert!(
            !state
                .calls
                .iter()
                .any(|(_, v, _)| v["command"] == core::login::easy::KEY_EXCHANGE
                    || v["command"] == core::login::easy::EASY_LOGIN)
        );
    }
}

#[path = "saved_tests.rs"]
mod saved_tests;
