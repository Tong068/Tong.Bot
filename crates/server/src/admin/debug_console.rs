//! Tong developer streams behind the existing admin session/CSRF boundary.
use super::*;
use futures_util::StreamExt;

pub(super) async fn activity(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> ApiResult<Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>>> {
    let auth = app.admin.as_ref().unwrap().clone();
    let (session_id, _) = auth
        .current(&headers)
        .await
        .ok_or(ApiError("ADMIN_SESSION_REQUIRED", 401))?;
    let mut receiver = app.events.subscribe_activity();
    let stop = app.stop.clone();
    let stream = async_stream::stream! {
        yield Ok(Event::default().data(json!({"kind":"ready"}).to_string()));
        let mut check = tokio::time::interval(Duration::from_secs(2));
        loop {
            let next = tokio::select! {
                _ = stop.cancelled() => break,
                _ = check.tick() => {
                    if auth.current(&headers).await.is_none_or(|(id, _)| id != session_id) { break; }
                    continue;
                },
                next = receiver.recv() => next,
            };
            if auth.current(&headers).await.is_none_or(|(id, _)| id != session_id) { break; }
            match next {
                Ok(value) => yield Ok(Event::default().data(value.to_string())),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(count)) => {
                    yield Ok(Event::default().data(json!({"kind":"dropped","count":count}).to_string()));
                },
                Err(_) => break,
            }
        }
    };
    Ok(Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keepalive"),
    ))
}

pub(super) async fn invoke_stream(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let input: DebugCall =
        serde_json::from_slice(&body).map_err(|_| ApiError("INVALID_REQUEST", 400))?;
    core::check(input.params.is_object(), "PARAMS_OBJECT_REQUIRED")?;
    let record = app.manager()?.record_by_id(input.instance_id).await?;
    let auth = app.admin.as_ref().unwrap().clone();
    let (session_id, _) = auth
        .current(&headers)
        .await
        .ok_or(ApiError("ADMIN_SESSION_REQUIRED", 401))?;
    let mut frames = onebot::frames(
        app.clone(),
        record,
        json!({"action":input.action,"params":input.params,"echo":input.echo}),
    );
    let stream = async_stream::stream! {
        let mut check = tokio::time::interval(Duration::from_secs(2));
        loop {
            let next = tokio::select! {
                _ = app.stop.cancelled() => break,
                _ = check.tick() => {
                    if auth.current(&headers).await.is_none_or(|(id, _)| id != session_id) { break; }
                    continue;
                },
                next = frames.next() => next,
            };
            if auth.current(&headers).await.is_none_or(|(id, _)| id != session_id) { break; }
            let Some(frame) = next else { break; };
            yield Ok::<_, Infallible>(format!("{frame}\n"));
        }
    };
    Ok((
        [
            (header::CONTENT_TYPE, "application/x-ndjson"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        axum::body::Body::from_stream(stream),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, BodyDataStream};
    use tower::ServiceExt;
    const ID: &str = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";
    async fn fixture() -> (Arc<App>, tempfile::TempDir) {
        let root = tempfile::tempdir().unwrap();
        let app = open_client(Config {
            private_dir: root.path().join(".private/client"),
            ui_dir: root.path().join("web"),
            log_messages: false,
            max_requests: 8,
        })
        .unwrap();
        app.admin.as_ref().unwrap().sessions.lock().await.insert(
            ID.into(),
            Session {
                username: "fixture".into(),
                csrf: "csrf".into(),
                expires: Instant::now() + Duration::from_secs(60),
            },
        );
        (app, root)
    }
    fn request(path: &str, body: Option<Value>, csrf: bool) -> Request {
        let mut request = Request::builder()
            .uri(path)
            .header("host", "localhost")
            .header("origin", "http://localhost")
            .header("x-tong-admin", "1")
            .header("cookie", format!("tong_admin={ID}"));
        if csrf {
            request = request.header("x-csrf-token", "csrf");
        }
        if let Some(body) = body {
            request
                .method("POST")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap()
        } else {
            request.body(Body::empty()).unwrap()
        }
    }
    async fn next(stream: &mut BodyDataStream) -> Value {
        let bytes = tokio::time::timeout(Duration::from_secs(3), stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let raw = String::from_utf8(bytes.to_vec()).unwrap();
        serde_json::from_str(
            raw.lines()
                .find_map(|line| line.strip_prefix("data: "))
                .unwrap(),
        )
        .unwrap()
    }
    #[tokio::test]
    async fn activity_merges_accounts_reports_overflow_and_ends_on_logout() {
        let (app, _root) = fixture().await;
        let response = router(app.clone())
            .oneshot(request("/admin/api/debug/activity", None, false))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(
            response.headers()[header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .starts_with("text/event-stream")
        );
        let mut stream = response.into_body().into_data_stream();
        assert_eq!(next(&mut stream).await["kind"], "ready");
        app.events.publish_onebot(
            "123",
            json!({"post_type":"message","message_type":"group","raw_message":"fixture"}),
        );
        app.events.publish_activity("456", json!({"kind":"action","uin":"456","action":"get_status","params":{},"response":{"status":"ok"},"ms":3}));
        let event = next(&mut stream).await;
        assert_eq!(event["uin"], "123");
        assert_eq!(event["event"]["raw_message"], "fixture");
        assert_eq!(next(&mut stream).await["action"], "get_status");
        for _ in 0..140 {
            app.events
                .publish_onebot("123", json!({"post_type":"notice"}));
        }
        let dropped = next(&mut stream).await;
        assert_eq!(dropped["kind"], "dropped");
        assert_eq!(dropped["count"], 12);
        app.admin.as_ref().unwrap().sessions.lock().await.clear();
        assert!(
            tokio::time::timeout(Duration::from_secs(3), stream.next())
                .await
                .unwrap()
                .is_none()
        );
        let denied = router(app.clone())
            .oneshot(request("/admin/api/debug/activity", None, false))
            .await
            .unwrap();
        assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
        app.close().await.unwrap();
    }
    #[tokio::test]
    async fn invocation_stream_is_real_ndjson_and_preserves_csrf() {
        let (app, _root) = fixture().await;
        let id = app
            .manager
            .as_ref()
            .unwrap()
            .add_pending("fixture".into(), "Linux", None)
            .await
            .unwrap();
        let body = json!({"instanceId":id,"action":"test_download_stream","params":{}});
        let denied = router(app.clone())
            .oneshot(request(
                "/admin/api/debug/call-stream",
                Some(body.clone()),
                false,
            ))
            .await
            .unwrap();
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        let response = router(app.clone())
            .oneshot(request("/admin/api/debug/call-stream", Some(body), true))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/x-ndjson"
        );
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let frames: Vec<Value> = std::str::from_utf8(&bytes)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(frames.len(), 11);
        assert_eq!(frames[0]["data"]["type"], "stream");
        assert_eq!(frames.last().unwrap()["data"]["type"], "response");
        app.close().await.unwrap();
    }
}
