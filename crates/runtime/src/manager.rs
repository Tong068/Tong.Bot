pub(crate) mod identity;
#[cfg(test)]
mod limits_tests;
#[cfg(test)]
mod login_tests;
mod startup;
#[cfg(test)]
mod startup_tests;
mod storage;
use crate::{
    Events,
    account::{Account, StartMode},
    core::{Error, Result, check},
    device::Device,
    remote::Endpoint,
    store::Store,
    transfer::{self, AccountData, Envelope},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, sync::Arc};
use tokio::sync::{Mutex, RwLock, Semaphore};
use zeroize::Zeroizing;

pub const MAX_ACCOUNTS: usize = 3000;

fn default_roster_cache() -> bool {
    true
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Record {
    pub id: uuid::Uuid,
    pub uin: String,
    pub label: String,
    #[serde(default)]
    pub profile: crate::core::profile::Profile,
    #[serde(default)]
    pub pending_login: bool,
    #[serde(default)]
    pub transfer_suspended: bool,
    #[serde(default)]
    pub packet_debug: bool,
    /// Message sender enrichment reads only the cached member roster, so a
    /// group push never waits for a QQ round trip. Opt out to allow a bounded
    /// live read when the snapshot is missing.
    #[serde(default = "default_roster_cache")]
    pub roster_cache: bool,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Registry {
    selected: Option<uuid::Uuid>,
    accounts: Vec<Record>,
}
#[derive(Default, Serialize)]
pub struct OneBotStatus {
    pub online: bool,
    pub good: bool,
    pub time: u64,
}

pub struct Manager {
    startup: startup::Startup,
    self_ref: std::sync::Weak<Self>,
    login_claims: std::sync::Mutex<identity::Claims>,
    // 只在创建进程内有效，首次受理登录后不再允许按创建回执回收。
    unstarted: std::sync::Mutex<BTreeMap<uuid::Uuid, uuid::Uuid>>,
    storage_cache: Arc<storage::Cache>,
    databases: std::sync::Mutex<BTreeMap<uuid::Uuid, crate::messages::Database>>,
    operation: Mutex<()>,
    store: Store,
    registry: Mutex<Registry>,
    accounts: Mutex<BTreeMap<uuid::Uuid, Arc<Account>>>,
    pub endpoint: RwLock<Option<Endpoint>>,
    events: Events,
    log_messages: bool,
    transfer_slot: Arc<Semaphore>,
}
impl Manager {
    pub fn open(root: &Path, events: Events, log_messages: bool) -> Result<Arc<Self>> {
        let store = Store::acquire(root)?;
        let registry: Registry = store
            .read("accounts.json")?
            .map(|b| {
                serde_json::from_slice(&b).map_err(|_| Error {
                    code: "ACCOUNT_REGISTRY_INVALID",
                })
            })
            .transpose()?
            .unwrap_or_default();
        check(registry.accounts.len() <= MAX_ACCOUNTS, "ACCOUNT_LIMIT")?;
        let mut ids = std::collections::HashSet::new();
        for r in &registry.accounts {
            valid_uin(&r.uin)?;
            valid_label(&r.label)?;
            check(ids.insert(r.id), "ACCOUNT_REGISTRY_INVALID")?;
        }
        check(
            registry.selected.is_none_or(|id| ids.contains(&id)),
            "ACCOUNT_REGISTRY_INVALID",
        )?;
        let startup = startup::Startup::load(&store, &registry, &events);
        Ok(Arc::new_cyclic(|self_ref| Self {
            self_ref: self_ref.clone(),
            login_claims: Default::default(),
            unstarted: Default::default(),
            startup,
            storage_cache: Default::default(),
            databases: Default::default(),
            operation: Mutex::new(()),
            store,
            registry: Mutex::new(registry),
            accounts: Mutex::new(BTreeMap::new()),
            endpoint: RwLock::new(None),
            events,
            log_messages,
            transfer_slot: Arc::new(Semaphore::new(1)),
        }))
    }
    pub async fn records(&self) -> Vec<Record> {
        self.registry.lock().await.accounts.clone()
    }
    pub async fn record(&self, uin: &str) -> Result<Record> {
        let matches = self
            .records()
            .await
            .into_iter()
            .filter(|r| !r.pending_login && r.uin == uin)
            .collect::<Vec<_>>();
        check(!matches.is_empty(), "ACCOUNT_NOT_FOUND")?;
        if matches.len() == 1 {
            return Ok(matches[0].clone());
        }
        let accounts = self.accounts.lock().await.clone();
        let mut online = None;
        for record in matches {
            if let Some(account) = accounts.get(&record.id)
                && account.status().await.online
            {
                check(online.is_none(), "ACCOUNT_SELECTION_REQUIRED")?;
                online = Some(record);
            }
        }
        online.ok_or(Error {
            code: "ACCOUNT_SELECTION_REQUIRED",
        })
    }
    pub async fn record_by_id(&self, id: uuid::Uuid) -> Result<Record> {
        self.registry
            .lock()
            .await
            .accounts
            .iter()
            .find(|record| record.id == id)
            .cloned()
            .ok_or(Error {
                code: "ACCOUNT_NOT_FOUND",
            })
    }
    pub fn root_for(&self, record: &Record) -> std::path::PathBuf {
        let root = self.store.root.join(record.id.to_string());
        self.databases
            .lock()
            .unwrap()
            .entry(record.id)
            .or_insert_with(|| crate::messages::Database::new(&root));
        root
    }
    /// Schedule a competing lookup in transport tests without exposing the map.
    #[cfg(feature = "test-util")]
    pub async fn hold_accounts_for_test(&self) -> impl Drop + '_ {
        self.accounts.lock().await
    }
    pub async fn onebot_status(&self, record: &Record) -> Value {
        json!(self.onebot_health(record).await)
    }
    /// Poll without cloning the device list, login profile or building JSON.
    pub async fn onebot_health(&self, record: &Record) -> OneBotStatus {
        let account = self.accounts.lock().await.get(&record.id).cloned();
        let Some(account) = account else {
            return OneBotStatus::default();
        };
        let generation = account.online_generation();
        OneBotStatus {
            online: generation.is_some(),
            good: generation.is_some_and(|g| account.generation_healthy(g)),
            time: account.uptime(),
        }
    }
    pub async fn online_generation(&self, record: &Record) -> Option<u64> {
        let account = self.accounts.lock().await.get(&record.id).cloned()?;
        account.online_generation()
    }
    pub async fn active_status(&self, record: &Record) -> Option<crate::account::Status> {
        let account = self.accounts.lock().await.get(&record.id).cloned();
        Some(account?.status().await)
    }
    pub async fn roster(
        &self,
        record: &Record,
        kind: crate::roster::Kind,
        refresh: bool,
        lookup: Option<u32>,
    ) -> Result<Arc<crate::roster::Snapshot>> {
        let account = self
            .accounts
            .lock()
            .await
            .get(&record.id)
            .cloned()
            .ok_or(Error {
                code: "ACCOUNT_OFFLINE",
            })?;
        account.roster(kind, refresh, lookup).await
    }
    pub async fn cached_roster(
        &self,
        record: &Record,
        kind: crate::roster::Kind,
        lookup: Option<u32>,
    ) -> Option<Arc<crate::roster::Snapshot>> {
        let account = self.accounts.lock().await.get(&record.id).cloned()?;
        account.cached_roster(kind, lookup).await
    }
    pub async fn online(&self, record: &Record) -> bool {
        self.active_status(record).await.is_some_and(|s| s.online)
    }
    pub async fn set_endpoint(&self, endpoint: Endpoint) -> Result<()> {
        self.configure(endpoint, || Ok(())).await
    }
    pub async fn configure(
        &self,
        endpoint: Endpoint,
        persist: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let _op = self.operation.lock().await;
        let mut ep = self.endpoint.write().await;
        for a in self.accounts.lock().await.values() {
            check(
                !a.status().await.running,
                "STOP_ACCOUNTS_BEFORE_CONNECTION_CHANGE",
            )?;
        }
        persist()?;
        self.accounts.lock().await.clear();
        *ep = Some(endpoint);
        Ok(())
    }
    pub async fn add(&self, uin: String, label: String, os_version: &str) -> Result<uuid::Uuid> {
        let _op = self.operation.lock().await;
        valid_uin(&uin)?;
        valid_label(&label)?;
        let mut registry = self.registry.lock().await;
        check(registry.accounts.len() < MAX_ACCOUNTS, "ACCOUNT_LIMIT")?;
        check(
            !registry.accounts.iter().any(|r| {
                !r.pending_login
                    && r.profile == crate::core::profile::Profile::Linux
                    && r.uin == uin
            }),
            "ACCOUNT_ALREADY_EXISTS",
        )?;
        let id = uuid::Uuid::new_v4();
        let d = Device::generate(os_version)?;
        let store = Store::acquire(&self.store.root.join(id.to_string()))?;
        store.write("device.json", &serde_json::to_vec(&d).unwrap())?;
        let record = Record {
            id,
            uin,
            label,
            profile: crate::core::profile::Profile::Linux,
            pending_login: false,
            transfer_suspended: false,
            packet_debug: false,
            roster_cache: true,
        };
        store.write("account.json", &serde_json::to_vec(&record).unwrap())?;
        let mut next = registry.clone();
        next.accounts.push(record);
        next.selected = Some(id);
        self.store
            .write("accounts.json", &serde_json::to_vec(&next).unwrap())?;
        *registry = next;
        self.events.publish(
            "accounts-changed",
            json!({"accountId":id,"code":"ACCOUNT_CREATED"}),
        );
        Ok(id)
    }
    pub async fn add_pending(
        &self,
        label: String,
        os_version: &str,
        device_name: Option<String>,
    ) -> Result<uuid::Uuid> {
        self.add_pending_profile(
            label,
            os_version,
            device_name,
            crate::core::profile::Profile::Linux,
        )
        .await
    }
    pub async fn add_pending_profile(
        &self,
        label: String,
        os_version: &str,
        device_name: Option<String>,
        profile: crate::core::profile::Profile,
    ) -> Result<uuid::Uuid> {
        self.add_pending_with_receipt(label, os_version, device_name, profile)
            .await
            .map(|(id, _)| id)
    }
    pub async fn add_pending_with_receipt(
        &self,
        label: String,
        os_version: &str,
        device_name: Option<String>,
        profile: crate::core::profile::Profile,
    ) -> Result<(uuid::Uuid, uuid::Uuid)> {
        let _op = self.operation.lock().await;
        valid_label(&label)?;
        let mut registry = self.registry.lock().await;
        check(registry.accounts.len() < MAX_ACCOUNTS, "ACCOUNT_LIMIT")?;
        let id = uuid::Uuid::new_v4();
        let mut device = Device::generate_profile(profile, os_version)?;
        if let Some(name) = device_name {
            check(
                !name.is_empty()
                    && name.len() <= 64
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
                "DEVICE_NAME_INVALID",
            )?;
            device.device_name = name;
            device.validate()?;
        }
        let placeholder = (900_000_000u32
            + (u32::from_le_bytes(id.as_bytes()[..4].try_into().unwrap()) % 99_999_999))
            .to_string();
        let store = Store::acquire(&self.store.root.join(id.to_string()))?;
        store.write("device.json", &serde_json::to_vec(&device).unwrap())?;
        let record = Record {
            id,
            uin: placeholder,
            label,
            profile,
            pending_login: true,
            transfer_suspended: false,
            packet_debug: false,
            roster_cache: true,
        };
        store.write("account.json", &serde_json::to_vec(&record).unwrap())?;
        let mut next = registry.clone();
        next.accounts.push(record);
        next.selected = Some(id);
        self.store
            .write("accounts.json", &serde_json::to_vec(&next).unwrap())?;
        *registry = next;
        self.events.publish(
            "accounts-changed",
            json!({"accountId":id,"code":"ACCOUNT_CREATED"}),
        );
        let receipt = uuid::Uuid::new_v4();
        self.unstarted.lock().unwrap().insert(id, receipt);
        Ok((id, receipt))
    }
    pub async fn select(&self, id: uuid::Uuid) -> Result<()> {
        let _op = self.operation.lock().await;
        let mut r = self.registry.lock().await;
        check(r.accounts.iter().any(|a| a.id == id), "ACCOUNT_NOT_FOUND")?;
        let mut next = r.clone();
        next.selected = Some(id);
        self.store
            .write("accounts.json", &serde_json::to_vec(&next).unwrap())?;
        *r = next;
        self.events.publish(
            "accounts-changed",
            json!({"accountId":id,"code":"ACCOUNT_SELECTED"}),
        );
        Ok(())
    }
    pub async fn rename(&self, id: uuid::Uuid, label: String) -> Result<()> {
        valid_label(&label)?;
        let _op = self.operation.lock().await;
        let mut registry = self.registry.lock().await;
        let mut next = registry.clone();
        let record = next.accounts.iter_mut().find(|r| r.id == id).ok_or(Error {
            code: "ACCOUNT_NOT_FOUND",
        })?;
        record.label = label;
        self.store
            .write("accounts.json", &serde_json::to_vec(&next).unwrap())?;
        *registry = next;
        self.events.publish(
            "accounts-changed",
            json!({"accountId":id,"code":"ACCOUNT_RENAMED"}),
        );
        Ok(())
    }
    /// Change only this account's packet capture; the QQ connection stays running.
    pub async fn set_packet_debug(self: &Arc<Self>, id: uuid::Uuid, enabled: bool) -> Result<()> {
        let manager = self.clone();
        // Finish the live/persisted switch together even if the HTTP caller leaves.
        tokio::spawn(async move { manager.set_packet_debug_inner(id, enabled).await })
            .await
            .map_err(|_| Error {
                code: "PACKET_DEBUG_WRITER",
            })?
    }
    async fn set_packet_debug_inner(&self, id: uuid::Uuid, enabled: bool) -> Result<()> {
        let _op = self.operation.lock().await;
        check(!self.is_closing(), "SERVICE_STOPPING")?;
        let mut registry = self.registry.lock().await;
        let mut next = registry.clone();
        let record = next.accounts.iter_mut().find(|r| r.id == id).ok_or(Error {
            code: "ACCOUNT_NOT_FOUND",
        })?;
        let previous = record.packet_debug;
        let account = self.accounts.lock().await.get(&id).cloned();
        let recorder = account
            .as_ref()
            .map(|a| a.packet_debug())
            .unwrap_or_else(|| {
                crate::packet_debug::Recorder::new(self.store.root.join(id.to_string()))
            });
        let target = recorder.clone();
        let live = account.is_some();
        let applied = tokio::task::spawn_blocking(move || {
            let result = target.set_enabled(enabled);
            if !live {
                target.close();
            }
            result
        })
        .await
        .map_err(|_| Error {
            code: "PACKET_DEBUG_IO",
        })?;
        if let Err(error) = applied {
            let _ = tokio::task::spawn_blocking(move || {
                let _ = recorder.set_enabled(previous);
                if !live {
                    recorder.close();
                }
            })
            .await;
            return Err(error);
        }
        record.packet_debug = enabled;
        if let Err(error) = self
            .store
            .write("accounts.json", &serde_json::to_vec(&next).unwrap())
        {
            let _ = tokio::task::spawn_blocking(move || {
                let _ = recorder.set_enabled(previous);
                if !live {
                    recorder.close();
                }
            })
            .await;
            return Err(error);
        }
        *registry = next;
        self.events.publish(
            "accounts-changed",
            json!({"accountId":id,"code":"ACCOUNT_PACKET_DEBUG_UPDATED","packetDebug":enabled}),
        );
        Ok(())
    }
    /// Choose whether message sender enrichment may read the member roster
    /// live. The setting applies to the running connection without a restart.
    pub async fn set_roster_cache(&self, id: uuid::Uuid, enabled: bool) -> Result<()> {
        let _op = self.operation.lock().await;
        check(!self.is_closing(), "SERVICE_STOPPING")?;
        let mut registry = self.registry.lock().await;
        let mut next = registry.clone();
        let record = next.accounts.iter_mut().find(|r| r.id == id).ok_or(Error {
            code: "ACCOUNT_NOT_FOUND",
        })?;
        record.roster_cache = enabled;
        self.store
            .write("accounts.json", &serde_json::to_vec(&next).unwrap())?;
        if let Some(account) = self.accounts.lock().await.get(&id) {
            account.set_roster_cache(enabled);
        }
        *registry = next;
        self.events.publish(
            "accounts-changed",
            json!({"accountId":id,"code":"ACCOUNT_ROSTER_CACHE_UPDATED","rosterCache":enabled}),
        );
        Ok(())
    }
    pub async fn set_device_name(&self, id: uuid::Uuid, name: String) -> Result<()> {
        check(
            !name.is_empty()
                && name.len() <= 64
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
            "DEVICE_NAME_INVALID",
        )?;
        let _op = self.operation.lock().await;
        let record = self.record_by_id(id).await?;
        let account = self.accounts.lock().await.get(&id).cloned();
        let running = match account {
            Some(account) => account.status().await.running,
            None => false,
        };
        check(!running, "DEVICE_BOUND_REQUIRES_NEW_LOGIN_INSTANCE")?;
        check(
            record.pending_login,
            "DEVICE_BOUND_REQUIRES_NEW_LOGIN_INSTANCE",
        )?;
        let store = Store::acquire(&self.store.root.join(id.to_string()))?;
        let mut device: Device =
            serde_json::from_slice(&store.read("device.json")?.ok_or(Error {
                code: "ACCOUNT_DEVICE_MISSING",
            })?)
            .map_err(|_| Error {
                code: "DEVICE_STATE_INVALID",
            })?;
        device.device_name = name;
        device.validate()?;
        store.write("device.json", &serde_json::to_vec(&device).unwrap())?;
        Ok(())
    }
    pub async fn logout(&self, id: uuid::Uuid) -> Result<()> {
        let _op = self.operation.lock().await;
        self.record_by_id(id).await?;
        self.stop_requested(id).await?;
        let store = Store::acquire(&self.store.root.join(id.to_string()))?;
        crate::store::remove_private(&store.root, "session-state.json")?;
        self.events.publish(
            "accounts-changed",
            json!({"accountId":id,"code":"ACCOUNT_LOGGED_OUT"}),
        );
        Ok(())
    }
    pub async fn delete(&self, id: uuid::Uuid) -> Result<()> {
        self.delete_guarded(id, None).await
    }
    pub async fn delete_guarded(&self, id: uuid::Uuid, attempt: Option<uuid::Uuid>) -> Result<()> {
        let _op = self.operation.lock().await;
        let record = self.record_by_id(id).await?;
        let root = self.store.root.join(id.to_string());
        if let Some(attempt) = attempt {
            // 插件只能自动回收尚未绑定且没有票据的临时实例。
            check(
                record.pending_login
                    && !record.transfer_suspended
                    && crate::store::read_private(&root, "session-state.json")?.is_none(),
                "LOGIN_ATTEMPT_CHANGED",
            )?;
            let unstarted = self.unstarted.lock().unwrap().get(&id) == Some(&attempt);
            if unstarted {
                check(
                    self.active_status(&record)
                        .await
                        .is_none_or(|status| !status.running && status.login_attempt_id.is_none()),
                    "LOGIN_ATTEMPT_CHANGED",
                )?;
            } else {
                self.cancel_attempt_locked(id, attempt).await?;
            }
        } else {
            self.stop_requested(id).await?;
        }
        let mut registry = self.registry.lock().await;
        let store = Store::acquire(&root)?;
        if attempt.is_some() {
            check(
                registry
                    .accounts
                    .iter()
                    .any(|r| r.id == id && r.pending_login && !r.transfer_suspended)
                    && store.read("session-state.json")?.is_none(),
                "LOGIN_ATTEMPT_CHANGED",
            )?;
        }
        // Store::acquire rejects redirected paths; constrain recursive deletion to
        // this UUID's direct child directory, never the registry or another account.
        check(
            store.root == root && root.parent() == Some(self.store.root.as_path()),
            "STATE_SYMLINK",
        )?;
        self.accounts.lock().await.remove(&id);
        if let Some(database) = self.databases.lock().unwrap().remove(&id) {
            database.close_idle();
        }
        drop(store); // Release the Windows file handle before removing the directory.
        std::fs::remove_dir_all(&root).map_err(|_| Error { code: "STATE_IO" })?;
        let mut next = registry.clone();
        next.accounts.retain(|record| record.id != id);
        if next.selected == Some(id) {
            next.selected = next.accounts.first().map(|record| record.id);
        }
        self.store
            .write("accounts.json", &serde_json::to_vec(&next).unwrap())?;
        *registry = next;
        self.unstarted.lock().unwrap().remove(&id);
        self.accounts.lock().await.remove(&id);
        self.events.publish(
            "accounts-changed",
            json!({"accountId":id,"code":"ACCOUNT_DELETED"}),
        );
        Ok(())
    }
    pub async fn account(&self, id: Option<uuid::Uuid>) -> Result<Arc<Account>> {
        let ep = self.endpoint.read().await;
        let r = self.registry.lock().await;
        let id = id.or(r.selected).ok_or(Error {
            code: "ACCOUNT_NOT_SELECTED",
        })?;
        let record = r.accounts.iter().find(|a| a.id == id).ok_or(Error {
            code: "ACCOUNT_NOT_FOUND",
        })?;
        let bytes =
            crate::store::read_private(&self.root_for(record), "device.json")?.ok_or(Error {
                code: "ACCOUNT_DEVICE_MISSING",
            })?;
        let device: Device = serde_json::from_slice(&bytes).map_err(|_| Error {
            code: "DEVICE_STATE_INVALID",
        })?;
        device.validate()?;
        check(
            device.profile == record.profile.id(),
            "DEVICE_PROFILE_MISMATCH",
        )?;
        let mut accounts = self.accounts.lock().await;
        if let Some(a) = accounts.get(&id) {
            return Ok(a.clone());
        }
        let endpoint = ep.clone().ok_or(Error {
            code: "CONNECTION_NOT_CONFIGURED",
        })?;
        endpoint.use_presence_store(&self.store);
        let a = if record.pending_login {
            Account::with_remote_pending(
                self.store.root.join(id.to_string()),
                self.events.scoped(&id.to_string()),
                self.log_messages,
                endpoint,
            )
        } else {
            Account::with_remote(
                self.store.root.join(id.to_string()),
                self.events.scoped(&id.to_string()),
                self.log_messages,
                endpoint,
                record.uin.clone(),
            )
        };
        let a = Account::for_profile(a, record.profile);
        let a = Account::with_manager(a, self.self_ref.clone(), id);
        a.set_roster_cache(record.roster_cache);
        if record.packet_debug {
            let recorder = a.packet_debug();
            // Capture errors are exposed separately and must not take QQ offline.
            let _ = tokio::task::spawn_blocking(move || recorder.set_enabled(true)).await;
        }
        a.set_log_identity(
            if record.pending_login {
                ""
            } else {
                &record.uin
            },
            &record.label,
        );
        accounts.insert(id, a.clone());
        Ok(a)
    }
    pub async fn start(&self, id: Option<uuid::Uuid>, qr: bool) -> Result<()> {
        self.start_mode(
            id,
            if qr {
                StartMode::Qr
            } else {
                StartMode::Restore
            },
        )
        .await
        .map(drop)
    }
    /// Renew this instance's tickets with an explicit scan, preserving its owner and device.
    pub async fn renew_qr(&self, id: uuid::Uuid) -> Result<()> {
        self.start_mode(Some(id), StartMode::RenewQr(None))
            .await
            .map(drop)
    }
    pub async fn start_tracked(&self, id: uuid::Uuid, scan: bool) -> Result<uuid::Uuid> {
        self.start_mode(
            Some(id),
            if scan {
                StartMode::RenewQr(None)
            } else {
                StartMode::Restore
            },
        )
        .await
    }
    pub async fn start_qr_for(&self, id: uuid::Uuid, uin: String) -> Result<uuid::Uuid> {
        valid_uin(&uin)?;
        self.start_mode(Some(id), StartMode::RenewQr(Some(uin)))
            .await
    }
    pub async fn login_password(
        &self,
        id: uuid::Uuid,
        uin: &str,
        password: Zeroizing<String>,
    ) -> Result<()> {
        self.login_password_tracked(id, uin, password)
            .await
            .map(drop)
    }
    pub async fn login_password_tracked(
        &self,
        id: uuid::Uuid,
        uin: &str,
        password: Zeroizing<String>,
    ) -> Result<uuid::Uuid> {
        valid_uin(uin)?;
        check(
            !password.is_empty() && password.len() <= 256 && !password.contains('\0'),
            "LOGIN_PASSWORD_REQUIRED",
        )?;
        let credentials = crate::login::Credentials {
            uin: uin.parse().unwrap(),
            password,
        };
        self.start_mode(Some(id), StartMode::Password(credentials))
            .await
    }
    pub(crate) async fn start_mode(
        &self,
        id: Option<uuid::Uuid>,
        mode: StartMode,
    ) -> Result<uuid::Uuid> {
        let _op = self.operation.lock().await;
        check(!self.is_closing(), "SERVICE_STOPPING")?;
        let id = {
            let r = self.registry.lock().await;
            let id = id.or(r.selected).ok_or(Error {
                code: "ACCOUNT_NOT_SELECTED",
            })?;
            let record = r.accounts.iter().find(|v| v.id == id).ok_or(Error {
                code: "ACCOUNT_NOT_FOUND",
            })?;
            check(!record.transfer_suspended, "ACCOUNT_TRANSFER_SUSPENDED")?;
            id
        };
        let a = self.account(Some(id)).await?;
        let mode = match mode {
            StartMode::Qr if self.record_by_id(id).await?.pending_login => StartMode::RenewQr(None),
            other => other,
        };
        let attempt = a.start_locked(mode, false).await?;
        self.unstarted.lock().unwrap().remove(&id);
        if let Err(error) = self.remember_running(id, true).await {
            // Do not leave an accepted but unrecorded account running.
            if let Err(stop_error) = a.stop().await {
                tracing::error!(operation = "account-startup", code = stop_error.code);
            }
            return Err(error);
        }
        Ok(attempt)
    }
    pub async fn cancel_attempt(&self, id: uuid::Uuid, attempt: uuid::Uuid) -> Result<()> {
        let _op = self.operation.lock().await;
        self.record_by_id(id).await?;
        self.cancel_attempt_locked(id, attempt).await
    }
    async fn cancel_attempt_locked(&self, id: uuid::Uuid, attempt: uuid::Uuid) -> Result<()> {
        // 在与启动相同的操作锁内核对，过期请求不得影响后继任务或其自动恢复记录。
        let account = self.accounts.lock().await.get(&id).cloned().ok_or(Error {
            code: "LOGIN_ATTEMPT_CHANGED",
        })?;
        check(
            account.status().await.login_attempt_id == Some(attempt),
            "LOGIN_ATTEMPT_CHANGED",
        )?;
        account.stop_if_offline().await?;
        self.remember_running(id, false).await
    }
    pub async fn stop(&self, id: Option<uuid::Uuid>) -> Result<()> {
        let _op = self.operation.lock().await;
        let id = id.or(self.registry.lock().await.selected).ok_or(Error {
            code: "ACCOUNT_NOT_SELECTED",
        })?;
        self.record_by_id(id).await?;
        self.stop_requested(id).await
    }
    pub async fn export(
        &self,
        id: uuid::Uuid,
        password: Zeroizing<String>,
        confirm_stop: bool,
    ) -> Result<Envelope> {
        transfer::valid_password(&password)?;
        check(confirm_stop, "TRANSFER_STOP_CONFIRMATION_REQUIRED")?;
        let _slot = self
            .transfer_slot
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error {
                code: "TRANSFER_BUSY",
            })?;
        let _op = self.operation.lock().await;
        let mut registry = self.registry.lock().await;
        let record = registry.accounts.iter().find(|v| v.id == id).ok_or(Error {
            code: "ACCOUNT_NOT_FOUND",
        })?;
        let root = self.store.root.join(id.to_string());
        // Validate saved state before interrupting a running account.
        let read = |name| {
            crate::store::read_private(&root, name)?.ok_or(Error {
                code: "ACCOUNT_SESSION_MISSING",
            })
        };
        let mut data = AccountData {
            format: transfer::FORMAT.into(),
            transfer_id: uuid::Uuid::new_v4().to_string(),
            exported_at: crate::core::clock_micros()? / 1000,
            source_stopped: true,
            uin: record.uin.clone(),
            label: record.label.clone(),
            device_json: String::from_utf8(read("device.json")?).map_err(|_| Error {
                code: "DEVICE_STATE_INVALID",
            })?,
            session_json: String::from_utf8(read("session-state.json")?).map_err(|_| Error {
                code: "SESSION_STATE_FORMAT",
            })?,
        };
        data.validate()?;
        self.stop_requested(id).await?;
        let store = Store::acquire(&root)?;
        // Take the final snapshot only after the owner released its lock.
        data.device_json = String::from_utf8(store.read("device.json")?.ok_or(Error {
            code: "ACCOUNT_DEVICE_MISSING",
        })?)
        .map_err(|_| Error {
            code: "DEVICE_STATE_INVALID",
        })?;
        data.session_json = String::from_utf8(store.read("session-state.json")?.ok_or(Error {
            code: "ACCOUNT_SESSION_MISSING",
        })?)
        .map_err(|_| Error {
            code: "SESSION_STATE_FORMAT",
        })?;
        let encrypted = tokio::task::spawn_blocking(move || transfer::encrypt(&data, &password))
            .await
            .map_err(|_| Error {
                code: "TRANSFER_TASK_FAILED",
            })??;
        let mut next = registry.clone();
        let record = next.accounts.iter_mut().find(|v| v.id == id).unwrap();
        record.transfer_suspended = true;
        store.write("account.json", &serde_json::to_vec(record).unwrap())?;
        self.store
            .write("accounts.json", &serde_json::to_vec(&next).unwrap())?;
        *registry = next;
        self.events.publish(
            "accounts-changed",
            json!({"accountId":id,"code":"ACCOUNT_EXPORTED","sourceStopped":true}),
        );
        Ok(encrypted)
    }
    pub async fn import(
        &self,
        envelope: Envelope,
        password: Zeroizing<String>,
        confirm_stopped: bool,
    ) -> Result<uuid::Uuid> {
        check(confirm_stopped, "TRANSFER_OWNER_CONFIRMATION_REQUIRED")?;
        let _slot = self
            .transfer_slot
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error {
                code: "TRANSFER_BUSY",
            })?;
        let data = tokio::task::spawn_blocking(move || transfer::decrypt(&envelope, &password))
            .await
            .map_err(|_| Error {
                code: "TRANSFER_TASK_FAILED",
            })??;
        let device = data.validate()?;
        let _op = self.operation.lock().await;
        let mut registry = self.registry.lock().await;
        check(registry.accounts.len() < MAX_ACCOUNTS, "ACCOUNT_LIMIT")?;
        check(
            !registry
                .accounts
                .iter()
                .any(|r| !r.pending_login && r.profile.id() == device.profile && r.uin == data.uin),
            "ACCOUNT_ALREADY_EXISTS",
        )?;
        for r in &registry.accounts {
            let bytes =
                crate::store::read_private(&self.store.root.join(r.id.to_string()), "device.json")?
                    .ok_or(Error {
                        code: "ACCOUNT_DEVICE_MISSING",
                    })?;
            let d: Device = serde_json::from_slice(&bytes).map_err(|_| Error {
                code: "DEVICE_STATE_INVALID",
            })?;
            d.validate()?;
            check(
                d.device_id != device.device_id,
                "ACCOUNT_DEVICE_ALREADY_EXISTS",
            )?;
        }
        let id = uuid::Uuid::new_v4();
        let store = Store::acquire(&self.store.root.join(id.to_string()))?;
        let record = Record {
            id,
            uin: data.uin.clone(),
            label: data.label.clone(),
            profile: crate::core::profile::Profile::parse(&device.profile)?,
            pending_login: false,
            transfer_suspended: false,
            packet_debug: false,
            roster_cache: true,
        };
        store.write("device.json", data.device_json.as_bytes())?;
        store.write("session-state.json", data.session_json.as_bytes())?;
        store.write("account.json", &serde_json::to_vec(&record).unwrap())?;
        let mut next = registry.clone();
        next.accounts.push(record);
        next.selected = Some(id);
        // Registry publication is the commit point. Import never starts QQ I/O.
        self.store
            .write("accounts.json", &serde_json::to_vec(&next).unwrap())?;
        *registry = next;
        self.events.publish(
            "accounts-changed",
            json!({"accountId":id,"code":"ACCOUNT_IMPORTED","started":false}),
        );
        Ok(id)
    }
    pub async fn preview_import(
        &self,
        envelope: Envelope,
        password: Zeroizing<String>,
    ) -> Result<Value> {
        use sha2::{Digest, Sha256};
        let slot = self
            .transfer_slot
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error {
                code: "TRANSFER_BUSY",
            })?;
        let data = tokio::task::spawn_blocking(move || {
            let _slot = slot;
            transfer::decrypt(&envelope, &password)
        })
        .await
        .map_err(|_| Error {
            code: "TRANSFER_TASK_FAILED",
        })??;
        let device = data.validate()?;
        let registry = self.registry.lock().await;
        let existing = registry
            .accounts
            .iter()
            .find(|r| !r.pending_login && r.profile.id() == device.profile && r.uin == data.uin)
            .map(|r| r.id);
        let fingerprint = hex::encode(Sha256::digest(device.device_id.as_bytes()));
        Ok(
            json!({"uinMasked":format!("{}***{}",&data.uin[..2],&data.uin[data.uin.len()-2..]),"label":data.label,"exportedAt":data.exported_at,"device":{"profile":device.profile,"name":device.device_name,"fingerprint":&fingerprint[..12],"protocolOs":device.protocol_os,"osVersion":device.os_version},"hasSession":true,"existingAccountId":existing}),
        )
    }
    pub async fn resume_local(&self, id: uuid::Uuid, confirm_stopped: bool) -> Result<()> {
        check(confirm_stopped, "TRANSFER_OWNER_CONFIRMATION_REQUIRED")?;
        let _op = self.operation.lock().await;
        let mut registry = self.registry.lock().await;
        let mut next = registry.clone();
        let record = next.accounts.iter_mut().find(|v| v.id == id).ok_or(Error {
            code: "ACCOUNT_NOT_FOUND",
        })?;
        self.remember_running(id, false).await?;
        let store = Store::acquire(&self.store.root.join(id.to_string()))?;
        record.transfer_suspended = false;
        store.write("account.json", &serde_json::to_vec(record).unwrap())?;
        self.store
            .write("accounts.json", &serde_json::to_vec(&next).unwrap())?;
        *registry = next;
        self.events.publish(
            "accounts-changed",
            json!({"accountId":id,"code":"ACCOUNT_LOCAL_RESUMED","started":false}),
        );
        Ok(())
    }
    pub async fn snapshot(&self) -> Value {
        let mut registry = self.registry.lock().await;
        let records = registry.accounts.clone();
        let cache = self.storage_cache.clone();
        let root = self.store.root.clone();
        let views = tokio::task::spawn_blocking(move || cache.load(root, &records))
            .await
            .unwrap_or_default();
        let mut next = registry.clone();
        let mut bound = Vec::new();
        for (index, record) in registry.accounts.iter().enumerate() {
            if !record.pending_login {
                continue;
            }
            if let Some(uin) = views
                .get(&record.id)
                .filter(|view| view.session_verified)
                .and_then(|view| view.session_uin.as_ref())
            {
                next.accounts[index].uin = uin.clone();
                next.accounts[index].pending_login = false;
                bound.push(index);
            }
        }
        if !bound.is_empty() {
            if let Err(error) = self
                .store
                .write("accounts.json", &serde_json::to_vec(&next).unwrap())
            {
                tracing::error!(operation = "account-identity", code = error.code);
            } else {
                *registry = next;
                for index in bound {
                    self.events.publish("accounts-changed",json!({"accountId":registry.accounts[index].id,"code":"ACCOUNT_IDENTITY_BOUND"}));
                }
            }
        }
        let selected_id = registry.selected;
        let records = registry.accounts.clone();
        drop(registry);
        // Never hold the map lock while awaiting an individual account.
        let accounts = self.accounts.lock().await.clone();
        let mut rows = Vec::with_capacity(records.len());
        let mut selected = crate::account::Status::default();
        for r in &records {
            let status = match accounts.get(&r.id) {
                Some(a) => a.status().await,
                None => crate::account::Status::default(),
            };
            if Some(r.id) == selected_id {
                selected = status.clone();
            }
            let mask = if r.pending_login {
                String::new()
            } else if r.uin.len() > 4 {
                format!("{}***{}", &r.uin[..2], &r.uin[r.uin.len() - 2..])
            } else {
                r.uin.clone()
            };
            let view = views.get(&r.id);
            let has_session = view.is_some_and(|v| v.session_uin.is_some());
            let storage_code = view.map_or(Some("STATE_IO"), |v| v.code);
            let device = view.map_or(Value::Null, |v| v.device.clone());
            let packet_debug_status = accounts.get(&r.id).map(|a| a.packet_debug().status()).unwrap_or_else(|| json!({
                "enabled":r.packet_debug,"recording":false,"error":null,"packets":0,"bytes":0,"pendingPackets":0,"failedPackets":0,
                "directory":self.store.root.join(r.id.to_string()).join("packet-debug")
            }));
            rows.push(json!({"profile":r.profile,"id":r.id,"label":r.label,"uin":if r.pending_login{Value::Null}else{json!(r.uin)},"nickname":status.login_nickname,"uinMasked":mask,"pendingLogin":r.pending_login,"status":status,"hasSession":has_session,"lastLoginAt":view.and_then(|v| v.last_login_at),"device":device,"storageCode":storage_code,"transferSuspended":r.transfer_suspended,"packetDebug":r.packet_debug,"packetDebugStatus":packet_debug_status,"rosterCache":r.roster_cache}));
        }
        json!({"client":selected,"accounts":rows,"selectedAccountId":selected_id,"ownerRole":"client","qqConnectionRole":"client"})
    }
    pub async fn close(&self) -> Result<()> {
        self.stop_startup().await;
        let _op = self.operation.lock().await;
        let accounts = self
            .accounts
            .lock()
            .await
            .values()
            .cloned()
            .collect::<Vec<_>>();
        let mut first = None;
        for a in accounts {
            if let Err(e) = a.stop().await {
                first.get_or_insert(e);
            }
        }
        self.accounts.lock().await.clear();
        self.endpoint.write().await.take();
        for database in self.databases.lock().unwrap().values() {
            database.close_idle();
        }
        self.store.release();
        first.map_or(Ok(()), Err)
    }
}
pub(crate) fn valid_uin(uin: &str) -> Result<()> {
    check(
        uin.len() >= 4
            && uin
                .parse::<u32>()
                .is_ok_and(|n| n > 0 && n.to_string() == uin),
        "ACCOUNT_UIN_INVALID",
    )
}
pub(crate) fn valid_label(label: &str) -> Result<()> {
    check(
        label.len() <= 128 && !label.chars().any(char::is_control),
        "ACCOUNT_LABEL_INVALID",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_accounts_default_to_cache_first_sender_resolution() {
        let record: Record = serde_json::from_value(json!({
            "id": uuid::Uuid::nil(),
            "uin": "12345678",
            "label": "legacy"
        }))
        .unwrap();
        assert!(record.roster_cache);
    }
    #[tokio::test]
    async fn roster_cache_switch_is_account_scoped_and_persisted() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(".private/accounts");
        let manager = Manager::open(&root, Events::new(), false).unwrap();
        let first = manager
            .add("12345678".into(), "cache-off".into(), "test-kernel")
            .await
            .unwrap();
        let second = manager
            .add("12345679".into(), "cache-on".into(), "test-kernel")
            .await
            .unwrap();
        assert!(manager.record_by_id(first).await.unwrap().roster_cache);
        manager.set_roster_cache(first, false).await.unwrap();
        assert!(!manager.record_by_id(first).await.unwrap().roster_cache);
        assert!(manager.record_by_id(second).await.unwrap().roster_cache);
        let rows = manager.snapshot().await["accounts"]
            .as_array()
            .unwrap()
            .clone();
        let row = rows
            .iter()
            .find(|row| row["id"] == first.to_string())
            .unwrap();
        assert_eq!(row["rosterCache"], false);
        drop(manager);
        let manager = Manager::open(&root, Events::new(), false).unwrap();
        assert!(!manager.record_by_id(first).await.unwrap().roster_cache);
    }
    #[tokio::test]
    async fn deletion_removes_local_data_without_signing_and_preserves_other_accounts() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(".private/accounts");
        let events = Events::new();
        let manager = Manager::open(&root, events.clone(), false).unwrap();
        let keep = manager
            .add_pending("keep".into(), "test-kernel", None)
            .await
            .unwrap();
        let remove = manager
            .add_pending("remove".into(), "test-kernel", None)
            .await
            .unwrap();
        let path = manager.root_for(&manager.record_by_id(remove).await.unwrap());
        let held = Store::acquire(&path).unwrap();
        held.write("session-state.json", b"private tickets")
            .unwrap();
        held.write("qrcode.png", b"private qr").unwrap();
        assert_eq!(
            manager.delete(remove).await.unwrap_err().code,
            "SESSION_STORE_BUSY"
        );
        assert_eq!(manager.records().await.len(), 2);
        drop(held);
        let mut changes = events.subscribe();
        manager.delete(remove).await.unwrap();
        assert!(!path.exists());
        assert!(root.join(keep.to_string()).join("device.json").is_file());
        assert_eq!(
            manager.snapshot().await["selectedAccountId"],
            keep.to_string()
        );
        assert_eq!(changes.try_recv().unwrap().data["code"], "ACCOUNT_DELETED");
        drop(manager);
        let manager = Manager::open(&root, Events::new(), false).unwrap();
        assert_eq!(manager.records().await.len(), 1);
        assert_eq!(
            manager.delete(remove).await.unwrap_err().code,
            "ACCOUNT_NOT_FOUND"
        );
        manager.delete(keep).await.unwrap();
        assert!(manager.snapshot().await["selectedAccountId"].is_null());
        assert!(manager.records().await.is_empty());
    }
    #[tokio::test]
    async fn transfer_preserves_device_tickets_suspension_and_offline_import() {
        let t = tempfile::tempdir().unwrap();
        let events = Events::new();
        let source =
            Manager::open(&t.path().join(".private/source"), events.clone(), false).unwrap();
        let target =
            Manager::open(&t.path().join(".private/target"), Events::new(), false).unwrap();
        let data = transfer::fixture();
        let bundle = transfer::encrypt(&data, "synthetic password").unwrap();
        let password = || Zeroizing::new("synthetic password".to_string());
        assert_eq!(
            source
                .import(bundle.clone(), password(), false)
                .await
                .err()
                .unwrap()
                .code,
            "TRANSFER_OWNER_CONFIRMATION_REQUIRED"
        );
        let id = source
            .import(bundle.clone(), password(), true)
            .await
            .unwrap();
        assert!(
            !source.snapshot().await["client"]["running"]
                .as_bool()
                .unwrap()
        );
        assert!(source.accounts.lock().await.is_empty());
        assert_eq!(
            source
                .import(bundle, password(), true)
                .await
                .err()
                .unwrap()
                .code,
            "ACCOUNT_ALREADY_EXISTS"
        );
        let path = source.store.root.join(id.to_string());
        let held = Store::acquire(&path).unwrap();
        assert_eq!(
            source
                .export(id, password(), true)
                .await
                .err()
                .unwrap()
                .code,
            "SESSION_STORE_BUSY"
        );
        drop(held);
        assert_eq!(
            source
                .export(id, password(), false)
                .await
                .err()
                .unwrap()
                .code,
            "TRANSFER_STOP_CONFIRMATION_REQUIRED"
        );
        let exported = source.export(id, password(), true).await.unwrap();
        assert_eq!(
            source.start(Some(id), false).await.err().unwrap().code,
            "ACCOUNT_TRANSFER_SUSPENDED"
        );
        assert!(!path.join("owner.lock").exists());
        let preview = target
            .preview_import(exported.clone(), password())
            .await
            .unwrap();
        assert_eq!(preview["uinMasked"], "12***78");
        let other = target.import(exported, password(), true).await.unwrap();
        assert_ne!(id, other);
        let dest = target.store.root.join(other.to_string());
        assert_eq!(
            std::fs::read(dest.join("device.json")).unwrap(),
            data.device_json.as_bytes()
        );
        assert_eq!(
            std::fs::read(dest.join("session-state.json")).unwrap(),
            data.session_json.as_bytes()
        );
        assert!(target.accounts.lock().await.is_empty());
        assert!(
            target.snapshot().await["accounts"][0]["hasSession"]
                .as_bool()
                .unwrap()
        );
        assert!(
            !target.snapshot().await["client"]["running"]
                .as_bool()
                .unwrap()
        );
        let public = serde_json::to_string(&events.recent()).unwrap();
        assert!(!public.contains("synthetic password"));
        assert!(!public.contains("12345678"));
        assert!(!public.contains("deviceJson"));
        let source_root = source.store.root.clone();
        drop(source);
        let source = Manager::open(&source_root, Events::new(), false).unwrap();
        assert!(
            source.snapshot().await["accounts"][0]["transferSuspended"]
                .as_bool()
                .unwrap()
        );
        assert_eq!(
            source.resume_local(id, false).await.err().unwrap().code,
            "TRANSFER_OWNER_CONFIRMATION_REQUIRED"
        );
        source.resume_local(id, true).await.unwrap();
        assert!(
            !source.snapshot().await["accounts"][0]["transferSuspended"]
                .as_bool()
                .unwrap()
        );
        assert!(
            !source.snapshot().await["client"]["running"]
                .as_bool()
                .unwrap()
        );
    }
    #[tokio::test]
    async fn corrupt_import_and_missing_session_leave_registry_unchanged() {
        let t = tempfile::tempdir().unwrap();
        let manager =
            Manager::open(&t.path().join(".private/accounts"), Events::new(), false).unwrap();
        let data = transfer::fixture();
        let bundle = transfer::encrypt(&data, "synthetic password").unwrap();
        let before = manager.snapshot().await;
        assert_eq!(
            manager
                .import(bundle, Zeroizing::new("wrong password".into()), true)
                .await
                .err()
                .unwrap()
                .code,
            "TRANSFER_AUTHENTICATION_FAILED"
        );
        assert_eq!(manager.snapshot().await, before);
        let id = manager
            .add("12345679".into(), "empty".into(), "synthetic-kernel")
            .await
            .unwrap();
        assert_eq!(
            manager
                .export(id, Zeroizing::new("synthetic password".into()), true)
                .await
                .err()
                .unwrap()
                .code,
            "ACCOUNT_SESSION_MISSING"
        );
        assert!(
            !manager.snapshot().await["accounts"][0]["transferSuspended"]
                .as_bool()
                .unwrap()
        );
    }
    #[tokio::test]
    async fn registry_is_unique_persistent_and_events_are_scoped() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join(".private/accounts");
        let events = Events::new();
        let m = Manager::open(&root, events.clone(), true).unwrap();
        assert!(Manager::open(&root, events.clone(), true).is_err());
        let a = m
            .add("12345678".into(), "one".into(), "synthetic-kernel")
            .await
            .unwrap();
        let b = m
            .add("12345679".into(), "two".into(), "synthetic-kernel")
            .await
            .unwrap();
        assert_eq!(
            m.add("12345678".into(), "duplicate".into(), "synthetic-kernel")
                .await
                .unwrap_err()
                .code,
            "ACCOUNT_ALREADY_EXISTS"
        );
        m.select(a).await.unwrap();
        events
            .scoped(&a.to_string())
            .publish("message", json!({"completeText":false}));
        events
            .scoped(&b.to_string())
            .publish("message", json!({"completeText":true}));
        let recent = events.recent();
        assert_eq!(recent[recent.len() - 2].data["accountId"], a.to_string());
        assert_eq!(recent.last().unwrap().data["accountId"], b.to_string());
        let before = m.snapshot().await;
        drop(m);
        let m = Manager::open(&root, events, true).unwrap();
        assert_eq!(m.snapshot().await, before);
        for id in [a, b] {
            assert!(root.join(id.to_string()).join("device.json").is_file());
            assert!(
                !root
                    .join(id.to_string())
                    .join("session-state.json")
                    .exists()
            );
        }
    }
}
