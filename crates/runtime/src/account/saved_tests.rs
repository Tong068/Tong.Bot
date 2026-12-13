use super::*;
use crate::core::codec::{bytes as b, uint as u};
use crate::core::login::easy::{EASY_LOGIN, KEY_EXCHANGE};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    RegistrationRejected,
    HeartbeatRejected,
    EasyRejected,
    FreshRegistrationRejected,
    WrongAccount,
    Malformed,
    MissingRegistrationResult,
    EmptyRegistrationResult,
    Cancelled,
    KickedAfterOnline,
    SecurityRejected,
    ReconnectRejected,
}
impl Case {
    fn fallback(self) -> bool {
        matches!(
            self,
            Self::RegistrationRejected
                | Self::HeartbeatRejected
                | Self::EasyRejected
                | Self::FreshRegistrationRejected
        )
    }
    fn refreshed(self) -> bool {
        self.fallback() && self != Self::EasyRejected
    }
    fn online(self) -> bool {
        matches!(self, Self::RegistrationRejected | Self::HeartbeatRejected)
    }
}

fn key_exchange(body: &[u8]) -> Vec<u8> {
    use p256::{PublicKey, SecretKey, elliptic_curve::sec1::ToEncodedPoint};
    let fields = codec::decode(body, 64).unwrap();
    let public = PublicKey::from_sec1_bytes(codec::blob(&fields, 1).unwrap().unwrap()).unwrap();
    let secret = SecretKey::from_slice(&[7; 32]).unwrap();
    let shared = p256::ecdh::diffie_hellman(secret.to_nonzero_scalar(), public.as_affine());
    let key: [u8; 32] = (*shared.raw_secret_bytes()).into();
    [
        b(
            1,
            core::security::encrypt(
                &key,
                &[1; 12],
                &[b(1, [9; 32]), b(2, "test-session"), u(3, 600)].concat(),
            )
            .unwrap(),
        ),
        b(3, secret.public_key().to_encoded_point(false).as_bytes()),
    ]
    .concat()
}
fn easy_reply(body: &[u8], rejected: bool) -> Vec<u8> {
    let fields = codec::decode(body, 64).unwrap();
    assert_eq!(codec::blob(&fields, 1).unwrap().unwrap(), b"test-session");
    let plain =
        core::security::decrypt(&[9; 32], codec::blob(&fields, 3).unwrap().unwrap()).unwrap();
    let fields = codec::decode(&plain, 64).unwrap();
    let tickets = codec::decode(codec::blob(&fields, 2).unwrap().unwrap(), 32).unwrap();
    assert_eq!(
        codec::blob(&tickets, 1).unwrap().unwrap(),
        &[3],
        "fallback uses the original A1"
    );
    let mut head = b(1, b(1, fixture::UIN.to_string()));
    if rejected {
        head.extend(b(4, u(1, 1)));
    }
    let plain = [
        b(1, head),
        b(
            2,
            b(
                1,
                [b(3, "new-A1"), b(4, "new-A2"), b(5, "new-D2"), b(6, KEY)].concat(),
            ),
        ),
    ]
    .concat();
    b(
        3,
        core::security::encrypt(&[9; 32], &[2; 12], &plain).unwrap(),
    )
}

async fn drain_login_refresh(peer: &mut tokio::net::TcpStream) {
    let mut refreshes = 0;
    while peer.peek(&mut [0]).await.unwrap() != 0 {
        let (seq, command, _) = request(peer).await;
        assert_eq!(command, core::security::A2_ESTABLISH);
        refreshes += 1;
        assert!(
            refreshes <= 1,
            "only one forced refresh per login observation"
        );
        let _ = peer
            .write_all(&response(seq, &command, vec![1, 2, 3]))
            .await;
    }
}

async fn saved_case(case: Case) {
    let f = fixture::fixture().await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/account");
    let store = Store::acquire(&root).unwrap();
    let mut device =
        crate::device::Device::generate_profile(core::profile::Profile::Mac, "fixture").unwrap();
    device.bind_sdk_guid(&store, fixture::GUID).unwrap();
    let key = hex::encode(KEY);
    let uid = hex::encode(b(9, b(11, b(1, "u_synthetic"))));
    let saved = serde_json::to_vec(&json!({"schema":1,"format":"Tong/session/v1","profile":fixture::PROFILE,"phase":"tickets-issued","deviceId":fixture::GUID,"deviceName":device.device_name,"ssoAppId":537403747,"uin":fixture::UIN.to_string(),"authenticated":false,"registered":false,"d2":"01","d2Key":key,"tgt":"02","ticketTlvs":{"262":"03","323":"01","773":key,"266":"02","1347":uid},"outerTlvs":{},"signingMode":2})).unwrap();
    store.write("session-state.json", &saved).unwrap();
    drop(store);
    let endpoint = crate::remote::Endpoint::new_tong(&f.url, "fixture").unwrap();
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
    let observer = account.clone();
    let peer = tokio::spawn(async move {
        let (mut peer, _) = listener.accept().await.unwrap();
        let mut commands = Vec::new();
        for expected in [
            sso::ALIVE,
            core::security::ESTABLISH,
            core::security::ESTABLISH,
            sso::sync::REQUEST,
            sso::D2_HEARTBEAT,
        ] {
            let (seq, cmd, _) = request(&mut peer).await;
            assert_eq!(cmd, expected, "{case:?}");
            commands.push(cmd.clone());
            if expected == sso::sync::REQUEST && case == Case::Cancelled {
                observer.cancel.lock().await.cancel();
                break;
            }
            let body = match expected {
                sso::ALIVE => 4u32.to_be_bytes().to_vec(),
                core::security::ESTABLISH => vec![1, 2, 3],
                sso::sync::REQUEST if case == Case::Malformed => vec![],
                sso::sync::REQUEST if case == Case::MissingRegistrationResult => b(7, []),
                sso::sync::REQUEST if case == Case::EmptyRegistrationResult => b(7, b(2, [])),
                sso::sync::REQUEST => b(
                    7,
                    b(
                        2,
                        if case.fallback() && case != Case::HeartbeatRejected {
                            "rejected"
                        } else {
                            "register success"
                        },
                    ),
                ),
                sso::D2_HEARTBEAT => {
                    assert!(!observer.status().await.online);
                    u(3, 120)
                }
                _ => unreachable!(),
            };
            let wrong = case == Case::WrongAccount && expected == sso::sync::REQUEST;
            let rejected = case == Case::HeartbeatRejected && expected == sso::D2_HEARTBEAT
                || case == Case::SecurityRejected && expected == core::security::ESTABLISH;
            peer.write_all(&response_as(
                seq,
                &cmd,
                body,
                if wrong { 87654321 } else { fixture::UIN },
                if rejected { -1 } else { 0 },
            ))
            .await
            .unwrap();
            if case == Case::SecurityRejected && expected == core::security::ESTABLISH {
                break;
            }
            if expected == sso::sync::REQUEST
                && case != Case::HeartbeatRejected
                && case != Case::KickedAfterOnline
                && case != Case::ReconnectRejected
            {
                break;
            }
        }
        if case == Case::KickedAfterOnline {
            while !observer.status().await.online {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            peer.write_all(&response(900, "StatusService.KickNT", vec![]))
                .await
                .unwrap();
        }
        if case == Case::ReconnectRejected {
            while !observer.status().await.online {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            // The first verified login queues a forced device-token refresh.
            // Finish it before testing a later transport-only reconnect.
            let verified = observer.clone();
            let ready = tokio::spawn(async move {
                verified
                    .request("Custom.MacSigned".into(), vec![])
                    .await
                    .unwrap()
            });
            let (seq, cmd, _) = request(&mut peer).await;
            assert_eq!(cmd, core::security::A2_ESTABLISH);
            peer.write_all(&response(seq, &cmd, vec![1, 2, 3]))
                .await
                .unwrap();
            let (seq, cmd, _) = request(&mut peer).await;
            assert_eq!(cmd, "Custom.MacSigned");
            peer.write_all(&response(seq, &cmd, vec![])).await.unwrap();
            ready.await.unwrap();
            drop(peer);
            peer = listener.accept().await.unwrap().0;
            for expected in [sso::ALIVE, sso::sync::REQUEST] {
                let (seq, cmd, _) = request(&mut peer).await;
                assert_eq!(cmd, expected);
                commands.push(cmd.clone());
                let body = if expected == sso::ALIVE {
                    4u32.to_be_bytes().to_vec()
                } else {
                    b(7, b(2, "rejected"))
                };
                peer.write_all(&response(seq, &cmd, body)).await.unwrap();
            }
        }
        if case == Case::KickedAfterOnline {
            drain_login_refresh(&mut peer).await;
        } else {
            assert_eq!(
                peer.read(&mut [0]).await.unwrap(),
                0,
                "old socket must close before fallback"
            );
        }
        if !case.fallback() {
            return commands;
        }
        let (mut peer, _) = listener.accept().await.unwrap();
        // A fresh owner must perform real KeyExchange and authenticated EasyLogin,
        // then register on that same socket without another Alive/reset.
        for expected in [
            sso::ALIVE,
            core::security::ESTABLISH,
            core::security::ESTABLISH,
            KEY_EXCHANGE,
            EASY_LOGIN,
            sso::sync::REQUEST,
            sso::D2_HEARTBEAT,
        ] {
            let (seq, cmd, body) = request(&mut peer).await;
            assert_eq!(cmd, expected, "{case:?}");
            commands.push(cmd.clone());
            let body = match expected {
                sso::ALIVE => 4u32.to_be_bytes().to_vec(),
                core::security::ESTABLISH => vec![1, 2, 3],
                KEY_EXCHANGE => key_exchange(&body),
                EASY_LOGIN => easy_reply(&body, case == Case::EasyRejected),
                sso::sync::REQUEST => b(
                    7,
                    b(
                        2,
                        if case == Case::FreshRegistrationRejected {
                            "rejected"
                        } else {
                            "register success"
                        },
                    ),
                ),
                sso::D2_HEARTBEAT => {
                    assert!(!observer.status().await.online);
                    u(3, 120)
                }
                _ => unreachable!(),
            };
            peer.write_all(&response(seq, &cmd, body)).await.unwrap();
            if expected == EASY_LOGIN && case == Case::EasyRejected
                || expected == sso::sync::REQUEST && case == Case::FreshRegistrationRejected
            {
                break;
            }
        }
        if case.online() {
            drain_login_refresh(&mut peer).await;
        } else {
            assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
        }
        commands
    });
    account.start().await.unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let state = account.status().await;
            if case.online() && state.online || !case.online() && state.state == "stopped" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let state = account.status().await;
        if case.online() {
            assert!(state.online, "{case:?}: {}", state.code);
            assert!(state.token_ready);
        } else {
            assert!(!state.online);
            let expected = match case {
                Case::EasyRejected => "EASY_LOGIN_REJECTED",
                Case::FreshRegistrationRejected => "REGISTER_REJECTED",
                Case::WrongAccount => "SSO_AUTHENTICATION_MISMATCH",
                Case::Malformed
                | Case::MissingRegistrationResult
                | Case::EmptyRegistrationResult => "REGISTER_RESPONSE_EMPTY",
                Case::Cancelled => "ACCOUNT_STOPPED",
                Case::KickedAfterOnline => "ACCOUNT_KICKED",
                Case::SecurityRejected => "SECURITY_HOST_REJECTED",
                Case::ReconnectRejected => "REGISTER_REJECTED",
                _ => unreachable!(),
            };
            assert_eq!(state.code, expected, "{case:?}");
        }
        account.stop().await.unwrap();
    })
    .await
    .unwrap_or_else(|_| panic!("{case:?}: account did not finish"));
    let commands = tokio::time::timeout(Duration::from_secs(2), peer)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        commands.iter().filter(|c| c.as_str() == EASY_LOGIN).count(),
        usize::from(case.fallback())
    );
    let state = f.state.lock().unwrap();
    assert!(state.closed);
    if case == Case::HeartbeatRejected {
        let outcomes = state
            .calls
            .iter()
            .filter(|(path, _, _)| path == "/api/tong/v1/presence")
            .map(|(_, event, _)| {
                assert_eq!(event["cmd"], sso::D2_HEARTBEAT);
                event["outcome"].as_str().unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(outcomes, ["failed", "success"]);
    }
    assert_eq!(
        state
            .calls
            .iter()
            .filter(|(_, v, _)| v["op"] == "login_state" && v["logged_in"] == true)
            .count(),
        usize::from(
            case.refreshed() || matches!(case, Case::KickedAfterOnline | Case::ReconnectRejected)
        ),
        "identity, cached token and rejected D2 observations must not imply login: {case:?}"
    );
    assert_eq!(
        state
            .calls
            .iter()
            .filter(|(p, _, _)| p == "/api/tong/macos/v1/contexts")
            .count(),
        if case.fallback() { 2 } else { 1 }
    );
    assert_eq!(
        state
            .calls
            .iter()
            .filter(|(_, v, _)| v["op"] == "connection_reset")
            .count(),
        usize::from(case == Case::ReconnectRejected)
    );
    drop(state);
    let store = Store::acquire(&account.root).unwrap();
    let current = store.read("session-state.json").unwrap().unwrap();
    if case.refreshed() {
        assert_eq!(Session::parse(&current).unwrap().d2, hex::encode("new-D2"));
    } else {
        assert_eq!(
            current, saved,
            "failed/cancelled restore must preserve saved tickets"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saved_tickets_incomplete_registration_does_not_trigger_easy_login() {
    for case in [
        Case::MissingRegistrationResult,
        Case::EmptyRegistrationResult,
    ] {
        saved_case(case).await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saved_tickets_rejection_performs_one_real_easy_login_and_reuses_its_socket() {
    for case in [
        Case::RegistrationRejected,
        Case::HeartbeatRejected,
        Case::EasyRejected,
        Case::FreshRegistrationRejected,
    ] {
        saved_case(case).await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saved_tickets_wrong_identity_malformed_security_failure_cancel_and_later_kick_do_not_relogin()
 {
    for case in [
        Case::WrongAccount,
        Case::Malformed,
        Case::SecurityRejected,
        Case::Cancelled,
        Case::KickedAfterOnline,
        Case::ReconnectRejected,
    ] {
        saved_case(case).await;
    }
}
