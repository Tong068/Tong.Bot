use super::*;
use std::{collections::BTreeSet, time::Duration};
use tokio::task::{JoinHandle, JoinSet};
use tokio_util::sync::CancellationToken;

const FILE: &str = "startup-state.json";
const CONCURRENCY: usize = 5;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Policy {
    version: u32,
    running: BTreeSet<uuid::Uuid>,
    #[serde(skip)]
    dirty: bool,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            version: 1,
            running: BTreeSet::new(),
            dirty: false,
        }
    }
}

pub(super) struct Startup {
    policy: Mutex<Policy>,
    stop: CancellationToken,
    task: Mutex<Option<JoinHandle<()>>>,
}
impl Startup {
    pub(super) fn load(store: &Store, registry: &Registry, events: &Events) -> Self {
        let policy = (|| -> Result<Policy> {
            let Some(bytes) = store.read(FILE)? else {
                return Ok(Policy::default());
            };
            let mut policy: Policy = serde_json::from_slice(&bytes).map_err(|_| Error {
                code: "ACCOUNT_STARTUP_STATE_INVALID",
            })?;
            check(
                policy.version == 1 && policy.running.len() <= MAX_ACCOUNTS,
                "ACCOUNT_STARTUP_STATE_INVALID",
            )?;
            policy.running.retain(|id| {
                registry
                    .accounts
                    .iter()
                    .any(|r| r.id == *id)
            });
            Ok(policy)
        })()
        .unwrap_or_else(|error| {
            // An optional recovery policy must not prevent opening the console.
            // Never infer login intent from the mere presence of saved tickets.
            events.publish(
                "system",
                json!({"code":error.code,"summary":"无法读取自动上线记录，本次不自动启动账号，请手动启动需要运行的账号"}),
            );
            Policy::default()
        });
        Self {
            policy: Mutex::new(policy),
            stop: CancellationToken::new(),
            task: Mutex::new(None),
        }
    }
}

impl Manager {
    pub(crate) fn clear_denied_startup(self: Arc<Self>, id: uuid::Uuid, task: tokio::task::Id) {
        tokio::spawn(async move {
            let _operation = self.operation.lock().await;
            let account = self.accounts.lock().await.get(&id).cloned();
            if let Some(account) = account
                && account.owns_task(task).await
                && let Err(error) = self.remember_running(id, false).await
            {
                tracing::error!(operation = "clear-denied-startup", code = error.code);
            }
        });
    }

    // All intent changes are serialized by Manager::operation. Keep this separate
    // from accounts.json so older versions can still read the account registry.
    pub(super) async fn remember_running(&self, id: uuid::Uuid, running: bool) -> Result<()> {
        let mut current = self.startup.policy.lock().await;
        if current.running.contains(&id) == running && !current.dirty {
            return Ok(());
        }
        let mut next = current.clone();
        if running {
            next.running.insert(id);
        } else {
            next.running.remove(&id);
        }
        let result = self.store.write(FILE, &serde_json::to_vec(&next).unwrap());
        if result.is_ok() || !running {
            // Even if disk is full, a stop cancels this boot's queued restore.
            // Keep the failed write dirty so a later stop retries persistence.
            next.dirty = result.is_err();
            *current = next;
        }
        result
    }

    pub(super) async fn stop_requested(&self, id: uuid::Uuid) -> Result<()> {
        let persisted = self.remember_running(id, false).await;
        // Stopping a live or queued account cannot depend on writable storage
        // or a configured signer. Still report failure to persist the intent.
        let account = self.accounts.lock().await.get(&id).cloned();
        if let Some(account) = account {
            account.stop().await?;
        }
        persisted
    }

    /// Start saved sessions requested by the user before shutdown. Call after
    /// restoring configuration and binding the management listener, once per boot.
    /// No network operation is awaited by the caller and QR login is never started.
    pub async fn restore_running(self: &Arc<Self>) {
        let mut task = self.startup.task.lock().await;
        if task.is_some() || self.startup.stop.is_cancelled() {
            return;
        }
        let ids = self.startup.policy.lock().await.running.clone();
        let manager = self.clone();
        *task = Some(tokio::spawn(async move {
            if !ids.is_empty() {
                // QR may have saved tickets just before the previous process
                // exited, without a browser polling to bind the registry yet.
                manager.snapshot().await;
            }
            let mut pending = ids.into_iter();
            let mut active = JoinSet::new();
            loop {
                while active.len() < CONCURRENCY && !manager.startup.stop.is_cancelled() {
                    let Some(id) = pending.next() else { break };
                    let owner = manager.clone();
                    active.spawn(async move { owner.restore_one(id).await });
                }
                if active.is_empty() {
                    break;
                }
                tokio::select! {
                    _ = manager.startup.stop.cancelled() => break,
                    result = active.join_next() => {
                        if result.is_some_and(|r| r.is_err()) {
                            manager.events.publish("system", json!({"code":"ACCOUNT_STARTUP_TASK_FAILED","summary":"一个账号的自动上线任务异常结束，其他账号继续恢复"}));
                        }
                    }
                }
            }
            // Only the scheduling/observation tasks are cancelled here. Account
            // owners are shut down normally by Manager::close, releasing Sign.
            active.shutdown().await;
        }));
    }

    async fn restore_one(&self, id: uuid::Uuid) {
        let result = async {
            let _op = self.operation.lock().await;
            if self.startup.stop.is_cancelled()
                || !self.startup.policy.lock().await.running.contains(&id)
            {
                return Ok(None);
            }
            let record = self.record_by_id(id).await?;
            if record.transfer_suspended {
                return Ok(None);
            }
            check(!record.pending_login, "ACCOUNT_IDENTITY_UNBOUND")?;
            let account = self.account(Some(id)).await?;
            if account.status().await.running {
                return Ok(None);
            }
            // Account::start validates tickets and device binding, including a
            // pending registry identity whose first login already saved tickets.
            account.start().await?;
            Ok::<_, Error>(Some(account))
        }
        .await;
        match result {
            Ok(Some(account)) => loop {
                tokio::select! {
                    _ = self.startup.stop.cancelled() => break,
                    _ = tokio::time::sleep(Duration::from_millis(100)) => {
                        let status = account.status().await;
                        if status.online || !status.running {
                            break;
                        }
                    }
                }
            },
            Ok(None) => {}
            Err(error) => {
                self.events.scoped(&id.to_string()).publish(
                    "system",
                    json!({"code":error.code,"summary":"账号自动上线未启动，请检查保存的登录态和签名配置后手动重试"}),
                );
            }
        }
    }

    #[cfg(test)]
    pub(super) async fn scheduler_finished(&self) -> bool {
        self.startup
            .task
            .lock()
            .await
            .as_ref()
            .is_some_and(tokio::task::JoinHandle::is_finished)
    }

    pub(super) fn is_closing(&self) -> bool {
        self.startup.stop.is_cancelled()
    }

    pub(super) async fn stop_startup(&self) {
        self.startup.stop.cancel();
        if let Some(task) = self.startup.task.lock().await.take() {
            let _ = task.await;
        }
    }
}
