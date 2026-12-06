use axum::{
    Router,
    extract::Request,
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::Response,
};
use std::path::PathBuf;
use tower_http::services::{ServeDir, ServeFile};

pub(super) fn router(directory: PathBuf) -> Router {
    // Missing chunks must be 404s, never the SPA shell with an immutable cache policy.
    Router::new()
        .nest_service(
            "/assets",
            ServeDir::new(directory.join("assets"))
                .precompressed_br()
                .precompressed_gzip(),
        )
        .fallback_service(
            ServeDir::new(&directory)
                .precompressed_br()
                .precompressed_gzip()
                .append_index_html_on_directories(true)
                .fallback(
                    ServeFile::new(directory.join("index.html"))
                        .precompressed_br()
                        .precompressed_gzip(),
                ),
        )
        .layer(middleware::from_fn(cache_headers))
}

fn versioned_asset(path: &str) -> bool {
    let Some(file) = path.strip_prefix("/assets/") else {
        return false;
    };
    if file.contains('/') {
        return false;
    }
    let Some((stem, "js" | "css")) = file.rsplit_once('.') else {
        return false;
    };
    // Vite's default content hash is eight URL-safe characters. Limit long-lived
    // caching to generated files; HTML and public files must be revalidated.
    stem.len() > 9
        && stem.as_bytes()[stem.len() - 9] == b'-'
        && stem.as_bytes()[stem.len() - 8..]
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

async fn cache_headers(request: Request, next: Next) -> Response {
    let versioned = versioned_asset(request.uri().path());
    let mut response = next.run(request).await;
    let cache = if versioned
        && (response.status().is_success() || response.status() == StatusCode::NOT_MODIFIED)
    {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    response
        .headers_mut()
        .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use tower::ServiceExt;

    #[tokio::test]
    async fn static_encoding_cache_and_missing_chunks() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("assets")).unwrap();
        std::fs::write(root.path().join("index.html"), b"<html>shell</html>").unwrap();
        std::fs::write(root.path().join("assets/app-aB_cD-12.js"), b"original").unwrap();
        // Opaque fixture bytes verify selection without pulling a compression
        // dependency into the server. The browser check decodes actual build files.
        std::fs::write(root.path().join("assets/app-aB_cD-12.js.gz"), b"gzip").unwrap();
        std::fs::write(root.path().join("assets/app-aB_cD-12.js.br"), b"brotli").unwrap();
        let service = router(root.path().to_path_buf());
        for (accept, encoding, body) in [
            ("identity", None, b"original".as_slice()),
            ("gzip", Some("gzip"), b"gzip".as_slice()),
            ("br, gzip;q=0.5", Some("br"), b"brotli".as_slice()),
            ("gzip;q=0, br;q=0", None, b"original".as_slice()),
        ] {
            let response = service
                .clone()
                .oneshot(
                    Request::builder()
                        .uri("/assets/app-aB_cD-12.js")
                        .header(header::ACCEPT_ENCODING, accept)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()[header::VARY], "Accept-Encoding");
            assert_eq!(
                response.headers()[header::CACHE_CONTROL],
                "public, max-age=31536000, immutable"
            );
            assert_eq!(
                response
                    .headers()
                    .get(header::CONTENT_ENCODING)
                    .map(|v| v.to_str().unwrap()),
                encoding
            );
            assert!(
                response.headers()[header::CONTENT_TYPE]
                    .to_str()
                    .unwrap()
                    .contains("javascript")
            );
            assert_eq!(
                to_bytes(response.into_body(), 1024).await.unwrap().as_ref(),
                body
            );
        }
        for (path, status) in [
            ("/", StatusCode::OK),
            ("/index.html", StatusCode::OK),
            ("/route", StatusCode::OK),
            ("/assets/missing-aB_cD-12.js", StatusCode::NOT_FOUND),
        ] {
            let response = service
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), status);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-cache");
        }
    }
}
