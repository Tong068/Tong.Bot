//! Resolve OneBot music segments into signed JSON cards before QQ publication.
use super::*;
const CARD_LIMIT: usize = 65536;
const TIMEOUT: Duration = Duration::from_secs(15);

fn error(code: &str) -> Value {
    let mut value = failed(100, code);
    value["delivery"] = "not-sent".into();
    value
}

fn field<'a>(data: &'a Value, key: &str, required: bool) -> Result<&'a str, Value> {
    let value = match data.get(key) {
        None | Some(Value::Null) if !required => "",
        Some(Value::String(value)) => value,
        _ => return Err(error("MUSIC_SEGMENT_INVALID")),
    };
    if value.len() > CARD_LIMIT || value.contains('\0') || (required && value.trim().is_empty()) {
        return Err(error("MUSIC_SEGMENT_INVALID"));
    }
    Ok(value)
}

pub(super) fn payload(data: &Value) -> Result<Value, Value> {
    let kind = field(data, "type", true)?;
    let id = match data.get("id") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(value)) if value.len() <= CARD_LIMIT && !value.contains('\0') => {
            value.clone()
        }
        Some(Value::Number(value)) if value.is_u64() || value.is_i64() => value.to_string(),
        _ => return Err(error("MUSIC_SEGMENT_INVALID")),
    };
    let custom = kind == "custom"
        || (id.trim().is_empty()
            && ["url", "audio", "title", "image", "content"]
                .iter()
                .any(|key| data.get(key).is_some()));
    if custom {
        Ok(
            json!({"type":kind,"url":field(data,"url",true)?,"audio":field(data,"audio",true)?,
            "title":field(data,"title",true)?,"image":field(data,"image",false)?,"singer":field(data,"content",false)?}),
        )
    } else if !id.trim().is_empty() {
        Ok(json!({"type":kind,"id":id}))
    } else {
        Err(error("MUSIC_SEGMENT_INVALID"))
    }
}

fn http_error(cause: reqwest::Error) -> Value {
    // reqwest errors include the full URL; never expose its query credentials.
    error(if cause.is_timeout() {
        "MUSIC_SIGN_TIMEOUT"
    } else {
        "MUSIC_SIGN_HTTP_IO"
    })
}

async fn signed_card(
    client: &reqwest::Client,
    endpoint: &str,
    payload: &Value,
) -> Result<String, Value> {
    let mut response = client
        .post(endpoint)
        .json(payload)
        .send()
        .await
        .map_err(http_error)?;
    if !response.status().is_success() {
        let mut failure = error("MUSIC_SIGN_HTTP_REJECTED");
        failure["http_status"] = response.status().as_u16().into();
        return Err(failure);
    }
    if response
        .content_length()
        .is_some_and(|size| size > CARD_LIMIT as u64)
    {
        return Err(error("MUSIC_SIGN_CARD_SIZE"));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(http_error)? {
        if bytes.len() + chunk.len() > CARD_LIMIT {
            return Err(error("MUSIC_SIGN_CARD_SIZE"));
        }
        bytes.extend_from_slice(&chunk);
    }
    let text = String::from_utf8(bytes).map_err(|_| error("MUSIC_SIGN_CARD_INVALID"))?;
    let card: Value = serde_json::from_str(&text).map_err(|_| error("MUSIC_SIGN_CARD_INVALID"))?;
    // HTTP 200 with an API error envelope is not an Ark card.
    if !["app", "view"]
        .iter()
        .all(|key| card[key].as_str().is_some_and(|s| !s.trim().is_empty()))
    {
        return Err(error("MUSIC_SIGN_CARD_INVALID"));
    }
    Ok(text)
}

pub(super) async fn prepare(app: &App, parts: &mut [Value]) -> Result<(), Value> {
    let requests = parts
        .iter()
        .enumerate()
        .filter(|(_, part)| part["type"] == "music")
        .map(|(index, part)| payload(&part["data"]).map(|body| (index, body)))
        .collect::<Result<Vec<_>, _>>()?;
    if requests.is_empty() {
        return Ok(());
    }
    let endpoint = app.music_settings.lock().await.endpoint().to_owned();
    static HTTP: std::sync::OnceLock<Result<reqwest::Client, reqwest::Error>> =
        std::sync::OnceLock::new();
    let client = HTTP
        .get_or_init(|| {
            reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(5))
                .timeout(TIMEOUT)
                .redirect(reqwest::redirect::Policy::none())
                .build()
        })
        .as_ref()
        .map_err(|_| error("MUSIC_SIGN_HTTP_IO"))?;
    for (index, body) in requests {
        let text = signed_card(client, &endpoint, &body).await?;
        parts[index] = json!({"type":"json","data":{"data":text}});
    }
    Ok(())
}

#[cfg(test)]
mod tests;
