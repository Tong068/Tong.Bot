//! Shared authenticated web helpers. Bodies/cookies are returned only to the caller.
use super::*;
pub(super) use tong_runtime::web::Session;
pub(super) fn error(e: Error) -> Value {
    let mut v = from_error(e.clone());
    v["delivery"] = if e.code == "WEB_BUSINESS_REJECTED" {
        "server-rejected"
    } else {
        "unknown"
    }
    .into();
    v
}
pub(super) async fn session(app: &App, r: &Record, domain: &str) -> Result<Session, Value> {
    authenticated_session(app, r, domain, true).await
}
async fn authenticated_session(
    app: &App,
    r: &Record,
    domain: &str,
    require_ticket: bool,
) -> Result<Session, Value> {
    let a = app
        .manager
        .as_ref()
        .unwrap()
        .account(Some(r.id))
        .await
        .map_err(from_error)?;
    let mut web = Session::new(a, &r.uin, domain)
        .await
        .map_err(request_error)?;
    let login = if require_ticket {
        web.login().await
    } else {
        web.login_cookies().await
    };
    login.map_err(|e| {
        let mut v = request_error(e);
        v["credential_delivery"] = v["delivery"].clone();
        v["delivery"] = "not-sent".into();
        v
    })?;
    Ok(web)
}
pub(super) fn form(p: &[(&str, String)]) -> String {
    let mut url = reqwest::Url::parse("https://qq.com/").unwrap();
    url.query_pairs_mut()
        .extend_pairs(p.iter().map(|(k, v)| (*k, v.as_str())));
    url.query().unwrap_or("").into()
}
pub(super) async fn fetch(
    web: &Session,
    url: &str,
    params: &[(&str, String)],
    post: bool,
) -> Result<Value, Value> {
    let text = web
        .request(
            if post {
                reqwest::Method::POST
            } else {
                reqwest::Method::GET
            },
            &if post {
                url.to_owned()
            } else {
                format!(
                    "{url}{}{}",
                    if url.contains('?') { "&" } else { "?" },
                    form(params)
                )
            },
            post.then(|| form(params)),
            "application/x-www-form-urlencoded",
            &[],
        )
        .await
        .map_err(request_error)?;
    core::web::jsonp(&text).map_err(error)
}
pub(super) fn string(v: &Value) -> Result<&str, Value> {
    v.as_str()
        .ok_or_else(|| error(Error { code: "WEB_FORMAT" }))
}
pub(super) fn nonempty(v: &Value) -> Result<&str, Value> {
    let s = string(v)?;
    if s.is_empty() {
        Err(error(Error {
            code: "WEB_FIELD_MISSING",
        }))
    } else {
        Ok(s)
    }
}
pub(super) fn uint(v: &Value) -> Result<u64, Value> {
    v.as_u64()
        .or_else(|| v.as_str()?.parse().ok())
        .filter(|n| *n <= 9007199254740991)
        .ok_or_else(|| error(Error { code: "WEB_FORMAT" }))
}
pub(super) fn object(v: &Value) -> Result<&serde_json::Map<String, Value>, Value> {
    v.as_object()
        .ok_or_else(|| error(Error { code: "WEB_FORMAT" }))
}
pub(super) fn list(v: &Value, optional: bool) -> Result<&[Value], Value> {
    if optional && v.is_null() {
        Ok(&[])
    } else {
        v.as_array()
            .map(Vec::as_slice)
            .ok_or_else(|| error(Error { code: "WEB_FORMAT" }))
    }
}
pub(super) fn success(v: &Value) -> Result<(), Value> {
    core::web::success(v, &["code", "subcode"]).map_err(error)
}
pub(super) fn value_id(v: &Value) -> Result<String, Value> {
    if let Some(s) = v.as_str() {
        if !s.trim().is_empty() {
            return Ok(s.into());
        }
    } else if let Ok(n) = uint(v) {
        return Ok(n.to_string());
    }
    Err(error(Error {
        code: "WEB_ID_MISSING",
    }))
}
pub(super) fn param<'a>(p: &'a Value, key: &str) -> Result<&'a str, Value> {
    let s = operations::string(p, key, None)?;
    if s.trim().is_empty() {
        Err(bad())
    } else {
        Ok(s)
    }
}
pub(super) fn cookie_domain<'a>(name: &str, p: &'a Value) -> Result<&'a str, Value> {
    let domain = if name == "get_csrf_token" {
        "qzone.qq.com"
    } else {
        let s = operations::string(p, "domain", Some("qun.qq.com"))?;
        if s.is_empty() { "qun.qq.com" } else { s }
    };
    tong_runtime::web::domain(domain).map_err(|_| bad())?;
    Ok(domain)
}
pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    let domain = cookie_domain(name, p)?;
    if name == "get_clientkey" {
        let a = app
            .manager
            .as_ref()
            .unwrap()
            .account(Some(r.id))
            .await
            .map_err(from_error)?;
        return Session::new(a, &r.uin, domain)
            .await
            .map_err(request_error)?
            .client_key()
            .await
            .map_err(request_error);
    }
    let web = authenticated_session(app, r, domain, false).await?;
    if name == "get_cookies" {
        return Ok(json!({"cookies":web.cookie_header()}));
    }
    let token = web.token(name == "get_csrf_token").map_err(from_error)?;
    Ok(if name == "get_csrf_token" {
        json!({"token":token})
    } else {
        json!({"cookies":web.cookie_header(),"token":token,"csrf_token":token})
    })
}
