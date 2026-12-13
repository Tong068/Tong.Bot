use super::*;

impl Account {
    /// Bootstrap through SsoInfoSync/PushParams if no snapshot has arrived yet.
    /// Reconnects clear it; explicit no_cache requests perform a real read.
    pub async fn online_clients(
        &self,
        refresh: bool,
    ) -> std::result::Result<Vec<core::message::OnlineDevice>, RequestError> {
        let _guard = self.online_devices_refresh.lock().await;
        let state = self.status().await;
        if !state.online {
            return Err(RequestError {
                code: "ACCOUNT_OFFLINE",
                delivery: Delivery::NotSent,
            });
        }
        if !refresh && let Some(devices) = state.online_devices {
            return Ok(devices);
        }
        let fail = |code| RequestError {
            code,
            delivery: Delivery::Unknown,
        };
        let nonce = u32::from_le_bytes(core::random().map_err(|e| fail(e.code))?).max(1);
        let mut pushes = self.owner_pushes();
        let cancel = self.cancel.lock().await.clone();
        let operation = async {
            let reply = self
                .request_inner(
                    sso::sync::REQUEST.into(),
                    // REQUEST_OPTIONAL_ONLINE only: no history replay or re-registration.
                    [
                        codec::uint(1, 1),
                        codec::uint(2, nonce.into()),
                        codec::uint(4, 2),
                    ]
                    .concat(),
                    true,
                )
                .await?;
            sso::sync::acknowledgement(&reply.body, nonce).map_err(|e| fail(e.code))?;
            loop {
                tokio::select! {
                    _=cancel.cancelled()=>return Err(fail("ABORTED")),
                    event=pushes.recv()=>{
                        let (generation,event)=event.map_err(|_|fail("SYNC_PUSH_LOST"))?;
                        if generation!=state.generation {return Err(fail("SYNC_CONNECTION_CHANGED"))}
                        // Missing seq is normal for this broadcast. Subscription
                        // precedes dispatch, and the generation is checked above;
                        // an explicitly different seq is still not our refresh.
                        if let OwnerPush::OnlineDevices(id,result)=event && id.is_none_or(|id|id==nonce) {
                            result.map_err(|e|fail(e.code))?;break
                        }
                    },
                    _=tokio::time::sleep(Duration::from_secs(1))=>{
                        let current=self.status().await;
                        if !current.online||current.generation!=state.generation{return Err(fail("SYNC_CONNECTION_CHANGED"))}
                    }
                }
            }
            let current = self.status.lock().unwrap();
            if !current.online || current.generation != state.generation {
                return Err(fail("SYNC_CONNECTION_CHANGED"));
            }
            current
                .online_devices
                .clone()
                .ok_or_else(|| fail("ONLINE_CLIENT_SNAPSHOT_UNAVAILABLE"))
        };
        timeout(Duration::from_secs(15), operation)
            .await
            .map_err(|_| fail("ONLINE_CLIENT_REFRESH_TIMEOUT"))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn refresh_waits_for_its_push_and_retains_an_explicit_empty_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let account = Account::new(temp.path().join(".private/owner"), Events::new(), false);
        {
            let mut state = account.status.lock().unwrap();
            state.online = true;
            state.running = true;
            state.registered = true;
            state.state = "online-verified".into();
            state.verified_at = Some(core::clock_micros().unwrap() / 1000);
            state.generation = 7;
        }
        let (sender, mut jobs) = tokio::sync::mpsc::channel::<crate::business::RawJob>(4);
        *account.packets.lock().await = Some(sender);
        let worker = account.clone();
        let peer = tokio::spawn(async move {
            for index in 0..3 {
                let job = jobs.recv().await.unwrap();
                assert!(job.owner_sync);
                assert_eq!(job.command, sso::sync::REQUEST);
                let fields = codec::decode(&job.body, 32).unwrap();
                assert_eq!(codec::scalar(&fields, 1).unwrap(), Some(1));
                assert!(codec::blob(&fields, 9).unwrap().is_none());
                let nonce = codec::scalar(&fields, 2).unwrap().unwrap() as u32;
                // Subscription must already exist, even before the ACK.
                let result = if index == 1 {
                    Err(Error {
                        code: "SYNC_REJECTED",
                    })
                } else {
                    Ok(())
                };
                if result.is_ok() {
                    worker.status.lock().unwrap().online_devices = Some(vec![]);
                }
                assert!(
                    worker
                        .owner_pushes
                        .send((
                            7,
                            OwnerPush::OnlineDevices(
                                if index == 0 { None } else { Some(nonce) },
                                result
                            )
                        ))
                        .is_ok()
                );
                if index == 2 {
                    worker.status.lock().unwrap().generation = 8;
                }
                let _ = job.reply.send(Ok(sso::Response {
                    received_order: 1,
                    protocol: 12,
                    encryption: 1,
                    packet_type: 0,
                    sequence: 1,
                    command: sso::sync::REQUEST.into(),
                    return_code: 0,
                    uin: "123".into(),
                    error_message: vec![],
                    session_id: vec![],
                    reserve: vec![],
                    body: codec::uint(3, nonce.into()),
                    error_trailer: vec![],
                }));
            }
        });
        assert!(account.online_clients(false).await.unwrap().is_empty());
        // A confirmed empty snapshot is cached; do not perform another query.
        assert!(account.online_clients(false).await.unwrap().is_empty());
        assert_eq!(
            account.online_clients(true).await.unwrap_err().code,
            "SYNC_REJECTED"
        );
        assert!(account.online_clients(false).await.unwrap().is_empty());
        assert_eq!(
            account.online_clients(true).await.unwrap_err().code,
            "SYNC_CONNECTION_CHANGED"
        );
        peer.await.unwrap();
    }
}
