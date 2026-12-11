use super::*;

fn delivery(ep: &Endpoint, ok: bool) {
    let was_ok = ep.stats.post.swap(ok, Ordering::Relaxed);
    if !ok {
        *ep.stats.last_error.lock().unwrap() = Some("HTTP_POST_FAILED");
        adapter_log(ep, "http_post", "disconnected", "HTTP_POST_FAILED");
    } else {
        *ep.stats.last_error.lock().unwrap() = None;
        if !was_ok {
            adapter_log(ep, "http_post", "connected", "HTTP_POST_RECOVERED");
        }
    }
}

async fn response_body(mut response: reqwest::Response) -> Result<Vec<u8>, &'static str> {
    if response
        .content_length()
        .is_some_and(|n| n > onebot::ACTION_BODY_BYTES as u64)
    {
        return Err("HTTP_POST_RESPONSE_TOO_LARGE");
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "HTTP_POST_RESPONSE_FAILED")?
    {
        if chunk.len() > onebot::ACTION_BODY_BYTES.saturating_sub(body.len()) {
            return Err("HTTP_POST_RESPONSE_TOO_LARGE");
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

async fn post_event(ep: &Endpoint, client: &reqwest::Client, event: &Value) {
    let body = serde_json::to_vec(event).unwrap();
    let mut request = client
        .post(&ep.settings.post_url)
        .header("X-Self-ID", &ep.record.uin)
        .header(header::CONTENT_TYPE, "application/json")
        .body(body.clone());
    if !ep.settings.post_token.is_empty() {
        request = request.bearer_auth(&ep.settings.post_token);
    }
    if !ep.settings.http_secret.is_empty() {
        let mut signer =
            hmac::Hmac::<sha1::Sha1>::new_from_slice(ep.settings.http_secret.as_bytes()).unwrap();
        signer.update(&body);
        request = request.header(
            "X-Signature",
            format!("sha1={}", hex::encode(signer.finalize().into_bytes())),
        );
    }
    let response = match request.send().await {
        Ok(response) if response.status().is_success() => response,
        _ => {
            delivery(ep, false);
            return;
        }
    };
    delivery(ep, true);
    // Only message/request events define quick operations. In particular a
    // generic receiver's response must not turn a heartbeat into a write action.
    if !matches!(event["post_type"].as_str(), Some("message" | "request"))
        || response.status() == StatusCode::NO_CONTENT
    {
        return;
    }
    let body = match response_body(response).await {
        Ok(body) => body,
        Err(code) => {
            adapter_log(ep, "http_post", "error", code);
            return;
        }
    };
    if body.iter().all(u8::is_ascii_whitespace) {
        return;
    }
    let operation = match serde_json::from_slice::<Value>(&body) {
        Ok(value) if value.is_object() => value,
        _ => {
            adapter_log(ep, "http_post", "error", "HTTP_POST_QUICK_INVALID");
            return;
        }
    };
    if operation.as_object().unwrap().is_empty() {
        return;
    }
    let result = onebot::last(
        ep.app.clone(),
        ep.record.clone(),
        json!({
            "action":".handle_quick_operation","params":{"context":event,"operation":operation}
        }),
    )
    .await;
    if result["status"] == "failed" {
        // The dispatcher records the actual action failure/partial result. Do
        // not retry the event or mark an acknowledged POST as disconnected.
        adapter_log(ep, "http_post", "error", "HTTP_POST_QUICK_FAILED");
    }
}

pub(super) async fn report(ep: Endpoint) {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(ep.settings.request_timeout_seconds))
        .build()
        .unwrap();
    let mut events = ep
        .app
        .events
        .scoped(&ep.record.id.to_string())
        .onebot_events(&ep.record.uin);
    let meta = ep.settings.event_types.contains("meta_event");
    let mut status_feed = StatusFeed::new(&ep);
    let drive = async {
        if meta {
            post_event(&ep, &client, &lifecycle(&ep, "enable")).await;
        }
        let mut tick = tokio::time::interval(Duration::from_secs(ep.settings.heartbeat_seconds));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        tick.tick().await;
        loop {
            tokio::select! {
                event = events.recv() => match event {
                    Ok(event) if ep.settings.accepts(&event) => post_event(&ep, &client, &event).await,
                    Ok(_) => {},
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        *ep.stats.last_error.lock().unwrap() = Some("HTTP_POST_EVENT_GAP");
                        adapter_log(&ep, "http_post", "error", "HTTP_POST_EVENT_GAP");
                    },
                    Err(_) => break,
                },
                status = status_feed.next(&ep), if meta => {
                    let Some(status) = status else { break };
                    post_event(&ep, &client, &heartbeat(&ep, status)).await;
                },
                _ = tick.tick(), if meta => {
                    let status = ep.app.manager.as_ref().unwrap().onebot_status(&ep.record).await;
                    status_feed.observe(&status);
                    post_event(&ep, &client, &heartbeat(&ep, status)).await;
                },
            }
        }
    };
    tokio::select! { biased; _ = ep.stop.cancelled() => {}, _ = drive => {} }
    if meta {
        // Cancellation drops the in-flight report/operation before this one
        // best-effort disable. Never delay shutdown indefinitely for a receiver.
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            post_event(&ep, &client, &lifecycle(&ep, "disable")),
        )
        .await;
    }
    ep.stats.post.store(false, Ordering::Relaxed);
}

#[cfg(test)]
mod tests;
