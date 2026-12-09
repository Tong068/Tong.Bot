use super::*;
use crate::onebot;
use axum::extract::{Query, WebSocketUpgrade, ws::Message as AxMessage};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use hmac::Mac;
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap},
    net::SocketAddr,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};
use tokio::{net::TcpListener, task::JoinHandle};
use tokio_tungstenite::tungstenite::{Message as WsMessage, client::IntoClientRequest};
use tong_runtime::manager::Record;

// The read buffer grows for large frames; protocol limits remain unchanged.
const WS_READ_BUFFER: usize = 4 * 1024;
const WS_WRITE_BUFFER: usize = 4 * 1024;
pub(super) const GLOBAL_INSTANCE_ID: &str = "*";
const GLOBAL_CONNECTION_PREFIX: &str = "global:";

fn websocket_config() -> tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
    let mut config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default();
    config.read_buffer_size = WS_READ_BUFFER;
    config.write_buffer_size = WS_WRITE_BUFFER;
    config.max_message_size = Some(onebot::ACTION_BODY_BYTES);
    config
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Settings {
    listen: SocketAddr,
    #[serde(default)]
    http_listen: Option<SocketAddr>,
    #[serde(default)]
    ws_listen: Option<SocketAddr>,
    http: bool,
    ws: bool,
    reverse_url: String,
    post_url: String,
    event_types: std::collections::BTreeSet<String>,
    token: String,
    #[serde(default)]
    http_token: String,
    #[serde(default)]
    ws_token: String,
    reverse_token: String,
    post_token: String,
    #[serde(default)]
    http_secret: String,
    heartbeat_seconds: u64,
    reconnect_seconds: u64,
    request_timeout_seconds: u64,
    report_self_message: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            listen: ([127, 0, 0, 1], 8111).into(),
            http_listen: None,
            ws_listen: None,
            http: false,
            ws: false,
            reverse_url: String::new(),
            post_url: String::new(),
            event_types: ["message", "notice", "request", "meta_event"]
                .map(String::from)
                .into(),
            token: String::new(),
            http_token: String::new(),
            ws_token: String::new(),
            reverse_token: String::new(),
            post_token: String::new(),
            http_secret: String::new(),
            heartbeat_seconds: 30,
            reconnect_seconds: 2,
            request_timeout_seconds: 6,
            report_self_message: true,
        }
    }
}
impl Settings {
    fn accepts(&self, event: &Value) -> bool {
        let Some(kind) = event["post_type"].as_str() else {
            return false;
        };
        let self_message = kind == "message_sent"
            || (kind == "message"
                && event["self_id"].as_u64().is_some()
                && event["self_id"].as_u64() == event["user_id"].as_u64());
        (!self_message || self.report_self_message)
            && self.event_types.contains(if kind == "message_sent" {
                "message"
            } else {
                kind
            })
    }
    fn validate(&self) -> ApiResult<()> {
        core::check(
            (5..=3600).contains(&self.heartbeat_seconds)
                && (1..=300).contains(&self.reconnect_seconds)
                && (1..=120).contains(&self.request_timeout_seconds),
            "ONEBOT_INTERVAL_INVALID",
        )?;
        if self.event_types.iter().any(|kind| {
            !matches!(
                kind.as_str(),
                "message" | "notice" | "request" | "meta_event"
            )
        }) {
            return Err(ApiError("EVENT_TYPE_INVALID", 422));
        }
        for (url, schemes) in [
            (&self.reverse_url, ["ws", "wss"]),
            (&self.post_url, ["http", "https"]),
        ] {
            if url.is_empty() {
                continue;
            }
            let u = reqwest::Url::parse(url).map_err(|_| ApiError("ENDPOINT_INVALID", 422))?;
            if !schemes.contains(&u.scheme())
                || u.host().is_none()
                || !u.username().is_empty()
                || u.password().is_some()
                || u.query().is_some()
                || u.fragment().is_some()
            {
                return Err(ApiError("ENDPOINT_INVALID", 422));
            }
        }
        for token in [
            &self.token,
            &self.http_token,
            &self.ws_token,
            &self.reverse_token,
            &self.post_token,
        ] {
            if !token.bytes().all(|b| b.is_ascii_graphic()) {
                return Err(ApiError("ONEBOT_TOKEN_INVALID", 422));
            }
        }
        Ok(())
    }
}
type ConnectionSettings = BTreeMap<String, Settings>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedConnections {
    connections: ConnectionSettings,
}
fn read_settings(app: &App, record: &Record) -> ApiResult<ConnectionSettings> {
    let root = app.manager()?.root_for(record);
    let Some(bytes) = store::read_private(&root, "onebot.json")? else {
        return Ok(BTreeMap::new());
    };
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Saved {
        Connections(SavedConnections),
        Legacy(Settings),
    }
    match serde_json::from_slice(&bytes).map_err(|_| ApiError("ONEBOT_CONFIG_INVALID", 422))? {
        Saved::Connections(mut saved) => {
            saved
                .connections
                .retain(|id, _| !id.starts_with(GLOBAL_CONNECTION_PREFIX));
            Ok(saved.connections)
        }
        Saved::Legacy(settings) => Ok([("legacy".into(), settings)].into()),
    }
}
fn save_settings(app: &App, record: &Record, connections: &ConnectionSettings) -> ApiResult<()> {
    store::write_private(
        &app.manager()?.root_for(record),
        "onebot.json",
        &serde_json::to_vec(&SavedConnections {
            // Global credentials live only in the shared configuration file.
            connections: connections
                .iter()
                .filter(|(id, _)| !id.starts_with(GLOBAL_CONNECTION_PREFIX))
                .map(|(id, settings)| (id.clone(), settings.clone()))
                .collect(),
        })
        .unwrap(),
    )?;
    Ok(())
}
#[derive(Default)]
struct Stats {
    clients: AtomicUsize,
    reverse: AtomicBool,
    post: AtomicBool,
    last_error: std::sync::Mutex<Option<&'static str>>,
}
struct Running {
    stop: CancellationToken,
    tasks: Vec<JoinHandle<()>>,
    http_addr: Option<SocketAddr>,
    ws_addr: Option<SocketAddr>,
    stats: Arc<Stats>,
}
impl Running {
    async fn stop(self) {
        self.stop.cancel();
        for mut task in self.tasks {
            if tokio::time::timeout(Duration::from_secs(3), &mut task)
                .await
                .is_err()
            {
                task.abort();
                let _ = task.await;
            }
        }
    }
}
struct Adapter {
    settings: Settings,
    generation: Option<u64>,
    running: Option<Running>,
}
impl Adapter {
    async fn reconcile(&mut self, app: &Arc<App>, record: &Record, generation: Option<u64>) {
        if self.generation == generation {
            return;
        }
        if let Some(running) = self.running.take() {
            running.stop().await;
        }
        self.generation = generation;
        if generation.is_some() && !app.stop.is_cancelled() {
            self.running = Some(restore_one(app, record, self.settings.clone()).await);
        }
    }
    async fn stop(self) {
        if let Some(running) = self.running {
            running.stop().await;
        }
    }
}
#[derive(Default)]
pub(super) struct Adapters {
    entries: AsyncMutex<HashMap<Uuid, BTreeMap<String, Adapter>>>,
    watcher: std::sync::Mutex<Option<JoinHandle<()>>>,
}
impl Adapters {
    pub(super) fn watch(app: &Arc<App>) {
        // Subscribe before inspecting state so a concurrent login cannot be missed.
        let mut events = app.events.subscribe();
        let weak = Arc::downgrade(app);
        let stop = app.stop.clone();
        let task = tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = tick.tick() => {},
                    event = events.recv() => match event {
                        Ok(event) if matches!(event.kind.as_str(), "account" | "accounts-changed") => {},
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {},
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        _ => continue,
                    },
                }
                let Some(app) = weak.upgrade() else { break };
                let _gate = tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    gate = app.connection_gate.lock() => gate,
                };
                let Ok(manager) = app.manager() else { break };
                if let Err(err) = inherit_unconfigured_accounts(&app).await {
                    tracing::warn!(
                        operation = "onebot-inherit",
                        code = err.0,
                        "new account adapter configuration could not be read"
                    );
                }
                let mut entries = app.adapters.entries.lock().await;
                for id in entries.keys().copied().collect::<Vec<_>>() {
                    let Ok(mut record) = manager.record_by_id(id).await else {
                        if let Some(adapters) = entries.remove(&id) {
                            for adapter in adapters.into_values() {
                                adapter.stop().await;
                            }
                        }
                        continue;
                    };
                    if record.pending_login && manager.online(&record).await {
                        // Bind the newly authenticated UIN before handshaking;
                        // this must also work without an open management page.
                        manager.snapshot().await;
                        let Ok(bound) = manager.record_by_id(id).await else {
                            continue;
                        };
                        record = bound;
                    }
                    // Events only wake the watcher. Current verified account
                    // state and connection generation remain authoritative.
                    let generation = online_generation(&app, &record).await;
                    for adapter in entries.get_mut(&id).unwrap().values_mut() {
                        adapter.reconcile(&app, &record, generation).await;
                    }
                }
            }
        });
        *app.adapters.watcher.lock().unwrap() = Some(task);
    }
    pub(super) async fn remove(&self, id: Uuid) {
        let entry = self.entries.lock().await.remove(&id);
        if let Some(entry) = entry {
            for adapter in entry.into_values() {
                adapter.stop().await;
            }
        }
    }
    pub(super) async fn close(&self) {
        let watcher = self.watcher.lock().unwrap().take();
        if let Some(watcher) = watcher {
            let _ = watcher.await;
        }
        let items = std::mem::take(&mut *self.entries.lock().await);
        for entry in items.into_values() {
            for adapter in entry.into_values() {
                adapter.stop().await;
            }
        }
    }
}
async fn online_generation(app: &App, record: &Record) -> Option<u64> {
    let status = app.manager.as_ref()?.active_status(record).await?;
    (!record.pending_login && !record.transfer_suspended && status.online)
        .then_some(status.generation)
}
fn runtime_connection_id(row: &Value) -> ApiResult<String> {
    let id = row["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or(ApiError("ONEBOT_CONFIG_INVALID", 422))?;
    Ok(if row["instanceId"] == GLOBAL_INSTANCE_ID {
        format!("{GLOBAL_CONNECTION_PREFIX}{id}")
    } else {
        id.to_owned()
    })
}

fn settings_from_connections(rows: &[Value]) -> ApiResult<ConnectionSettings> {
    let mut connections = BTreeMap::new();
    for row in rows.iter().filter(|row| row["enabled"] == true) {
        let global = row["instanceId"] == GLOBAL_INSTANCE_ID;
        let id = runtime_connection_id(row)?;
        let mut settings = Settings::default();
        let kind = row["kind"]
            .as_str()
            .ok_or(ApiError("ONEBOT_KIND_INVALID", 422))?;
        if global && kind != "reverse_ws" {
            return Err(ApiError("ONEBOT_GLOBAL_REVERSE_WS_ONLY", 422));
        }
        let secret = row["accessToken"].as_str().unwrap_or("").to_owned();
        settings.heartbeat_seconds = row["heartbeatSeconds"]
            .as_u64()
            .unwrap_or(settings.heartbeat_seconds);
        settings.reconnect_seconds = row["reconnectSeconds"]
            .as_u64()
            .unwrap_or(settings.reconnect_seconds);
        settings.request_timeout_seconds = row["requestTimeoutSeconds"]
            .as_u64()
            .unwrap_or(settings.request_timeout_seconds);
        settings.report_self_message = row["reportSelfMessage"]
            .as_bool()
            .unwrap_or(settings.report_self_message);
        match kind {
            "http_api" => {
                let host = row["host"]
                    .as_str()
                    .ok_or(ApiError("ONEBOT_LISTENER_INVALID", 422))?;
                let ip = host
                    .parse::<std::net::IpAddr>()
                    .map_err(|_| ApiError("ONEBOT_LISTENER_INVALID", 422))?;
                let port = row["port"]
                    .as_u64()
                    .filter(|port| (1024..=65535).contains(port))
                    .ok_or(ApiError("ONEBOT_LISTENER_INVALID", 422))?
                    as u16;
                settings.http = true;
                settings.http_listen = Some(SocketAddr::new(ip, port));
                settings.http_token = secret;
            }
            "forward_ws" => {
                let host = row["host"]
                    .as_str()
                    .ok_or(ApiError("ONEBOT_LISTENER_INVALID", 422))?;
                let ip = host
                    .parse::<std::net::IpAddr>()
                    .map_err(|_| ApiError("ONEBOT_LISTENER_INVALID", 422))?;
                let port = row["port"]
                    .as_u64()
                    .filter(|port| (1024..=65535).contains(port))
                    .ok_or(ApiError("ONEBOT_LISTENER_INVALID", 422))?
                    as u16;
                settings.ws = true;
                settings.ws_listen = Some(SocketAddr::new(ip, port));
                settings.ws_token = secret;
            }
            "reverse_ws" => {
                settings.reverse_url = row["url"].as_str().unwrap_or("").to_owned();
                settings.reverse_token = secret;
            }
            "http_post" => {
                settings.post_url = row["url"].as_str().unwrap_or("").to_owned();
                settings.post_token = secret;
                settings.http_secret = row["httpSecret"].as_str().unwrap_or("").to_owned();
            }
            _ => return Err(ApiError("ONEBOT_KIND_INVALID", 422)),
        }
        settings.validate()?;
        if connections.insert(id, settings).is_some() {
            return Err(ApiError("ONEBOT_CONFIG_INVALID", 422));
        }
    }
    Ok(connections)
}
#[cfg(test)]
pub(super) async fn apply_tong_connections(
    app: &Arc<App>,
    record: Record,
    rows: &[Value],
) -> ApiResult<()> {
    let next = settings_from_connections(rows)?;
    apply_settings(app, record, next).await
}
fn read_configured_connections(app: &App) -> ApiResult<Option<Vec<Value>>> {
    store::read_private(&app.config.private_dir, "onebot-connections.json")?
        .map(|bytes| {
            serde_json::from_slice(&bytes).map_err(|_| ApiError("ONEBOT_CONFIG_INVALID", 422))
        })
        .transpose()
}

fn settings_for_account(
    app: &App,
    record: &Record,
    configured: Option<&[Value]>,
    managed_local_ids: &[String],
) -> ApiResult<ConnectionSettings> {
    let Some(configured) = configured else {
        return read_settings(app, record);
    };
    let instance_id = record.id.to_string();
    let rows = configured
        .iter()
        .filter(|row| row["instanceId"] == GLOBAL_INSTANCE_ID || row["instanceId"] == instance_id)
        .cloned()
        .collect::<Vec<_>>();
    // Remove only centrally managed IDs, including IDs deleted/moved in this
    // transaction. Never erase legacy/unmanaged account-local connections.
    let mut settings = read_settings(app, record)?;
    for id in managed_local_ids {
        settings.remove(id);
    }
    for row in rows.iter().filter(|row| row["instanceId"] == instance_id) {
        let id = row["id"]
            .as_str()
            .ok_or(ApiError("ONEBOT_CONFIG_INVALID", 422))?;
        settings.remove(id);
    }
    settings.extend(settings_from_connections(&rows)?);
    Ok(settings)
}

pub(super) async fn apply_account_connections(
    app: &Arc<App>,
    record: Record,
    configured: &[Value],
    managed_local_ids: &[String],
) -> ApiResult<()> {
    let next = settings_for_account(app, &record, Some(configured), managed_local_ids)?;
    apply_settings(app, record, next).await
}

// Callers hold connection_gate so account creation and global CRUD are serialized.
pub(super) async fn inherit_connections(app: &Arc<App>, record: Record) -> ApiResult<()> {
    if admin::default_connections::inherit(app, &record).await? {
        return Ok(());
    }
    let configured = read_configured_connections(app)?;
    let next = settings_for_account(app, &record, configured.as_deref(), &[])?;
    apply_settings(app, record, next).await
}

async fn inherit_unconfigured_accounts(app: &Arc<App>) -> ApiResult<()> {
    let records = app.manager()?.records().await;
    let missing = {
        let entries = app.adapters.entries.lock().await;
        records
            .into_iter()
            .filter(|record| !entries.contains_key(&record.id))
            .collect::<Vec<_>>()
    };
    if missing.is_empty() {
        return Ok(());
    }
    for record in missing {
        if let Err(err) = inherit_connections(app, record).await {
            tracing::warn!(
                operation = "onebot-inherit",
                code = err.0,
                "account adapter configuration could not be applied"
            );
        }
    }
    Ok(())
}

pub(super) async fn configured_listener_ports(
    app: &Arc<App>,
) -> ApiResult<std::collections::BTreeSet<u16>> {
    let mut ports = std::collections::BTreeSet::new();
    for record in app.manager()?.records().await {
        for settings in read_settings(app, &record)?.values() {
            if settings.http {
                ports.insert(settings.http_listen.unwrap_or(settings.listen).port());
            }
            if settings.ws {
                ports.insert(settings.ws_listen.unwrap_or(settings.listen).port());
            }
        }
    }
    Ok(ports)
}

pub(super) async fn connection_status(app: &Arc<App>, record: &Record, row: &Value) -> Value {
    let online = online_generation(app, record).await.is_some();
    let id = runtime_connection_id(row).unwrap_or_default();
    let entries = app.adapters.entries.lock().await;
    let entry = entries
        .get(&record.id)
        .and_then(|connections| connections.get(&id))
        .and_then(|entry| entry.running.as_ref())
        .filter(|_| online);
    connection_state(record, row, online, entry)
}
fn connection_state(record: &Record, row: &Value, online: bool, entry: Option<&Running>) -> Value {
    let kind = row["kind"].as_str().unwrap_or("unknown");
    let enabled = row["enabled"] == true;
    let error = entry.and_then(|entry| *entry.stats.last_error.lock().unwrap());
    let (state, connected, transport) = if !enabled {
        ("disabled", false, kind)
    } else if !online {
        ("waiting_login", false, kind)
    } else if let Some(error) = error {
        ("error", false, error)
    } else if entry.is_none() {
        ("starting", false, kind)
    } else {
        match kind {
            "http_api" => {
                if entry.is_some_and(|e| e.http_addr.is_some()) {
                    ("listening", false, kind)
                } else {
                    ("error", false, "ONEBOT_BIND_FAILED")
                }
            }
            "forward_ws" => {
                if let Some(e) = entry.filter(|e| e.ws_addr.is_some()) {
                    if e.stats.clients.load(Ordering::Relaxed) > 0 {
                        ("connected", true, kind)
                    } else {
                        ("listening", false, kind)
                    }
                } else {
                    ("error", false, "ONEBOT_BIND_FAILED")
                }
            }
            "reverse_ws" => {
                if entry.is_some_and(|e| e.stats.reverse.load(Ordering::Relaxed)) {
                    ("connected", true, kind)
                } else {
                    ("reconnecting", false, kind)
                }
            }
            "http_post" => {
                if entry.is_some_and(|e| e.stats.post.load(Ordering::Relaxed)) {
                    ("connected", true, kind)
                } else {
                    ("reconnecting", false, kind)
                }
            }
            _ => ("error", false, "ONEBOT_KIND_INVALID"),
        }
    };
    let id = if row["instanceId"] == GLOBAL_INSTANCE_ID {
        json!(format!(
            "{GLOBAL_CONNECTION_PREFIX}{}:{}",
            row["id"].as_str().unwrap_or(""),
            record.id
        ))
    } else {
        row["id"].clone()
    };
    let connections = if kind == "reverse_ws" {
        usize::from(connected)
    } else {
        entry.map_or(0, |e| e.stats.clients.load(Ordering::Relaxed))
    };
    json!({"id":id,"connectionId":row["id"],"name":row["name"],"kind":kind,"transport":transport,"instanceId":record.id,"accountName":record.label,"uin":record.uin,"online":online,"state":state,"connected":connected,"healthy":matches!(state,"listening"|"connected"),"configured":enabled,"error":error,"sent":0,"failures":0,"lost":0,"connections":connections})
}

pub(super) async fn global_connection_status(app: &Arc<App>, row: &Value) -> Value {
    let Ok(manager) = app.manager() else {
        return Value::Null;
    };
    let mut accounts = Vec::new();
    for record in manager.records().await {
        accounts.push(connection_status(app, &record, row).await);
    }
    global_connection_state(row, accounts)
}

fn global_connection_state(row: &Value, accounts: Vec<Value>) -> Value {
    let enabled = row["enabled"] == true;
    let online = accounts
        .iter()
        .filter(|account| account["online"] == true)
        .count();
    let connected = accounts
        .iter()
        .filter(|account| account["connected"] == true)
        .count();
    let errors = accounts
        .iter()
        .filter(|account| account["state"] == "error")
        .count();
    let waiting = accounts
        .iter()
        .filter(|account| account["state"] == "waiting_login")
        .count();
    let state = if !enabled {
        "disabled"
    } else if online == 0 {
        "waiting_login"
    } else if connected == online {
        "connected"
    } else if connected > 0 {
        "partial"
    } else if errors > 0 {
        "error"
    } else if accounts
        .iter()
        .any(|account| account["state"] == "starting")
    {
        "starting"
    } else {
        "reconnecting"
    };
    let error = accounts
        .iter()
        .find(|account| !account["error"].is_null())
        .map(|account| account["error"].clone())
        .unwrap_or(Value::Null);
    let total = |field: &str| -> u64 {
        accounts
            .iter()
            .filter_map(|account| account[field].as_u64())
            .sum()
    };
    json!({
        "id":row["id"],"name":row["name"],"kind":row["kind"],"transport":row["kind"],
        "instanceId":GLOBAL_INSTANCE_ID,"state":state,"configured":enabled,
        "connected":enabled && connected > 0,"healthy":enabled && online > 0 && connected == online,
        "error":error,"accountCount":accounts.len(),"onlineCount":online,
        "connectedCount":connected,"waitingCount":waiting,"errorCount":errors,
        "connections":total("connections"),"sent":total("sent"),"failures":total("failures"),"lost":total("lost"),
        "accounts":accounts
    })
}

async fn apply_settings(app: &Arc<App>, record: Record, next: ConnectionSettings) -> ApiResult<()> {
    let generation = online_generation(app, &record).await;
    configure(app, record, next, generation).await
}
async fn configure(
    app: &Arc<App>,
    record: Record,
    next: ConnectionSettings,
    generation: Option<u64>,
) -> ApiResult<()> {
    let mut entries = app.adapters.entries.lock().await;
    if app.stop.is_cancelled() {
        return Err(ApiError("ONEBOT_MANAGER_STOPPED", 503));
    }
    // The runtime includes shared adapters that are deliberately not duplicated
    // in onebot.json; keep those settings when rolling back a failed change.
    let old = match entries.get(&record.id) {
        Some(adapters) => adapters
            .iter()
            .map(|(id, adapter)| (id.clone(), adapter.settings.clone()))
            .collect(),
        None => read_settings(app, &record)?,
    };
    let adapters = entries.entry(record.id).or_default();
    let result = async {
        reconcile_connections(app, &record, adapters, &next, generation, true).await?;
        save_settings(app, &record, &next)
    }
    .await;
    if result.is_err() {
        // Only newly changed transports are rolled back; unrelated sockets stay open.
        let _ = reconcile_connections(app, &record, adapters, &old, generation, false).await;
    }
    result
}
async fn reconcile_connections(
    app: &Arc<App>,
    record: &Record,
    adapters: &mut BTreeMap<String, Adapter>,
    next: &ConnectionSettings,
    generation: Option<u64>,
    strict: bool,
) -> ApiResult<()> {
    for id in adapters.keys().cloned().collect::<Vec<_>>() {
        if next.get(&id) != Some(&adapters[&id].settings) {
            adapters.remove(&id).unwrap().stop().await;
        }
    }
    for (id, settings) in next {
        if let Some(adapter) = adapters.get_mut(id) {
            adapter.reconcile(app, record, generation).await;
            continue;
        }
        let running = if generation.is_none() {
            None
        } else if strict {
            Some(start(app.clone(), record.clone(), settings.clone()).await?)
        } else {
            Some(restore_one(app, record, settings.clone()).await)
        };
        adapters.insert(
            id.clone(),
            Adapter {
                settings: settings.clone(),
                generation,
                running,
            },
        );
    }
    Ok(())
}
async fn restore_one(app: &Arc<App>, record: &Record, s: Settings) -> Running {
    match start(app.clone(), record.clone(), s).await {
        Ok(r) => r,
        Err(e) => {
            let stats = Arc::new(Stats::default());
            *stats.last_error.lock().unwrap() = Some(e.0);
            Running {
                stop: app.stop.child_token(),
                tasks: vec![],
                http_addr: None,
                ws_addr: None,
                stats,
            }
        }
    }
}
pub async fn restore(app: &Arc<App>) -> ApiResult<()> {
    let _gate = app.connection_gate.lock().await;
    if app.stop.is_cancelled() {
        return Err(ApiError("ONEBOT_MANAGER_STOPPED", 503));
    }
    let records = app.manager()?.records().await;
    // Keep the shared source failure visible even when there are no accounts.
    read_configured_connections(app)?;
    for record in records {
        match admin::default_connections::inherit(app, &record).await {
            Ok(true) => continue,
            Ok(false) => {}
            Err(err) => {
                tracing::warn!(
                    operation = "onebot-restore",
                    code = err.0,
                    "account default configuration could not be initialized"
                );
                continue;
            }
        }
        let configured = read_configured_connections(app)?;
        let settings = settings_for_account(app, &record, configured.as_deref(), &[]);
        match settings {
            Ok(settings) => {
                save_settings(app, &record, &settings)?;
                let mut entries = app.adapters.entries.lock().await;
                if let Some(previous) = entries.remove(&record.id) {
                    for adapter in previous.into_values() {
                        adapter.stop().await;
                    }
                }
                let mut adapters = BTreeMap::new();
                reconcile_connections(
                    app,
                    &record,
                    &mut adapters,
                    &settings,
                    online_generation(app, &record).await,
                    false,
                )
                .await?;
                entries.insert(record.id, adapters);
            }
            Err(err) => tracing::warn!(
                operation = "onebot-restore",
                code = err.0,
                "account adapter configuration could not be read"
            ),
        }
    }
    Ok(())
}

#[derive(Clone)]
struct Endpoint {
    app: Arc<App>,
    record: Record,
    settings: Arc<Settings>,
    stats: Arc<Stats>,
    stop: CancellationToken,
    slots: Arc<Semaphore>,
}
async fn start(app: Arc<App>, record: Record, s: Settings) -> ApiResult<Running> {
    s.validate()?;
    let http_listener = if s.http {
        Some(
            TcpListener::bind(s.http_listen.unwrap_or(s.listen))
                .await
                .map_err(|_| ApiError("ONEBOT_BIND_FAILED", 409))?,
        )
    } else {
        None
    };
    let ws_listener = if s.ws {
        Some(
            TcpListener::bind(s.ws_listen.unwrap_or(s.listen))
                .await
                .map_err(|_| ApiError("ONEBOT_BIND_FAILED", 409))?,
        )
    } else {
        None
    };
    let http_addr = http_listener
        .as_ref()
        .and_then(|listener| listener.local_addr().ok());
    let ws_addr = ws_listener
        .as_ref()
        .and_then(|listener| listener.local_addr().ok());
    let stop = app.stop.child_token();
    let stats = Arc::new(Stats::default());
    let ep = Endpoint {
        app,
        record,
        settings: Arc::new(s),
        stats: stats.clone(),
        stop: stop.clone(),
        slots: Arc::new(Semaphore::new(24)),
    };
    let mut tasks = vec![];
    if let Some(listener) = http_listener {
        adapter_log(&ep, "http_api", "listening", "ONEBOT_HTTP_LISTENING");
        let router = Router::new()
            .route("/", post(http_root))
            .route("/{action}", get(http_get).post(http_action))
            .layer(axum::extract::DefaultBodyLimit::max(
                onebot::ACTION_BODY_BYTES,
            ))
            .layer(middleware::from_fn_with_state(ep.clone(), auth))
            .with_state(ep.clone());
        let cancel = stop.clone();
        tasks.push(tokio::spawn(async move {
            let _ = axum::serve(listener, router)
                .with_graceful_shutdown(cancel.cancelled_owned())
                .await;
        }));
    }
    if let Some(listener) = ws_listener {
        adapter_log(&ep, "forward_ws", "listening", "ONEBOT_WS_LISTENING");
        let router = Router::new()
            .route("/", get(upgrade))
            .route("/ws", get(upgrade))
            .layer(middleware::from_fn_with_state(ep.clone(), auth))
            .with_state(ep.clone());
        let cancel = stop.clone();
        tasks.push(tokio::spawn(async move {
            let _ = axum::serve(listener, router)
                .with_graceful_shutdown(cancel.cancelled_owned())
                .await;
        }));
    }
    if !ep.settings.reverse_url.is_empty() {
        tasks.push(tokio::spawn(reverse(ep.clone())))
    }
    if !ep.settings.post_url.is_empty() {
        tasks.push(tokio::spawn(report(ep)))
    }
    Ok(Running {
        stop,
        tasks,
        http_addr,
        ws_addr,
        stats,
    })
}
async fn auth(State(ep): State<Endpoint>, req: Request, next: Next) -> Response {
    let websocket = req.uri().path() == "/ws" || req.headers().contains_key("sec-websocket-key");
    let configured = if websocket {
        if ep.settings.ws_token.is_empty() {
            &ep.settings.token
        } else {
            &ep.settings.ws_token
        }
    } else if ep.settings.http_token.is_empty() {
        &ep.settings.token
    } else {
        &ep.settings.http_token
    };
    if !configured.is_empty() {
        let expected = Sha256::digest(format!("Bearer {configured}"));
        let headers = req.headers();
        let actual = Sha256::digest(
            headers
                .get(header::AUTHORIZATION)
                .map_or(&[][..], |v| v.as_bytes()),
        );
        if headers.get_all(header::AUTHORIZATION).iter().count() != 1
            || !bool::from(expected.ct_eq(&actual))
        {
            return StatusCode::UNAUTHORIZED.into_response();
        }
    }
    let Ok(permit) = ep.slots.clone().try_acquire_owned() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let response = tokio::select! {
        _ = ep.stop.cancelled() => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        result = tokio::time::timeout(Duration::from_secs(onebot::ACTION_TIMEOUT_SECONDS+10), next.run(req)) => match result {
            Ok(response) => response,
            Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
        }
    };
    response.map(|body| {
        let frames = body.into_data_stream().map(move |frame| {
            let _hold = &permit;
            frame
        });
        axum::body::Body::from_stream(frames)
    })
}
async fn http_get(
    State(ep): State<Endpoint>,
    Path(name): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    http(ep, json!({"action":name,"params":params})).await
}
async fn http_action(
    State(ep): State<Endpoint>,
    Path(name): Path<String>,
    Json(params): Json<Value>,
) -> Response {
    http(ep, json!({"action":name,"params":params})).await
}
async fn http_root(State(ep): State<Endpoint>, Json(request): Json<Value>) -> Response {
    http(ep, request).await
}
async fn http(ep: Endpoint, r: Value) -> Response {
    if !ep.settings.http {
        return StatusCode::NOT_FOUND.into_response();
    }
    if onebot::stream_action(&r) {
        let frames = onebot::frames(ep.app, ep.record, r)
            .take_until(ep.stop.cancelled_owned())
            .map(|v| Ok::<_, Infallible>(format!("{v}\r\n\r\n")));
        return (
            [(header::CONTENT_TYPE, "application/octet-stream")],
            axum::body::Body::from_stream(frames),
        )
            .into_response();
    }
    Json(onebot::last(ep.app, ep.record, r).await).into_response()
}
async fn upgrade(State(ep): State<Endpoint>, ws: WebSocketUpgrade) -> Response {
    if !ep.settings.ws {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Ok(permit) = ep.slots.clone().try_acquire_owned() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    ws.read_buffer_size(WS_READ_BUFFER)
        .write_buffer_size(WS_WRITE_BUFFER)
        .max_message_size(onebot::ACTION_BODY_BYTES)
        .on_upgrade(move |socket| async move {
            let _permit = permit;
            session(ep, socket).await
        })
}
trait Frame {
    fn json(v: &Value) -> Self;
    fn text(self) -> Option<String>;
    fn closed(&self) -> bool;
}
macro_rules! frame {
    ($ty:ty) => {
        impl Frame for $ty {
            fn json(v: &Value) -> Self {
                Self::Text(v.to_string().into())
            }
            fn text(self) -> Option<String> {
                if let Self::Text(s) = self {
                    Some(s.to_string())
                } else {
                    None
                }
            }
            fn closed(&self) -> bool {
                matches!(self, Self::Close(_))
            }
        }
    };
}
frame!(AxMessage);
frame!(WsMessage);
async fn session<S, M, E>(ep: Endpoint, socket: S)
where
    S: Stream<Item = Result<M, E>> + Sink<M, Error = E> + Unpin,
    M: Frame,
{
    let (mut sink, mut source) = socket.split();
    let mut events = ep
        .app
        .events
        .scoped(&ep.record.id.to_string())
        .onebot_events(&ep.record.uin);
    let self_id = ep.record.uin.parse::<u64>().unwrap();
    ep.stats.clients.fetch_add(1, Ordering::Relaxed);
    adapter_log(&ep, "websocket", "connected", "ONEBOT_WS_CONNECTED");
    let drive = async {
        let send = |value: Value| M::json(&value);
        let time = || core::clock_micros().unwrap_or(0) / 1_000_000;
        let meta = ep.settings.event_types.contains("meta_event");
        if meta {
            let manager = ep.app.manager.as_ref()?;
            while !manager.online(&ep.record).await {
                tokio::select! {
                    _ = ep.stop.cancelled() => return None,
                    _ = tokio::time::sleep(Duration::from_millis(250)) => {}
                }
            }
            sink.send(send(json!({"time":time(),"self_id":self_id,"post_type":"meta_event","meta_event_type":"lifecycle","sub_type":"connect"}))).await.ok()?;
        }
        let mut tick = tokio::time::interval(Duration::from_secs(ep.settings.heartbeat_seconds));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        tick.tick().await;
        let mut actions = futures_util::stream::SelectAll::new();
        loop {
            tokio::select! {
                item = source.next() => {
                    let frame = item?.ok()?;
                    if frame.closed() { return None::<()>; }
                    let Some(text) = frame.text() else { continue };
                    match serde_json::from_str::<Value>(&text) {
                        Ok(request) => {
                            if actions.len() >= 16 {
                                let mut error = onebot::failed(100,"ACTION_QUEUE_FULL");
                                if let Some(echo) = request.get("echo") { error["echo"] = echo.clone(); }
                                error["delivery"] = "not-sent".into();
                                sink.send(send(error)).await.ok()?;
                            } else {
                                actions.push(onebot::frames(ep.app.clone(), ep.record.clone(), request));
                            }
                        }
                        Err(_) => sink.send(send(onebot::failed(1400,"INVALID_JSON"))).await.ok()?,
                    }
                }
                Some(reply) = actions.next(), if !actions.is_empty() => {
                    sink.send(send(reply)).await.ok()?;
                }
                event = events.recv() => {
                    let event = event.ok()?;
                    if ep.settings.accepts(&event) {
                        sink.send(M::json(&event)).await.ok()?;
                    }
                }
                _ = tick.tick(), if meta => {
                    let status = ep.app.manager.as_ref()?.onebot_status(&ep.record).await;
                    sink.send(send(json!({"time":time(),"self_id":self_id,"post_type":"meta_event","meta_event_type":"heartbeat","interval":ep.settings.heartbeat_seconds * 1000,"status":status}))).await.ok()?;
                }
            }
        }
    };
    tokio::select! {_=ep.stop.cancelled()=>{},_=drive=>{}}
    ep.stats.clients.fetch_sub(1, Ordering::Relaxed);
    adapter_log(&ep, "websocket", "disconnected", "ONEBOT_WS_DISCONNECTED");
}
fn adapter_log(ep: &Endpoint, transport: &str, state: &str, code: &str) {
    ep.app.events.scoped(&ep.record.id.to_string()).publish("onebot",
        json!({"uin":ep.record.uin,"accountName":ep.record.label,"transport":transport,"state":state,"code":code}));
}
async fn reverse(ep: Endpoint) {
    let drive = async {
        loop {
            let Ok(mut req) = ep.settings.reverse_url.as_str().into_client_request() else {
                break;
            };
            req.headers_mut()
                .insert("x-self-id", ep.record.uin.parse().unwrap());
            req.headers_mut()
                .insert("x-client-role", HeaderValue::from_static("Universal"));
            if !ep.settings.reverse_token.is_empty() {
                req.headers_mut().insert(
                    header::AUTHORIZATION,
                    format!("Bearer {}", ep.settings.reverse_token)
                        .parse()
                        .unwrap(),
                );
            }
            match tokio::time::timeout(
                Duration::from_secs(ep.settings.request_timeout_seconds),
                tokio_tungstenite::connect_async_with_config(req, Some(websocket_config()), false),
            )
            .await
            {
                Ok(Ok((socket, _))) => {
                    ep.stats.reverse.store(true, Ordering::Relaxed);
                    *ep.stats.last_error.lock().unwrap() = None;
                    adapter_log(&ep, "reverse_ws", "connected", "ONEBOT_REVERSE_CONNECTED");
                    session(ep.clone(), socket).await;
                    ep.stats.reverse.store(false, Ordering::Relaxed);
                }
                _ => {
                    *ep.stats.last_error.lock().unwrap() = Some("REVERSE_WS_CONNECT_FAILED");
                    adapter_log(
                        &ep,
                        "reverse_ws",
                        "disconnected",
                        "REVERSE_WS_CONNECT_FAILED",
                    );
                }
            }
            tokio::time::sleep(Duration::from_secs(ep.settings.reconnect_seconds)).await;
        }
    };
    tokio::select! {_=ep.stop.cancelled()=>{},_=drive=>{}}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_transport_settings_map_to_each_runtime_adapter() {
        for token in [
            None,
            Some(String::new()),
            Some("x".into()),
            Some("a".repeat(65536)),
        ] {
            let mut rows = [
                json!({"id":"http","kind":"http_api","enabled":true,"host":"127.0.0.1","port":3001}),
                json!({"id":"ws","kind":"forward_ws","enabled":true,"host":"127.0.0.1","port":3002}),
                json!({"id":"reverse","kind":"reverse_ws","enabled":true,"url":"wss://example.test/onebot"}),
                json!({"id":"post","kind":"http_post","enabled":true,"url":"https://example.test/events","httpSecret":"http-secret"}),
            ];
            if let Some(token) = &token {
                for row in &mut rows {
                    row["accessToken"] = json!(token);
                }
            }
            let settings = settings_from_connections(&rows)
                .unwrap_or_else(|_| panic!("valid OneBot connection configuration rejected"));
            assert_eq!(settings.len(), 4);
            assert_eq!(settings["http"].http_listen.unwrap().port(), 3001);
            assert_eq!(settings["ws"].ws_listen.unwrap().port(), 3002);
            let token = token.unwrap_or_default();
            assert_eq!(settings["http"].http_token, token);
            assert_eq!(settings["ws"].ws_token, token);
            assert_eq!(settings["reverse"].reverse_url, "wss://example.test/onebot");
            assert_eq!(settings["reverse"].reverse_token, token);
            assert_eq!(settings["post"].post_url, "https://example.test/events");
            assert_eq!(settings["post"].post_token, token);
            assert_eq!(settings["post"].http_secret, "http-secret");
        }
    }
}
async fn report(ep: Endpoint) {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(ep.settings.request_timeout_seconds))
        .build()
        .unwrap();
    let mut events = ep
        .app
        .events
        .scoped(&ep.record.id.to_string())
        .onebot_events(&ep.record.uin);
    let drive = async {
        loop {
            let v = match events.recv().await {
                Ok(v) => v,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    *ep.stats.last_error.lock().unwrap() = Some("HTTP_POST_EVENT_GAP");
                    adapter_log(&ep, "http_post", "disconnected", "HTTP_POST_EVENT_GAP");
                    continue;
                }
                Err(_) => break,
            };
            if !ep.settings.accepts(&v) {
                continue;
            }
            let Ok(body) = serde_json::to_vec(v.as_ref()) else {
                continue;
            };
            let mut req = client
                .post(&ep.settings.post_url)
                .header("X-Self-ID", &ep.record.uin)
                .header(header::CONTENT_TYPE, "application/json")
                .body(body.clone());
            if !ep.settings.post_token.is_empty() {
                req = req.bearer_auth(&ep.settings.post_token)
            }
            if !ep.settings.http_secret.is_empty() {
                type HmacSha1 = hmac::Hmac<sha1::Sha1>;
                if let Ok(mut signer) = HmacSha1::new_from_slice(ep.settings.http_secret.as_bytes())
                {
                    signer.update(&body);
                    req = req.header(
                        "X-Signature",
                        format!("sha1={}", hex::encode(signer.finalize().into_bytes())),
                    );
                }
            }
            let ok = req.send().await.is_ok_and(|r| r.status().is_success());
            let was_ok = ep.stats.post.swap(ok, Ordering::Relaxed);
            if !ok {
                *ep.stats.last_error.lock().unwrap() = Some("HTTP_POST_FAILED");
                adapter_log(&ep, "http_post", "disconnected", "HTTP_POST_FAILED");
            } else if !was_ok {
                *ep.stats.last_error.lock().unwrap() = None;
                adapter_log(&ep, "http_post", "connected", "HTTP_POST_RECOVERED");
            }
        }
    };
    tokio::select! {_=ep.stop.cancelled()=>{},_=drive=>{}}
}

#[cfg(test)]
mod behavior_tests;
#[cfg(test)]
mod global_tests;
#[cfg(test)]
mod lifecycle_tests;
#[cfg(test)]
mod multiple_tests;
#[cfg(test)]
mod transaction_tests;
#[cfg(test)]
mod transport_tests;
