//! Prepare a saved D2 session without a KeyExchange/EasyLogin round trip.
use super::*;

pub(crate) async fn restore(
    store: &Store,
    endpoint: &crate::remote::Endpoint,
    session: &Session,
    cancel: &CancellationToken,
    generation: u64,
    address: &str,
) -> Result<(crate::remote::Context, ReadyConnection)> {
    let prepare_at = tokio::time::Instant::now();
    let device = crate::device::Device::load(store)?;
    check(
        session.profile == device.profile
            && session.device_id == device.device_id
            && session.device_name == device.device_name,
        "SESSION_BINDING_MISMATCH",
    )?;
    let uin = session.uin.parse().map_err(|_| Error {
        code: "SESSION_STATE_FORMAT",
    })?;
    let key = hex::decode(&session.d2_key)
        .ok()
        .and_then(|key| key.try_into().ok())
        .ok_or(Error {
            code: "SESSION_STATE_FORMAT",
        })?;
    let profile = core::profile::Profile::parse(&session.profile)?;
    let (mut signer, conn) = prepare::open_connection_with_key(
        profile,
        address,
        generation,
        Some(key),
        cancel,
        prepare::timed(
            profile,
            "saved_signer_open",
            crate::remote::cancellable(cancel, endpoint.open_saved(&device, uin)),
        ),
    )
    .await?;
    let result = async {
        crate::remote::cancellable(cancel, signer.connected(&conn)).await?;
        let started = core::clock_micros()? / 1_000_000;
        let family = family().await?;
        let seq = conn.sequence().map_err(|e| Error { code: e.code })?;
        conn.pause_after(seq);
        let response = conn
            .exchange(
                seq,
                sso::ALIVE,
                if profile == core::profile::Profile::Mac {
                    sso::alive_mac(seq, &device.device_id, started, None, uin)?
                } else {
                    sso::alive_for(profile, seq, &device.device_id, started, None)?
                },
                Duration::from_secs(3),
                cancel,
            )
            .await
            .map_err(|e| Error { code: e.code })?;
        if profile == core::profile::Profile::Mac {
            sso::check_alive_mac(&response, uin)?;
        } else {
            sso::check_alive(&response)?;
        }
        Ok((started, family))
    }
    .await;
    match result {
        Ok((started, family)) => {
            tracing::debug!(
                operation = "login-timing",
                profile = profile.id(),
                phase = "saved_restore_prepare",
                elapsed_ms = prepare_at.elapsed().as_millis() as u64,
                alive_requests = 1,
                generation,
                code = "OK"
            );
            Ok((
                signer,
                ReadyConnection {
                    conn,
                    started,
                    family,
                },
            ))
        }
        Err(error) => {
            conn.close().await;
            signer.close().await;
            Err(error)
        }
    }
}
