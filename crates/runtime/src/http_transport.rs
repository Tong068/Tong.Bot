//! Transport substitution exists only in the explicitly selected synthetic build.
//! Business code constructs and validates the real URL before this boundary.
pub fn wire_url(url: &reqwest::Url) -> crate::core::Result<reqwest::Url> {
    #[cfg(feature = "synthetic-peer")]
    if !matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")) {
        let port = std::env::var("TONG_SYNTHETIC_WEB_PORT")
            .ok()
            .and_then(|v| v.parse::<u16>().ok())
            .filter(|v| *v > 0)
            .ok_or(crate::core::Error {
                code: "SYNTHETIC_WEB_NOT_CONFIGURED",
            })?;
        let host = url.host_str().ok_or(crate::core::Error {
            code: "MEDIA_URL_INVALID",
        })?;
        let mut wire =
            reqwest::Url::parse(&format!("http://127.0.0.1:{port}/{host}{}", url.path())).map_err(
                |_| crate::core::Error {
                    code: "MEDIA_URL_INVALID",
                },
            )?;
        wire.set_query(url.query());
        return Ok(wire);
    }
    Ok(url.clone())
}
