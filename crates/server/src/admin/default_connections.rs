use super::*;
use std::collections::HashSet;
use tong_runtime::manager::Record;

const FILE: &str = "onebot-defaults.json";
const SCOPE: &str = "defaults";

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Defaults {
    revision: u64,
    connections: Vec<StoredConnection>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveDefaults {
    revision: u64,
    connections: Vec<DefaultConnectionInput>,
}

// Keep a typed boundary: deserializing through Value would silently discard
// duplicate JSON keys before ConnectionInput could reject them.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DefaultConnectionInput {
    id: Uuid,
    name: String,
    instance_id: String,
    kind: String,
    enabled: bool,
    host: Option<String>,
    port: Option<u16>,
    url: Option<String>,
    access_token: Option<String>,
    http_secret: Option<String>,
    heartbeat_seconds: Option<u64>,
    reconnect_seconds: Option<u64>,
    request_timeout_seconds: Option<u64>,
    report_self_message: Option<bool>,
    revision: Option<u64>,
}

impl DefaultConnectionInput {
    fn into_connection(self) -> (String, ConnectionInput) {
        (
            self.id.to_string(),
            ConnectionInput {
                name: self.name,
                instance_id: self.instance_id,
                kind: self.kind,
                enabled: self.enabled,
                host: self.host,
                port: self.port,
                url: self.url,
                access_token: self.access_token,
                http_secret: self.http_secret,
                heartbeat_seconds: self.heartbeat_seconds,
                reconnect_seconds: self.reconnect_seconds,
                request_timeout_seconds: self.request_timeout_seconds,
                report_self_message: self.report_self_message,
                revision: self.revision,
            },
        )
    }
}

fn load(app: &App) -> ApiResult<Defaults> {
    let Some(bytes) = store::read_private(&app.config.private_dir, FILE)? else {
        return Ok(Defaults::default());
    };
    let defaults: Defaults =
        serde_json::from_slice(&bytes).map_err(|_| ApiError("ONEBOT_DEFAULTS_INVALID", 500))?;
    let mut ids = HashSet::new();
    for row in &defaults.connections {
        if row.instance_id != SCOPE
            || Uuid::parse_str(&row.id).is_err()
            || !ids.insert(row.id.as_str())
        {
            return Err(ApiError("ONEBOT_DEFAULTS_INVALID", 500));
        }
    }
    validate_connection_set(&defaults.connections)
        .map_err(|_| ApiError("ONEBOT_DEFAULTS_INVALID", 500))?;
    Ok(defaults)
}

fn view(defaults: &Defaults) -> Value {
    let rows = defaults
        .connections
        .iter()
        .map(|row| {
            let mut value = connection_value(row);
            value["status"] = Value::Null;
            value
        })
        .collect::<Vec<_>>();
    json!({"revision":defaults.revision,"connections":rows})
}

pub(super) async fn get(State(app): State<Arc<App>>) -> ApiResult<Json<Value>> {
    Ok(Json(view(&load(&app)?)))
}

pub(super) async fn save(State(app): State<Arc<App>>, body: Bytes) -> ApiResult<Json<Value>> {
    let input: SaveDefaults =
        serde_json::from_slice(&body).map_err(|_| ApiError("INVALID_REQUEST", 400))?;
    let _gate = app.connection_gate.lock().await;
    let previous = load(&app)?;
    if input.revision != previous.revision {
        return Err(ApiError("ONEBOT_REVISION_CONFLICT", 409));
    }
    let mut ids = HashSet::new();
    let mut connections = Vec::with_capacity(input.connections.len());
    for node in input.connections {
        let (id, node) = node.into_connection();
        if !ids.insert(id.clone()) {
            return Err(ApiError("ONEBOT_DEFAULT_ID_INVALID", 422));
        }
        core::check(node.instance_id == SCOPE, "ONEBOT_DEFAULTS_INVALID")?;
        let old = previous.connections.iter().find(|row| row.id == id);
        if node.revision.is_some() && node.revision != old.map(|row| row.revision) {
            return Err(ApiError("ONEBOT_REVISION_CONFLICT", 409));
        }
        connections.push(connection_from_input(node, old, id, SCOPE.into())?);
    }
    validate_connection_set(&connections)?;
    let defaults = Defaults {
        revision: previous
            .revision
            .checked_add(1)
            .ok_or(ApiError("ONEBOT_REVISION_CONFLICT", 409))?,
        connections,
    };
    // No awaits after writing: saving a template never starts or changes an adapter.
    store::write_private(
        &app.config.private_dir,
        FILE,
        &serde_json::to_vec(&defaults).unwrap(),
    )?;
    Ok(Json(view(&defaults)))
}

/// Copy once, while the caller holds connection_gate. An empty account file is
/// an intentional initialized configuration, so deleting the last node or
/// changing the template cannot re-seed an existing account on restart.
pub(crate) async fn inherit(app: &Arc<App>, record: &Record) -> ApiResult<bool> {
    let root = app.manager()?.root_for(record);
    if store::read_private(&root, "onebot.json")?.is_some() {
        return Ok(false);
    }
    let defaults = load(app);
    if defaults
        .as_ref()
        .is_ok_and(|defaults| defaults.connections.is_empty())
    {
        // Without a template, keep the existing runtime loader's legacy
        // compatibility instead of requiring the newer management row shape.
        return Ok(false);
    }
    let old = load_connections(app).map_err(|error| {
        if error.0 == "ONEBOT_CONFIG_INVALID" {
            ApiError("ONEBOT_CONFIG_INVALID", 422)
        } else {
            error
        }
    })?;
    let instance_id = record.id.to_string();
    if old.iter().any(|row| row.instance_id == instance_id) {
        // A centrally saved account configuration is also authoritative. This
        // covers recovery between the central write and account-file write.
        return Ok(false);
    }
    let defaults = defaults?;
    let mut ports = onebot_net::configured_listener_ports(app).await?;
    ports.extend(
        old.iter()
            .filter(|row| matches!(row.kind.as_str(), "http_api" | "forward_ws"))
            .map(|row| row.port),
    );
    let mut next = old.clone();
    let mut copied_ids = Vec::new();
    for mut row in defaults.connections {
        row.id = Uuid::new_v4().to_string();
        row.instance_id = instance_id.clone();
        row.revision = 1;
        if matches!(row.kind.as_str(), "http_api" | "forward_ws") && row.port >= 1024 {
            row.port = (row.port..=u16::MAX)
                .find(|port| !ports.contains(port))
                .ok_or(ApiError("ONEBOT_PORT_EXHAUSTED", 409))?;
            ports.insert(row.port);
        }
        copied_ids.push(row.id.clone());
        next.push(row);
    }
    validate_connection_set(&next)?;
    let original = store::read_private(&app.config.private_dir, "onebot-connections.json")?;
    save_connections(app, &next)?;
    let configured = next.iter().map(adapter_value).collect::<Vec<_>>();
    if let Err(error) =
        onebot_net::apply_account_connections(app, record.clone(), &configured, &copied_ids).await
    {
        match original {
            Some(bytes) => {
                store::write_private(&app.config.private_dir, "onebot-connections.json", &bytes)?
            }
            None => {
                store::remove_private(&app.config.private_dir, "onebot-connections.json")?;
            }
        }
        // configure rolls transports back; remove its empty entry so the
        // watcher can retry initialization after the underlying error is fixed.
        app.adapters.remove(record.id).await;
        return Err(error);
    }
    Ok(true)
}

#[cfg(test)]
mod tests;
