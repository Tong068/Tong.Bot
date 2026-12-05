use super::*;
fn request_actions(event: &Value, op: &Value) -> Result<Vec<(&'static str, Value)>, Value> {
    let kind = operations::string(event, "request_type", None)?;
    let reason = operations::string(op, "reason", Some(""))?;
    let remark = operations::string(op, "remark", Some(""))?;
    if !matches!(kind, "friend" | "group")
        || (kind == "friend" && (!reason.is_empty() || op.get("resolution_cursor").is_some()))
        || (kind == "group" && !remark.is_empty())
    {
        return Err(bad());
    }
    if op.get("approve").is_none() {
        return if reason.is_empty() && remark.is_empty() && op.get("resolution_cursor").is_none() {
            Ok(vec![])
        } else {
            Err(bad())
        };
    }
    let approve = boolean(op, "approve", true)?;
    let flag = operations::string(event, "flag", None)?;
    if flag.is_empty() {
        return Err(bad());
    }
    if kind == "friend" {
        Ok(vec![(
            "set_friend_add_request",
            json!({"flag":flag,"approve":approve,"remark":remark}),
        )])
    } else {
        let sub = operations::string(event, "sub_type", None)?;
        if !matches!(sub, "add" | "invite") {
            return Err(bad());
        }
        let mut params = json!({"flag":flag,"sub_type":sub,"approve":approve,"reason":reason});
        if let Some(cursor) = op.get("resolution_cursor") {
            if cursor
                .as_str()
                .is_none_or(|s| uuid::Uuid::parse_str(s).is_err())
            {
                return Err(bad());
            }
            params["resolution_cursor"] = cursor.clone();
        }
        Ok(vec![("set_group_add_request", params)])
    }
}
fn reply_parameters(
    original: &Value,
    owner: u32,
    reply: &Value,
    escape: bool,
) -> Result<Value, Value> {
    if original["message_type"] == "group" {
        return Ok(
            json!({"group_id":id(original,"group_id")?,"message":reply,"auto_escape":escape}),
        );
    }
    let sender = id(original, "user_id")?;
    let peer = if sender == i64::from(owner) {
        id(original, "target_id")?
    } else {
        sender
    };
    let mut params = json!({"user_id":peer,"message":reply,"auto_escape":escape});
    if original["sub_type"] == "group" {
        params["group_id"] = id(original, "group_id")?.into();
    }
    Ok(params)
}
pub(super) async fn execute(app: &App, r: &Record, p: &Value) -> Result<Value, Value> {
    let event = p.get("context").filter(|v| v.is_object()).ok_or_else(bad)?;
    let op = p
        .get("operation")
        .filter(|v| v.is_object())
        .ok_or_else(bad)?;
    if event["self_id"] != r.uin.parse::<u32>().unwrap() {
        return Err(failed(100, "QUICK_OWNER_MISMATCH"));
    }
    let mut actions: Vec<(&str, Value)> = Vec::new();
    if event["post_type"] == "request" {
        if op.as_object().unwrap().keys().any(|k| {
            !matches!(
                k.as_str(),
                "approve" | "reason" | "remark" | "resolution_cursor"
            )
        }) {
            return Err(bad());
        }
        actions = request_actions(event, op)?;
    } else if event["post_type"] == "message" {
        if op.as_object().unwrap().keys().any(|k| {
            !matches!(
                k.as_str(),
                "reply" | "auto_escape" | "at_sender" | "delete" | "kick" | "ban" | "ban_duration"
            )
        }) {
            return Err(bad());
        }
        let root = app.manager.as_ref().unwrap().root_for(r);
        let original =
            messages::get(&root, number(event, "message_id", None)?).map_err(from_error)?;
        for key in ["message_type", "group_id", "user_id"] {
            if event[key] != original[key] {
                return Err(failed(100, "QUICK_MESSAGE_MISMATCH"));
            }
        }
        for key in ["target_id", "sub_type", "anonymous"] {
            if event.get(key).is_some() && event[key] != original[key] {
                return Err(failed(100, "QUICK_MESSAGE_MISMATCH"));
            }
        }
        let group = original["message_type"] == "group";
        let escape = boolean(op, "auto_escape", false)?;
        let at = boolean(op, "at_sender", true)?;
        let delete = boolean(op, "delete", false)?;
        let kick = boolean(op, "kick", false)?;
        let ban = boolean(op, "ban", false)?;
        let duration = number(op, "ban_duration", Some(1800))?;
        if !(0..=2592000).contains(&duration) || (!group && (delete || kick || ban)) {
            return Err(bad());
        }
        let anonymous = !original["anonymous"].is_null();
        if anonymous && kick {
            return Err(failed(100, "QUICK_ANONYMOUS_OPERATION_UNSUPPORTED"));
        }
        if anonymous && ban {
            legacy::anonymous_identity(&json!({"anonymous":original["anonymous"]}))?;
        }
        if let Some(reply) = op.get("reply") {
            let mut params = reply_parameters(&original, r.uin.parse().unwrap(), reply, escape)?;
            let mut parts = segments(&params)?;
            if group && at && !anonymous {
                parts.insert(
                    0,
                    json!({"type":"at","data":{"qq":original["user_id"].to_string()}}),
                );
            }
            params["message"] = parts.into();
            actions.push((
                if group {
                    "send_group_msg"
                } else {
                    "send_private_msg"
                },
                params,
            ));
        }
        if delete {
            actions.push(("delete_msg", json!({"message_id":original["message_id"]})));
        }
        if kick {
            actions.push(("set_group_kick",json!({"group_id":original["group_id"],"user_id":original["user_id"],"reject_add_request":false})));
        }
        if ban {
            if anonymous {
                actions.push(("set_group_anonymous_ban",json!({"group_id":original["group_id"],"anonymous":original["anonymous"],"duration":duration})));
            } else {
                actions.push(("set_group_ban",json!({"group_id":original["group_id"],"user_id":original["user_id"],"duration":duration})));
            }
        }
    } else {
        return Err(bad());
    }
    run_actions(
        actions,
        |name, params| async move {
            Box::pin(super::execute(
                app,
                r,
                Handler::for_name(name),
                &json!({"name":name}),
                &params,
            ))
            .await
        },
        Duration::from_secs(280),
    )
    .await
}
async fn run_actions<F, Fut>(
    actions: Vec<(&'static str, Value)>,
    mut execute: F,
    budget: Duration,
) -> Result<Value, Value>
where
    F: FnMut(&'static str, Value) -> Fut,
    Fut: std::future::Future<Output = Result<Value, Value>>,
{
    let mut completed = Vec::new();
    let mut results = Vec::new();
    let deadline = tokio::time::Instant::now() + budget;
    for (name, params) in actions {
        progress::checkpoint(json!({}));
        let result = tokio::time::timeout_at(deadline, execute(name, params))
            .await
            .unwrap_or_else(|_| Err(progress::timeout("QUICK_OPERATION_TIMEOUT")))
            .map_err(|mut e| {
                let mut done = json!(completed).as_array().unwrap().clone();
                if let Some(inner) = e["completed_operations"].as_array() {
                    done.extend(inner.clone());
                }
                e["completed_operations"] = done.into();
                e["failed_action"] = name.into();
                e["completed_results"] = json!(results);
                if !completed.is_empty() {
                    e["batch_delivery"] = "partially-accepted".into();
                }
                e
            })?;
        completed.push(name);
        results.push(json!({"action":name,"data":result}));
        progress::append("completed_results", results.last().unwrap().clone());
    }
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn ordered_actions_preserve_completed_results_and_never_replay_after_failure_or_cancel() {
        for mode in 0..3 {
            let calls = std::cell::RefCell::new(Vec::new());
            let actions = vec![
                ("send_group_msg", json!({})),
                ("delete_msg", json!({})),
                ("set_group_ban", json!({})),
            ];
            let value = progress::run(
                Duration::from_secs(1),
                run_actions(
                    actions,
                    |name, _| {
                        calls.borrow_mut().push(name.to_owned());
                        let fail = name == "delete_msg";
                        async move {
                            if fail && mode != 0 {
                                if mode == 2 {
                                    std::future::pending::<()>().await;
                                }
                                return Err(failed(100, "SYNTHETIC_DENIED"));
                            }
                            Ok(json!({"message_id":7}))
                        }
                    },
                    Duration::from_millis(10),
                ),
            )
            .await;
            if mode == 0 {
                assert_eq!(value.unwrap(), Value::Null);
                assert_eq!(calls.borrow().len(), 3);
            } else {
                let error = value.unwrap_err();
                assert_eq!(*calls.borrow(), ["send_group_msg", "delete_msg"]);
                assert_eq!(error["failed_action"], "delete_msg");
                assert_eq!(error["completed_operations"], json!(["send_group_msg"]));
                assert_eq!(error["completed_results"][0]["data"]["message_id"], 7);
                assert_eq!(error["batch_delivery"], "partially-accepted");
                if mode == 2 {
                    assert_eq!(error["delivery"], "unknown");
                }
            }
        }
    }
    #[test]
    fn request_continuation_round_trips_only_for_explicit_group_approval() {
        let token = uuid::Uuid::new_v4().to_string();
        let event = json!({"request_type":"group","flag":"flag","sub_type":"invite"});
        let value =
            request_actions(&event, &json!({"approve":true,"resolution_cursor":token})).unwrap();
        assert_eq!(value[0].1["resolution_cursor"], token);
        assert!(request_actions(&event, &json!({"resolution_cursor":token})).is_err());
        assert!(
            request_actions(
                &event,
                &json!({"approve":true,"resolution_cursor":"invented"})
            )
            .is_err()
        );
        assert!(
            request_actions(
                &json!({"request_type":"friend","flag":"flag"}),
                &json!({"approve":true,"resolution_cursor":token})
            )
            .is_err()
        );
    }
    #[test]
    fn request_options_are_validated_even_without_approve() {
        for (event, op) in [
            (json!({"request_type":"unexpected"}), json!({})),
            (json!({"request_type":"friend"}), json!({"reason":1})),
            (
                json!({"request_type":"friend"}),
                json!({"remark":"ignored"}),
            ),
            (
                json!({"request_type":"group","flag":"x","sub_type":"wrong"}),
                json!({"approve":true}),
            ),
        ] {
            assert!(request_actions(&event, &op).is_err());
        }
        let actions = request_actions(
            &json!({"request_type":"group","flag":"fixture","sub_type":"invite"}),
            &json!({"approve":false,"reason":"fixture"}),
        )
        .unwrap();
        assert_eq!(actions[0].0, "set_group_add_request");
        assert_eq!(actions[0].1["approve"], false);
    }

    #[test]
    fn reply_keeps_temporary_route_and_resolves_outgoing_peer() {
        let received =
            json!({"message_type":"private","sub_type":"group","user_id":20,"group_id":30});
        assert_eq!(
            reply_parameters(&received, 10, &json!("hi"), true).unwrap(),
            json!({"user_id":20,"group_id":30,"message":"hi","auto_escape":true})
        );
        let sent = json!({"message_type":"private","user_id":10,"target_id":20});
        assert_eq!(
            reply_parameters(&sent, 10, &json!("hi"), false).unwrap()["user_id"],
            20
        );
        assert!(
            reply_parameters(
                &json!({"message_type":"private","user_id":10}),
                10,
                &json!("hi"),
                false
            )
            .is_err()
        );
        assert!(
            reply_parameters(
                &json!({"message_type":"private","user_id":20,"sub_type":"group"}),
                10,
                &json!("hi"),
                false
            )
            .is_err()
        );
    }

    #[test]
    fn decoded_temporary_message_replies_use_the_original_group_route() {
        use tong_runtime::core::codec::{bytes as b, uint as u};
        let raw = [
            b(1, [u(1, 20), u(5, 10), b(7, u(5, 30))].concat()),
            b(
                2,
                [u(1, 141), u(4, 4), u(5, 5), u(6, 1000), u(11, 200)].concat(),
            ),
            b(3, b(1, b(2, b(1, b(1, "fixture"))))),
        ]
        .concat();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(".private");
        let decoded = core::message::decode(&raw).unwrap();
        let event = messages::receive(&root, "10", &decoded).unwrap().unwrap();
        let params = reply_parameters(&event, 10, &json!("reply"), false).unwrap();
        assert_eq!(params["user_id"], 20);
        assert_eq!(params["group_id"], 30);
        assert_eq!(params["message"], "reply");
    }
}
