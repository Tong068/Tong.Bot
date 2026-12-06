use super::*;
use tong_runtime::transport::RequestError;

pub(super) async fn execute<F, Fut>(params: &Value, send: F) -> Result<Value, Value>
where
    F: FnOnce(String, Vec<u8>) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<u8>, RequestError>>,
{
    let (command, body, rsp) = packet_parameters(params)?;
    let reply = send(command.to_owned(), body)
        .await
        .map_err(request_error)?;
    Ok(if rsp {
        hex::encode(reply).into()
    } else {
        Value::Null
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tong_runtime::transport::Delivery;

    #[tokio::test]
    async fn raw_rsp_variants_wait_once_and_preserve_transport_outcomes() {
        for rsp in [false, true] {
            let call_counter = AtomicUsize::new(0);
            let calls = &call_counter;
            let params = json!({"cmd":"Synthetic.Echo","data":"AAbb00","rsp":rsp});
            let value = execute(&params, |command, body| async move {
                calls.fetch_add(1, Ordering::SeqCst);
                assert_eq!(command, "Synthetic.Echo");
                assert_eq!(body, [0xaa, 0xbb, 0]);
                Ok(vec![0xff, 0])
            })
            .await
            .unwrap();
            assert_eq!(value, if rsp { json!("ff00") } else { Value::Null });
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            for (delivery, expected) in [
                (Delivery::NotSent, "not-sent"),
                (Delivery::Unknown, "unknown"),
                (Delivery::ServerRejected, "server-rejected"),
            ] {
                let error = execute(&params, |_, _| async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Err(RequestError {
                        code: "SYNTHETIC_FAILURE",
                        delivery,
                    })
                })
                .await
                .unwrap_err();
                assert_eq!(error["wording"], "SYNTHETIC_FAILURE");
                assert_eq!(error["delivery"], expected);
            }
            assert_eq!(calls.load(Ordering::SeqCst), 4);
            let error = progress::run(
                Duration::from_millis(10),
                execute(&params, |_, _| async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    std::future::pending().await
                }),
            )
            .await
            .unwrap_err();
            assert_eq!(error["wording"], "ACTION_TIMEOUT");
            assert_eq!(error["delivery"], "unknown");
            assert_eq!(
                calls.load(Ordering::SeqCst),
                5,
                "timeout never replays a packet"
            );
        }
    }

    #[tokio::test]
    async fn raw_defaults_accept_empty_response_and_preflight_never_dispatches() {
        assert_eq!(
            execute(&json!({"cmd":"Synthetic.Empty"}), |_, body| async move {
                assert!(body.is_empty());
                Ok(vec![])
            })
            .await
            .unwrap(),
            ""
        );
        for params in [
            json!({"cmd":"Synthetic.Echo","data":"abc"}),
            json!({"cmd":"Synthetic.Echo","rsp":"bad"}),
            json!({"cmd":"wtlogin.login"}),
        ] {
            assert!(
                execute(&params, |_, _| async {
                    panic!("invalid or owner-only commands must not dispatch")
                })
                .await
                .is_err()
            );
        }
    }
}
