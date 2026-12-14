use super::*;
use std::sync::OnceLock;

const INVALID: &str = "QUOTA_INVALID_RESPONSE";
const NETWORK: &str = "QUOTA_NETWORK_ERROR";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Personal,
    Shared,
}

#[derive(Deserialize, Serialize)]
struct SignQuota {
    kind: Kind,
    quota: Option<u32>,
    used: Option<u32>,
    remaining: Option<u32>,
    any_account: bool,
}

#[derive(Deserialize)]
struct Envelope {
    code: i32,
    value: SignQuota,
}

pub(super) async fn read(State(app): State<Arc<App>>) -> Json<Value> {
    let Some(config) = app.settings.lock().await.clone() else {
        return Json(json!({"configured":false,"quota":null}));
    };
    response(json!({"configured":true}), fetch(&config).await)
}

pub(super) fn response(mut view: Value, quota: Result<Value, &'static str>) -> Json<Value> {
    match quota {
        Ok(value) => view["quota"] = value,
        Err(code) => {
            view["quota"] = Value::Null;
            view["quotaError"] = json!(code);
        }
    }
    Json(view)
}

fn transport_error(error: reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "QUOTA_TIMEOUT"
    } else {
        NETWORK
    }
}

pub(super) async fn fetch(config: &SignConfig) -> Result<Value, &'static str> {
    static HTTP: OnceLock<Result<reqwest::Client, reqwest::Error>> = OnceLock::new();
    let http = HTTP
        .get_or_init(|| {
            reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(8))
                .build()
        })
        .as_ref()
        .map_err(|_| NETWORK)?;
    let base = config.url.trim_end_matches('/');
    let mut reply = http
        .get(format!("{base}/api/tong/v1/account/quota"))
        .bearer_auth(&config.token)
        .send()
        .await
        .map_err(transport_error)?;
    match reply.status() {
        StatusCode::OK => {}
        StatusCode::NOT_FOUND => return Err("QUOTA_ENDPOINT_UNAVAILABLE"),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err("QUOTA_UNAUTHORIZED"),
        _ => return Err("QUOTA_REQUEST_FAILED"),
    }
    let mut bytes = Zeroizing::new(Vec::new());
    while let Some(chunk) = reply.chunk().await.map_err(transport_error)? {
        if bytes.len() + chunk.len() > 16 * 1024 {
            return Err(INVALID);
        }
        bytes.extend_from_slice(&chunk);
    }
    let Envelope { code, value } = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    let valid = match (&value.kind, value.any_account, value.quota, value.used) {
        (Kind::Shared, true, None, None) | (Kind::Personal, true, Some(_), Some(_)) => {
            value.remaining.is_none()
        }
        (Kind::Personal, false, Some(total), Some(used)) => {
            value.remaining == Some(total.saturating_sub(used))
        }
        _ => false,
    };
    if code != 0 || !valid {
        return Err(INVALID);
    }
    Ok(json!(value))
}
