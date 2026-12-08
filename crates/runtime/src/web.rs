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
fn web_oidb_response(data: &[u8], method: u32) -> Result<Vec<codec::Field>> {
    core::oidb::response(data, 0x102a, method, true).map_err(|e| {
        // 0x102a_0 explicitly refuses domains outside this client's permissions.
        // Keep other OIDB failures distinct, including client-key failures.
        if method == 0 && e.code == "OIDB_REJECTED" {
            if let Ok(env) = codec::decode(data, 128) {
                if codec::scalar(&env, 3).ok().flatten() == Some(1003)
                    && codec::blob(&env, 5).ok().flatten() == Some(b"domain no permission")
                {
                    return fail("WEB_DOMAIN_DENIED", Delivery::ServerRejected);
                }
            }
        }
        after(e)
    })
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
    #[cfg(test)]
    pub(crate) http_origin: Option<Url>,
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
        // Cookies and generation checks stay in Session. This shared transport
        // has no cookie jar or default credentials.
        static HTTP: std::sync::Mutex<Option<Client>> = std::sync::Mutex::new(None);
        let client = {
            let mut shared = HTTP.lock().unwrap();
            if shared.is_none() {
                // Cache success only, so a failed initialization can be retried.
                // Serialize construction to avoid concurrent duplicate pools.
                *shared = Some(
                    Client::builder()
                        .timeout(Duration::from_secs(15))
                        .connect_timeout(Duration::from_secs(5))
                        .redirect(reqwest::redirect::Policy::none())
                        .no_proxy()
                        .user_agent("Mozilla/5.0 QQ/9.9.32 Tong/0.3")
                        .pool_max_idle_per_host(2)
                        .pool_idle_timeout(Duration::from_secs(15))
                        .build()
                        .map_err(|_| fail("WEB_CLIENT", Delivery::NotSent))?,
                );
            }
            shared.as_ref().unwrap().clone()
        };
        Ok(Self {
            account,
            generation: status.generation,
            uin: uin.into(),
            domain: cookie_domain.into(),
            client,
            cookies: BTreeMap::new(),
            #[cfg(test)]
            http_origin: None,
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
        web_oidb_response(&r.body, method)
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
        #[cfg(test)]
        if let Some(origin) = &self.http_origin {
            let mut wire = origin.clone();
            wire.set_path(&format!("/{}{}", url.host_str().unwrap(), url.path()));
            wire.set_query(url.query());
            return Ok(wire);
        }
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
        self.login_with_ticket_requirement(true).await
    }
    /// OneBot cookie exports can use shared skey/uin even when QQ declines to
    /// issue an optional p_skey. Business sessions still require a domain ticket.
    pub async fn login_cookies(&mut self) -> Result<()> {
        self.login_with_ticket_requirement(false).await
    }
    async fn login_with_ticket_requirement(&mut self, require_ticket: bool) -> Result<()> {
        self.login_jump(&self.domain.clone()).await?;
        if self.cookie("p_skey").is_none_or(|s| s.is_empty()) {
            match self.domain_ticket().await {
                Ok(value) => {
                    self.cookies
                        .insert(("p_skey".into(), self.domain.clone()), value.to_string());
                }
                Err(e)
                    if !require_ticket
                        && matches!(e.code, "WEB_DOMAIN_DENIED" | "WEB_PSKEY_MISSING") => {}
                Err(e) => return Err(e),
            }
        }
        self.validate_owner()?;
        // Some permitted domains (e.g. docs.qq.com) issue a domain ticket but
        // skip web SSO in /jump. Obtain shared .qq.com cookies once through the
        // group login landing. The jar still filters for the original domain;
        // a qun.qq.com p_skey must never replace that domain's ticket.
        if self.needs_shared_login() {
            self.login_jump("qun.qq.com").await?;
        }
        self.validate_cookies()?;
        if require_ticket && self.cookie("p_skey").is_none_or(|v| v.is_empty()) {
            return Err(fail("WEB_PSKEY_MISSING", Delivery::Unknown));
        }
        self.check(true).await
    }
    fn needs_shared_login(&self) -> bool {
        (self.domain == "qq.com" || self.domain.ends_with(".qq.com"))
            && self.domain != "qun.qq.com"
            && (self.cookie("skey").is_none_or(|v| v.is_empty())
                || self.cookie("uin").is_none_or(|v| v.is_empty()))
    }
    fn collect_cookies(&mut self, headers: &header::HeaderMap, origin: &str) -> Result<()> {
        for value in headers.get_all(header::SET_COOKIE) {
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
        Ok(())
    }
    async fn login_jump(&mut self, landing_domain: &str) -> Result<()> {
        let mut key = self.client_key().await?;
        let mut url = Url::parse("https://ssl.ptlogin2.qq.com/jump").unwrap();
        url.query_pairs_mut().extend_pairs([
            ("ptlang", "1033"),
            ("clientuin", &self.uin),
            ("clientkey", key["clientKey"].as_str().unwrap()),
            ("keyindex", key["keyIndex"].as_str().unwrap()),
            (
                "u1",
                &format!("https://{landing_domain}/{}/infocenter", self.uin),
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
            self.collect_cookies(response.headers(), origin)?;
            // Required cookies have already arrived; the landing page is unnecessary.
            if self.cookie("skey").is_some_and(|s| !s.is_empty())
                && self.cookie("uin").is_some_and(|s| !s.is_empty())
                && (landing_domain != self.domain
                    || self.cookie("p_skey").is_some_and(|s| !s.is_empty()))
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
        Ok(())
    }
    fn validate_owner(&self) -> Result<()> {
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
        Ok(())
    }
    fn validate_cookies(&self) -> Result<()> {
        self.validate_owner()?;
        // No fabricated skey or cookies; missing authentication is explicit.
        if self.cookie("skey").is_none_or(|v| v.is_empty()) || self.cookie("uin").is_none() {
            return Err(fail("WEB_COOKIE_MISSING", Delivery::Unknown));
        }
        Ok(())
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
    fn fixture(domain: &str) -> (tempfile::TempDir, Session) {
        let root = tempfile::tempdir().unwrap();
        let session = Session {
            account: Account::new(root.path().join(".private"), crate::Events::new(), false),
            generation: 0,
            uin: "12345678".into(),
            domain: domain.into(),
            client: Client::new(),
            cookies: BTreeMap::new(),
            http_origin: None,
        };
        (root, session)
    }
    fn headers(values: &[&str]) -> header::HeaderMap {
        let mut headers = header::HeaderMap::new();
        for value in values {
            headers.append(header::SET_COOKIE, value.parse().unwrap());
        }
        headers
    }
    #[test]
    fn shared_login_fills_docs_cookies_without_replacing_its_ticket() {
        let (_root, mut session) = fixture("docs.qq.com");
        session.cookies.insert(
            ("p_skey".into(), "docs.qq.com".into()),
            "docs-ticket".into(),
        );
        assert!(session.needs_shared_login());
        assert_eq!(
            session.validate_cookies().unwrap_err().code,
            "WEB_COOKIE_MISSING"
        );
        session
            .collect_cookies(
                &headers(&[
                    "skey=shared-key; Domain=qq.com; Path=/",
                    "uin=o012345678; Domain=qq.com; Path=/",
                    "pt2gguin=private; Domain=ptlogin2.qq.com; Path=/",
                ]),
                "ssl.ptlogin2.qq.com",
            )
            .unwrap();
        session
            .collect_cookies(
                &headers(&[
                    "p_skey=qun-ticket; Domain=qun.qq.com; Path=/",
                    "p_skey=; Domain=qq.com; Path=/; Max-Age=0",
                ]),
                "ptlogin2.qun.qq.com",
            )
            .unwrap();
        assert!(!session.needs_shared_login());
        session.validate_cookies().unwrap();
        assert_eq!(session.cookie("p_skey"), Some("docs-ticket"));
        assert_eq!(session.cookie("skey"), Some("shared-key"));
        assert_eq!(session.token(false).unwrap(), bkn("docs-ticket"));
        assert_eq!(session.token(true).unwrap(), bkn("shared-key"));
        assert!(!session.cookie_header().contains("qun-ticket"));
        assert!(!session.cookie_header().contains("private"));
        session
            .collect_cookies(
                &headers(&["p_skey=; Domain=docs.qq.com; Path=/; Max-Age=0"]),
                "docs.qq.com",
            )
            .unwrap();
        session.validate_cookies().unwrap();
        assert_eq!(session.token(false).unwrap(), bkn("shared-key"));
    }
    #[test]
    fn shared_login_respects_scope_expiry_and_owner() {
        let (_root, mut session) = fixture("docs.qq.com");
        session
            .collect_cookies(
                &headers(&[
                    "skey=expired; Domain=qq.com; Path=/; Max-Age=0",
                    "uin=o12345678; Domain=qq.com; Path=/",
                ]),
                "ssl.ptlogin2.qq.com",
            )
            .unwrap();
        assert!(session.needs_shared_login());
        assert_eq!(
            session.validate_cookies().unwrap_err().code,
            "WEB_COOKIE_MISSING"
        );
        session
            .collect_cookies(
                &headers(&[
                    "skey=valid; Domain=qq.com; Path=/",
                    "uin=o99999999; Domain=qq.com; Path=/",
                ]),
                "ssl.ptlogin2.qq.com",
            )
            .unwrap();
        assert_eq!(
            session.validate_cookies().unwrap_err().code,
            "WEB_OWNER_MISMATCH"
        );
        for domain in ["weiyun.com", "collector.weiyun.com", "qun.qq.com"] {
            let (_root, session) = fixture(domain);
            assert!(!session.needs_shared_login());
        }
    }
    #[test]
    fn only_explicit_domain_permission_rejection_gets_domain_error() {
        let envelope = |service, method, code, message| {
            [
                codec::uint(1, service),
                codec::uint(2, method),
                codec::uint(3, code),
                codec::bytes(5, message),
            ]
            .concat()
        };
        let data = envelope(0x102a, 0, 1003, "domain no permission");
        let error = web_oidb_response(&data, 0).unwrap_err();
        assert_eq!(error.code, "WEB_DOMAIN_DENIED");
        assert_eq!(error.delivery, Delivery::ServerRejected);
        for data in [
            envelope(0x102a, 0, 1004, "domain no permission"),
            envelope(0x102a, 0, 1003, "other rejection"),
        ] {
            assert_eq!(
                web_oidb_response(&data, 0).unwrap_err().code,
                "OIDB_REJECTED"
            );
        }
        assert_eq!(
            web_oidb_response(&envelope(0x102a, 1, 1003, "domain no permission"), 1)
                .unwrap_err()
                .code,
            "OIDB_REJECTED"
        );
        assert_eq!(
            web_oidb_response(&envelope(0x9999, 0, 1003, "domain no permission"), 0)
                .unwrap_err()
                .code,
            "OIDB_RESPONSE_MISMATCH"
        );
    }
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
