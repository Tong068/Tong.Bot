//! Serialize API values once, with request metadata supplied by the boundary.
use super::*;

pub(crate) struct ApiJson<T = Value>(pub T);
tokio::task_local! { pub(crate) static CONTEXT: (String, usize); }
#[derive(Clone)]
pub(crate) struct Serialized(pub String);
struct LimitedBytes {
    bytes: Vec<u8>,
    limit: usize,
}
impl std::io::Write for LimitedBytes {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
            return Err(std::io::Error::other("HTTP_RESPONSE_LIMIT"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
// 顶层对象才添加请求信息；数组直接编码元素，仍走同一个响应上限和错误路径。
trait Payload: serde::Serialize {
    fn prepare(&mut self, id: &str, code: &mut String);
}

impl Payload for Value {
    fn prepare(&mut self, id: &str, code: &mut String) {
        if let Some(error) = self.pointer("/error/code").and_then(Value::as_str) {
            *code = error.to_owned();
        }
        if let Some(object) = self.as_object_mut() {
            object.insert("requestId".into(), id.into());
        }
    }
}

impl<T: serde::Serialize> Payload for Vec<T> {
    fn prepare(&mut self, _: &str, _: &mut String) {}
}

impl<T: Payload> IntoResponse for ApiJson<T> {
    fn into_response(self) -> Response {
        let Ok((id, limit)) = CONTEXT.try_with(Clone::clone) else {
            return axum::Json(self.0).into_response();
        };
        let response = Response::new(axum::body::Body::empty());
        let mut code = String::new();
        let mut response = finish(response, self.0, &id, limit, &mut code);
        response.extensions_mut().insert(Serialized(code));
        response
    }
}

fn finish(
    mut response: Response,
    mut value: impl Payload,
    id: &str,
    limit: usize,
    code: &mut String,
) -> Response {
    value.prepare(id, code);
    let mut output = LimitedBytes {
        bytes: Vec::new(),
        limit,
    };
    let bytes = match serde_json::to_writer(&mut output, &value) {
        Ok(()) => output.bytes,
        _ => {
            *code = "HTTP_RESPONSE_LIMIT".into();
            *response.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
            serde_json::to_vec(&json!({"error":{"code":code,"message":code},"requestId":id}))
                .unwrap()
        }
    };
    response.headers_mut().remove(header::CONTENT_LENGTH);
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    *response.body_mut() = axum::body::Body::from(bytes);
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn preserves_shape_headers_status_and_request_identity() {
        for value in [
            json!([1, 2]),
            json!(null),
            json!({"requestId":"old","data":[1,2]}),
        ] {
            let mut expected = value.clone();
            if let Some(object) = expected.as_object_mut() {
                object.insert("requestId".into(), "new".into());
            }
            let mut response = (StatusCode::CREATED, ()).into_response();
            response
                .headers_mut()
                .insert(header::SET_COOKIE, HeaderValue::from_static("session=test"));
            let response = finish(response, value, "new", 4096, &mut String::new());
            assert_eq!(response.status(), StatusCode::CREATED);
            assert_eq!(response.headers()[header::SET_COOKIE], "session=test");
            assert_eq!(
                serde_json::from_slice::<Value>(
                    &to_bytes(response.into_body(), 4096).await.unwrap()
                )
                .unwrap(),
                expected
            );
        }
    }
    #[tokio::test]
    async fn context_is_request_local_and_plain_json_still_works() {
        let (a, b) = tokio::join!(
            CONTEXT.scope(("first".into(), 4096), async {
                tokio::task::yield_now().await;
                ApiJson(json!({})).into_response()
            }),
            CONTEXT.scope(("second".into(), 4096), async {
                ApiJson(json!({})).into_response()
            }),
        );
        for (response, id) in [(a, "first"), (b, "second")] {
            let body = to_bytes(response.into_body(), 4096).await.unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap()["requestId"],
                id
            );
        }
        let response = ApiJson(json!({"plain":true})).into_response();
        assert!(response.extensions().get::<Serialized>().is_none());
        assert_eq!(
            serde_json::from_slice::<Value>(&to_bytes(response.into_body(), 4096).await.unwrap())
                .unwrap(),
            json!({"plain":true})
        );
    }
    #[tokio::test]
    async fn limits_structured_responses_and_records_error_codes() {
        let mut code = String::new();
        let response = finish(
            ().into_response(),
            json!({"data":"x".repeat(100)}),
            "id",
            64,
            &mut code,
        );
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(code, "HTTP_RESPONSE_LIMIT");
        let response = finish(
            StatusCode::UNPROCESSABLE_ENTITY.into_response(),
            json!({"error":{"code":"TEST_ERROR"}}),
            "id",
            4096,
            &mut code,
        );
        assert_eq!(response.status().as_u16(), 422);
        assert_eq!(code, "TEST_ERROR");
    }
}
