use super::*;

/// Only for actions on an inherently single-use reference. This is not an
/// idempotency key for messages and does not suppress intentional repeat sends.
pub(super) async fn execute<F, Fut>(
    root: &std::path::Path,
    key: &str,
    operation: F,
) -> Result<Value, Value>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Value, Value>>,
{
    messages::claim_operation(root, key).map_err(|e| {
        let mut error = from_error(e);
        error["delivery"] = "not-sent".into();
        error["previous_delivery"] = if error["wording"] == "OPERATION_ALREADY_ACCEPTED" {
            "server-accepted"
        } else {
            "unknown"
        }
        .into();
        error
    })?;
    let result = operation().await;
    let delivery = match &result {
        Ok(_) => "server-accepted",
        Err(e) => e["delivery"].as_str().unwrap_or("unknown"),
    };
    if let Err(e) = messages::finish_operation(root, key, delivery) {
        let mut error = from_error(e);
        error["delivery"] = delivery.into();
        return Err(error);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn cancelled_and_acknowledged_operations_are_not_replayed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join(".private");
        let result = tokio::time::timeout(
            Duration::from_millis(10),
            execute(&root, "pending", || async { std::future::pending().await }),
        )
        .await;
        assert!(result.is_err());
        let error = execute(&root, "pending", || async { panic!("must not replay") })
            .await
            .unwrap_err();
        assert_eq!(error["previous_delivery"], "unknown");
        execute(&root, "accepted", || async { Ok(Value::Null) })
            .await
            .unwrap();
        let error = execute(&root, "accepted", || async { panic!("must not replay") })
            .await
            .unwrap_err();
        assert_eq!(error["previous_delivery"], "server-accepted");
    }
}
