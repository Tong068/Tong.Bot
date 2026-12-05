//! Reauthenticate a saved owner for Tong.sign without inventing restored SDK state.
use super::*;
use crate::core::login::easy::Exchange;
use crate::core::login::easy::{EASY_LOGIN, KEY_EXCHANGE};

pub(crate) async fn resume(
    store: &Store,
    endpoint: &crate::remote::Endpoint,
    mut session: Session,
    cancel: &CancellationToken,
) -> Result<(Session, Option<crate::remote::Context>)> {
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
    check(
        session.device_id == device.device_id && session.device_name == device.device_name,
        "SESSION_BINDING_MISMATCH",
    )?;
    let uin = session.uin.parse::<u32>().map_err(|_| Error {
        code: "SESSION_STATE_FORMAT",
    })?;
    let guid = hex::decode(&device.device_id).unwrap().try_into().unwrap();
    let uid = session.uid()?;
    let exchange = Exchange::new()?;
    let mut signer = crate::remote::cancellable(cancel, endpoint.open_easy(&device, uin)).await?;
    let conn = match Connection::connect("msfwifi.3g.qq.com:8080", 1, None, cancel).await {
        Ok(conn) => conn,
        Err(error) => {
            signer.close().await;
            return Err(Error { code: error.code });
        }
    };
    let result = async {
        signer.connected(&conn).await?;
        let started = core::clock_micros()? / 1_000_000;
        let family = family().await?;
        let mut mode = session.signing_mode.unwrap_or(2);
        alive(&conn, &device.device_id, started, &mut mode, cancel).await?;
        let request = exchange.request(uin, &guid, started as u32)?;
        let response = send(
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
        let request = key.request(uin, &guid, &device.device_name, &a1)?;
        let response = send(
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
            Err(e) => {
                if e.code == "EASY_LOGIN_REJECTED" {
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
        let bytes = zeroize::Zeroizing::new(serde_json::to_vec(&session).map_err(|_| Error {
            code: "SESSION_STATE_FORMAT",
        })?);
        Session::parse(&bytes)?;
        store.write("session-state.json", &bytes)?;
        Ok(())
    }
    .await;
    conn.close().await;
    if let Err(e) = result {
        signer.close().await;
        return Err(e);
    }
    Ok((session, Some(signer)))
}
fn apply_tickets(session: &mut Session, t: core::login::easy::Tickets, mode: u8) -> Result<()> {
    session.d2 = hex::encode(&*t.d2);
    session.d2_key = hex::encode(&*t.d2_key);
    session.tgt = hex::encode(&*t.a2);
    for (tag, value) in [
        ("262", t.a1.as_slice()),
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
async fn send(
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
    pump(conn, signer, device, started, family, cancel).await?;
    let seq = conn.sequence().map_err(|e| Error { code: e.code })?;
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
    let reserve = sso::reserve(device, started, None, true)?;
    let wire = sso::encode_nt_login(
        &sso::Request {
            command,
            sequence: seq,
            body,
            app_id: 537403759,
            device,
            reserve: &reserve,
            family,
        },
        uin,
        &signature,
    )?;
    if command == EASY_LOGIN {
        conn.finish_after(seq);
    }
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
        .map_err(|e| Error { code: e.code })?;
    check(
        response.uin == uin.to_string() && response.encryption == 2,
        "LOGIN_ACCOUNT_MISMATCH",
    )?;
    check(
        response.return_code == 0
            && response.error_message.is_empty()
            && response.error_trailer.is_empty(),
        "LOGIN_SSO_REJECTED",
    )?;
    sso::observe_policy(mode, &response.reserve)?;
    Ok(response.body)
}
