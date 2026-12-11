//! Per invocation receipts survive the enclosing timeout dropping its future.
use super::*;
use std::sync::{Arc, Mutex};

struct HistoryCheckpoint {
    messages: Arc<Mutex<Vec<Value>>>,
    sort_key: &'static str,
}
tokio::task_local! {
    static RECEIPTS: std::cell::RefCell<Value>;
    static QUERY: std::cell::RefCell<Value>;
    static PREPARING: bool;
    static HISTORY: std::cell::RefCell<Option<HistoryCheckpoint>>;
}
fn materialize_history(mut fields: Value) -> Value {
    let _ = HISTORY.try_with(|history| {
        if let Some(checkpoint) = history.borrow().as_ref() {
            let mut messages = checkpoint.messages.lock().unwrap().clone();
            messages.sort_by_key(|message| message[checkpoint.sort_key].as_u64().unwrap_or(0));
            fields["data"]["messages"] = messages.into();
        }
    });
    fields
}
/// A read checkpoint contains only fully validated pages and the first unread
/// cursor. Replacing it atomically avoids publishing half a page on cancellation.
pub(super) fn checkpoint(mut fields: Value) {
    let _ = HISTORY.try_with(|history| *history.borrow_mut() = None);
    if PREPARING.try_with(|v| *v).unwrap_or(false) {
        fields["delivery"] = "not-sent".into();
    }
    let _ = QUERY.try_with(|value| *value.borrow_mut() = fields);
}
/// Retain committed history rows until an error needs a complete response body.
pub(super) fn checkpoint_history(
    messages: Arc<Mutex<Vec<Value>>>,
    mut fields: Value,
    sort_key: &'static str,
) {
    if PREPARING.try_with(|v| *v).unwrap_or(false) {
        fields["delivery"] = "not-sent".into();
    }
    let _ = QUERY.try_with(|value| *value.borrow_mut() = fields);
    let _ = HISTORY.try_with(|history| {
        *history.borrow_mut() = Some(HistoryCheckpoint { messages, sort_key });
    });
}
pub(super) fn clear_history_checkpoint() {
    let _ = HISTORY.try_with(|history| *history.borrow_mut() = None);
}
/// Reads nested inside send preparation must retain read data without claiming
/// that a chat write could have started when the enclosing deadline expires.
pub(super) async fn before_send<F: std::future::Future>(action: F) -> F::Output {
    PREPARING.scope(true, action).await
}
pub(super) fn preserve(mut error: Value, fields: &Value) -> Value {
    for (key, value) in fields.as_object().unwrap() {
        if error.get(key).is_none_or(Value::is_null) {
            error[key] = value.clone();
        }
    }
    error
}
pub(super) fn append(key: &str, receipt: Value) {
    let _ = RECEIPTS.try_with(|value| {
        let mut value = value.borrow_mut();
        if !value[key].is_array() {
            value[key] = json!([]);
        }
        let rows = value[key].as_array_mut().unwrap();
        if !rows.contains(&receipt) {
            rows.push(receipt);
        }
    });
}
pub(super) fn uploaded(id: &str, stage: &str) {
    append("uploaded_resource_stages", json!({"id":id,"stage":stage}));
    if stage == "complete" {
        append("uploaded_resources", json!(id));
    }
}
pub(super) fn timeout(code: &str) -> Value {
    let mut error = failed(100, code);
    error["delivery"] = QUERY
        .try_with(|query| {
            if query.borrow()["delivery"] == "not-sent" {
                "not-sent"
            } else {
                "unknown"
            }
        })
        .unwrap_or("unknown")
        .into();
    error
}
fn receipts(mut error: Value) -> Value {
    RECEIPTS.with(|receipts| {
        for (key, value) in receipts.borrow().as_object().unwrap() {
            let mut all = value.as_array().unwrap().clone();
            for row in error[key].as_array().into_iter().flatten() {
                if !all.contains(row) {
                    all.push(row.clone());
                }
            }
            error[key] = all.into();
        }
    });
    if error["completed_message_ids"].is_array() || error["completed_results"].is_array() {
        error["batch_delivery"] = "partially-accepted".into();
    }
    if (error["uploaded_resources"].is_array() || error["uploaded_resource_stages"].is_array())
        && error["upload_delivery"] != "server-accepted"
    {
        error["upload_batch_delivery"] = "partially-accepted".into();
    }
    error
}
pub(super) async fn run<F>(budget: Duration, action: F) -> Result<Value, Value>
where
    F: std::future::Future<Output = Result<Value, Value>>,
{
    RECEIPTS
        .scope(
            std::cell::RefCell::new(json!({})),
            QUERY.scope(
                std::cell::RefCell::new(json!({})),
                HISTORY.scope(std::cell::RefCell::new(None), async {
                    let result = match tokio::time::timeout(budget, action).await {
                        Ok(result) => result,
                        Err(_) => Err(timeout("ACTION_TIMEOUT")),
                    };
                    result.map_err(|error| {
                        let fields =
                            QUERY.with(|query| materialize_history(query.borrow().clone()));
                        preserve(receipts(error), &fields)
                    })
                }),
            ),
        )
        .await
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn nested_preparation_read_timeout_is_not_a_chat_send_and_keeps_completed_reads() {
        let error = run(Duration::from_millis(10), before_send(async {
            checkpoint(json!({"data":{"messages":[{"time":123}]},"read_stage":"forward_media_refresh","partial":true}));
            uploaded("child", "complete");
            std::future::pending().await
        })).await.unwrap_err();
        assert_eq!(error["delivery"], "not-sent");
        assert_eq!(error["data"]["messages"][0]["time"], 123);
        assert_eq!(error["uploaded_resources"], json!(["child"]));
        let error = run(Duration::from_millis(10), async {
            before_send(async {
                checkpoint(json!({"delivery":"not-sent"}));
            })
            .await;
            checkpoint(json!({}));
            std::future::pending().await
        })
        .await
        .unwrap_err();
        assert_eq!(error["delivery"], "unknown");
    }
    #[tokio::test]
    async fn ordinary_failure_merges_receipts_from_nested_media_and_preserves_stage_semantics() {
        let error = run(Duration::from_secs(1), async {
            uploaded("file", "bytes");
            uploaded("file", "complete");
            uploaded("video", "main");
            let mut e = failed(100, "COVER_REJECTED");
            e["delivery"] = "not-sent".into();
            e["upload_delivery"] = "server-rejected".into();
            e["uploaded_resources"] = json!(["file", "nested-forward"]);
            Err(e)
        })
        .await
        .unwrap_err();
        assert_eq!(
            error["uploaded_resources"],
            json!(["file", "nested-forward"])
        );
        assert_eq!(
            error["uploaded_resource_stages"],
            json!([{"id":"file","stage":"bytes"},{"id":"file","stage":"complete"},{"id":"video","stage":"main"}])
        );
        assert_eq!(error["delivery"], "not-sent");
        assert_eq!(error["upload_delivery"], "server-rejected");
        assert_eq!(error["upload_batch_delivery"], "partially-accepted");
        assert!(
            error.get("batch_delivery").is_none(),
            "uploads are not chat deliveries"
        );
        let accepted = run(Duration::from_secs(1), async {
            uploaded("file", "complete");
            let mut e = failed(100, "CHAT_REJECTED");
            e["upload_delivery"] = "server-accepted".into();
            Err(e)
        })
        .await
        .unwrap_err();
        assert_eq!(accepted["upload_delivery"], "server-accepted");
        assert!(accepted.get("upload_batch_delivery").is_none());
    }
    #[tokio::test]
    async fn outer_timeout_retains_receipts_without_leaking_into_another_call() {
        let error = run(Duration::from_millis(10), async {
            append("completed_message_ids", json!(7));
            append("uploaded_resources", json!("fixture"));
            std::future::pending().await
        })
        .await
        .unwrap_err();
        assert_eq!(error["delivery"], "unknown");
        assert_eq!(error["completed_message_ids"], json!([7]));
        assert_eq!(error["upload_batch_delivery"], "partially-accepted");
        let next = run(Duration::from_millis(10), std::future::pending())
            .await
            .unwrap_err();
        assert!(next.get("completed_message_ids").is_none());
    }
    #[tokio::test]
    async fn read_checkpoints_survive_failure_timeout_and_remain_call_scoped() {
        for timeout in [false, true] {
            let error = run(Duration::from_millis(10), async {
                checkpoint(json!({"data":{"items":[1],"partial":true},"next_cursor":"page-2"}));
                if timeout {
                    std::future::pending::<()>().await;
                }
                Err(failed(100, "SYNTHETIC_PAGE_FAILURE"))
            })
            .await
            .unwrap_err();
            assert_eq!(error["data"]["items"], json!([1]));
            assert_eq!(error["next_cursor"], "page-2");
        }
        let error = run(Duration::from_millis(10), async {
            checkpoint(json!({"data":{"items":[1]},"next_cursor":"old"}));
            let mut error = failed(100, "SPECIFIC_FAILURE");
            error["data"] = json!({"items":[1,2]});
            error["next_cursor"] = "new".into();
            Err(error)
        })
        .await
        .unwrap_err();
        assert_eq!(error["next_cursor"], "new");
        assert_eq!(error["data"]["items"], json!([1, 2]));
        let error = run(Duration::from_millis(10), std::future::pending())
            .await
            .unwrap_err();
        assert!(error["data"].is_null());
        assert!(error.get("next_cursor").is_none());
    }
}
