use super::*;

fn prepare(message: &mut Value) -> Vec<(usize, String, String)> {
    let Some(parts) = message["message"].as_array_mut() else {
        return Vec::new();
    };
    let mut pending = Vec::new();
    for (index, part) in parts.iter_mut().enumerate() {
        let Some(kind @ ("image" | "record" | "video" | "file")) = part["type"].as_str() else {
            continue;
        };
        let Some(key) = part["data"]["file"].as_str() else {
            continue;
        };
        pending.push((index, key.to_owned(), kind.to_owned()));
        let data = part["data"].as_object_mut().unwrap();
        // Clear every stale URL before the first await, including resources
        // whose turn has not yet arrived if the enclosing request is cancelled.
        data.remove("url");
        data.remove("refresh_error");
        data.insert("refresh_pending".into(), true.into());
    }
    message["raw_message"] = raw_output(parts).into();
    pending
}
fn apply(message: &mut Value, index: usize, result: Result<(String, u64), Value>) {
    let data = message["message"][index]["data"].as_object_mut().unwrap();
    data.remove("refresh_pending");
    match result {
        Ok((url, size)) if !url.is_empty() => {
            data.insert("url".into(), url.into());
            data.insert("file_size".into(), size.into());
        }
        Ok(_) => {
            data.insert("refresh_error".into(), "MEDIA_URL_MISSING".into());
        }
        Err(error) => {
            data.insert("refresh_error".into(), error["wording"].clone());
        }
    }
    message["raw_message"] = raw_output(message["message"].as_array().unwrap()).into();
}
pub(super) async fn run<F, Fut>(message: &mut Value, lookup: F, mut save: impl FnMut(&Value))
where
    F: Fn(String, String) -> Fut,
    Fut: std::future::Future<Output = Result<(String, u64), Value>>,
{
    let mut root = json!({"messages":[message.clone()]});
    tree(&mut root, lookup, |root| save(&root["messages"][0])).await;
    *message = root["messages"][0].take();
}

pub(super) async fn tree<F, Fut>(value: &mut Value, lookup: F, mut save: impl FnMut(&Value))
where
    F: Fn(String, String) -> Fut,
    Fut: std::future::Future<Output = Result<(String, u64), Value>>,
{
    fn collect(value: &mut Value, path: &str, out: &mut Vec<(String, usize, String, String)>) {
        if value["message"].is_array() {
            out.extend(
                prepare(value)
                    .into_iter()
                    .map(|(i, key, kind)| (path.into(), i, key, kind)),
            );
            for (i, part) in value["message"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .enumerate()
            {
                if part["type"] == "forward"
                    && let Some(children) = part["data"]["content"].as_array_mut()
                {
                    for (j, child) in children.iter_mut().enumerate() {
                        collect(child, &format!("{path}/message/{i}/data/content/{j}"), out);
                    }
                } else if part["type"] == "reply" && part["data"]["message"].is_array() {
                    collect(&mut part["data"], &format!("{path}/message/{i}/data"), out);
                }
            }
        }
    }
    let mut pending = Vec::new();
    for (i, message) in value["messages"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        collect(message, &format!("/messages/{i}"), &mut pending);
    }
    save(value);
    for (path, index, key, kind) in pending {
        let result = lookup(key, kind).await;
        apply(value.pointer_mut(&path).unwrap(), index, result);
        save(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn quoted_media_refresh_retains_source_metadata_and_pending_state_on_cancel() {
        let mut message = json!({"message_id":12,"message":[{"type":"reply","data":{"seq":7,"qq":42,"time":123,"id_available":false,"message":[
            {"type":"image","data":{"file":"first","url":"https://stale.invalid/first"}},
            {"type":"video","data":{"file":"later","url":"https://stale.invalid/later"}}
        ]}}]});
        let error = progress::run(Duration::from_millis(10), async {
            run(
                &mut message,
                |key, _| async move {
                    if key == "later" {
                        std::future::pending::<()>().await;
                    }
                    Ok((format!("https://fresh.invalid/{key}"), 5))
                },
                |m| progress::checkpoint(json!({"data":m,"partial":true})),
            )
            .await;
            Ok(Value::Null)
        })
        .await
        .unwrap_err();
        let quote = &error["data"]["message"][0]["data"];
        assert_eq!(quote["seq"], 7);
        assert_eq!(quote["qq"], 42);
        assert_eq!(quote["time"], 123);
        assert_eq!(quote["id_available"], false);
        assert_eq!(
            quote["message"][0]["data"]["url"],
            "https://fresh.invalid/first"
        );
        assert_eq!(quote["message"][1]["data"]["refresh_pending"], true);
        assert!(!error.to_string().contains("stale.invalid"));
    }
    #[tokio::test]
    async fn nested_forward_cancellation_preserves_all_nodes_and_completed_resources() {
        let mut root = json!({"messages":[message(),{"user_id":456,"message":[
            {"type":"forward","data":{"id":"nested","content":[message()]}}
        ]}]});
        let calls = std::cell::Cell::new(0);
        let error = progress::run(Duration::from_millis(10), async {
            tree(
                &mut root,
                |key, _| {
                    calls.set(calls.get() + 1);
                    let n = calls.get();
                    async move {
                        if n == 6 {
                            std::future::pending::<()>().await;
                        }
                        Ok((format!("https://fresh.invalid/{key}"), 123))
                    }
                },
                |v| {
                    progress::checkpoint(
                        json!({"data":v,"partial":true,"read_stage":"forward_media_refresh"}),
                    )
                },
            )
            .await;
            Ok(Value::Null)
        })
        .await
        .unwrap_err();
        assert_eq!(error["data"]["messages"].as_array().unwrap().len(), 2);
        assert_eq!(error["data"]["messages"][1]["user_id"], 456);
        let child = &error["data"]["messages"][1]["message"][0]["data"]["content"][0];
        assert_eq!(
            child["message"][1]["data"]["url"],
            "https://fresh.invalid/file-id"
        );
        for i in [2, 3, 4] {
            assert_eq!(child["message"][i]["data"]["refresh_pending"], true);
        }
        assert!(!error.to_string().contains("stale.invalid"));
    }
    fn message() -> Value {
        json!({"message_id":7,"message_type":"group","group_id":42,"message":[
            {"type":"text","data":{"text":"keep"}},
            {"type":"file","data":{"file":"file-id","name":"fixture.bin","url":"https://stale.invalid/file"}},
            {"type":"image","data":{"file":"image-id","url":"https://stale.invalid/image"}},
            {"type":"record","data":{"file":"record-id","url":"https://stale.invalid/record"}},
            {"type":"video","data":{"file":"video-id","url":"https://stale.invalid/video"}}
        ]})
    }
    #[tokio::test]
    async fn file_and_all_media_refresh_in_order_keep_independent_failures() {
        let mut message = message();
        let seen = std::sync::Mutex::new(Vec::new());
        run(
            &mut message,
            |key, kind| {
                seen.lock().unwrap().push((key.clone(), kind));
                async move {
                    if key == "image-id" {
                        Err(failed(100, "MEDIA_EXPIRED"))
                    } else {
                        Ok((format!("https://fresh.invalid/{key}"), 123))
                    }
                }
            },
            |_| {},
        )
        .await;
        assert_eq!(
            seen.lock()
                .unwrap()
                .iter()
                .map(|v| v.1.as_str())
                .collect::<Vec<_>>(),
            ["file", "image", "record", "video"]
        );
        assert_eq!(message["message_id"], 7);
        assert_eq!(message["message"][0]["data"]["text"], "keep");
        assert_eq!(message["message"][1]["data"]["name"], "fixture.bin");
        assert_eq!(message["message"][1]["data"]["file_size"], 123);
        assert!(message["message"][2]["data"].get("url").is_none());
        assert_eq!(
            message["message"][2]["data"]["refresh_error"],
            "MEDIA_EXPIRED"
        );
        for n in [1, 3, 4] {
            assert!(
                message["message"][n]["data"]["url"]
                    .as_str()
                    .unwrap()
                    .starts_with("https://fresh.invalid/")
            );
        }
        assert!(!message.to_string().contains("stale.invalid"));
        assert!(!message.to_string().contains("refresh_pending"));
    }
    #[tokio::test]
    async fn cancellation_retains_message_completed_urls_and_explicit_pending_resources() {
        let error = progress::run(Duration::from_millis(10), async {
            let mut message = message();
            run(
                &mut message,
                |key, _| async move {
                    if key == "image-id" {
                        std::future::pending::<()>().await;
                    }
                    Ok((format!("https://fresh.invalid/{key}"), 123))
                },
                |value| {
                    progress::checkpoint(
                        json!({"data":value,"partial":true,"read_stage":"media_refresh"}),
                    )
                },
            )
            .await;
            Ok(message)
        })
        .await
        .unwrap_err();
        assert_eq!(error["wording"], "ACTION_TIMEOUT");
        assert_eq!(error["data"]["message_id"], 7);
        assert_eq!(
            error["data"]["message"][1]["data"]["url"],
            "https://fresh.invalid/file-id"
        );
        for n in [2, 3, 4] {
            assert_eq!(error["data"]["message"][n]["data"]["refresh_pending"], true);
            assert!(error["data"]["message"][n]["data"].get("url").is_none());
        }
        assert!(!error.to_string().contains("stale.invalid"));
    }
}
