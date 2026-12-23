use super::*;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Claims {
    sequence: u64,
    pub(super) active: BTreeMap<String, (u64, uuid::Uuid)>,
    // 只有尚未确认账号的旧二维码可能迟到。它们结束后不再保留登录顺序。
    scanning: BTreeSet<u64>,
    latest: BTreeMap<String, u64>,
}

impl Claims {
    fn finish_scan(&mut self, order: u64) {
        if self.scanning.remove(&order) {
            if let Some(first) = self.scanning.first() {
                self.latest.retain(|_, last| *last > *first);
            } else {
                self.latest.clear();
            }
        }
    }
}

/// 从发起请求到连接退出（含重连）都属于同一次登录。自动恢复的优先级最低。
pub(crate) struct Lease {
    manager: std::sync::Weak<Manager>,
    id: uuid::Uuid,
    order: u64,
    uin: Option<String>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(manager) = self.manager.upgrade() {
            let mut claims = manager.login_claims.lock().unwrap();
            if let Some(uin) = &self.uin {
                if claims.active.get(uin) == Some(&(self.order, self.id)) {
                    claims.active.remove(uin);
                }
            } else {
                claims.finish_scan(self.order);
            }
        }
    }
}

impl Lease {
    pub(crate) async fn confirm(&mut self, uin: &str) -> Result<()> {
        if let Some(owner) = &self.uin {
            return check(owner == uin, "LOGIN_ACCOUNT_MISMATCH");
        }
        let manager = self.manager.upgrade().ok_or(Error {
            code: "SERVICE_STOPPING",
        })?;
        let _op = manager.operation.lock().await;
        manager.claim_locked(self, uin).await
    }
}

impl Manager {
    /// 调用方已持有 operation；已知 QQ 的任务必须在派发前占位，不能由调度顺序决定胜负。
    pub(crate) async fn begin_login_locked(
        &self,
        id: uuid::Uuid,
        uin: Option<&str>,
        automatic: bool,
    ) -> Result<Lease> {
        let order = {
            let mut claims = self.login_claims.lock().unwrap();
            let order = if automatic {
                0
            } else {
                claims.sequence += 1;
                claims.sequence
            };
            if uin.is_none() {
                claims.scanning.insert(order);
            }
            order
        };
        let mut lease = Lease {
            manager: self.self_ref.clone(),
            id,
            order,
            uin: None,
        };
        if let Some(uin) = uin {
            self.claim_locked(&mut lease, uin).await?;
        }
        Ok(lease)
    }

    async fn claim_locked(&self, lease: &mut Lease, uin: &str) -> Result<()> {
        check(!self.is_closing(), "SERVICE_STOPPING")?;
        valid_uin(uin)?;
        let record = self.record_by_id(lease.id).await?;
        check(!record.transfer_suspended, "ACCOUNT_TRANSFER_SUSPENDED")?;
        check(
            record.pending_login || record.uin == uin,
            "LOGIN_ACCOUNT_MISMATCH",
        )?;

        let previous = {
            let claims = self.login_claims.lock().unwrap();
            check(
                claims
                    .latest
                    .get(uin)
                    .is_none_or(|last| *last <= lease.order),
                "ABORTED",
            )?;
            claims.active.get(uin).copied()
        };
        let mut others = self
            .registry
            .lock()
            .await
            .accounts
            .iter()
            .filter(|r| r.id != lease.id && !r.pending_login && r.uin == uin)
            .map(|r| r.id)
            .collect::<BTreeSet<_>>();
        // 首次登录即使尚未写回注册表，也要保护已上线的持有者。
        if let Some((_, id)) = previous
            && id != lease.id
        {
            others.insert(id);
        }
        {
            let accounts = self.accounts.lock().await;
            check(
                !others.iter().any(|id| {
                    accounts
                        .get(id)
                        .is_some_and(|a| a.online_generation().is_some())
                }),
                "ACCOUNT_ALREADY_ONLINE",
            )?;
        }
        if let Some((order, id)) = previous {
            check(order < lease.order, "ABORTED")?;
            if id != lease.id {
                let account = self.accounts.lock().await.get(&id).cloned();
                if let Some(account) = account {
                    account.stop_if_offline().await?;
                }
            }
        }
        if lease.order != 0 {
            // 只撤销旧实例的开机恢复意图，不改设备、历史消息、票据或 OneBot 配置。
            for id in others {
                self.remember_running(id, false).await?;
            }
        }
        let mut claims = self.login_claims.lock().unwrap();
        claims.finish_scan(lease.order);
        if claims
            .scanning
            .first()
            .is_some_and(|first| *first < lease.order)
        {
            claims.latest.insert(uin.to_owned(), lease.order);
        }
        claims
            .active
            .insert(uin.to_owned(), (lease.order, lease.id));
        lease.uin = Some(uin.to_owned());
        Ok(())
    }

    #[cfg(test)]
    pub(crate) async fn claim_login(&self, id: uuid::Uuid, uin: &str) -> Result<Lease> {
        let _op = self.operation.lock().await;
        self.begin_login_locked(id, Some(uin), false).await
    }
}
