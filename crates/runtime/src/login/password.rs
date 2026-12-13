use super::{verification::Prompt, *};
use crate::{
    core::login::{
        easy::{Exchange, KEY_EXCHANGE, SessionKey},
        password::{Authenticated, Captcha, Login, Reply, Request},
    },
    device::Device,
    remote::{Context, Endpoint, cancellable},
};
use reqwest::Url;
use tokio::time::Instant;
use zeroize::Zeroizing;

mod device;
mod sms;

pub(crate) struct Credentials {
    pub uin: u32,
    pub password: Zeroizing<String>,
}

enum Step {
    Password,
    SaltList(sms::Proof),
    AuthNewDevice(Zeroizing<Vec<u8>>),
    DeviceLogin(Zeroizing<Vec<u8>>),
    NewDevice(Zeroizing<Vec<u8>>),
    Unusual(Zeroizing<Vec<u8>>),
}

struct Attempt<'a> {
    conn: &'a Connection,
    signer: &'a mut Context,
    device: &'a Device,
    profile: core::profile::Profile,
    uin: u32,
    started: u64,
    family: u8,
    mode: u8,
    ui: &'a DeviceUi,
    verification: &'a Verification,
    cancel: &'a CancellationToken,
}

fn qq_url(value: &str) -> Result<Url> {
    let error = Error {
        code: "LOGIN_CHALLENGE_INVALID",
    };
    check(
        value.len() <= 8192 && !value.chars().any(char::is_control),
        error.code,
    )?;
    let url = Url::parse(value).map_err(|_| error.clone())?;
    check(
        url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.domain().is_some_and(|host| host.ends_with(".qq.com")),
        error.code,
    )?;
    Ok(url)
}

fn parameter(url: &Url, name: &str) -> Result<Zeroizing<String>> {
    let mut values = url.query_pairs().filter(|(key, _)| key == name);
    let (_, value) = values.next().ok_or(Error {
        code: "LOGIN_CHALLENGE_INVALID",
    })?;
    check(
        values.next().is_none()
            && !value.is_empty()
            && value.len() <= 4096
            && !value.chars().any(char::is_control),
        "LOGIN_CHALLENGE_INVALID",
    )?;
    Ok(Zeroizing::new(value.into_owned()))
}

impl Attempt<'_> {
    async fn maintain(&mut self) -> Result<()> {
        pump(
            self.profile,
            self.conn,
            self.signer,
            &self.device.device_id,
            self.started,
            self.family,
            self.cancel,
        )
        .await?;
        if self.conn.idle().await > Duration::from_secs(10) {
            alive(
                self.profile,
                self.uin,
                self.conn,
                &self.device.device_id,
                self.started,
                &mut self.mode,
                self.cancel,
            )
            .await?;
        }
        Ok(())
    }

    async fn ask(&mut self, prompt: Prompt, verification_id: Option<&str>) -> Result<Answer> {
        self.ask_until(
            prompt,
            verification_id,
            core::clock_micros()? / 1000 + 180_000,
        )
        .await
    }

    async fn ask_until(
        &mut self,
        prompt: Prompt,
        verification_id: Option<&str>,
        expires_at: u64,
    ) -> Result<Answer> {
        let state = match prompt {
            Prompt::Captcha { .. } => "waiting-for-captcha",
            Prompt::SmsRequest { .. } => "waiting-for-sms-request",
            Prompt::SmsIssue { .. } => "waiting-for-sms-action",
            Prompt::VerifyUin { .. } => "waiting-for-verify-uin",
            Prompt::Sms { .. } => "waiting-for-sms",
            Prompt::DeviceChoice { .. } => "waiting-for-device-choice",
            Prompt::UplinkSms { .. } => "waiting-for-uplink-sms",
            Prompt::Phone { .. } => "waiting-for-phone",
            Prompt::Device { .. } => {
                return Err(Error {
                    code: "LOGIN_CHALLENGE_MISMATCH",
                });
            }
        };
        let now = core::clock_micros()? / 1000;
        check(expires_at > now, "LOGIN_CHALLENGE_EXPIRED")?;
        let deadline = Instant::now() + Duration::from_millis(expires_at - now);
        let mut waiting = self.verification.present(prompt, expires_at);
        login_state(
            &self.ui.status,
            &self.ui.events,
            state,
            "LOGIN_VERIFICATION_REQUIRED",
        )
        .await;
        if let Some(id) = verification_id {
            self.signer
                .verification_action("verification_dispatched", id, None)
                .await?;
        }
        let disconnected = self.conn.cancelled();
        let answer = loop {
            tokio::select! {
                biased;
                _ = self.cancel.cancelled() => return Err(Error { code: "ABORTED" }),
                _ = disconnected.cancelled() => return Err(Error { code: "CONNECTION_CLOSED" }),
                _ = tokio::time::sleep_until(deadline) => return Err(Error { code: "LOGIN_CHALLENGE_EXPIRED" }),
                result = &mut waiting.receiver => break result.map_err(|_| Error {code:"ABORTED"})?,
                _ = tokio::time::sleep(Duration::from_secs(3)) => self.maintain().await?,
            }
        };
        login_state(
            &self.ui.status,
            &self.ui.events,
            "authenticating",
            "LOGIN_VERIFICATION_SUBMITTED",
        )
        .await;
        Ok(answer)
    }

    async fn captcha(&mut self, link: String) -> Result<Captcha> {
        let url = qq_url(&link)?;
        let sid = parameter(&url, "sid")?;
        check(sid.len() <= 1024, "LOGIN_CHALLENGE_INVALID")?;
        let id = self.signer.begin_captcha().await?;
        let mut answer = self
            .ask(
                Prompt::Captcha {
                    url: url.to_string(),
                    uin: self.uin,
                },
                id.as_deref(),
            )
            .await?;
        let Answer::Captcha { ticket, randstr } = &mut answer else {
            return Err(Error {
                code: "LOGIN_CHALLENGE_MISMATCH",
            });
        };
        if let Some(id) = id {
            self.signer
                .verification_action("complete_verification", &id, Some("captcha_accepted"))
                .await?;
        }
        Ok(Captcha {
            ticket: Zeroizing::new(std::mem::take(ticket)),
            randstr: Zeroizing::new(std::mem::take(randstr)),
            sid,
        })
    }

    async fn send(&mut self, operation: &str, command: &str, body: &[u8]) -> Result<Vec<u8>> {
        easy::send(
            self.profile,
            &[],
            self.conn,
            self.signer,
            &self.device.device_id,
            self.started,
            self.family,
            self.uin,
            &mut self.mode,
            operation,
            command,
            body,
            self.cancel,
        )
        .await
    }

    async fn exchange_key(&mut self, guid: &[u8; 16]) -> Result<SessionKey> {
        let exchange = Exchange::new()?;
        let timestamp = (core::clock_micros()? / 1_000_000) as u32;
        let request = exchange.request(self.uin, guid, timestamp)?;
        let response = self.send("key_exchange", KEY_EXCHANGE, &request).await?;
        let key = exchange.response(&response)?;
        self.signer
            .login_completed(json!({"kind":"key_exchange_ready"}))
            .await?;
        Ok(key)
    }

    async fn run(
        &mut self,
        password: Zeroizing<String>,
        expected_uid: Option<String>,
    ) -> Result<Session> {
        let guid = hex::decode(&self.device.device_id)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or(Error {
                code: "DEVICE_STATE_INVALID",
            })?;
        let mut login = Login::new(self.profile, self.uin, guid, password, self.started as u32)?;
        self.signer.connected(self.conn).await?;
        alive(
            self.profile,
            self.uin,
            self.conn,
            &self.device.device_id,
            self.started,
            &mut self.mode,
            self.cancel,
        )
        .await?;
        let mut key = self.exchange_key(&guid).await?;
        let mut step = Step::Password;
        let mut captcha = None;
        for _ in 0..16 {
            let proof = captcha.take();
            let request = match &step {
                Step::Password => Request::Password(proof.as_ref()),
                Step::SaltList(proof) => {
                    if let Some(cookie) = proof.cookie.as_deref() {
                        login.adopt_cookie(cookie);
                    } else if proof.encrypt_uin.is_some() {
                        login.clear_cookie();
                    }
                    Request::SaltList {
                        encrypt_uin: proof.encrypt_uin.as_ref().map(|value| value.as_slice()),
                        verify_sign: None,
                    }
                }
                Step::AuthNewDevice(sig) => Request::AuthNewDevice(sig),
                Step::DeviceLogin(sig) => Request::DevicePassword(sig),
                Step::NewDevice(sig) => Request::NewDevice(sig),
                Step::Unusual(sig) => Request::Unusual(sig),
            };
            let (operation, command) = request.operation();
            let body = login.request(
                &key,
                &self.device.device_name,
                &self.device.os_version,
                request,
            )?;
            drop(proof);
            let reply = self
                .send(operation, command, &body)
                .await
                .and_then(|wire| login.response(&key, command, &wire))
                .inspect_err(|error| {
                    if error.code.starts_with("LOGIN_SSO_")
                        || error.code.starts_with("LOGIN_HEADER_ACCOUNT_")
                        || error.code.starts_with("LOGIN_RESULT_ACCOUNT_")
                        || error.code == "SESSION_UID_INVALID"
                    {
                        self.ui.events.publish(
                            "login-response-invalid",
                            json!({"stage":operation,"code":error.code}),
                        );
                    }
                })?;
            if let Reply::Accepted(auth) = reply {
                check(!self.cancel.is_cancelled(), "ABORTED")?;
                check(
                    expected_uid.as_ref().is_none_or(|uid| *uid == auth.uid),
                    "LOGIN_ACCOUNT_MISMATCH",
                )?;
                let session = self.session(auth)?;
                self.signer
                    .login_completed(
                        json!({"kind":"succeeded","uin":self.uin,"uid":session.uid()?}),
                    )
                    .await?;
                self.signer.initialize_account().await?;
                return Ok(session);
            }
            self.conn.resume_after_reply();
            match reply {
                Reply::DeviceAuthorized(signature) => {
                    check(
                        matches!(&step, Step::AuthNewDevice(_)),
                        "LOGIN_CHALLENGE_UNSUPPORTED",
                    )?;
                    self.signer
                        .login_completed(json!({"kind":"device_authorized"}))
                        .await?;
                    step = Step::DeviceLogin(signature);
                }
                Reply::SaltList { salt, cookie, .. } => {
                    check(
                        matches!(&step, Step::SaltList(_)),
                        "LOGIN_CHALLENGE_UNSUPPORTED",
                    )?;
                    let Step::SaltList(proof) = step else {
                        return Err(Error {
                            code: "LOGIN_CHALLENGE_UNSUPPORTED",
                        });
                    };
                    if let Some(cookie) = cookie.as_deref().or(proof.cookie.as_deref()) {
                        login.adopt_cookie(cookie);
                    }
                    login.resalt(salt, (core::clock_micros()? / 1_000_000) as u32)?;
                    self.signer
                        .login_completed(json!({"kind":"salt_list"}))
                        .await?;
                    step = Step::AuthNewDevice(proof.verify_sign);
                }
                Reply::Captcha(link) if matches!(step, Step::Password) => {
                    self.signer
                        .login_completed(json!({"kind":"challenge","challenge":{"kind":"captcha"}}))
                        .await?;
                    captcha = Some(self.captcha(link).await?);
                }
                Reply::Verify(challenge) => {
                    if let Some(proof) = self.verify_challenge(challenge).await? {
                        step = match proof {
                            device::DeviceProof::Mobile(proof) => Step::SaltList(proof),
                            device::DeviceProof::Succeed(signature) => Step::NewDevice(signature),
                        };
                    } else {
                        login.clear_challenge();
                        login.resalt(
                            u64::from(self.uin),
                            (core::clock_micros()? / 1_000_000) as u32,
                        )?;
                        key = self.exchange_key(&guid).await?;
                        step = Step::Password;
                    }
                }
                Reply::Unusual(signature) => {
                    self.signer
                        .login_completed(
                            json!({"kind":"challenge","challenge":{"kind":"device_qr"}}),
                        )
                        .await?;
                    let proof = easy::confirm_device(
                        self.conn,
                        self.signer,
                        self.device,
                        self.uin,
                        self.started,
                        self.family,
                        &mut self.mode,
                        &signature,
                        self.ui,
                        self.cancel,
                        login::fresh_keys,
                    )
                    .await?;
                    login_state(
                        &self.ui.status,
                        &self.ui.events,
                        "authenticating",
                        "LOGIN_VERIFICATION_SUBMITTED",
                    )
                    .await;
                    step = Step::Unusual(proof);
                }
                Reply::Rejected { code, remote_code } => {
                    self.ui.events.publish(
                        "login-rejected",
                        json!({"stage":operation,"remoteCode":remote_code,"code":code}),
                    );
                    self.signer
                        .login_completed(json!({"kind":"rejected"}))
                        .await?;
                    return Err(Error { code });
                }
                _ => {
                    return Err(Error {
                        code: "LOGIN_CHALLENGE_UNSUPPORTED",
                    });
                }
            }
        }
        Err(Error {
            code: "LOGIN_CHALLENGE_LIMIT",
        })
    }

    fn session(&self, auth: Authenticated) -> Result<Session> {
        use crate::core::codec::bytes;
        let mut session = Session {
            schema: 1,
            format: "Tong/session/v1".into(),
            profile: self.device.profile.clone(),
            phase: "tickets-issued".into(),
            device_id: self.device.device_id.clone(),
            device_name: self.device.device_name.clone(),
            sso_app_id: self.profile.sub_app_id(),
            uin: self.uin.to_string(),
            authenticated: false,
            registered: false,
            d2: String::new(),
            d2_key: String::new(),
            tgt: String::new(),
            ticket_tlvs: Default::default(),
            outer_tlvs: Default::default(),
            signing_mode: None,
            issued_at: None,
            verified_at: None,
        };
        session.ticket_tlvs.insert(
            "1347".into(),
            hex::encode(bytes(9, bytes(11, bytes(1, auth.uid)))),
        );
        if let Some(name) = auth.nickname {
            let mut info = vec![0, 0, 0, 0, name.len() as u8];
            info.extend_from_slice(name.as_bytes());
            session.ticket_tlvs.insert("282".into(), hex::encode(info));
        }
        easy::apply_tickets(&mut session, auth.tickets, self.mode)?;
        Ok(session)
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn perform_password(
    store: &Store,
    endpoint: &Endpoint,
    credentials: Credentials,
    cancel: &CancellationToken,
    ui: DeviceUi,
    verification: &Verification,
    expected_uid: Option<String>,
    generation: u64,
    address: &str,
) -> Result<(Session, Option<Context>, Option<ReadyConnection>)> {
    check(
        !cfg!(feature = "synthetic-peer"),
        "SYNTHETIC_LOGIN_DISABLED",
    )?;
    let mut device = Device::load(store)?;
    let profile = core::profile::Profile::parse(&device.profile)?;
    let (mut signer, conn) = prepare::open_connection_at(
        profile,
        address,
        generation,
        cancel,
        cancellable(cancel, endpoint.open_password(&device, credentials.uin)),
    )
    .await?;
    let result = async {
        if let Some(guid) = signer.mac_guid() {
            device.bind_sdk_guid(store, guid)?;
        }
        let started = core::clock_micros()? / 1_000_000;
        let family = family().await?;
        let mut attempt = Attempt {
            conn: &conn,
            signer: &mut signer,
            device: &device,
            profile,
            uin: credentials.uin,
            started,
            family,
            mode: 2,
            ui: &ui,
            verification,
            cancel,
        };
        let session = attempt.run(credentials.password, expected_uid).await?;
        check(!cancel.is_cancelled(), "ABORTED")?;
        easy::save_session(store, &session, Some(&conn))?;
        Ok((session, started, family))
    }
    .await;
    *ui.qr.lock().await = None;
    match result {
        Ok((session, started, family)) => Ok((
            session,
            Some(signer),
            Some(ReadyConnection {
                conn,
                started,
                family,
            }),
        )),
        Err(error) => {
            conn.close().await;
            signer.close().await;
            Err(error)
        }
    }
}
