use super::*;
use crate::core::sso::sync;
use sha2::{Digest, Sha256};

impl Account {
    /// One initial first-view read per owner generation, or an explicit refresh.
    /// Subscription precedes the request, because pushes can precede its ACK.
    pub async fn sync_recent(&self, refresh: bool) -> std::result::Result<(), RequestError> {
        let failure = |code| RequestError {
            code,
            delivery: Delivery::Unknown,
        };
        let mut synced = self.recent_generation.lock().await;
        let state = self.status().await;
        if !state.online {
            return Err(RequestError {
                code: "ACCOUNT_OFFLINE",
                delivery: Delivery::NotSent,
            });
        }
        if !refresh && *synced == Some(state.generation) {
            return Ok(());
        }
        let nonce = loop {
            let value = u32::from_le_bytes(core::random().map_err(|e| failure(e.code))?);
            if value != 0 {
                break value;
            }
        };
        let owner = self
            .expected_uin
            .read()
            .unwrap()
            .clone()
            .ok_or_else(|| failure("SESSION_OWNER_MISMATCH"))?;
        let uin = owner
            .parse()
            .map_err(|_| failure("SESSION_OWNER_MISMATCH"))?;
        let uid = self.own_uid().map_err(|e| failure(e.code))?;
        let mut subscription = self.owner_pushes();
        let cancel = self.cancel.lock().await.clone();
        let operation = async {
            let reply = self
                .request_inner(
                    sync::REQUEST.into(),
                    sync::request(nonce).map_err(|e| failure(e.code))?,
                    true,
                )
                .await?;
            sync::acknowledgement(&reply.body, nonce).map_err(|e| RequestError {
                code: e.code,
                delivery: if e.code == "SYNC_REJECTED" {
                    Delivery::ServerRejected
                } else {
                    Delivery::Unknown
                },
            })?;
            let mut contacts = Vec::new();
            let mut messages = Vec::new();
            let mut hashes = std::collections::HashSet::new();
            let mut bytes = 0usize;
            let mut unsupported = 0usize;
            let mut skipped = sync::Skipped::default();
            loop {
                let (epoch, push) = tokio::select! {
                    _=cancel.cancelled()=>return Err(failure("ABORTED")),
                    result=subscription.recv()=>result.map_err(|_| failure("SYNC_PUSH_LOST"))?,
                    _=tokio::time::sleep(Duration::from_secs(1))=>{
                        let current=self.status().await;
                        if !current.online || current.generation != state.generation { return Err(failure("SYNC_CONNECTION_CHANGED")); }
                        continue;
                    }
                };
                if epoch != state.generation {
                    return Err(failure("SYNC_CONNECTION_CHANGED"));
                }
                let OwnerPush::InfoSync(raw) = push else {
                    continue;
                };
                if sync::push_nonce(&raw).map_err(|e| failure(e.code))? != nonce {
                    continue;
                }
                let hash: [u8; 32] = Sha256::digest(&*raw).into();
                if !hashes.insert(hash) {
                    continue;
                }
                bytes += raw.len();
                if bytes > 16 * 1024 * 1024 || hashes.len() > 128 {
                    return Err(failure("SYNC_SIZE_LIMIT"));
                }
                let page = sync::push(&raw, nonce, uin, &uid).map_err(|e| RequestError {
                    code: e.code,
                    delivery: if e.code == "SYNC_REJECTED" {
                        Delivery::ServerRejected
                    } else {
                        Delivery::Unknown
                    },
                })?;
                contacts.extend(page.contacts);
                messages.extend(page.messages);
                unsupported += page.unsupported;
                skipped.non_qq_sessions += page.skipped.non_qq_sessions;
                skipped.unavailable_group_messages += page.skipped.unavailable_group_messages;
                skipped.unsupported_messages += page.skipped.unsupported_messages;
                if contacts.len() > 10000 || messages.len() > 10000 {
                    return Err(failure("SYNC_ROW_LIMIT"));
                }
                if page.complete {
                    break;
                }
            }
            let current = self.status().await;
            if !current.online || current.generation != state.generation {
                return Err(failure("SYNC_CONNECTION_CHANGED"));
            }
            // No replay to subscribers: historical messages only populate the
            // owner's index, including verified incoming invitation tuples.
            let held_store = self
                .storage_owner
                .lock()
                .unwrap()
                .clone()
                .ok_or_else(|| failure("SYNC_CONNECTION_CHANGED"))?;
            crate::messages::run(self.root.clone(), move |root| {
                let _held_store = held_store;
                crate::messages::save_sync(root, &owner, &messages, contacts, unsupported, &skipped)
            })
            .await
            .map_err(|e| failure(e.code))?;
            *synced = Some(state.generation);
            Ok(())
        };
        timeout(Duration::from_secs(30), operation)
            .await
            .map_err(|_| failure("SYNC_TIMEOUT"))?
    }
}
