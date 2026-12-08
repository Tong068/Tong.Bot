//! Deployment-wide music-card signing endpoint, independent of QQ session signing.
use super::*;

pub(crate) const DEFAULT_URL: &str =
    "https://api-arksign.9e.nz:442/music_card/card?key=snowluma-wing-tong";

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MusicConfig {
    pub music_sign_url: String,
    pub revision: u64,
}

impl MusicConfig {
    pub fn endpoint(&self) -> &str {
        if self.music_sign_url.is_empty() {
            DEFAULT_URL
        } else {
            &self.music_sign_url
        }
    }

    fn view(&self) -> Value {
        json!({"musicSignUrl":self.music_sign_url,"defaultUrl":DEFAULT_URL,"revision":self.revision})
    }
}

fn normalize(value: &str) -> core::Result<String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(String::new());
    }
    let url = reqwest::Url::parse(value).map_err(|_| Error {
        code: "MUSIC_SIGN_URL_INVALID",
    })?;
    core::check(
        value.len() <= 8192
            && !value.chars().any(char::is_control)
            && matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none(),
        "MUSIC_SIGN_URL_INVALID",
    )?;
    // Keep path, query and their escaping intact: query parameters can carry the API key.
    Ok(value.to_owned())
}

pub(crate) fn load(root: &std::path::Path) -> core::Result<MusicConfig> {
    let Some(bytes) = store::read_private(root, "music.json")? else {
        return Ok(MusicConfig::default());
    };
    let mut config: MusicConfig = serde_json::from_slice(&bytes).map_err(|_| Error {
        code: "MUSIC_CONFIG_INVALID",
    })?;
    config.music_sign_url = normalize(&config.music_sign_url)?;
    Ok(config)
}

pub(super) fn routes() -> Router<Arc<App>> {
    Router::new().route("/admin/api/settings/music", get(read).put(save))
}

async fn read(State(app): State<Arc<App>>) -> Json<Value> {
    Json(app.music_settings.lock().await.view())
}

async fn save(State(app): State<Arc<App>>, body: Bytes) -> ApiResult<Json<Value>> {
    let mut input: MusicConfig =
        serde_json::from_slice(&body).map_err(|_| ApiError("INVALID_REQUEST", 400))?;
    input.music_sign_url = normalize(&input.music_sign_url)?;
    let mut saved = app.music_settings.lock().await;
    if input.revision != saved.revision {
        return Err(ApiError("MUSIC_REVISION_CONFLICT", 409));
    }
    input.revision = saved
        .revision
        .checked_add(1)
        .ok_or(ApiError("MUSIC_REVISION_CONFLICT", 409))?;
    store::write_private(
        &app.config.private_dir,
        "music.json",
        &serde_json::to_vec(&input).unwrap(),
    )?;
    let view = input.view();
    *saved = input;
    app.events
        .publish("settings-changed", json!({"code":"MUSIC_CONFIG_SAVED"}));
    Ok(Json(view))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn music_endpoint_preserves_keys_and_restores_saved_configuration() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(load(root.path()).unwrap().endpoint(), DEFAULT_URL);
        let url = "https://example.invalid:442/music_card/card?key=a%2Bb&format=json";
        assert_eq!(normalize(&format!("  {url}  ")).unwrap(), url);
        for invalid in [
            "ftp://example.invalid/card",
            "https://name:password@example.invalid",
            "https://example.invalid/#fragment",
            "not a URL",
            "https://example.invalid/a\nb",
        ] {
            assert!(normalize(invalid).is_err(), "{invalid}");
        }
        let saved = MusicConfig {
            music_sign_url: url.into(),
            revision: 3,
        };
        store::write_private(
            root.path(),
            "music.json",
            &serde_json::to_vec(&saved).unwrap(),
        )
        .unwrap();
        let restored = load(root.path()).unwrap();
        assert_eq!(restored.endpoint(), url);
        assert_eq!(restored.revision, 3);
    }
}
