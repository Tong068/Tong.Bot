//! Reauthenticate a saved owner for Tong.sign without inventing restored SDK state.
use super::*;
use crate::core::login::easy::Exchange;
use crate::core::login::easy::{EASY_LOGIN, KEY_EXCHANGE, UNUSUAL_DEVICE, UNUSUAL_LOGIN};

pub(crate) struct DeviceUi {
    pub qr: Arc<Mutex<Option<QrImage>>>,
    pub events: crate::Events,
    pub status: Arc<std::sync::Mutex<crate::account::Status>>,
}
pub(crate) async fn resume_device(
    store: &Store,
    endpoint: &crate::remote::Endpoint,
    session: Session,
    cancel: &CancellationToken,
    ui: DeviceUi,
    generation: u64,
) -> Result<(Session, Option<crate::remote::Context>, ReadyConnection)> {
    resume_inner(
        store,
        endpoint,
        session,
        cancel,
        "msfwifi.3g.qq.com:8080",
        Some(ui),
        login::fresh_keys,
        generation,
    )
    .await
}

pub(crate) async fn resume(
    store: &Store,
    endpoint: &crate::remote::Endpoint,
    session: Session,
    cancel: &CancellationToken,
    generation: u64,
    address: &str,
) -> Result<(Session, Option<crate::remote::Context>, ReadyConnection)> {
    resume_inner(
        store,
        endpoint,
        session,
        cancel,
        address,
        None,
        login::fresh_keys,
        generation,
    )
    .await
}
#[allow(clippy::too_many_arguments)]
pub(super) async fn resume_inner(
    store: &Store,
    endpoint: &crate::remote::Endpoint,
    mut session: Session,
    cancel: &CancellationToken,
    address: &str,
    ui: Option<DeviceUi>,
    keys: fn() -> Result<login::LoginKeys>,
    generation: u64,
) -> Result<(Session, Option<crate::remote::Context>, ReadyConnection)> {
    check(
        !cfg!(feature = "synthetic-peer"),
        "SYNTHETIC_LOGIN_DISABLED",
    )?;
    let a1 = zeroize::Zeroizing::new(
        hex::decode(session.ticket_tlvs.get("262").ok_or(Error {
            code: "EASY_LOGIN_A1_MISSING",
        })?)
        .map_err(|_| Error {
            code: "SESSION_STATE_FORMAT",
        })?,
    );
    check(!a1.is_empty(), "EASY_LOGIN_A1_MISSING")?;
    let device = crate::device::Device::load(store)?;
    let profile = core::profile::Profile::parse(&session.profile)?;
    check(
        ui.is_none() || profile == core::profile::Profile::Mac,
        "LOGIN_PROFILE_UNSUPPORTED",
    )?;
    check(
        session.profile == device.profile
            && session.device_id == device.device_id
            && session.device_name == device.device_name,
        "SESSION_BINDING_MISMATCH",
    )?;
    let uin = session.uin.parse::<u32>().map_err(|_| Error {
        code: "SESSION_STATE_FORMAT",
    })?;
    let guid = hex::decode(&device.device_id).unwrap().try_into().unwrap();
    let uid = session.uid()?;
    let tgt = zeroize::Zeroizing::new(hex::decode(&session.tgt).map_err(|_| Error {
        code: "SESSION_STATE_FORMAT",
    })?);
    let exchange = Exchange::new()?;
    let (mut signer, conn) = prepare::open_connection_at(
        profile,
        address,
        generation,
        cancel,
        prepare::timed(
            profile,
            "signer_open",
            crate::remote::cancellable(cancel, endpoint.open_easy(&device, uin)),
        ),
    )
    .await?;
    let result = async {
        signer.connected(&conn).await?;
        let started = core::clock_micros()? / 1_000_000;
        let family = family().await?;
        let mut mode = session.signing_mode.unwrap_or(2);
        alive(
            profile,
            uin,
            &conn,
            &device.device_id,
            started,
            &mut mode,
            cancel,
        )
        .await?;
        let request = exchange.request(uin, &guid, started as u32)?;
        let response = send(
            profile,
            &tgt,
            &conn,
            &mut signer,
            &device.device_id,
            started,
            family,
            uin,
            &mut mode,
            "key_exchange",
            KEY_EXCHANGE,
            &request,
            cancel,
        )
        .await?;
        let key = exchange.response(&response)?;
        signer
            .login_completed(json!({"kind":"key_exchange_ready"}))
            .await?;
        let request = key.request_profile(profile, uin, &guid, &device.device_name, &a1)?;
        let response = send(
            profile,
            &tgt,
            &conn,
            &mut signer,
            &device.device_id,
            started,
            family,
            uin,
            &mut mode,
            "easy_login",
            EASY_LOGIN,
            &request,
            cancel,
        )
        .await?;
        let tickets = match key.response(&response, uin) {
            Ok(t) => t,
            Err(e)
                if e.code == "EASY_LOGIN_REJECTED"
                    && ui.is_some()
                    && key.rejection_code(&response, uin)? == Some(UNUSUAL_DEVICE) =>
            {
                let challenge = key.mac_device_challenge(&response, uin)?;
                tracing::info!(
                    operation = "mac-login",
                    phase = "easy_login",
                    command = EASY_LOGIN,
                    profile = profile.id(),
                    connection_generation = conn.generation(),
                    server_code = UNUSUAL_DEVICE,
                    code = "MAC_DEVICE_CONFIRMATION_REQUIRED"
                );
                signer
                    .login_completed(json!({"kind":"device_confirmation_required"}))
                    .await?;
                conn.resume_after_reply();
                let ui = ui.as_ref().unwrap();
                let proof = confirm_device(
                    &conn,
                    &mut signer,
                    &device,
                    uin,
                    started,
                    family,
                    &mut mode,
                    &challenge,
                    ui,
                    cancel,
                    keys,
                )
                .await?;
                let request =
                    key.mac_device_request(uin, &guid, &device.device_name, &a1, &proof)?;
                login_state(
                    &ui.status,
                    &ui.events,
                    "authenticating",
                    "MAC_DEVICE_LOGIN_STARTED",
                )
                .await;
                let response = send(
                    profile,
                    &tgt,
                    &conn,
                    &mut signer,
                    &device.device_id,
                    started,
                    family,
                    uin,
                    &mut mode,
                    "device_login",
                    UNUSUAL_LOGIN,
                    &request,
                    cancel,
                )
                .await?;
                match key.response(&response, uin) {
                    Ok(t) => t,
                    Err(e) => {
                        if let Some(server_code) = key.rejection_code(&response, uin)? {
                            tracing::warn!(
                                operation = "login-decode",
                                phase = "device_login",
                                command = UNUSUAL_LOGIN,
                                profile = profile.id(),
                                connection_generation = conn.generation(),
                                decode_layer = "nt_login.head.error",
                                server_code,
                                code = e.code
                            );
                        }
                        signer.login_completed(json!({"kind":"rejected"})).await?;
                        return Err(e);
                    }
                }
            }
            Err(e) => {
                if e.code == "EASY_LOGIN_REJECTED" {
                    if let Some(server_code) = key.rejection_code(&response, uin)? {
                        tracing::warn!(
                            operation = "login-decode",
                            phase = "easy_login",
                            command = EASY_LOGIN,
                            profile = profile.id(),
                            connection_generation = conn.generation(),
                            decode_layer = "nt_login.head.error",
                            server_code,
                            code = e.code
                        );
                    }
                    signer.login_completed(json!({"kind":"rejected"})).await?;
                }
                return Err(e);
            }
        };
        apply_tickets(&mut session, tickets, mode)?;
        signer
            .login_completed(json!({"kind":"succeeded","uin":uin,"uid":uid}))
            .await?;
        signer.initialize_account().await?;
        save_session(store, &session, Some(&conn))?;
        Ok((started, family))
    }
    .await;
    if let Some(ui) = ui {
        *ui.qr.lock().await = None;
    }
    match result {
        Ok((started, family)) => Ok((
            session,
            Some(signer),
            ReadyConnection {
                conn,
                started,
                family,
            },
        )),
        Err(e) => {
            conn.close().await;
            signer.close().await;
            Err(e)
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn confirm_device(
    conn: &Connection,
    signer: &mut crate::remote::Context,
    device: &crate::device::Device,
    uin: u32,
    started: u64,
    family: u8,
    mode: &mut u8,
    challenge: &[u8],
    ui: &DeviceUi,
    cancel: &CancellationToken,
    keys: fn() -> Result<login::LoginKeys>,
) -> Result<zeroize::Zeroizing<Vec<u8>>> {
    let profile = core::profile::Profile::parse(&device.profile)?;
    let guid = hex::decode(&device.device_id).unwrap().try_into().unwrap();
    let keys = keys()?;
    let mut oicq_seq = 0;
    let begin = tokio::time::Instant::now();
    let epoch = core::clock_micros()? / 1000;
    let body = login::qr_transport_profile(
        profile,
        &login::device_qr_fetch(profile, &guid, &device.device_name, uin, challenge)?,
        started as u32,
    )?;
    let reply = exchange(
        profile,
        conn,
        signer,
        &keys,
        &device.device_id,
        started,
        family,
        uin,
        0x812,
        &mut oicq_seq,
        mode,
        "qr_fetch",
        &body,
        cancel,
    )
    .await?;
    let qr = login::decode_qr_profile(profile, &reply)?;
    signer
        .login_completed(json!({"kind":"qr_available"}))
        .await?;
    *ui.qr.lock().await = Some(QrImage {
        image: qr.image,
        expires_at: epoch + u64::from(qr.expires) * 1000,
    });
    login_state(&ui.status, &ui.events, "waiting-for-scan", "QR_READY").await;
    loop {
        tokio::select! { _=cancel.cancelled()=>return Err(Error{code:"ABORTED"}),
        _=tokio::time::sleep(Duration::from_secs(u64::from(qr.interval)))=>{} }
        check(
            begin.elapsed() < Duration::from_secs(u64::from(qr.expires)),
            "QR_EXPIRED",
        )?;
        pump(
            profile,
            conn,
            signer,
            &device.device_id,
            started,
            family,
            cancel,
        )
        .await?;
        if conn.idle().await > Duration::from_secs(10) {
            alive(profile, uin, conn, &device.device_id, started, mode, cancel).await?;
        }
        let body = login::qr_transport_profile(
            profile,
            &login::device_qr_poll(profile, &qr.signature, uin)?,
            (core::clock_micros()? / 1_000_000) as u32,
        )?;
        let reply = exchange(
            profile,
            conn,
            signer,
            &keys,
            &device.device_id,
            started,
            family,
            uin,
            0x812,
            &mut oicq_seq,
            mode,
            "qr_poll",
            &body,
            cancel,
        )
        .await?;
        match login::decode_device_poll(profile, &reply, uin)? {
            login::MacDevicePoll::Confirmed(proof) => {
                let outcome = if signer.is_mac() {
                    json!({"kind":"device_confirmed"})
                } else {
                    json!({"kind":"qr_confirmed","uin":uin})
                };
                signer.login_completed(outcome).await?;
                *ui.qr.lock().await = None;
                return Ok(proof);
            }
            login::MacDevicePoll::Waiting => {
                signer.login_completed(json!({"kind":"qr_waiting"})).await?
            }
            login::MacDevicePoll::Confirmation => {
                signer.login_completed(json!({"kind":"qr_waiting"})).await?;
                login_state(
                    &ui.status,
                    &ui.events,
                    "waiting-for-confirmation",
                    "QR_SCANNED",
                )
                .await;
            }
            login::MacDevicePoll::Expired => {
                signer.login_completed(json!({"kind":"rejected"})).await?;
                return Err(Error { code: "QR_EXPIRED" });
            }
            login::MacDevicePoll::Cancelled => {
                signer.login_completed(json!({"kind":"rejected"})).await?;
                return Err(Error {
                    code: "QR_CANCELLED",
                });
            }
        }
    }
}
pub(super) fn save_session(
    store: &Store,
    session: &Session,
    connection: Option<&Connection>,
) -> Result<()> {
    let bytes = zeroize::Zeroizing::new(serde_json::to_vec(session).map_err(|_| Error {
        code: "SESSION_STATE_FORMAT",
    })?);
    Session::parse(&bytes)?;
    if let Some(conn) = connection {
        conn.install_login_key(
            hex::decode(&session.d2_key)
                .ok()
                .and_then(|key| key.try_into().ok())
                .ok_or(Error {
                    code: "SESSION_STATE_FORMAT",
                })?,
        )?;
    }
    store.write("session-state.json", &bytes)?;
    Ok(())
}
pub(super) fn apply_tickets(
    session: &mut Session,
    t: core::login::easy::Tickets,
    mode: u8,
) -> Result<()> {
    session.d2 = hex::encode(&*t.d2);
    session.d2_key = hex::encode(&*t.d2_key);
    session.tgt = hex::encode(&*t.a2);
    if !t.a1.is_empty() {
        session
            .ticket_tlvs
            .insert("262".into(), hex::encode(&*t.a1));
    }
    for (tag, value) in [
        ("266", t.a2.as_slice()),
        ("323", t.d2.as_slice()),
        ("773", t.d2_key.as_slice()),
    ] {
        session.ticket_tlvs.insert(tag.into(), hex::encode(value));
    }
    session.signing_mode = Some(mode);
    session.issued_at = Some(
        time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .map_err(|_| Error {
                code: "CLOCK_FORMAT",
            })?,
    );
    session.verified_at = None;
    Ok(())
}
#[allow(clippy::too_many_arguments)]
pub(super) async fn send(
    profile: core::profile::Profile,
    tgt: &[u8],
    conn: &Connection,
    signer: &mut crate::remote::Context,
    device: &str,
    started: u64,
    family: u8,
    uin: u32,
    mode: &mut u8,
    operation: &str,
    command: &str,
    body: &[u8],
    cancel: &CancellationToken,
) -> Result<Vec<u8>> {
    prepare::timed(profile, operation, async {
        if signer.is_mac() {
            ensure_mac_security(profile, conn, signer, device, started, family, cancel).await?;
        } else {
            pump(profile, conn, signer, device, started, family, cancel).await?;
        }
        let seq = conn.sequence().map_err(|e| Error { code: e.code })?;
        let reserve = sso::reserve_for(profile, device, started, None, true)?;
        let request = sso::Request {
            command,
            sequence: seq,
            body,
            app_id: profile.sub_app_id(),
            device,
            reserve: &reserve,
            family,
        };
        let signature = crate::remote::cancellable(
            cancel,
            signer.sign_login(
                operation,
                uin,
                command,
                body,
                seq,
                &uuid::Uuid::new_v4().to_string(),
            ),
        )
        .await?;
        let verification = matches!(command, core::security::ESTABLISH | core::security::ACCESS);
        let wire = if verification {
            sso::encode_sign_task(&request, uin, &signature)
        } else if profile == core::profile::Profile::Mac && !tgt.is_empty() {
            sso::encode_mac_nt_login(&request, uin, tgt, &signature)
        } else {
            sso::encode_nt_login(&request, uin, &signature)
        }?;
        if command != KEY_EXCHANGE && !verification {
            conn.pause_after(seq);
        }
        mac_phase_started(profile, operation, command, conn, seq);
        let response = signer
            .exchange_signed(
                conn,
                None,
                seq,
                command,
                wire,
                Duration::from_secs(15),
                cancel,
            )
            .await
            .map_err(|e| mac_transport_error(profile, operation, command, conn, seq, e))?;
        check(response.encryption == 2, "LOGIN_SSO_ENCRYPTION_INVALID")?;
        check(
            !response.uin.is_empty() && response.uin != "0",
            "LOGIN_SSO_ACCOUNT_MISSING",
        )?;
        check(
            response.uin == uin.to_string(),
            "LOGIN_SSO_ACCOUNT_MISMATCH",
        )?;
        check(
            response.return_code == 0
                && response.error_message.is_empty()
                && response.error_trailer.is_empty(),
            "LOGIN_SSO_REJECTED",
        )?;
        if profile == core::profile::Profile::Linux {
            sso::observe_policy(mode, &response.reserve)?;
        }
        Ok(response.body)
    })
    .await
}
