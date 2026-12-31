use super::*;

pub(super) fn require_d2(
    response: &sso::Response,
    session: &Session,
    unverified: bool,
) -> std::result::Result<(), RequestError> {
    if session.profile == core::profile::Profile::Mac.id() {
        return sso::require_d2(response, &session.uin).map_err(|e| rejection(e, unverified));
    }
    // Official 54395 SSO enum: -10001 D2_EXPIRED, -10003 INVALID_A2D2.
    // Only these ticket failures from a correlated, D2-encrypted response
    // may enter the single fallback. Generic registration/business failures,
    // header-encryption negotiation and untrusted plaintext never qualify.
    if unverified
        && response.protocol == 12
        && response.encryption == 1
        && response.uin == session.uin
        && matches!(response.return_code, -10001 | -10003)
        && matches!(response.command.as_str(), sso::REGISTER | sso::D2_HEARTBEAT)
    {
        return Err(RequestError {
            code: "SAVED_TICKETS_REJECTED",
            delivery: Delivery::ServerRejected,
        });
    }
    sso::require_d2(response, &session.uin).map_err(|e| rejection(e, false))
}

/// Only an authenticated registration/heartbeat rejection can request a fresh
/// login. Signing failures, malformed packets and business failures cannot.
pub(super) fn rejection(error: Error, saved_unverified: bool) -> RequestError {
    let rejected = matches!(error.code, "SSO_REJECTED" | "REGISTER_REJECTED");
    RequestError {
        code: if saved_unverified && rejected {
            "SAVED_TICKETS_REJECTED"
        } else {
            error.code
        },
        delivery: if rejected {
            Delivery::ServerRejected
        } else {
            Delivery::Unknown
        },
    }
}

impl Account {
    pub(super) async fn recover_signer(
        &self,
        session: &Session,
        store: &Store,
        cancel: &CancellationToken,
        signer: &mut Option<crate::remote::Context>,
        mut code: &'static str,
    ) -> Result<()> {
        let mut delay = 1;
        loop {
            self.state("restoring-signature", code).await;
            tokio::select! {
                _ = cancel.cancelled() => return Ok(()),
                _ = tokio::time::sleep(Duration::from_secs(delay)+crate::remote::jitter(500)) => {},
            }
            let result = crate::remote::cancellable(cancel, async {
                let endpoint = self.endpoint.as_ref().unwrap();
                let _slot = endpoint.recovery_slot().await;
                if let Some(owner) = signer.as_mut() {
                    owner.retire_for_recovery().await?;
                    *signer = None;
                }
                let device = crate::device::Device::load(store)?;
                endpoint.settle_creation(&device).await?;
                let owner = endpoint
                    .open_saved(
                        &device,
                        session.uin.parse().map_err(|_| Error {
                            code: "SESSION_STATE_FORMAT",
                        })?,
                    )
                    .await?;
                *signer = Some(owner);
                Ok(())
            })
            .await;
            match result {
                Ok(()) => return Ok(()),
                Err(_) if cancel.is_cancelled() => return Ok(()),
                Err(error) if crate::remote::recoverable(error.code) => {
                    code = error.code;
                    delay = (delay * 2).min(30);
                }
                Err(error) => return Err(error),
            }
        }
    }
    pub(super) async fn run_saved(
        &self,
        session: Session,
        store: &Store,
        cancel: &CancellationToken,
    ) -> Result<()> {
        *self.expected_uin.write().unwrap() = Some(session.uin.clone());
        self.events.set_log_uin(&session.uin);
        self.state("restoring", "SAVED_TICKETS_CONNECTING").await;
        let generation = self.status.lock().unwrap().generation + 1;
        let mut delay = 1;
        let (signer, connection) = loop {
            let result = crate::remote::cancellable(cancel, async {
                let endpoint = self.endpoint.as_ref().unwrap();
                let device = crate::device::Device::load(store)?;
                // Reconcile a lost creation/close receipt before opening a new
                // owner. A retry must not steal an existing signing context.
                endpoint.settle_creation(&device).await?;
                Box::pin(crate::login::restore(
                    store,
                    endpoint,
                    &session,
                    cancel,
                    generation,
                    &self.address,
                ))
                .await
            })
            .await;
            match result {
                Ok(ready) => break ready,
                Err(_) if cancel.is_cancelled() => return Ok(()),
                Err(error)
                    if crate::remote::recoverable(error.code)
                        || matches!(
                            error.code,
                            "CONNECT_FAILED"
                                | "CONNECT_TIMEOUT"
                                | "CONNECTION_CLOSED"
                                | "FRAME_TIMEOUT"
                                | "REQUEST_TIMEOUT"
                                | "SIGNING_SERVER_TIMEOUT"
                        ) =>
                {
                    self.state("restoring", error.code).await;
                    tokio::select! {
                        _ = cancel.cancelled() => return Ok(()),
                        _ = tokio::time::sleep(Duration::from_secs(delay)+crate::remote::jitter(500)) => {},
                    }
                    delay = (delay * 2).min(30);
                }
                Err(error) => return Err(error),
            }
        };
        // Retry only the anonymous preparation above. Once QQ registration or
        // ticket fallback starts, keep the existing bounded recovery semantics.
        let mut signer = Some(signer);
        let mut connection = Some(connection);
        // This flag stays false once any socket has verified a D2 heartbeat.
        // A later kick, reconnect or business error must never replay login.
        let mut saved_unverified = true;
        let result = self
            .run_connections(
                &session,
                store,
                cancel,
                &mut signer,
                &mut connection,
                &mut saved_unverified,
            )
            .await;
        if let Some(connection) = connection {
            connection.conn.close().await;
        }
        if let Some(mut signer) = signer {
            signer.close().await;
        }
        if cancel.is_cancelled() {
            return Ok(());
        }
        if !matches!(&result, Err(e) if e.code == "SAVED_TICKETS_REJECTED") {
            return result;
        }
        self.state("restoring", "SAVED_TICKETS_EASY_LOGIN_FALLBACK")
            .await;
        tracing::debug!(
            operation = "login-timing",
            profile = self.profile.id(),
            phase = "saved_ticket_fallback",
            code = "SAVED_TICKETS_REJECTED"
        );
        let generation = self.status.lock().unwrap().generation + 1;
        let (session, signer, connection) = Box::pin(crate::login::resume(
            store,
            self.endpoint.as_ref().unwrap(),
            session,
            cancel,
            generation,
            &self.address,
        ))
        .await?;
        self.run(session, store, cancel, signer, Some(connection))
            .await
    }
}
