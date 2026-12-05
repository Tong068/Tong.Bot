//! QQ web access derived exclusively from the current Rust account connection.
//! No cookie persistence, redirects on business calls, retries, or raw logging.
use crate::{
    account::Account,
    core::{
        self, codec,
        message_actions::{rows, scalar, text},
    },
    transport::{Delivery, RequestError},
};
use reqwest::{Client, Method, Url, header};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use zeroize::Zeroize;

type Result<T> = std::result::Result<T, RequestError>;
fn fail(code: &'static str, delivery: Delivery) -> RequestError {
    RequestError { code, delivery }
}
fn before(e: core::Error) -> RequestError {
    fail(e.code, Delivery::NotSent)
}
fn after(e: core::Error) -> RequestError {
    fail(
        e.code,
        if e.code == "OIDB_REJECTED" {
            Delivery::ServerRejected
        } else {
            Delivery::Unknown
        },
    )
}
pub fn bkn(key: &str) -> u32 {
    key.encode_utf16()
        .fold(5381u32, |h, c| h.wrapping_mul(33).wrapping_add(c.into()))
        & 0x7fffffff
}
pub fn domain(value: &str) -> core::Result<()> {
    core::check(
        value.len() <= 253
            && (value == "qq.com"
                || value.ends_with(".qq.com")
                || matches!(value, "weiyun.com" | "collector.weiyun.com"))
            && value.split('.').all(|s| {
                !s.is_empty()
                    && s.len() <= 63
                    && !s.starts_with('-')
                    && !s.ends_with('-')
                    && s.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            }),
        "WEB_DOMAIN_INVALID",
    )
}
fn allowed_url(url: &Url) -> core::Result<()> {
    core::check(
        url.scheme() == "https"
            && url.port_or_known_default() == Some(443)
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none(),
        "WEB_URL_INVALID",
    )?;
    domain(url.host_str().ok_or(core::Error {
        code: "WEB_URL_INVALID",
    })?)
}

pub struct Session {
    account: Arc<Account>,
    generation: u64,
    uin: String,
    domain: String,
    client: Client,
    cookies: BTreeMap<(String, String), String>,
}
impl Drop for Session {
    fn drop(&mut self) {
        for v in self.cookies.values_mut() {
            v.zeroize();
        }
    }
}
impl Session {
    pub async fn new(account: Arc<Account>, uin: &str, cookie_domain: &str) -> Result<Self> {
        domain(cookie_domain).map_err(before)?;
        let status = account.status().await;
        if !status.online {
            return Err(fail("ACCOUNT_OFFLINE", Delivery::NotSent));
        }
        let client = Client::builder()
            .timeout(Duration::from_secs(15))
            .connect_timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .user_agent("Mozilla/5.0 QQ/9.9.32 Tong/0.3")
            .build()
            .map_err(|_| fail("WEB_CLIENT", Delivery::NotSent))?;
        Ok(Self {
            account,
            generation: status.generation,
            uin: uin.into(),
            domain: cookie_domain.into(),
            client,
            cookies: BTreeMap::new(),
        })
    }
    async fn valid(&self) -> bool {
        let s = self.account.status().await;
        s.online && s.generation == self.generation
    }
    async fn check(&self, sent: bool) -> Result<()> {
        if self.valid().await {
            Ok(())
        } else {
            Err(fail(
                "WEB_CONNECTION_CHANGED",
                if sent {
                    Delivery::Unknown
                } else {
                    Delivery::NotSent
                },
            ))
        }
    }
    async fn watch<T>(&self, future: impl std::future::Future<Output = Result<T>>) -> Result<T> {
        tokio::pin!(future);
        loop {
            tokio::select! { biased;
                result=&mut future=> {self.check(true).await?; return result},
                _=tokio::time::sleep(Duration::from_millis(100))=>self.check(true).await?,
            }
        }
    }
    async fn oidb(&self, method: u32, body: Vec<u8>) -> Result<Vec<codec::Field>> {
        self.check(false).await?;
        let r = self
            .account
            .request(
                format!("OidbSvcTrpcTcp.0x102a_{method}"),
                core::oidb::request(0x102a, method, &body, false),
            )
            .await?;
        self.check(true).await?;
        core::oidb::response(&r.body, 0x102a, method, true).map_err(after)
    }
    pub async fn client_key(&self) -> Result<Value> {
        let f = self.oidb(1, vec![]).await?;
        let key = text(&f, 3).map_err(after)?;
        if key.is_empty() || key.len() > 4096 || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(fail("WEB_CLIENT_KEY_INVALID", Delivery::Unknown));
        }
        let index = scalar(&f, 2).map_err(after)?;
        let expires = scalar(&f, 4).map_err(after)?;
        Ok(
            json!({"clientKey":key,"keyIndex":if index==0 {19}else{index}.to_string(),"expireTime":if expires==0 {1800}else{expires}.to_string()}),
        )
    }
    /// Obtain the exact requested domain ticket through this owner's SSO channel.
    pub async fn domain_ticket(&self) -> Result<zeroize::Zeroizing<String>> {
        let f = self.oidb(0, codec::bytes(1, &self.domain)).await?;
        let mut found = None;
        for row in rows(&f, 1).map_err(after)? {
            if text(&row, 1).map_err(after)? == self.domain {
                if found.is_some() {
                    return Err(fail("WEB_PSKEY_DUPLICATE", Delivery::Unknown));
                }
                found = Some(text(&row, 2).map_err(after)?);
            }
        }
        let value = found
            .filter(|v| !v.is_empty())
            .ok_or_else(|| fail("WEB_PSKEY_MISSING", Delivery::Unknown))?;
        safe_value(&value).map_err(after)?;
        Ok(zeroize::Zeroizing::new(value))
    }
    // This substitution is compiled only into the explicit synthetic-peer binary.
    fn wire_url(&self, url: &Url) -> Result<Url> {
        allowed_url(url).map_err(before)?;
        #[cfg(feature = "synthetic-peer")]
        {
            let port = std::env::var("TONG_SYNTHETIC_WEB_PORT")
                .ok()
                .and_then(|v| v.parse::<u16>().ok())
                .filter(|p| *p != 0)
                .ok_or_else(|| fail("SYNTHETIC_WEB_NOT_CONFIGURED", Delivery::NotSent))?;
            let mut wire = Url::parse(&format!(
                "http://127.0.0.1:{port}/{}{}",
                url.host_str().unwrap(),
                url.path()
            ))
            .map_err(|_| fail("WEB_URL_INVALID", Delivery::NotSent))?;
            wire.set_query(url.query());
            Ok(wire)
        }
        #[cfg(not(feature = "synthetic-peer"))]
        {
            Ok(url.clone())
        }
    }
    pub async fn login(&mut self) -> Result<()> {
        let mut key = self.client_key().await?;
        let mut url = Url::parse("https://ssl.ptlogin2.qq.com/jump").unwrap();
        url.query_pairs_mut().extend_pairs([
            ("ptlang", "1033"),
            ("clientuin", &self.uin),
            ("clientkey", key["clientKey"].as_str().unwrap()),
            ("keyindex", key["keyIndex"].as_str().unwrap()),
            (
                "u1",
                &format!("https://{}/{}/infocenter", self.domain, self.uin),
            ),
        ]);
        if let Value::String(v) = &mut key["clientKey"] {
            v.zeroize();
        }
        key["clientKey"] = Value::Null;
        for depth in 0..6 {
            self.check(false).await?;
            let wire = self.wire_url(&url)?;
            // Login redirect hops never receive cookies collected for a different origin.
            let request = self
                .client
                .get(wire)
                .header(header::ACCEPT_ENCODING, "identity");
            let response = self
                .watch(async {
                    request
                        .send()
                        .await
                        .map_err(|_| fail("WEB_LOGIN_IO", Delivery::Unknown))
                })
                .await?;
            let origin = url.host_str().unwrap();
            for value in response.headers().get_all(header::SET_COOKIE) {
                let value = value
                    .to_str()
                    .map_err(|_| fail("WEB_COOKIE_INVALID", Delivery::Unknown))?;
                if let Some((name, scope, value, expired)) =
                    cookie(value, origin, &self.domain).map_err(after)?
                {
                    if expired {
                        self.cookies.remove(&(name, scope));
                    } else {
                        self.cookies.insert((name, scope), value);
                    }
                }
            }
            // Required cookies have already arrived; the landing page is unnecessary.
            if self.cookie("skey").is_some_and(|s| !s.is_empty())
                && self.cookie("p_skey").is_some_and(|s| !s.is_empty())
            {
                break;
            }
            if !response.status().is_redirection() {
                break;
            }
            if depth == 5 {
                return Err(fail("WEB_REDIRECT_LIMIT", Delivery::Unknown));
            }
            let location = response
                .headers()
                .get(header::LOCATION)
                .and_then(|h| h.to_str().ok())
                .ok_or_else(|| fail("WEB_REDIRECT_INVALID", Delivery::Unknown))?;
            url = url
                .join(location)
                .map_err(|_| fail("WEB_REDIRECT_INVALID", Delivery::Unknown))?;
            allowed_url(&url).map_err(after)?;
        }
        if self.cookie("p_skey").is_none_or(|s| s.is_empty()) {
            let f = self.oidb(0, codec::bytes(1, &self.domain)).await?;
            let mut found = None;
            for row in rows(&f, 1).map_err(after)? {
                if text(&row, 1).map_err(after)? == self.domain {
                    if found.is_some() {
                        return Err(fail("WEB_PSKEY_DUPLICATE", Delivery::Unknown));
                    }
                    found = Some(text(&row, 2).map_err(after)?);
                }
            }
            let value = found
                .filter(|s| !s.is_empty())
                .ok_or_else(|| fail("WEB_PSKEY_MISSING", Delivery::Unknown))?;
            safe_value(&value).map_err(after)?;
            self.cookies
                .insert(("p_skey".into(), self.domain.clone()), value);
        }
        for name in ["uin", "p_uin"] {
            if let Some(value) = self.cookie(name) {
                let n = value
                    .strip_prefix('o')
                    .unwrap_or(value)
                    .trim_start_matches('0');
                if n != self.uin {
                    return Err(fail("WEB_OWNER_MISMATCH", Delivery::Unknown));
                }
            }
        }
        // No fabricated skey or cookies; missing authentication is explicit.
        if self.cookie("skey").is_none_or(|v| v.is_empty()) || self.cookie("uin").is_none() {
            return Err(fail("WEB_COOKIE_MISSING", Delivery::Unknown));
        }
        self.check(true).await
    }
    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.cookies
            .iter()
            .filter(|((key, _), _)| key == name)
            .max_by_key(|((_, scope), _)| scope.len())
            .map(|(_, value)| value.as_str())
    }
    pub fn cookie_header(&self) -> String {
        let names: std::collections::BTreeSet<_> =
            self.cookies.keys().map(|(k, _)| k.as_str()).collect();
        names
            .iter()
            .filter_map(|k| self.cookie(k).map(|v| format!("{k}={v}")))
            .collect::<Vec<_>>()
            .join("; ")
    }
    pub fn token(&self, skey_only: bool) -> core::Result<u32> {
        let key = if skey_only {
            self.cookie("skey")
        } else {
            self.cookie("p_skey")
                .filter(|s| !s.is_empty())
                .or_else(|| self.cookie("skey"))
        };
        Ok(bkn(key.filter(|v| !v.is_empty()).ok_or(core::Error {
            code: "WEB_COOKIE_MISSING",
        })?))
    }
    pub async fn request(
        &self,
        method: Method,
        url: &str,
        body: Option<String>,
        content_type: &str,
        headers: &[(&str, String)],
    ) -> Result<String> {
        self.request_bytes(
            method,
            url,
            body.map(String::into_bytes),
            content_type,
            headers,
        )
        .await
    }
    pub async fn request_bytes(
        &self,
        method: Method,
        url: &str,
        body: Option<Vec<u8>>,
        content_type: &str,
        headers: &[(&str, String)],
    ) -> Result<String> {
        let bytes = self
            .request_binary(method, url, body, content_type, headers, 4 * 1024 * 1024)
            .await?;
        String::from_utf8(bytes).map_err(|_| fail("WEB_UTF8", Delivery::Unknown))
    }
    pub async fn request_binary(
        &self,
        method: Method,
        url: &str,
        body: Option<Vec<u8>>,
        content_type: &str,
        headers: &[(&str, String)],
        limit: usize,
    ) -> Result<Vec<u8>> {
        if !(1..=16 * 1024 * 1024).contains(&limit) {
            return Err(fail("WEB_RESPONSE_LIMIT", Delivery::NotSent));
        }
        self.check(false).await?;
        let url = Url::parse(url).map_err(|_| fail("WEB_URL_INVALID", Delivery::NotSent))?;
        allowed_url(&url).map_err(before)?;
        let host = url.host_str().unwrap();
        if host != self.domain && !host.ends_with(&format!(".{}", self.domain)) {
            return Err(fail("WEB_COOKIE_SCOPE", Delivery::NotSent));
        }
        let mut request = self
            .client
            .request(method, self.wire_url(&url)?)
            .header(header::ACCEPT_ENCODING, "identity");
        if !headers
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case("cookie"))
        {
            let cookies = self.cookie_header();
            if !cookies.is_empty() {
                request = request.header(header::COOKIE, cookies);
            }
        }
        if let Some(body) = body {
            request = request
                .header(header::CONTENT_TYPE, content_type)
                .body(body);
        }
        for (key, value) in headers {
            request = request.header(*key, value);
        }
        self.watch(async {
            let mut response = request
                .send()
                .await
                .map_err(|_| fail("WEB_HTTP_IO", Delivery::Unknown))?;
            if !response.status().is_success() {
                return Err(fail("WEB_HTTP_REJECTED", Delivery::Unknown));
            }
            if response.content_length().is_some_and(|n| n > limit as u64) {
                return Err(fail("WEB_RESPONSE_LIMIT", Delivery::Unknown));
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| fail("WEB_HTTP_IO", Delivery::Unknown))?
            {
                if bytes.len() + chunk.len() > limit {
                    return Err(fail("WEB_RESPONSE_LIMIT", Delivery::Unknown));
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(bytes)
        })
        .await
    }
}
fn safe_value(s: &str) -> core::Result<()> {
    core::check(
        s.len() <= 16384
            && s.bytes()
                .all(|b| b.is_ascii_graphic() && b != b';' && b != b','),
        "WEB_COOKIE_INVALID",
    )
}
fn cookie(
    s: &str,
    origin: &str,
    target: &str,
) -> core::Result<Option<(String, String, String, bool)>> {
    let mut parts = s.split(';');
    let (name, value) = parts
        .next()
        .unwrap_or("")
        .split_once('=')
        .ok_or(core::Error {
            code: "WEB_COOKIE_INVALID",
        })?;
    core::check(
        !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
        "WEB_COOKIE_INVALID",
    )?;
    safe_value(value)?;
    let mut scope = origin;
    let mut domain_attribute = false;
    let mut root_path = true;
    let mut expires = false;
    let mut max_age = None;
    for part in parts {
        if let Some((key, value)) = part.trim().split_once('=') {
            if key.eq_ignore_ascii_case("domain") {
                scope = value.trim_start_matches('.');
                domain_attribute = true;
            }
            if key.eq_ignore_ascii_case("path") {
                root_path = value == "/";
            }
            if key.eq_ignore_ascii_case("expires") {
                expires = time::OffsetDateTime::parse(
                    value,
                    &time::format_description::well_known::Rfc2822,
                )
                .is_ok_and(|t| t <= time::OffsetDateTime::now_utc());
            }
            if key.eq_ignore_ascii_case("max-age") {
                max_age = value.parse::<i64>().ok();
            }
        }
    }
    domain(scope)?;
    // Browsers ignore Set-Cookie whose Domain is not a suffix of the response
    // origin. Login gateways also send clearing cookies for other QQ domains;
    // these must neither enter this jar nor invalidate valid same-domain cookies.
    if origin != scope && !origin.ends_with(&format!(".{scope}")) {
        return Ok(None);
    }
    let applies = if domain_attribute {
        target == scope || target.ends_with(&format!(".{scope}"))
    } else {
        target == scope
    };
    Ok((applies && root_path).then(|| {
        (
            name.to_owned(),
            scope.to_owned(),
            value.to_owned(),
            max_age.map_or(expires, |age| age <= 0),
        )
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn domains_and_cookie_scope() {
        for s in [
            "qq.com.evil.test",
            "evilqq.com",
            "qq.com:443",
            "https://qq.com",
            "qzone.qq.com/",
            ".qq.com",
            "x..qq.com",
        ] {
            assert!(domain(s).is_err());
        }
        assert!(domain("qzone.qq.com").is_ok());
        assert_eq!(
            cookie(
                "skey=value; Domain=.qq.com; Path=/; Secure",
                "ssl.ptlogin2.qq.com",
                "qzone.qq.com"
            )
            .unwrap(),
            Some(("skey".into(), "qq.com".into(), "value".into(), false))
        );
        assert_eq!(
            cookie(
                "p_skey=value; Domain=qun.qq.com; Path=/",
                "qun.qq.com",
                "qzone.qq.com"
            )
            .unwrap(),
            None
        );
        assert!(cookie("skey=x\r\nX:evil; Domain=.qq.com", "qq.com", "qq.com").is_err());
        assert_eq!(
            cookie("skey=value; Path=/", "ssl.ptlogin2.qq.com", "qzone.qq.com").unwrap(),
            None
        );
        assert_eq!(bkn("abc"), 193485963);
        assert_eq!(
            cookie(
                "p_skey=ignored; Domain=.qzone.qq.com; Path=/",
                "ssl.ptlogin2.qq.com",
                "qzone.qq.com"
            )
            .unwrap(),
            None
        );
    }
}
