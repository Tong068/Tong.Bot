//! Parse server data from the dress page without evaluating remote JavaScript.
use super::*;
fn optional(v: &Value, key: &str, default: Value) -> Result<Value, Value> {
    match v.get(key) {
        None => Ok(default),
        Some(value)
            if (default.is_string() && value.is_string())
                || (default.is_boolean() && value.is_boolean())
                || (default.is_number() && value.is_number()) =>
        {
            Ok(value.clone())
        }
        _ => Err(failed(100, "FRIEND_DRESS_FORMAT")),
    }
}
fn parse(html: &str, target: &str) -> Result<Value, Value> {
    let rest = html
        .split_once("window.__INITIAL_ASYNCDATA__")
        .ok_or_else(|| failed(100, "FRIEND_DRESS_PARSE"))?
        .1
        .trim_start();
    let rest = rest
        .strip_prefix('=')
        .ok_or_else(|| failed(100, "FRIEND_DRESS_PARSE"))?
        .trim_start();
    let mut decoder = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
    let data = decoder
        .next()
        .ok_or_else(|| failed(100, "FRIEND_DRESS_PARSE"))?
        .map_err(|_| failed(100, "FRIEND_DRESS_PARSE"))?;
    if data["targetUin"].as_str() != Some(target) {
        return Err(failed(100, "FRIEND_DRESS_UIN_MISMATCH"));
    }
    let mut items = Vec::new();
    for row in web::list(&data["rawUsingList"], false)? {
        web::object(row)?;
        let app = row["appId"]
            .as_u64()
            .ok_or_else(|| failed(100, "FRIEND_DRESS_FORMAT"))?;
        if matches!(app, 2 | 5 | 23) {
            continue;
        }
        let kind = match app {
            4 => "挂件".into(),
            15 => "名片".into(),
            17 => "来电".into(),
            22 => "彩色屏保".into(),
            47 => "头像双击动作".into(),
            352 => "输入状态".into(),
            _ => format!("appId={app}"),
        };
        let image = optional(row, "image", json!(""))?;
        let mut video = String::new();
        for path in ["/extrainfo", "/extraappinfo", "/extraappinfo/extraInfo"] {
            if let Some(v) = row.pointer(path) {
                web::object(v)?;
            }
        }
        if let Some(value) = row.pointer("/extraappinfo/extraInfo/immersiveMaterial") {
            let encoded = web::string(value)?;
            if !encoded.is_empty() {
                let material: Value = serde_json::from_str(encoded)
                    .map_err(|_| failed(100, "FRIEND_DRESS_FORMAT"))?;
                video = web::nonempty(&material["videoUrl"])?.into();
            }
        }
        if video.is_empty() && app == 17 {
            let url = image.as_str().unwrap();
            for suffix in ["/web_image.jpg", "/image.jpg"] {
                if let Some(base) = url.strip_suffix(suffix) {
                    video = format!("{base}/media.mp4");
                    break;
                }
            }
        }
        let price = match row.get("extrainfo") {
            None => json!(0),
            Some(v) => optional(v, "price", json!(0))?,
        };
        items.push(json!({"app_id":app,"kind":kind,"item_id":optional(row,"itemId",json!(0))?,"name":optional(row,"name",json!(""))?,"preview_url":image,"video_url":video,"price":price}));
    }
    Ok(
        json!({"target_uin":target,"is_svip":optional(&data,"isSvip",json!(false))?,"avatar_url":optional(&data,"avatarImage",json!(""))?,"items":items}),
    )
}
pub(super) async fn execute(app: &App, r: &Record, p: &Value) -> Result<Value, Value> {
    let target = id(p, "user_id")?.to_string();
    let session = web::session(app, r, "vip.qq.com").await?;
    let query = web::form(&[
        ("fromPage", "1".into()),
        ("enteranceId", "aio".into()),
        ("fontEffectId", "0".into()),
        ("chatId", target.clone()),
        ("widgetId", "0".into()),
        ("targetUin", target.clone()),
        ("isGroup", "0".into()),
        ("bgId", "custom".into()),
    ]);
    let html = session
        .request(
            reqwest::Method::GET,
            &format!("https://zb.vip.qq.com/v2/pages/aioDressPage?{query}"),
            None,
            "",
            &[("Accept", "text/html".into())],
        )
        .await
        .map_err(request_error)?;
    parse(&html, &target)
}
