use super::*;

/// A QQ's live login slot, not a permanent restriction on saved instances.
/// Failure, cancellation and stop release it; offline history never occupies it.
pub(crate) struct Lease {
    manager: std::sync::Weak<Manager>,
    uin: String,
    id: uuid::Uuid,
}
impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(manager) = self.manager.upgrade() {
            let mut claims = manager.login_claims.lock().unwrap();
            if claims.get(&self.uin) == Some(&self.id) {
                claims.remove(&self.uin);
            }
        }
    }
}
impl Manager {
    pub(crate) async fn claim_login(self: &Arc<Self>, id: uuid::Uuid, uin: &str) -> Result<Lease> {
        let _op = self.operation.lock().await;
        check(!self.is_closing(), "SERVICE_STOPPING")?;
        valid_uin(uin)?;
        let record = self.record_by_id(id).await?;
        check(!record.transfer_suspended, "ACCOUNT_TRANSFER_SUSPENDED")?;
        check(
            record.pending_login || record.uin == uin,
            "LOGIN_ACCOUNT_MISMATCH",
        )?;
        let records = self.records().await;
        let accounts = self.accounts.lock().await.clone();
        for other in records
            .iter()
            .filter(|other| other.id != id && !other.pending_login && other.uin == uin)
        {
            if let Some(account) = accounts.get(&other.id) {
                check(!account.status().await.online, "ACCOUNT_ALREADY_ONLINE")?;
            }
        }
        check(
            !self.login_claims.lock().unwrap().contains_key(uin),
            "ACCOUNT_LOGIN_IN_PROGRESS",
        )?;
        self.login_claims
            .lock()
            .unwrap()
            .insert(uin.to_string(), id);
        Ok(Lease {
            manager: Arc::downgrade(self),
            uin: uin.to_string(),
            id,
        })
    }
}
