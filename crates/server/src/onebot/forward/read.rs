use super::*;

// Find the next external layer only after validating all currently decoded
// inline layers. Shared resources in separate branches are not cycles.
fn pending(root: &Value, resource: &str) -> Result<Option<(String, String)>, Value> {
    fn visit(
        rows: &Value,
        path: &str,
        ancestors: &mut Vec<String>,
        count: &mut usize,
        next: &mut Option<(String, String)>,
    ) -> Result<(), Value> {
        let rows = rows
            .as_array()
            .ok_or_else(|| failed(100, "FORWARD_MAIN_MISSING"))?;
        *count += rows.len();
        if *count > 200 {
            return Err(failed(100, "FORWARD_NODE_LIMIT"));
        }
        for (i, row) in rows.iter().enumerate() {
            let parts = row["message"].as_array().ok_or_else(bad)?;
            for (j, part) in parts.iter().enumerate() {
                if part["type"] != "forward" {
                    continue;
                }
                let id = part["data"]["id"]
                    .as_str()
                    .filter(|s| !s.is_empty() && s.len() <= 1024)
                    .ok_or_else(|| failed(100, "FORWARD_RESOURCE_MISSING"))?;
                if ancestors.len() >= 9 || ancestors.iter().any(|s| s == id) {
                    return Err(failed(100, "FORWARD_CYCLE_OR_DEPTH"));
                }
                let child = format!("{path}/{i}/message/{j}/data");
                if let Some(content) = part["data"].get("content") {
                    ancestors.push(id.into());
                    visit(content, &format!("{child}/content"), ancestors, count, next)?;
                    ancestors.pop();
                } else if next.is_none() {
                    *next = Some((child, id.into()));
                }
            }
        }
        Ok(())
    }
    let mut next = None;
    visit(
        &root["messages"],
        "/messages",
        &mut vec![resource.into()],
        &mut 0,
        &mut next,
    )?;
    Ok(next)
}

pub(super) async fn expand<F, Fut>(resource: String, fetch: F) -> Result<Value, Value>
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = Result<Value, Value>>,
{
    let mut result = fetch(resource.clone()).await?;
    loop {
        let next = pending(&result, &resource)?;
        let Some((path, child)) = next else {
            return Ok(result);
        };
        let fields = json!({"data":result,"partial":true,"read_stage":"forward_expand",
            "pending_resource":child,"pending_path":path});
        progress::checkpoint(fields.clone());
        let layer = fetch(child)
            .await
            .map_err(|e| progress::preserve(e, &fields))?;
        let mut staged = result.clone();
        staged.pointer_mut(&path).ok_or_else(bad)?["content"] = layer["messages"].clone();
        pending(&staged, &resource).map_err(|e| progress::preserve(e, &fields))?;
        result = staged;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn card(id: &str) -> Value {
        json!({"type":"forward","data":{"id":id}})
    }
    fn row(parts: Vec<Value>) -> Value {
        json!({"time":123,"user_id":42,"message":parts})
    }
    #[tokio::test]
    async fn external_layers_expand_in_order_with_shared_children_and_preserved_identity() {
        let calls = std::cell::RefCell::new(Vec::new());
        let result = expand("root".into(), |id| {
            calls.borrow_mut().push(id.clone());
            std::future::ready(Ok(
                json!({"messages":[row(if id == "root" {vec![card("a"),card("a")]} else {
                    vec![json!({"type":"text","data":{"text":"original"}})]
                })]}),
            ))
        })
        .await
        .unwrap();
        assert_eq!(*calls.borrow(), ["root", "a", "a"]);
        for i in 0..2 {
            let child = &result["messages"][0]["message"][i]["data"]["content"][0];
            assert_eq!(child["time"], 123);
            assert_eq!(child["user_id"], 42);
            assert_eq!(child["message"][0]["data"]["text"], "original");
        }
    }
    #[tokio::test]
    async fn later_layer_failure_cancel_and_invalid_graph_preserve_completed_layers() {
        for mode in ["denied", "cancel", "cycle", "budget", "malformed"] {
            let error = progress::run(
                Duration::from_millis(10),
                expand("root".into(), |id| async move {
                    match id.as_str() {
                        "root" => Ok(json!({"messages":[row(vec![card("a"),card("b")])]})),
                        "a" => Ok(json!({"messages":[row(vec![])]})),
                        "b" => match mode {
                            "denied" => Err(failed(100, "OIDB_REJECTED")),
                            "cancel" => std::future::pending().await,
                            "cycle" => Ok(json!({"messages":[row(vec![card("root")])]})),
                            "budget" => Ok(json!({"messages":vec![row(vec![]);199]})),
                            _ => Ok(json!({"messages":null})),
                        },
                        _ => panic!("invalid graph must not fetch again"),
                    }
                }),
            )
            .await
            .unwrap_err();
            assert_eq!(error["pending_resource"], "b");
            assert_eq!(error["pending_path"], "/messages/0/message/1/data");
            assert_eq!(
                error["data"]["messages"][0]["message"][0]["data"]["content"][0]["user_id"],
                42
            );
            assert!(
                error["data"]["messages"][0]["message"][1]["data"]
                    .get("content")
                    .is_none()
            );
        }
    }
}
