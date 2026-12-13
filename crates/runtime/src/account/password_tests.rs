use super::*;
use crate::core::login::password::{AUTH_NEW_DEVICE, NEW_DEVICE, PASSWORD, SALT_LIST};
use crate::login::{Answer, Challenge, Credentials};
use base64::{Engine, engine::general_purpose::STANDARD};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use serde_json::Value;
use tokio::net::{TcpListener, TcpStream};
use zeroize::Zeroizing;

const LINK: &str = "https://t.captcha.qq.com/example?sid=sample%2Bsid&aid=1234";
const PHONE_LINK: &str =
    "https://accounts.qq.com/safe/verify?uin-token=test-account&sig=test-device";
const PASSWORD_TEXT: &str = "local-fixture-secret";

struct Peer {
    _temp: tempfile::TempDir,
    signer: fixture::Fixture,
    account: Arc<Account>,
    stream: TcpStream,
    channel: Option<([u8; 32], Vec<u8>)>,
    initial_header: Option<Vec<u8>>,
}

fn credentials(uin: u32) -> StartMode {
    StartMode::Password(Credentials {
        uin,
        password: Zeroizing::new(PASSWORD_TEXT.to_string()),
    })
}

fn success(uid: &str, tag: u32) -> Vec<u8> {
    let mut tickets = [b(4, "new-A2"), b(5, "new-D2"), b(6, KEY)].concat();
    if tag == 4 || tag == 3 {
        tickets.extend(b(3, "new-A1"));
    }
    let mut account = Vec::new();
    // LinuxQQ new-device success echoes the QQ number only in the authenticated header.
    if tag != 3 {
        account.extend(u(1, fixture::UIN.into()));
    }
    account.extend(b(2, uid));
    account.extend(b(3, b(1, "Test")));
    [b(1, tickets), b(tag, account)].concat()
}

fn proof() -> Answer {
    Answer::Captcha {
        ticket: "sample-ticket".into(),
        randstr: "sample-rand".into(),
    }
}

impl Peer {
    async fn open(saved: bool) -> Self {
        Self::start(saved, false).await
    }

    async fn start(saved: bool, sms: bool) -> Self {
        Self::with_sms(saved, sms, false).await
    }

    async fn with_sms(saved: bool, sms: bool, desktop: bool) -> Self {
        let signer = fixture::fixture().await;
        signer.state.lock().unwrap().login_sms = sms;
        signer.state.lock().unwrap().login_sms_nt = desktop;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(".private/account");
        let store = Store::acquire(&root).unwrap();
        let mut device = crate::device::Device::generate("fixture").unwrap();
        device.device_id = DEVICE.into();
        device.device_name = "synthetic".into();
        store
            .write("device.json", &serde_json::to_vec(&device).unwrap())
            .unwrap();
        if saved {
            store
                .write(
                    "session-state.json",
                    &serde_json::to_vec(&session_tests::session_fixture()).unwrap(),
                )
                .unwrap();
        }
        drop(store);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = crate::remote::Endpoint::new_tong(&signer.url, "fixture").unwrap();
        let mut account = Account::with_remote_pending(root, Events::new(), false, endpoint);
        Arc::get_mut(&mut account).unwrap().address = listener.local_addr().unwrap().to_string();
        if saved {
            assert_eq!(
                account
                    .start_mode(credentials(87654321))
                    .await
                    .unwrap_err()
                    .code,
                "LOGIN_ACCOUNT_MISMATCH"
            );
        }
        account.start_mode(credentials(fixture::UIN)).await.unwrap();
        let stream = listener.accept().await.unwrap().0;
        let mut peer = Self {
            _temp: temp,
            signer,
            account,
            stream,
            channel: None,
            initial_header: None,
        };
        peer.next(sso::ALIVE, 4u32.to_be_bytes().to_vec()).await;
        peer.exchange().await;
        peer
    }

    fn assert_no_sms_requested(&self) {
        let state = self.signer.state.lock().unwrap();
        for (_, call, _) in &state.calls {
            assert_ne!(call["operation"], "get_security_sms");
        }
    }

    async fn exchange(&mut self) {
        let (seq, command, body) = request(&mut self.stream).await;
        assert_eq!(command, KEY_EXCHANGE);
        self.reply(seq, &command, key_exchange(&body)).await;
    }

    async fn reply(&mut self, seq: u32, command: &str, body: Vec<u8>) {
        self.stream
            .write_all(&response_as(seq, command, body, fixture::UIN, 0))
            .await
            .unwrap();
    }

    async fn next(&mut self, expected: &str, reply: Vec<u8>) -> Vec<u8> {
        let (seq, command, body) = request(&mut self.stream).await;
        assert_eq!(command, expected);
        self.reply(seq, &command, reply).await;
        body
    }

    async fn login(&mut self, command: &str, code: u64, reply: Vec<u8>) -> Vec<u8> {
        self.login_response(command, code, vec![], reply).await
    }

    async fn salt_list(&mut self) -> u64 {
        let salt = 0x1122_3344_5566_7788u64;
        let body = self
            .login_response(SALT_LIST, 0, vec![], b(1, u(2, salt)))
            .await;
        let fields = codec::decode(&body, 32).unwrap();
        assert!(
            codec::blob(&fields, 2)
                .unwrap()
                .unwrap_or_default()
                .is_empty()
        );
        salt
    }

    async fn auth_new_device(&mut self) -> Vec<u8> {
        self.salt_list().await;
        let body = self
            .login_response(AUTH_NEW_DEVICE, 0, vec![], b(1, "device-succeed"))
            .await;
        let fields = codec::decode(&body, 32).unwrap();
        assert_eq!(codec::blob(&fields, 1).unwrap(), Some(&b"login-proof"[..]));
        assert!(
            codec::blob(&fields, 2)
                .unwrap()
                .is_some_and(|v| !v.is_empty())
        );
        body
    }

    async fn complete_mobile_login(&mut self, uid: &str) {
        let auth = self.auth_new_device().await;
        let auth = codec::decode(&auth, 32).unwrap();
        let body = self.login(PASSWORD, 0, success(uid, 4)).await;
        let fields = codec::decode(&body, 32).unwrap();
        assert_eq!(
            codec::blob(&fields, 1).unwrap(),
            codec::blob(&auth, 2).unwrap()
        );
        assert_eq!(
            codec::blob(&fields, 3).unwrap(),
            Some(&b"device-succeed"[..])
        );
        assert_eq!(codec::blob(&fields, 5).unwrap(), Some(&b(1, [1])[..]));
    }

    async fn complete_desktop_login(&mut self, expected: &[u8]) {
        let body = self.login(NEW_DEVICE, 0, success("u_synthetic", 3)).await;
        assert!(body == b(1, expected));
        let state = self.signer.state.lock().unwrap();
        let operations = state
            .calls
            .iter()
            .filter_map(|(_, call, _)| call["operation"].as_str())
            .collect::<Vec<_>>();
        assert!(operations.ends_with(&["get_security_sms", "check_security_sms", "new_device"]));
    }

    async fn sms_offer(&mut self, code: u64, methods: &[u8]) -> Vec<u8> {
        let request = self
            .login_response(PASSWORD, code, b(5, PHONE_LINK), vec![])
            .await;
        if code == 140022010 {
            let choice = self.challenge("device_choice").await;
            assert_eq!(json!(choice)["sms"], true);
            self.account.verify(choice.id, Answer::Phone).unwrap();
        }
        let data = self
            .security(
                "QueryVerifyList",
                json!({
                    "result":{"state":1}, "verify_list":methods,
                    "sms_phone":{"phone":"13812345678","sign":"list-sign"}
                }),
            )
            .await;
        assert_eq!(data["login_sig"]["sig"], "test-device");
        assert_eq!(data["login_sig"]["uin_token"], "test-account");
        assert!(data.get("code").is_none() && data.get("sign").is_none());
        request
    }

    async fn security(&mut self, method: &str, response: Value) -> Value {
        let (seq, command, wire) = request(&mut self.stream).await;
        let fields = codec::decode(&wire, 12).unwrap();
        let field = |tag| codec::blob(&fields, tag).unwrap().unwrap();
        assert_eq!(field(1), method.as_bytes());
        let query = matches!(method, "QueryVerifyList" | "QueryVerifyMethod");
        let payload = serde_json::to_vec(&response).unwrap();
        let (clear, reply) = if query {
            assert_eq!(command, fixture::SECURITY);
            let peer = p256::SecretKey::from_slice(&[42; 32]).unwrap();
            let public = p256::PublicKey::from_sec1_bytes(field(2)).unwrap();
            let shared = p256::ecdh::diffie_hellman(peer.to_nonzero_scalar(), public.as_affine());
            let mut key = [0; 32];
            shared
                .extract::<sha2::Sha256>(None)
                .expand(&[], &mut key)
                .unwrap();
            let plain = core::security::decrypt(&key, field(5)).unwrap();
            let inner = codec::decode(&plain, 8).unwrap();
            assert_eq!(codec::blob(&inner, 3).unwrap(), Some(field(6)));
            let challenge = codec::scalar(&inner, 1).unwrap().unwrap();
            let statement = [
                peer.public_key().to_encoded_point(true).as_bytes(),
                &challenge.to_be_bytes(),
                &123u64.to_be_bytes(),
            ]
            .concat();
            let signature: Signature = SigningKey::from(peer).sign(&statement);
            let reply = [
                b(1, signature.to_bytes()),
                u(2, 123),
                u(3, core::clock_micros().unwrap() / 1_000_000 + 180),
                b(4, payload),
            ]
            .concat();
            self.channel = Some((key, field(6).to_vec()));
            (codec::blob(&inner, 2).unwrap().unwrap().to_vec(), reply)
        } else {
            assert_eq!(command, fixture::ACCESS);
            let (key, id) = self.channel.as_ref().unwrap();
            assert_eq!(field(3), id);
            (core::security::decrypt(key, field(2)).unwrap(), payload)
        };
        let (key, id) = self.channel.as_ref().unwrap();
        let mut body = b(
            1,
            core::security::encrypt(key, &core::random().unwrap(), &reply).unwrap(),
        );
        if !query {
            body.extend(b(3, id));
        }
        self.reply(seq, &command, body).await;
        let input: Value = serde_json::from_slice(&clear).unwrap();
        let state = self.signer.state.lock().unwrap();
        let desktop = state.login_sms_nt && state.phase == "new_device";
        assert_eq!(input["busi_type"], if desktop { 1 } else { 7 });
        assert_eq!(input["scene_type"], if desktop { 3 } else { 9 });
        input
    }

    async fn desktop_methods(&mut self, methods: &[u8]) {
        self.login_response(
            PASSWORD,
            140022010,
            b(5, PHONE_LINK),
            b(3, b(1, "challenge-signature")),
        )
        .await;
        let choice = self.challenge("device_choice").await;
        assert_eq!(json!(choice)["sms"], true);
        self.account.verify(choice.id, Answer::Phone).unwrap();
        let query = self
            .security(
                "QueryVerifyMethod",
                json!({"ret_code":0,"data":{
                    "verify_list":methods,
                    "sms_phone":{"sign":"wrong-list-sign","phone":"138****1234"},
                    "verify_url":"https://accounts.qq.com/safe/nt/verify?uin=12345678&sig=page%2Bsig%2F%3D"
                }}),
            )
            .await;
        assert!(query["login_time"].as_u64().unwrap() > 0);
        assert_eq!(
            query["login_sig"],
            json!({"uin":fixture::UIN,"sig":"challenge-signature"})
        );
        for key in ["device", "verify_type", "sign", "code"] {
            assert!(query.get(key).is_none());
        }
    }

    async fn login_response(
        &mut self,
        command: &str,
        code: u64,
        detail: Vec<u8>,
        reply: Vec<u8>,
    ) -> Vec<u8> {
        let mut user = b(1, fixture::UIN.to_string());
        if code == 140022010 {
            user.extend(u(2, 86));
        }
        let cookies = match (command, code) {
            (PASSWORD, 140022010 | 140022007) | (AUTH_NEW_DEVICE | SALT_LIST, _) => {
                [b(5, b(1, "fixture-send")), b(8, b(1, "long-lived"))].concat()
            }
            _ => b(5, b(1, "challenge-cookie")),
        };
        let error = if command == NEW_DEVICE && code == 0 && detail.is_empty() {
            vec![]
        } else {
            b(4, [u(1, code), detail].concat())
        };
        let head = [b(1, user), error, cookies].concat();
        let plain = [b(1, head), b(2, reply)].concat();
        let encrypted =
            core::security::encrypt(&[9; 32], &core::random().unwrap(), &plain).unwrap();
        let body = self.next(command, b(3, encrypted)).await;
        let envelope = codec::decode(&body, 32).unwrap();
        assert_eq!(codec::blob(&envelope, 1).unwrap().unwrap(), b"test-session");
        let plain =
            core::security::decrypt(&[9; 32], codec::blob(&envelope, 3).unwrap().unwrap()).unwrap();
        let fields = codec::decode(&plain, 32).unwrap();
        let inner = codec::blob(&fields, 2).unwrap().unwrap();
        assert!(
            !plain
                .windows(PASSWORD_TEXT.len())
                .any(|window| window == PASSWORD_TEXT.as_bytes())
        );
        let header_bytes = codec::blob(&fields, 1).unwrap().unwrap();
        let header = codec::decode(header_bytes, 32).unwrap();
        let request = codec::decode(inner, 32).unwrap();
        if command == PASSWORD && code == 140022010 {
            self.initial_header = Some(header_bytes.to_vec());
        }
        if command == NEW_DEVICE {
            let initial = codec::decode(self.initial_header.as_ref().unwrap(), 32).unwrap();
            assert_eq!(
                initial.iter().map(|f| f.number).collect::<Vec<_>>(),
                [1, 2, 3, 7]
            );
            assert_eq!(
                header.iter().map(|f| f.number).collect::<Vec<_>>(),
                [1, 2, 3, 5, 7]
            );
            for tag in [1, 2, 3, 7] {
                assert!(codec::blob(&initial, tag).unwrap() == codec::blob(&header, tag).unwrap());
            }
            let app = codec::decode(codec::blob(&header, 3).unwrap().unwrap(), 8).unwrap();
            assert_eq!(app.iter().map(|f| f.number).collect::<Vec<_>>(), [1, 2, 3]);
            assert_eq!(codec::blob(&app, 1).unwrap(), Some(b"fixture".as_slice()));
            assert!(codec::blob(&header, 5).unwrap() == Some(b(1, "fixture-send").as_slice()));
            assert_eq!(request.len(), 1);
            assert_eq!(request[0].number, 1);
            return inner.to_vec();
        }
        if command == AUTH_NEW_DEVICE {
            assert!(
                codec::blob(&request, 1)
                    .unwrap()
                    .is_some_and(|v| !v.is_empty())
            );
            assert!(
                codec::blob(&request, 2)
                    .unwrap()
                    .is_some_and(|v| !v.is_empty())
            );
        }
        let device_login = command == PASSWORD
            && (codec::blob(&request, 3).unwrap().is_some()
                || codec::blob(&request, 5).unwrap().is_some());
        if command == AUTH_NEW_DEVICE || command == SALT_LIST || device_login {
            assert_eq!(
                codec::blob(&header, 5).unwrap().unwrap(),
                b(1, "fixture-send")
            );
        } else if command != PASSWORD || codec::blob(&request, 2).unwrap().is_some() {
            assert_eq!(
                codec::blob(&header, 5).unwrap().unwrap(),
                b(1, "challenge-cookie")
            );
        } else {
            assert!(
                codec::blob(&header, 5)
                    .unwrap()
                    .unwrap_or_default()
                    .is_empty()
            );
            let user = codec::decode(codec::blob(&header, 1).unwrap().unwrap(), 8).unwrap();
            assert!(codec::scalar(&user, 2).unwrap().is_none());
            if self.signer.state.lock().unwrap().generation > 1 {
                assert_eq!(
                    codec::blob(&header, 8).unwrap().unwrap(),
                    b(1, "long-lived")
                );
            }
        }
        inner.to_vec()
    }

    async fn challenge(&self, kind: &str) -> Challenge {
        loop {
            if let Some(challenge) = self.account.verification().unwrap() {
                assert_eq!(json!(challenge)["kind"], kind);
                return challenge;
            }
            let status = self.account.status().await;
            assert!(status.running, "login stopped: {}", status.code);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn captcha(&mut self) -> Vec<u8> {
        let body = self.login(PASSWORD, 140022008, b(2, b(3, LINK))).await;
        let challenge = self.challenge("captcha").await;
        assert_eq!(json!(challenge)["url"], LINK);
        assert_eq!(json!(challenge)["uin"], fixture::UIN);
        assert!(
            !json!(self.account.status().await)
                .to_string()
                .contains("sid")
        );
        self.account.verify(challenge.id, proof()).unwrap();
        assert_eq!(
            self.account.verify(challenge.id, proof()).unwrap_err().code,
            "LOGIN_CHALLENGE_EXPIRED"
        );
        let iframe = [
            b(1, "sample-ticket"),
            b(2, "sample-rand"),
            b(3, "sample+sid"),
        ]
        .concat();
        [body, b(2, iframe)].concat()
    }

    async fn finish(mut self) {
        loop {
            let (seq, command, _) = request(&mut self.stream).await;
            assert!(!self.account.status().await.online);
            let reply = match command.as_str() {
                sso::ALIVE => 4u32.to_be_bytes().to_vec(),
                sso::REGISTER => u(4, 120),
                sso::D2_HEARTBEAT => u(3, 120),
                fixture::SECURITY | fixture::ACCESS => vec![1, 2, 3],
                _ => panic!("unexpected {command}"),
            };
            self.reply(seq, &command, reply).await;
            if command == sso::D2_HEARTBEAT {
                break;
            }
        }
        wait_for(&self.account, true).await;
        self.account.stop().await.unwrap();
        let bytes = crate::store::read_private(&self.account.root, "session-state.json")
            .unwrap()
            .unwrap();
        let session = Session::parse(&bytes).unwrap();
        assert_eq!(session.uid().unwrap(), "u_synthetic");
        assert_eq!(session.login_nickname().as_deref(), Some("Test"));
        let calls = format!("{:?}", self.signer.state.lock().unwrap().calls);
        for secret in [
            PASSWORD_TEXT,
            "sample-ticket",
            "sample-rand",
            "challenge-cookie",
            "fixture-send",
            "list-sign",
            "check-sign",
            "login-proof",
            "13812345678",
            "0012 A+B",
            "long-lived",
            LINK,
            PHONE_LINK,
            "test-device",
        ] {
            assert!(!calls.contains(secret));
            assert!(!String::from_utf8_lossy(&bytes).contains(secret));
        }
    }
}

#[tokio::test]
async fn password_captcha_resumes_original_attempt_and_registers() {
    timeout(Duration::from_secs(12), async {
        let mut peer = Peer::open(false).await;
        let expected = peer.captcha().await;
        assert_eq!(
            peer.login(PASSWORD, 0, success("u_synthetic", 4)).await,
            expected
        );
        peer.finish().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn phone_verification_requires_fresh_authentication_before_registration() {
    timeout(Duration::from_secs(12), async {
        let mut peer = Peer::open(false).await;
        let original = peer
            .login_response(PASSWORD, 140022010, b(5, PHONE_LINK), vec![])
            .await;
        let choice = peer.challenge("device_choice").await;
        assert!(json!(choice).get("url").is_none());
        assert_eq!(
            peer.account
                .verify(choice.id, Answer::SendSms)
                .unwrap_err()
                .code,
            "LOGIN_CHALLENGE_MISMATCH"
        );
        peer.account.verify(choice.id, Answer::Phone).unwrap();
        let phone = peer.challenge("phone").await;
        assert_eq!(json!(phone)["url"], PHONE_LINK);
        assert_eq!(json!(phone)["device"], true);
        assert!(
            !json!(peer.account.status().await)
                .to_string()
                .contains("test-device")
        );
        peer.account.verify(phone.id, Answer::Continue).unwrap();
        peer.exchange().await;
        assert!(!peer.account.status().await.online);
        assert!(
            crate::store::read_private(&peer.account.root, "session-state.json")
                .unwrap()
                .is_none()
        );
        let repeated = peer
            .login_response(
                PASSWORD,
                140022010,
                b(
                    7,
                    b(
                        2,
                        "https://accounts.qq.com/safe/up/sms/verify?sig=test-device&uin=12345678",
                    ),
                ),
                vec![],
            )
            .await;
        assert_eq!(original, repeated);
        let next = peer.challenge("phone").await;
        assert_eq!(json!(next)["device"], false);
        assert_eq!(
            peer.account
                .verify(phone.id, Answer::Continue)
                .unwrap_err()
                .code,
            "LOGIN_CHALLENGE_EXPIRED"
        );
        peer.account.verify(next.id, Answer::Continue).unwrap();
        peer.exchange().await;
        assert_eq!(
            peer.login(PASSWORD, 0, success("u_synthetic", 4)).await,
            original
        );
        let operations = peer
            .signer
            .state
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter_map(|(_, value, _)| {
                value
                    .get("operation")
                    .and_then(|op| op.as_str())
                    .map(str::to_owned)
            })
            .collect::<Vec<_>>();
        assert_eq!(
            operations,
            [
                "key_exchange",
                "password",
                "key_exchange",
                "password",
                "key_exchange",
                "password"
            ]
        );
        assert!(
            !json!(peer.account.events.recent_logs())
                .to_string()
                .contains("test-device")
        );
        peer.finish().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn account_protection_only_offers_the_official_page_and_respects_login_rejection() {
    timeout(Duration::from_secs(12), async {
        let mut peer = Peer::open(false).await;
        let detail = [
            b(7, b(2, "https://accounts.qq.com/help")),
            b(7, b(2, PHONE_LINK)),
        ]
        .concat();
        peer.login_response(PASSWORD, 140022007, detail, vec![])
            .await;
        let phone = peer.challenge("phone").await;
        assert_eq!(json!(phone)["url"], PHONE_LINK);
        assert_eq!(json!(phone)["device"], false);
        peer.account.verify(phone.id, Answer::Continue).unwrap();
        peer.exchange().await;
        peer.login(PASSWORD, 140022007, vec![]).await;
        wait_for(&peer.account, false).await;
        assert_eq!(peer.account.status().await.code, "LOGIN_ACCOUNT_PROTECTED");
        assert!(peer.account.verification().unwrap().is_none());
        assert!(
            crate::store::read_private(&peer.account.root, "session-state.json")
                .unwrap()
                .is_none()
        );
        peer.account.stop().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn desktop_sms_initializes_before_manual_send_and_uses_each_steps_own_sign() {
    timeout(Duration::from_secs(15), async {
        let mut peer = Peer::with_sms(false, true, true).await;
        peer.desktop_methods(&[4]).await;
        let check_type = peer
            .security(
                "CheckVerifyType",
                json!({"result":{"state":1},"sms_phone":{"phone":"13812345678","sign":"type-sign"}}),
            )
            .await;
        let login_sig = json!({"uin":fixture::UIN,"sig":"page+sig/="});
        assert_eq!(
            check_type,
            json!({"busi_type":1,"scene_type":3,"login_sig":login_sig,"verify_type":4})
        );
        let prompt = peer.challenge("sms_request").await;
        assert_eq!(json!(prompt)["phoneNum"], "****5678");
        assert_eq!(json!(prompt)["uplink"], false);
        assert!(!json!(prompt).to_string().contains("type-sign"));
        peer.assert_no_sms_requested();
        peer.account.verify(prompt.id, Answer::SendSms).unwrap();
        let get = peer
            .security(
                "GetSMS",
                json!({"ret_code":0,"data":{"result":{"state":1},"sign":"check-sign","resend_interval":60}}),
            )
            .await;
        assert_eq!(
            get,
            json!({"busi_type":1,"scene_type":3,"login_sig":login_sig,"verify_type":4,"sign":"type-sign"})
        );
        let challenge = peer.challenge("sms").await;
        assert_eq!(json!(challenge)["phoneNum"], "****5678");
        assert_eq!(
            peer.account.verify(challenge.id, Answer::SendSms).unwrap_err().code,
            "LOGIN_SMS_COOLDOWN"
        );
        peer.account
            .verify(challenge.id, Answer::Sms { code: "000123".into() })
            .unwrap();
        // A desktop success carried 103 bytes. Exercise NULs and high bytes
        // so passing the Base64 text or re-encoding it as UTF-8 cannot pass.
        let expected: [u8; 103] = std::array::from_fn(|i| (i as u8).wrapping_mul(127));
        let encoded = STANDARD.encode(expected);
        assert_eq!(encoded.len(), 140);
        let check = peer
            .security(
                "CheckSMS",
                json!({"result":{"state":1,"code":1},"verify_sign":encoded}),
            )
            .await;
        assert_eq!(
            check,
            json!({"busi_type":1,"scene_type":3,"login_sig":login_sig,"verify_type":4,"sign":"check-sign","code":"000123"})
        );
        peer.complete_desktop_login(&expected).await;
        let records = peer.account.events.recent_logs();
        let verified = records.iter().find(|log| log.code == "LOGIN_SMS_VERIFIED").unwrap();
        assert_eq!(verified.details["proofBytes"], 103);
        assert!(verified.summary.contains("103 字节"));
        let logs = json!(records).to_string();
        assert!(!logs.contains(&encoded));
        for secret in ["challenge-signature", "page+sig", "type-sign", "000123"] {
            assert!(!logs.contains(secret));
        }
        peer.finish().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn desktop_sms_malformed_proof_cannot_advance_login() {
    timeout(Duration::from_secs(15), async {
        let mut peer = Peer::with_sms(false, true, true).await;
        peer.desktop_methods(&[4]).await;
        peer.security(
            "CheckVerifyType",
            json!({"result":{"state":1},"sms_phone":{"sign":"type-sign"}}),
        )
        .await;
        let request = peer.challenge("sms_request").await;
        peer.account.verify(request.id, Answer::SendSms).unwrap();
        peer.security("GetSMS", json!({"result":{"state":1},"sign":"check-sign"}))
            .await;
        let input = peer.challenge("sms").await;
        peer.account
            .verify(
                input.id,
                Answer::Sms {
                    code: "000123".into(),
                },
            )
            .unwrap();
        peer.security(
            "CheckSMS",
            json!({"result":{"state":1,"code":1},"verify_sign":"invalid!base64"}),
        )
        .await;
        let phone = peer.challenge("phone").await;
        assert_eq!(json!(phone)["smsError"], "LOGIN_SMS_RESPONSE_INVALID");
        let logs = peer.account.events.recent_logs();
        assert!(!logs.iter().any(|log| log.code == "LOGIN_SMS_VERIFIED"));
        assert!(!json!(logs).to_string().contains("invalid!base64"));
        assert!(!peer.account.status().await.online);
        peer.account.stop().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn desktop_rejection_after_sms_never_replays_or_saves_tickets() {
    for (remote_code, reason) in [
        (140022002, "LOGIN_NEW_DEVICE_SYSTEM_FAILED"),
        (140022012, "LOGIN_COOKIE_INVALID"),
    ] {
        assert_desktop_failure(remote_code, vec![], reason).await;
    }
}

#[tokio::test]
async fn desktop_success_with_wrong_identity_is_a_local_failure_and_never_binds() {
    for (number, reason) in [
        (u(1, 0), "LOGIN_RESULT_ACCOUNT_MISSING"),
        (u(1, 87654321), "LOGIN_RESULT_ACCOUNT_MISMATCH"),
    ] {
        let tickets = [b(3, "new-A1"), b(4, "new-A2"), b(5, "new-D2"), b(6, KEY)].concat();
        let account = [number, b(2, "u_untrusted")].concat();
        assert_desktop_failure(0, [b(1, tickets), b(3, account)].concat(), reason).await;
    }
}

async fn assert_desktop_failure(remote_code: u64, response: Vec<u8>, reason: &str) {
    timeout(Duration::from_secs(15), async {
        let mut peer = Peer::with_sms(false, true, true).await;
        peer.desktop_methods(&[4]).await;
        peer.security(
            "CheckVerifyType",
            json!({"result":{"state":1},"sms_phone":{"sign":"type-sign"}}),
        )
        .await;
        let request = peer.challenge("sms_request").await;
        peer.account.verify(request.id, Answer::SendSms).unwrap();
        peer.security("GetSMS", json!({"result":{"state":1},"sign":"check-sign"}))
            .await;
        let challenge = peer.challenge("sms").await;
        peer.account
            .verify(
                challenge.id,
                Answer::Sms {
                    code: "001728".into(),
                },
            )
            .unwrap();
        peer.security(
            "CheckSMS",
            json!({"result":{"state":1,"code":1},"verify_sign":STANDARD.encode(b"login-proof")}),
        )
        .await;
        peer.login(NEW_DEVICE, remote_code, response).await;
        wait_for(&peer.account, false).await;
        peer.account.stop().await.unwrap();
        let status = peer.account.status().await;
        assert_eq!(status.code, reason);
        assert!(!status.online);
        assert!(peer.account.verification().unwrap().is_none());
        assert!(
            crate::store::read_private(&peer.account.root, "session-state.json")
                .unwrap()
                .is_none()
        );
        let logs = peer.account.events.recent_logs();
        let mut results = logs.iter().filter(|log| {
            matches!(
                log.operation.as_str(),
                "login-sms-verified" | "login-rejected" | "login-response-invalid"
            )
        });
        let verified = results.next().unwrap();
        assert_eq!(verified.code, "LOGIN_SMS_VERIFIED");
        assert_eq!(verified.details["stage"], "check_security_sms");
        assert_eq!(verified.details["smsFlow"], "nt");
        assert_eq!(verified.details["smsMethod"], "receive");
        assert_eq!(verified.details["remoteState"], 1);
        assert_eq!(verified.details["remoteCode"], 1);
        assert_eq!(verified.details["proofBytes"], b"login-proof".len());
        let rejected = results.next().unwrap();
        assert_eq!(rejected.code, status.code);
        if remote_code == 0 {
            assert_eq!(rejected.operation, "login-response-invalid");
            assert!(!rejected.details.contains_key("remoteCode"));
        } else {
            assert_eq!(rejected.operation, "login-rejected");
            assert_eq!(rejected.details["remoteCode"], remote_code);
        }
        assert_eq!(rejected.details["stage"], "new_device");
        assert!(results.next().is_none());
        let public = json!([status, logs]).to_string();
        for secret in [
            PASSWORD_TEXT,
            "001728",
            "login-proof",
            "check-sign",
            "type-sign",
            "u_untrusted",
            "87654321",
        ] {
            assert!(!public.contains(secret));
        }
        let state = peer.signer.state.lock().unwrap();
        let operations = state
            .calls
            .iter()
            .filter_map(|(_, call, _)| call["operation"].as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            operations,
            [
                "key_exchange",
                "password",
                "query_verify_method",
                "check_verify_type",
                "get_security_sms",
                "check_security_sms",
                "new_device"
            ]
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn mobile_final_device_login_system_failure_never_saves_tickets() {
    timeout(Duration::from_secs(15), async {
        let mut peer = Peer::start(false, true).await;
        peer.sms_offer(140022010, &[4]).await;
        let request = peer.challenge("sms_request").await;
        peer.account.verify(request.id, Answer::SendSms).unwrap();
        peer.security("GetSMS", json!({"result":{"state":1},"sign":"check-sign"}))
            .await;
        let challenge = peer.challenge("sms").await;
        peer.account
            .verify(
                challenge.id,
                Answer::Sms {
                    code: "001728".into(),
                },
            )
            .unwrap();
        peer.security(
            "CheckSMS",
            json!({"result":{"state":1,"code":1},"verify_sign":"login-proof"}),
        )
        .await;
        peer.auth_new_device().await;
        peer.login(PASSWORD, 140022002, vec![]).await;
        wait_for(&peer.account, false).await;
        peer.account.stop().await.unwrap();
        let status = peer.account.status().await;
        assert_eq!(status.code, "LOGIN_SYSTEM_FAILED");
        assert!(!status.online);
        assert!(
            crate::store::read_private(&peer.account.root, "session-state.json")
                .unwrap()
                .is_none()
        );
        let rejected = peer
            .account
            .events
            .recent_logs()
            .into_iter()
            .find(|log| log.operation == "login-rejected")
            .unwrap();
        assert_eq!(rejected.details["stage"], "password");
        assert_eq!(rejected.details["remoteCode"], 140022002);
        let state = peer.signer.state.lock().unwrap();
        for (operation, count) in [("auth_new_device", 1), ("password", 2), ("new_device", 0)] {
            assert_eq!(
                state
                    .calls
                    .iter()
                    .filter(|(_, call, _)| call["operation"] == operation)
                    .count(),
                count
            );
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn desktop_uplink_waits_for_selection_and_manual_confirmation() {
    timeout(Duration::from_secs(15), async {
        let mut peer = Peer::with_sms(false, true, true).await;
        peer.desktop_methods(&[3, 4]).await;
        let choice = peer.challenge("sms_request").await;
        assert_eq!(json!(choice)["receive"], true);
        assert_eq!(json!(choice)["uplink"], true);
        peer.account.verify(choice.id, Answer::RequestUplink).unwrap();
        let checked = peer
            .security(
                "CheckVerifyType",
                json!({"result":{"state":1},"sms_phone":{"sign":"type-sign"}}),
            )
            .await;
        assert_eq!(checked["verify_type"], 3);
        let get = peer
            .security(
                "GetSMS",
                json!({"result":{"state":1},"send_to":"00123456","sms":"0012 A+B","sign":"check-sign"}),
            )
            .await;
        assert_eq!(get["sign"], "type-sign");
        assert_eq!(get["verify_type"], 3);
        let uplink = peer.challenge("uplink_sms").await;
        assert_eq!(json!(uplink)["sms"], "0012 A+B");
        assert_eq!(json!(uplink)["sendTo"], "00123456");
        peer.account.verify(uplink.id, Answer::CheckUplink).unwrap();
        let check = peer
            .security(
                "CheckSMS",
                json!({
                    "result":{"state":1},
                    "verify_sign":STANDARD.encode(b"login-proof"),
                    "loginContext":{"cookie":[1, 2, 3], "encryptUin":[4, 5]},
                    "uinInfoList":[{"cookie":[6, 7]}]
                }),
            )
            .await;
        assert_eq!(check["sign"], "check-sign");
        assert_eq!(check["verify_type"], 3);
        assert!(check.get("code").is_none());
        peer.complete_desktop_login(b"login-proof").await;
        peer.finish().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn desktop_type_rejection_or_missing_sign_never_sends_sms_or_reuses_list_sign() {
    timeout(Duration::from_secs(15), async {
        for rejected in [true, false] {
            let mut peer = Peer::with_sms(false, true, true).await;
            peer.desktop_methods(&[4]).await;
            let response = if rejected {
                json!({"result":{"state":2,"code":4},"sms_phone":{"sign":"invalid-sign"}})
            } else {
                json!({"result":{"state":1},"sms_phone":{"phone":"138****5678"}})
            };
            peer.security("CheckVerifyType", response).await;
            if rejected {
                let issue = peer.challenge("sms_issue").await;
                assert_eq!(json!(issue)["stage"], "check_verify_type");
                assert_eq!(json!(issue)["remoteCode"], 4);
                peer.account.verify(issue.id, Answer::Phone).unwrap();
            }
            let phone = peer.challenge("phone").await;
            assert_eq!(json!(phone)["url"], PHONE_LINK);
            let logs = peer.account.events.recent_logs();
            let event = logs
                .iter()
                .find(|log| {
                    log.operation == "login-rejected" || log.operation == "login-phone-fallback"
                })
                .unwrap();
            assert_eq!(event.details["stage"], "check_verify_type");
            assert_eq!(event.details["smsFlow"], "nt");
            peer.assert_no_sms_requested();
            assert!(!peer.account.status().await.online);
            peer.account.stop().await.unwrap();
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn desktop_capability_keeps_account_protection_on_the_mobile_flow() {
    timeout(Duration::from_secs(12), async {
        let mut peer = Peer::with_sms(false, true, true).await;
        peer.sms_offer(140022007, &[4]).await;
        let choice = peer.challenge("sms_request").await;
        peer.account.verify(choice.id, Answer::Phone).unwrap();
        let phone = peer.challenge("phone").await;
        assert_eq!(json!(phone)["url"], PHONE_LINK);
        peer.account.stop().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn password_sms_is_explicit_and_wrong_code_can_be_retried() {
    timeout(Duration::from_secs(15), async {
        let mut peer = Peer::start(false, true).await;
        let expected = peer.captcha().await;
        assert_eq!(peer.sms_offer(140022010, &[4]).await, expected);
        let prompt = peer.challenge("sms_request").await;
        assert_eq!(json!(prompt)["phoneNum"], "****5678");
        assert!(!json!(prompt).to_string().contains("list-sign"));
        assert_eq!(
            peer.account
                .verify(prompt.id, Answer::RequestUplink)
                .unwrap_err()
                .code,
            "LOGIN_CHALLENGE_MISMATCH"
        );
        peer.account.verify(prompt.id, Answer::SendSms).unwrap();
        let get = peer
            .security(
                "GetSMS",
                json!({"result":{"state":1},"sign":"check-sign","resend_interval":60}),
            )
            .await;
        assert_eq!(get["verify_type"], 4);
        assert_eq!(get["sign"], "list-sign");
        assert!(get.get("code").is_none());
        for (invalid, code) in [(false, "012345"), (true, "654321")] {
            let sms = peer.challenge("sms").await;
            assert_eq!(json!(sms)["invalid"], invalid);
            if invalid {
                assert_eq!(json!(sms)["message"], "请重新输入验证码");
            }
            assert_eq!(sms.expires_at, prompt.expires_at);
            assert_eq!(
                peer.account
                    .verify(sms.id, Answer::SendSms)
                    .unwrap_err()
                    .code,
                "LOGIN_SMS_COOLDOWN"
            );
            peer.account
                .verify(sms.id, Answer::Sms { code: code.into() })
                .unwrap();
            let reply = if invalid {
                json!({"result":{"state":1,"code":1},"verify_sign":"login-proof"})
            } else {
                json!({"result":{"state":2,"code":3,"prompt":"请重新输入验证码"}})
            };
            let check = peer.security("CheckSMS", reply).await;
            assert_eq!(check["verify_type"], 4);
            assert_eq!(check["sign"], "check-sign");
            assert_eq!(check["code"], code);
        }
        peer.complete_mobile_login("u_synthetic").await;
        peer.finish().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn receiving_sms_keeps_original_url_encoding_for_both_sms_steps() {
    timeout(Duration::from_secs(12), async {
        let mut peer = Peer::start(false, true).await;
        let link = "https://accounts.qq.com/safe/verify?sig=a%2Bb%2fc%3D&uin-token=d%252Be%2Bf%3D&envfrom=fixture";
        peer.login_response(PASSWORD, 140022007, b(5, link), vec![])
            .await;
        let query = peer
            .security(
                "QueryVerifyList",
                json!({"result":{"state":1}, "verify_list":[4], "sms_phone":{"sign":"list+/="}}),
            )
            .await;
        assert_eq!(
            query["login_sig"],
            json!({"uin":0, "uin_token":"d%2Be+f=", "sig":"a+b/c="})
        );
        let choice = peer.challenge("sms_request").await;
        peer.account.verify(choice.id, Answer::SendSms).unwrap();
        let get = peer
            .security(
                "GetSMS",
                json!({"result":{"state":1},"sign":"check+/=","resend_interval":60}),
            )
            .await;
        assert_eq!(
            get["login_sig"],
            json!({"uin":0, "uin_token":"d%252Be%2Bf%3D", "sig":"a%2Bb%2fc%3D"})
        );
        assert_eq!(get["sign"], "list+/=");
        let prompt = peer.challenge("sms").await;
        peer.account
            .verify(
                prompt.id,
                Answer::Sms {
                    code: "000123".into(),
                },
            )
            .unwrap();
        let check = peer
            .security(
                "CheckSMS",
                json!({"result":{"state":2,"code":4,"prompt":"请求失败，请稍后重试或选择其他验证方式"}}),
            )
            .await;
        assert_eq!(check["login_sig"], get["login_sig"]);
        assert_eq!(check["sign"], "check+/=");
        assert_eq!(check["code"], "000123");
        let issue = peer.challenge("sms_issue").await;
        assert_eq!(json!(issue)["stage"], "check_security_sms");
        let logs = peer.account.events.recent_logs();
        let log = logs
            .iter()
            .find(|log| log.operation == "login-rejected")
            .unwrap();
        assert_eq!(log.details["smsUrlEscaped"], true);
        assert_eq!(log.details["smsPrompt"], "request_failed");
        let public = json!(logs).to_string();
        for secret in ["a%2Bb", "a+b/c=", "list+/=", "check+/=", "请求失败"] {
            assert!(!public.contains(secret));
        }
        assert!(!peer.account.status().await.online);
        peer.account.stop().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn uplink_waits_for_qq_confirmation_and_then_reauthenticates() {
    timeout(Duration::from_secs(20), async {
        let mut peer = Peer::start(false, true).await;
        let original = peer.sms_offer(140022007, &[3, 4]).await;
        let choice = peer.challenge("sms_request").await;
        assert_eq!(json!(choice)["uplink"], true);
        assert_eq!(json!(choice)["receive"], true);
        peer.account.verify(choice.id, Answer::RequestUplink).unwrap();
        let info = json!({"result":{"state":1},"sign":"check-sign","send_to":"00123456","sms":"0012 A+B","masked_phone":"138****5678"});
        let request = peer.security("GetSMS", json!({"retcode":0,"data":info})).await;
        assert_eq!(request["verify_type"], 3);
        assert_eq!(request["sign"], "list-sign");
        let prompt = peer.challenge("uplink_sms").await;
        let public = json!(prompt);
        assert_eq!(public["phoneNum"], "138****5678");
        assert_eq!(public["sendTo"], "00123456");
        assert_eq!(public["sms"], "0012 A+B");
        assert_eq!(public["retryAt"], 0);
        assert!(!public.to_string().contains("sign"));
        assert_eq!(peer.account.verify(prompt.id, Answer::Continue).unwrap_err().code, "LOGIN_CHALLENGE_MISMATCH");
        peer.account.verify(prompt.id, Answer::CheckUplink).unwrap();
        assert_eq!(peer.account.verify(prompt.id, Answer::CheckUplink).unwrap_err().code, "LOGIN_CHALLENGE_EXPIRED");
        let request = peer.security("CheckSMS", json!({"result":{"state":2,"code":3}})).await;
        assert_eq!(request["verify_type"], 3);
        assert_eq!(request["sign"], "check-sign");
        assert!(request.get("code").is_none());
        let retry = peer.challenge("uplink_sms").await;
        assert_ne!(retry.id, prompt.id);
        assert_eq!(retry.expires_at, choice.expires_at);
        assert_eq!(peer.account.verify(retry.id, Answer::CheckUplink).unwrap_err().code, "LOGIN_UPLINK_SMS_COOLDOWN");
        assert!(!peer.account.status().await.online);
        assert!(crate::store::read_private(&peer.account.root, "session-state.json").unwrap().is_none());
        let wait = json!(retry)["retryAt"].as_u64().unwrap().saturating_sub(core::clock_micros().unwrap() / 1000);
        tokio::time::sleep(Duration::from_millis(wait + 5)).await;
        peer.account.verify(retry.id, Answer::CheckUplink).unwrap();
        assert_eq!(peer.security("CheckSMS", json!({"result":{"state":1,"code":1},"verify_sign":"login-proof"})).await, request);
        peer.exchange().await;
        assert_eq!(peer.login(PASSWORD, 0, success("u_synthetic", 4)).await, original);
        let logs = json!(peer.account.events.recent_logs()).to_string();
        for secret in ["00123456", "0012 A+B", "138****5678", "list-sign", "check-sign", "test-device"] {
            assert!(!logs.contains(secret));
        }
        peer.finish().await;
    }).await.unwrap();
}

#[tokio::test]
async fn unsupported_methods_use_phone_and_cancelled_uplink_cannot_resume() {
    timeout(Duration::from_secs(12), async {
        for offered in [false, true] {
            let mut peer = Peer::start(false, true).await;
            peer.sms_offer(140022007, if offered { &[3] } else { &[10] }).await;
            let prompt = if offered {
                peer.security("GetSMS", json!({"result":{"state":1},"sign":"check-sign","send_to":"00123","sms":"0007"})).await;
                peer.challenge("uplink_sms").await
            } else {
                peer.challenge("phone").await
            };
            peer.account.stop().await.unwrap();
            assert!(peer.account.verify(prompt.id, Answer::CheckUplink).is_err());
            assert!(peer.account.verification().unwrap().is_none());
            assert!(crate::store::read_private(&peer.account.root, "session-state.json").unwrap().is_none());
        }
    }).await.unwrap();
}

#[tokio::test]
async fn sms_rejection_reports_qq_code_and_stage_without_replaying_the_request() {
    timeout(Duration::from_secs(12), async {
        let mut peer = Peer::start(false, true).await;
        peer.sms_offer(140022007, &[4]).await;
        let prompt = peer.challenge("sms_request").await;
        peer.account.verify(prompt.id, Answer::SendSms).unwrap();
        peer.security("GetSMS", json!({"result":{"state":2,"code":140022012}}))
            .await;
        let phone = peer.challenge("phone").await;
        assert_eq!(phone.expires_at, prompt.expires_at);
        assert_eq!(json!(phone)["smsError"], "LOGIN_COOKIE_INVALID");
        assert_eq!(json!(phone)["url"], PHONE_LINK);
        assert!(!peer.account.status().await.online);
        assert!(peer.account.verify(phone.id, Answer::SendSms).is_err());
        let logs = peer.account.events.recent_logs();
        let log = logs
            .iter()
            .find(|log| log.operation == "login-rejected")
            .unwrap();
        assert_eq!(log.details["stage"], "get_security_sms");
        assert_eq!(log.details["remoteCode"], 140022012);
        assert_eq!(log.summary, "QQ 拒绝获取短信验证信息");
        let logs = json!(logs).to_string();
        for secret in [PASSWORD_TEXT, "fixture-send", "long-lived"] {
            assert!(!logs.contains(secret));
        }
        peer.account.stop().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn sms_break_waits_for_explicit_phone_selection_and_keeps_the_reason_private() {
    timeout(Duration::from_secs(12), async {
        let mut peer = Peer::start(false, true).await;
        peer.sms_offer(140022010, &[3, 4]).await;
        let choice = peer.challenge("sms_request").await;
        peer.account.verify(choice.id, Answer::SendSms).unwrap();
        let get = peer
            .security(
                "GetSMS",
                json!({"retcode":0,"data":{
                    "result":{"state":2,"code":4,"prompt":"请稍后再试，手机号 13812345678","title":"标题"},
                    "sign":"check-secret","sms":"0012","send_to":"00123456","resend_interval":1
                }}),
            )
            .await;
        assert_eq!(get["verify_type"], 4);
        let issue = peer.challenge("sms_issue").await;
        assert_eq!(issue.expires_at, choice.expires_at);
        assert_eq!(
            json!(issue),
            json!({"id":issue.id,"kind":"sms_issue","expiresAt":issue.expires_at,
                "stage":"get_security_sms","method":"receive","remoteCode":4,
                "message":"请稍后再试，手机号 …"})
        );
        for answer in [
            Answer::SendSms,
            Answer::RetrySms,
            Answer::RequestUplink,
            Answer::Continue,
            Answer::Sms {
                code: "123456".into(),
            },
        ] {
            assert_eq!(
                peer.account.verify(issue.id, answer).unwrap_err().code,
                "LOGIN_CHALLENGE_MISMATCH"
            );
        }
        let status = peer.account.status().await;
        assert_eq!(status.state, "waiting-for-sms-action");
        assert!(!status.online);
        let logs = peer.account.events.recent_logs();
        assert!(!logs.iter().any(|log| log.operation == "login-phone-fallback"));
        let log = logs
            .iter()
            .find(|log| log.operation == "login-rejected")
            .unwrap();
        assert_eq!(log.code, "LOGIN_SMS_INTERRUPTED");
        assert_eq!(log.details["stage"], "get_security_sms");
        assert_eq!(log.details["smsMethod"], "receive");
        assert_eq!(log.details["remoteCode"], 4);
        assert_eq!(log.details["remoteState"], 2);
        assert_eq!(log.details["smsUrlEscaped"], false);
        assert_eq!(log.details["smsPrompt"], "available");
        let public = json!([logs, status]).to_string();
        for secret in [
            "请稍后再试",
            "标题",
            "13812345678",
            "check-secret",
            "list-sign",
            "00123456",
            "test-device",
        ] {
            assert!(!public.contains(secret));
        }
        peer.account.verify(issue.id, Answer::Phone).unwrap();
        let phone = peer.challenge("phone").await;
        assert_eq!(phone.expires_at, choice.expires_at);
        assert_eq!(json!(phone)["url"], PHONE_LINK);
        assert!(json!(phone).get("smsError").is_none());
        assert!(peer.account.verify(issue.id, Answer::Phone).is_err());
        peer.account.stop().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn retryable_sms_request_respects_cooldown_and_reuses_only_the_selected_method() {
    timeout(Duration::from_secs(12), async {
        let mut peer = Peer::start(false, true).await;
        peer.sms_offer(140022007, &[3, 4]).await;
        let choice = peer.challenge("sms_request").await;
        peer.account
            .verify(choice.id, Answer::RequestUplink)
            .unwrap();
        let get = peer
            .security(
                "GetSMS",
                json!({"result":{"state":2,"code":3,"prompt":"请稍后再试"},"resend_interval":1}),
            )
            .await;
        assert_eq!(get["verify_type"], 3);
        let issue = peer.challenge("sms_issue").await;
        assert_eq!(json!(issue)["method"], "uplink");
        assert_eq!(json!(issue)["message"], "请稍后再试");
        assert_eq!(
            peer.account
                .verify(issue.id, Answer::RetrySms)
                .unwrap_err()
                .code,
            "LOGIN_SMS_COOLDOWN"
        );
        assert!(peer.account.verify(issue.id, Answer::SendSms).is_err());
        let wait = json!(issue)["retryAt"]
            .as_u64()
            .unwrap()
            .saturating_sub(core::clock_micros().unwrap() / 1000);
        tokio::time::sleep(Duration::from_millis(wait + 5)).await;
        assert_eq!(peer.challenge("sms_issue").await.id, issue.id);
        peer.account.verify(issue.id, Answer::RetrySms).unwrap();
        let retry = peer
            .security(
                "GetSMS",
                json!({"result":{"state":1},"send_to":"00123","sms":"0007","sign":"check-sign"}),
            )
            .await;
        assert_eq!(retry, get);
        let sms = peer.challenge("uplink_sms").await;
        assert_eq!(sms.expires_at, choice.expires_at);
        assert_eq!(json!(sms)["sms"], "0007");
        assert!(peer.account.verify(issue.id, Answer::RetrySms).is_err());
        peer.account.stop().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn uin_uplink_requires_manual_account_confirmation_and_server_approval() {
    timeout(Duration::from_secs(15), async {
        for verified in [false, true] {
            let mut peer = Peer::start(false, true).await;
            peer.sms_offer(140022010, &[15]).await;
            let prompt = peer.challenge("verify_uin").await;
            assert!(!json!(prompt).to_string().contains(&fixture::UIN.to_string()));
            assert_eq!(peer.account.verify(prompt.id, Answer::VerifyUin { uin: "87654321".into() }).unwrap_err().code, "LOGIN_VERIFY_UIN_MISMATCH");
            assert_eq!(peer.account.verify(prompt.id, Answer::CheckUplink).unwrap_err().code, "LOGIN_CHALLENGE_MISMATCH");
            peer.account.verify(prompt.id, Answer::VerifyUin { uin: fixture::UIN.to_string() }).unwrap();
            let submit = peer.security("SubmitVerifyUin", json!({"result":{"state":1},"verify_status":if verified {1} else {2}})).await;
            assert_eq!(submit["verify_type"], 15);
            assert_eq!(submit["verify_uin"], fixture::UIN.to_string());
            assert!(submit["login_sig"].get("uin").is_none());
            assert!(submit.get("sign").is_none());
            if !verified {
                let phone = peer.challenge("phone").await;
                assert_eq!(json!(phone)["smsError"], "LOGIN_SMS_UNAVAILABLE");
                peer.account.stop().await.unwrap();
                continue;
            }
            let get = peer.security("GetSMS", json!({"result":{"state":1},"send_to":"00123","sms":"0007","sign":"check-sign"})).await;
            assert_eq!(get["verify_type"], 15);
            assert!(get["login_sig"].get("uin").is_none());
            assert!(get.get("verify_uin").is_none());
            let uplink = peer.challenge("uplink_sms").await;
            assert_eq!(prompt.expires_at, uplink.expires_at);
            peer.account.verify(uplink.id, Answer::CheckUplink).unwrap();
            let check = peer.security("CheckSMS", json!({"result":{"state":1},"verify_sign":"login-proof"})).await;
            assert_eq!(check["verify_type"], 15);
            assert!(check.get("code").is_none());
            peer.complete_mobile_login("u_synthetic").await;
            peer.finish().await;
        }
    }).await.unwrap();
}

#[tokio::test]
async fn incomplete_sms_replies_never_authorize_login_or_display_untrusted_instructions() {
    timeout(Duration::from_secs(15), async {
        for stage in ["query", "details", "missing-proof", "additional-check"] {
            let mut peer = Peer::start(false, true).await;
            if stage == "query" {
                peer.login_response(PASSWORD, 140022007, b(5, PHONE_LINK), vec![])
                    .await;
                peer.security("QueryVerifyList", json!({"retcode":0,"data":{}}))
                    .await;
            } else {
                peer.sms_offer(140022007, &[3]).await;
                let number = if stage == "details" {
                    "00123?body=other"
                } else {
                    "00123"
                };
                peer.security(
                    "GetSMS",
                    json!({"result":{"state":1},"sign":"check-sign","send_to":number,"sms":"0007"}),
                )
                .await;
                if stage != "details" {
                    let prompt = peer.challenge("uplink_sms").await;
                    peer.account.verify(prompt.id, Answer::CheckUplink).unwrap();
                    let response = if stage == "missing-proof" {
                        json!({"result":{"state":1,"code":1}})
                    } else {
                        json!({"result":{"state":1,"code":2},"verify_sign":"login-proof"})
                    };
                    peer.security("CheckSMS", response).await;
                }
            }
            if stage == "additional-check" {
                let issue = peer.challenge("sms_issue").await;
                assert_eq!(json!(issue)["remoteCode"], 2);
                assert_eq!(json!(issue)["stage"], "check_security_sms");
                assert!(!json!(issue).to_string().contains("login-proof"));
                assert!(peer.account.verify(issue.id, Answer::Continue).is_err());
                assert!(peer.account.verify(issue.id, Answer::RetrySms).is_err());
                assert!(!peer.account.status().await.online);
                peer.account.stop().await.unwrap();
                continue;
            }
            let phone = peer.challenge("phone").await;
            assert_eq!(json!(phone)["smsError"], "LOGIN_SMS_RESPONSE_INVALID");
            let logs = peer.account.events.recent_logs();
            assert!(!logs.iter().any(|log| log.code == "LOGIN_SMS_VERIFIED"));
            let fallback = logs
                .iter()
                .find(|log| log.operation == "login-phone-fallback")
                .unwrap();
            assert_eq!(fallback.code, "LOGIN_SMS_RESPONSE_INVALID");
            assert_eq!(
                fallback.details["stage"],
                match stage {
                    "query" => "query_verify_list",
                    "details" => "get_security_sms",
                    _ => "check_security_sms",
                }
            );
            assert_eq!(json!(phone)["url"], PHONE_LINK);
            assert!(json!(phone).get("sms").is_none());
            assert!(!peer.account.status().await.online);
            assert!(
                crate::store::read_private(&peer.account.root, "session-state.json")
                    .unwrap()
                    .is_none()
            );
            peer.account.stop().await.unwrap();
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn password_stop_rejection_and_owner_change_keep_existing_tickets() {
    timeout(Duration::from_secs(15), async {
        for code in [
            "ABORTED",
            "LOGIN_PASSWORD_INVALID",
            "LOGIN_SYSTEM_FAILED",
            "LOGIN_ACCOUNT_MISMATCH",
        ] {
            let mut peer = Peer::open(true).await;
            match code {
                "ABORTED" => {
                    peer.login(PASSWORD, 140022008, b(2, b(3, LINK))).await;
                    let challenge = peer.challenge("captcha").await;
                    peer.account.stop().await.unwrap();
                    assert!(peer.account.verify(challenge.id, proof()).is_err());
                }
                "LOGIN_PASSWORD_INVALID" => {
                    peer.login(PASSWORD, 140022013, vec![]).await;
                }
                "LOGIN_SYSTEM_FAILED" => {
                    peer.login(PASSWORD, 140022002, vec![]).await;
                }
                _ => {
                    peer.login(PASSWORD, 0, success("u_another", 4)).await;
                }
            }
            wait_for(&peer.account, false).await;
            peer.account.stop().await.unwrap();
            assert_eq!(peer.account.status().await.code, code);
            assert!(peer.account.verification().unwrap().is_none());
            let bytes = crate::store::read_private(&peer.account.root, "session-state.json")
                .unwrap()
                .unwrap();
            assert_eq!(
                bytes,
                serde_json::to_vec(&session_tests::session_fixture()).unwrap()
            );
        }
    })
    .await
    .unwrap();
}
