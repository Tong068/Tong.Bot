use super::*;
pub(super) struct Context {
    pub group: bool,
    pub nonce: u64,
    pub sender: u32,
    pub receiver: u32,
    pub uuid: Vec<u8>,
}
pub(super) async fn run<R, N, F>(
    context: Context,
    request: R,
    mut next: N,
    budget: Duration,
) -> Result<Value, Value>
where
    R: std::future::Future<Output = Result<Vec<u8>, Value>>,
    N: FnMut() -> F,
    F: std::future::Future<Output = Result<OwnerPush, Value>>,
{
    tokio::time::timeout(budget, async {
        let bytes = request.await?;
        let (code, text) =
            core::interactions::transcription_reply(&bytes, context.group, context.nonce)
                .map_err(operations::business_error)?;
        if code != 0 {
            let mut result = failed(100, "BUSINESS_REJECTED");
            result["business_code"] = code.into();
            result["delivery"] = "server-rejected".into();
            return Err(result);
        }
        // A complete synchronous result is valid even if the connection closes
        // immediately afterwards. Generation is checked when awaiting pushes.
        if let Some(text) = text {
            return Ok(json!({"text":text}));
        }
        loop {
            if let OwnerPush::Transcription(result) = next().await?
                && result.id == context.nonce
                && result.uuid == context.uuid
                && result.sender == u64::from(context.sender)
                && result.receiver == u64::from(context.receiver)
            {
                return Ok(json!({"text":result.text}));
            }
        }
    })
    .await
    .map_err(|_| unknown("PTT_RESULT_TIMEOUT"))?
}
#[cfg(test)]
mod tests {
    use super::*;
    fn context(group: bool) -> Context {
        Context {
            group,
            nonce: 123,
            sender: 42,
            receiver: 43,
            uuid: b"resource".to_vec(),
        }
    }
    fn ack(group: bool, code: u64, text: Option<&str>) -> Vec<u8> {
        let mut item = [u(1, 123), u(2, code)].concat();
        if let Some(text) = text {
            item.extend(b(if group { 9 } else { 8 }, text));
        }
        [
            u(1, if group { 1 } else { 2 }),
            b(if group { 2 } else { 3 }, item),
        ]
        .concat()
    }
    fn result() -> core::interactions::PttResult {
        core::interactions::PttResult {
            id: 123,
            text: "transcript".into(),
            sender: 42,
            receiver: 43,
            uuid: b"resource".to_vec(),
        }
    }
    #[tokio::test]
    async fn group_and_private_sync_results_do_not_wait_for_an_unneeded_callback() {
        for group in [false, true] {
            let value = run(
                context(group),
                async move { Ok(ack(group, 0, Some("text"))) },
                || async { panic!("complete result needs no callback") },
                Duration::from_secs(1),
            )
            .await
            .unwrap();
            assert_eq!(value, json!({"text":"text"}));
            let error = run(
                context(group),
                async move { Ok(ack(group, 13, None)) },
                || async { panic!("rejected request needs no callback") },
                Duration::from_secs(1),
            )
            .await
            .unwrap_err();
            assert_eq!(error["business_code"], 13);
            assert_eq!(error["delivery"], "server-rejected");
        }
    }
    #[tokio::test]
    async fn callback_requires_matching_nonce_resource_and_both_participants() {
        let good = result();
        let mut wrong = Vec::new();
        for i in 0..4 {
            let mut value = good.clone();
            match i {
                0 => value.id += 1,
                1 => value.uuid = b"other".to_vec(),
                2 => value.sender += 1,
                _ => value.receiver += 1,
            }
            wrong.push(OwnerPush::Transcription(value));
        }
        wrong.push(OwnerPush::Transcription(good));
        let mut queue = wrong.into_iter();
        let value = run(
            context(false),
            async { Ok(ack(false, 0, None)) },
            || std::future::ready(Ok(queue.next().unwrap())),
            Duration::from_secs(1),
        )
        .await
        .unwrap();
        assert_eq!(value, json!({"text":"transcript"}));
        assert!(queue.next().is_none());
    }
    #[tokio::test]
    async fn omitted_zero_ack_waits_for_the_scoped_callback_and_never_returns_empty_success() {
        for group in [false, true] {
            let ack = [
                u(1, if group { 1 } else { 2 }),
                b(if group { 2 } else { 3 }, []),
            ]
            .concat();
            let value = run(
                context(group),
                std::future::ready(Ok(ack.clone())),
                || async { Ok(OwnerPush::Transcription(result())) },
                Duration::from_secs(1),
            )
            .await
            .unwrap();
            assert_eq!(value["text"], "transcript");
            let error = run(
                context(group),
                std::future::ready(Ok(ack)),
                std::future::pending,
                Duration::from_millis(10),
            )
            .await
            .unwrap_err();
            assert_eq!(error["wording"], "PTT_RESULT_TIMEOUT");
        }
    }
    #[tokio::test]
    async fn transport_generation_gap_timeout_and_outer_cancel_do_not_replay() {
        for code in ["INTERACTION_CONNECTION_CHANGED", "INTERACTION_CALLBACK_GAP"] {
            let error = run(
                context(false),
                async { Ok(ack(false, 0, None)) },
                || std::future::ready(Err(unknown(code))),
                Duration::from_secs(1),
            )
            .await
            .unwrap_err();
            assert_eq!(error["wording"], code);
            assert_eq!(error["delivery"], "unknown");
        }
        let error = run(
            context(false),
            async { Err(unknown("SSO_IO")) },
            || async { panic!() },
            Duration::from_secs(1),
        )
        .await
        .unwrap_err();
        assert_eq!(error["wording"], "SSO_IO");
        let error = run(
            context(false),
            async { Ok(ack(false, 0, None)) },
            || std::future::pending(),
            Duration::from_millis(10),
        )
        .await
        .unwrap_err();
        assert_eq!(error["wording"], "PTT_RESULT_TIMEOUT");
        let requests = std::cell::Cell::new(0);
        let error = progress::run(
            Duration::from_millis(10),
            run(
                context(false),
                async {
                    requests.set(requests.get() + 1);
                    Ok(ack(false, 0, None))
                },
                || std::future::pending(),
                Duration::from_secs(1),
            ),
        )
        .await
        .unwrap_err();
        assert_eq!(error["wording"], "ACTION_TIMEOUT");
        assert_eq!(requests.get(), 1);
    }
}
