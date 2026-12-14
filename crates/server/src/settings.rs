//! Durable signing configuration. Public responses never contain the token.
use super::*;
use serde::{Deserialize, Serialize};
use tong_runtime::remote::Endpoint;
use zeroize::Zeroizing;
pub(super) mod music;
mod quota;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SignConfig {
    url: String,
    // Read-only compatibility marker. New files contain no protocol selector.
    #[serde(default, skip_serializing)]
    protocol: Option<String>,
    token: String,
    pub(super) revision: u64,
}
impl Drop for SignConfig {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.token.zeroize();
    }
}
impl SignConfig {
    pub(super) fn endpoint(&self) -> core::Result<Endpoint> {
        check_protocol(self.protocol.as_deref())?;
        Endpoint::new_tong(&self.url, &self.token)
    }
    fn view(&self) -> Value {
        json!({"url":self.url,"hasToken":!self.token.is_empty(),"revision":self.revision,"configured":true})
    }
}
fn check_protocol(protocol: Option<&str>) -> core::Result<()> {
    core::check(
        protocol.is_none_or(|p| p == "tong-v1"),
        "SIGN_PROTOCOL_REMOVED",
    )
}
fn normalize_url(value: &str) -> core::Result<String> {
    let mut url = reqwest::Url::parse(value.trim()).map_err(|_| Error {
        code: "SIGN_URL_INVALID",
    })?;
    core::check(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "SIGN_URL_INVALID",
    )?;
    if matches!(url.path(), "/api" | "/api/") {
        url.set_path("/");
    }
    core::check(url.path() == "/", "SIGN_URL_INVALID")?;
    Ok(url.as_str().trim_end_matches('/').to_owned())
}
pub(super) fn load(root: &std::path::Path) -> core::Result<Option<SignConfig>> {
    if let Some(bytes) = store::read_private(root, "sign.json")? {
        let bytes = Zeroizing::new(bytes);
        let saved: SignConfig = serde_json::from_slice(&bytes).map_err(|_| Error {
            code: "SIGN_STORE_INVALID",
        })?;
        if saved
            .protocol
            .as_deref()
            .is_some_and(|protocol| protocol != "tong-v1")
        {
            // Do not send credentials from the removed API to Tong.sign.
            // Keep the original file until the administrator explicitly saves.
            tracing::warn!(
                operation = "sign-config",
                code = "SIGN_RECONFIGURATION_REQUIRED"
            );
            return Ok(None);
        }
        saved.endpoint()?;
        return Ok(Some(saved));
    }
    // Import previous deployments once; subsequent UI saves are authoritative.
    let Some(url) = std::env::var("TONG_BOT_SIGN_URL")
        .ok()
        .filter(|v| !v.trim().is_empty())
    else {
        return Ok(None);
    };
    check_protocol(
        std::env::var("TONG_BOT_SIGN_PROTOCOL")
            .ok()
            .filter(|v| !v.is_empty())
            .as_deref(),
    )?;
    let token = match std::env::var("TONG_BOT_SIGN_TOKEN")
        .ok()
        .filter(|v| !v.is_empty())
    {
        Some(token) => token,
        None => {
            let path = std::env::var("TONG_BOT_SIGN_TOKEN_FILE").map_err(|_| Error {
                code: "SIGN_TOKEN_INVALID",
            })?;
            std::fs::read_to_string(path)
                .map_err(|_| Error {
                    code: "SIGN_TOKEN_INVALID",
                })?
                .trim_end_matches(['\r', '\n'])
                .to_owned()
        }
    };
    let saved = SignConfig {
        url: normalize_url(&url)?,
        token,
        protocol: None,
        revision: 1,
    };
    saved.endpoint()?;
    store::write_private(
        root,
        "sign.json",
        &Zeroizing::new(serde_json::to_vec(&saved).unwrap()),
    )?;
    Ok(Some(saved))
}
pub(super) fn routes() -> Router<Arc<App>> {
    Router::new()
        .merge(music::routes())
        .route("/admin/api/settings/sign", get(read).put(save))
        .route("/admin/api/settings/sign/quota", get(quota::read))
        .route("/admin/api/settings/sign/test", post(test))
}
async fn read(State(app): State<Arc<App>>) -> Json<Value> {
    Json(
        app.settings
            .lock()
            .await
            .as_ref()
            .map(SignConfig::view)
            .unwrap_or_else(|| json!({"url":"","hasToken":false,"revision":0,"configured":false})),
    )
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SignInput {
    url: String,
    // Accept only the previous Tong.sign marker from an already-open browser.
    protocol: Option<String>,
    token: Option<String>,
    revision: u64,
}
fn candidate(input: SignInput, previous: &Option<SignConfig>) -> ApiResult<SignConfig> {
    check_protocol(input.protocol.as_deref())?;
    let revision = previous.as_ref().map_or(0, |c| c.revision);
    if revision != input.revision {
        return Err(ApiError("SIGN_REVISION_CONFLICT", 409));
    }
    let url = normalize_url(&input.url)?;
    let token = match input.token.filter(|v| !v.is_empty()) {
        Some(token) => token,
        None => {
            let previous = previous
                .as_ref()
                .ok_or(ApiError("SIGN_TOKEN_REQUIRED", 422))?;
            // Never forward the old secret to a newly entered server.
            if previous.url != url {
                return Err(ApiError("SIGN_TOKEN_REQUIRED", 422));
            }
            previous.token.clone()
        }
    };
    let saved = SignConfig {
        url,
        protocol: None,
        token,
        revision: revision + 1,
    };
    saved.endpoint()?;
    Ok(saved)
}
async fn save(State(app): State<Arc<App>>, body: Bytes) -> ApiResult<Json<Value>> {
    let input = serde_json::from_slice(&body).map_err(|_| ApiError("INVALID_REQUEST", 400))?;
    let mut saved = app.settings.lock().await;
    let next = candidate(input, &saved)?;
    let bytes = Zeroizing::new(serde_json::to_vec(&next).unwrap());
    app.manager()?
        .configure(next.endpoint()?, || {
            store::write_private(&app.config.private_dir, "sign.json", &bytes)
        })
        .await?;
    let view = next.view();
    *saved = Some(next);
    // Invalidate before releasing settings; old probes must never publish into
    // the replacement configuration, even when the address is unchanged.
    *app.sign_health.lock().await = Default::default();
    app.events
        .publish("settings-changed", json!({"code":"SIGN_CONFIG_SAVED"}));
    Ok(Json(view))
}
async fn test(State(app): State<Arc<App>>, body: Bytes) -> ApiResult<Json<Value>> {
    let input = serde_json::from_slice(&body).map_err(|_| ApiError("INVALID_REQUEST", 400))?;
    let config = {
        let saved = app.settings.lock().await;
        candidate(input, &saved)?
    };
    let endpoint = config.endpoint()?;
    let (health, quota) = tokio::try_join!(test_capabilities(&endpoint), async {
        Ok(quota::fetch(&config).await)
    })?;
    Ok(quota::response(health, quota))
}
async fn test_capabilities(endpoint: &Endpoint) -> ApiResult<Value> {
    let caps = tokio::time::timeout(
        Duration::from_secs(10),
        endpoint.capabilities(&Uuid::new_v4().to_string()),
    )
    .await
    .map_err(|_| ApiError("SIGNING_SERVER_TIMEOUT", 504))??;
    core::check(
        caps["role"] == "signing-service" && caps["profile"] == core::PROFILE,
        "SIGN_PROFILE_UNAVAILABLE",
    )?;
    Ok(json!({"healthy":true,"profile":core::PROFILE,"profiles":caps["profiles"]}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persisted_tong_configuration_survives_without_serializing_a_protocol() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for protocol in [None, Some("tong-v1")] {
            let mut value =
                json!({"url":"http://127.0.0.1:9","token":"fixture-token","revision":7});
            if let Some(protocol) = protocol {
                value["protocol"] = json!(protocol);
            }
            store::write_private(root, "sign.json", &serde_json::to_vec(&value).unwrap()).unwrap();
            let saved = load(root).unwrap().unwrap();
            assert_eq!(saved.revision, 7);
            assert_eq!(
                saved.endpoint().unwrap().transport_path(),
                "/api/tong/v1/contexts"
            );
            assert!(saved.view().get("protocol").is_none());
            assert!(saved.view().get("token").is_none());
            let input =
                serde_json::from_value(json!({"url":saved.url,"protocol":"tong-v1","revision":7}))
                    .unwrap();
            let next = candidate(input, &Some(saved)).unwrap_or_else(|e| panic!("{}", e.0));
            assert_eq!(next.token, "fixture-token");
            assert_eq!(next.revision, 8);
            assert!(
                serde_json::to_value(&next)
                    .unwrap()
                    .get("protocol")
                    .is_none()
            );
        }
    }

    #[test]
    fn removed_protocol_requires_explicit_reconfiguration_without_reusing_its_secret() {
        let dir = tempfile::tempdir().unwrap();
        let value = json!({"url":"http://127.0.0.1:9","protocol":"unsupported-v1","token":"old-fixture-token","revision":7});
        let bytes = serde_json::to_vec(&value).unwrap();
        store::write_private(dir.path(), "sign.json", &bytes).unwrap();
        let previous = load(dir.path()).unwrap();
        assert!(previous.is_none());
        assert_eq!(
            store::read_private(dir.path(), "sign.json")
                .unwrap()
                .unwrap(),
            bytes
        );
        let missing =
            serde_json::from_value(json!({"url":"http://127.0.0.1:9","revision":0})).unwrap();
        assert_eq!(
            candidate(missing, &previous).err().unwrap().0,
            "SIGN_TOKEN_REQUIRED"
        );
        let replacement = serde_json::from_value(
            json!({"url":"http://127.0.0.1:9","token":"new-fixture-token","revision":0}),
        )
        .unwrap();
        let next = candidate(replacement, &previous).unwrap_or_else(|e| panic!("{}", e.0));
        store::write_private(dir.path(), "sign.json", &serde_json::to_vec(&next).unwrap()).unwrap();
        let saved = load(dir.path()).unwrap().unwrap();
        assert_eq!(saved.token, "new-fixture-token");
        assert_eq!(saved.revision, 1);
    }
}
