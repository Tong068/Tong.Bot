use super::*;
use operations::{business_error, string};
mod preview;
mod read;
pub(super) use preview::Card;
struct Level {
    raw: Vec<Vec<u8>>,
    extra: Vec<(String, Vec<Vec<u8>>)>,
    previews: Vec<String>,
}
fn uploaded_error(mut error: Value, resource: &str) -> Value {
    error["res_id"] = resource.into();
    error["forward_id"] = resource.into();
    error["upload_delivery"] = "server-accepted".into();
    error
}
fn preparation_error(mut error: Value, resources: &[String]) -> Value {
    if error.get("upload_delivery").is_none()
        && let Some(delivery) = error.get("delivery").cloned()
    {
        error["upload_delivery"] = delivery;
    }
    error["delivery"] = "not-sent".into();
    if !resources.is_empty() {
        error["uploaded_resources"] = json!(resources);
        error["upload_batch_delivery"] = "partially-accepted".into();
    }
    error
}
fn nested_nodes(content: &Value) -> Option<&Vec<Value>> {
    content
        .as_array()
        .filter(|v| v.iter().any(|v| v["type"] == "node"))
}
fn preview_news(value: &Value) -> Result<Option<Vec<String>>, Value> {
    value
        .get("news")
        // Lain uses false to request the automatically generated preview.
        .filter(|news| news.as_bool() != Some(false))
        .map(|news| {
            news.as_array()
                .filter(|v| v.len() <= 50)
                .ok_or_else(bad)?
                .iter()
                .map(|v| string(v, "text", None).map(str::to_owned))
                .collect()
        })
        .transpose()
}
fn target_group(name: &str, p: &Value) -> Result<Option<u32>, Value> {
    let kind = p
        .get("message_type")
        .map(|v| v.as_str().ok_or_else(bad))
        .transpose()?;
    if kind.is_some_and(|v| !matches!(v, "private" | "group")) {
        return Err(bad());
    }
    match name {
        "send_group_forward_msg" | "forward_group_single_msg" => {
            if kind == Some("private") {
                return Err(bad());
            }
            Ok(Some(id(p, "group_id")? as u32))
        }
        "send_private_forward_msg" | "forward_friend_single_msg" => {
            if kind == Some("group") {
                return Err(bad());
            }
            Ok(None)
        }
        _ if kind == Some("group") => Ok(Some(id(p, "group_id")? as u32)),
        _ if kind == Some("private") => Ok(None),
        _ => p
            .get("group_id")
            .map(|_| id(p, "group_id").map(|v| v as u32))
            .transpose(),
    }
}
fn resource_id(root: &std::path::Path, p: &Value) -> Result<String, Value> {
    let explicit = string(p, "id", Some(""))?;
    if !explicit.is_empty() && p.get("message_id").is_none() {
        return Ok(explicit.into());
    }
    let value = p.get("message_id").ok_or_else(bad)?;
    if let Some(index) = integer(value) {
        let message = messages::get(root, index).map_err(from_error)?;
        let resources = message["message"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|part| part["type"] == "forward")
            .filter_map(|part| part["data"]["id"].as_str())
            .filter(|v| !v.is_empty())
            .collect::<std::collections::BTreeSet<_>>();
        if !explicit.is_empty() {
            return if resources.contains(explicit) {
                Ok(explicit.into())
            } else {
                Err(bad())
            };
        }
        if resources.len() > 1 {
            return Err(failed(100, "FORWARD_RESOURCE_AMBIGUOUS"));
        }
        return resources
            .first()
            .map(|v| (*v).to_owned())
            .ok_or_else(|| failed(100, "FORWARD_RESOURCE_MISSING"));
    }
    let resource = value
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(bad)?;
    if !explicit.is_empty() && explicit != resource {
        return Err(bad());
    }
    Ok(resource)
}
fn node_id(data: &Value) -> Result<Option<i64>, Value> {
    let a = data
        .get("id")
        .map(|_| number(data, "id", None))
        .transpose()?;
    let b = data
        .get("message_id")
        .map(|_| number(data, "message_id", None))
        .transpose()?;
    if a.is_some() && b.is_some() && a != b {
        return Err(bad());
    }
    Ok(a.or(b))
}
fn destination(group: Option<u32>, peer: u32, temporary: Option<u32>) -> Value {
    if let Some(group) = group {
        json!({"group_id":group})
    } else {
        let mut value = json!({"message_type":"private","user_id":peer});
        if let Some(group) = temporary {
            value["group_id"] = group.into();
        }
        value
    }
}
fn reject_temporary_files(
    value: &Value,
    root: &std::path::Path,
    depth: usize,
) -> Result<(), Value> {
    if depth > 32 {
        return Err(failed(100, "FORWARD_NODE_LIMIT"));
    }
    if value["type"] == "file" {
        return Err(failed(100, "FORWARD_TEMP_FILE_UNSUPPORTED"));
    }
    if value["type"] == "node"
        && let Some(id) = node_id(&value["data"])?
    {
        reject_temporary_files(
            &messages::get(root, id).map_err(from_error)?["message"],
            root,
            depth + 1,
        )?;
    }
    match value {
        Value::Array(values) => {
            for v in values {
                reject_temporary_files(v, root, depth + 1)?;
            }
        }
        Value::Object(values) => {
            for v in values.values() {
                reject_temporary_files(v, root, depth + 1)?;
            }
        }
        _ => (),
    }
    Ok(())
}
fn restore_quotes(root: &std::path::Path, parts: &mut [Value]) -> Result<(), Value> {
    restore_quote_tree(root, parts, 0, &mut Vec::new())
}
fn restore_quote_tree(
    root: &std::path::Path,
    parts: &mut [Value],
    depth: usize,
    path: &mut Vec<i64>,
) -> Result<(), Value> {
    if depth > 8 {
        return Err(failed(100, "FORWARD_QUOTE_DEPTH"));
    }
    for part in parts {
        if part["type"] != "reply" {
            continue;
        }
        if part["data"].get("seq").is_some() {
            if let Some(preview) = part["data"]["message"].as_array_mut() {
                restore_quote_tree(root, preview, depth + 1, path)?;
            }
            continue;
        }
        // Custom quotes can be specified entirely by their preview.
        if part["data"].get("id").is_none() && part["data"].get("message").is_some() {
            if let Some(preview) = part["data"]["message"].as_array_mut() {
                restore_quote_tree(root, preview, depth + 1, path)?;
            }
            continue;
        }
        let index = number(&part["data"], "id", None)?;
        if path.contains(&index) {
            return Err(failed(100, "FORWARD_QUOTE_CYCLE"));
        }
        path.push(index);
        let original = messages::get(root, index).map_err(from_error)?;
        if original["completeText"] == false {
            return Err(failed(100, "FORWARD_QUOTE_CONTENT_UNSUPPORTED"));
        }
        let seq = group_admin::word(
            &original,
            if original["message_type"] == "private" {
                "client_sequence"
            } else {
                "message_seq"
            },
            None,
        )?;
        let mut preview = original["message"]
            .as_array()
            .ok_or_else(bad)?
            .iter()
            .cloned()
            .collect::<Vec<_>>();
        restore_quote_tree(root, &mut preview, depth + 1, path)?;
        path.pop();
        let data = &mut part["data"];
        data["seq"] = seq.into();
        data["qq"] = id(&original, "user_id")?.into();
        data["time"] = group_admin::word(&original, "time", None)?.into();
        if !preview.is_empty() {
            data["message"] = preview.into();
        }
        custom_quote(part, 1, 0)?;
    }
    Ok(())
}
fn validate_tree(
    nodes: &[Value],
    root: &std::path::Path,
    private: bool,
    depth: usize,
    count: &mut usize,
) -> Result<(), Value> {
    *count += nodes.len();
    if nodes.is_empty() || *count > 200 || depth > 8 {
        return Err(failed(100, "FORWARD_NODE_LIMIT"));
    }
    for node in nodes {
        if node["type"] != "node" {
            return Err(bad());
        }
        let d = &node["data"];
        let reference = node_id(d)?;
        let content = if let Some(reference) = reference {
            let message = messages::get(root, reference).map_err(from_error)?;
            if message["completeText"] == false {
                return Err(failed(100, "FORWARD_CONTENT_UNSUPPORTED"));
            }
            message["message"].clone()
        } else {
            d["content"].clone()
        };
        if let Some(children) = nested_nodes(&content) {
            validate_tree(children, root, private, depth + 1, count)?;
        } else {
            let mut parts = segments(&json!({"message":content}))?;
            media::validate_parts(&parts)?;
            restore_quotes(root, &mut parts)?;
            if private && parts.iter().filter(|v| v["type"] == "file").count() > 1 {
                return Err(failed(100, "FORWARD_PRIVATE_FILE_LIMIT"));
            }
            for part in &parts {
                custom_quote(part, 1, 0)?;
            }
        }
        if reference.is_none() {
            id(
                d,
                if d.get("user_id").is_some() {
                    "user_id"
                } else {
                    "uin"
                },
            )?;
            if d.get("user_id").is_some()
                && d.get("uin").is_some()
                && id(d, "user_id")? != id(d, "uin")?
            {
                return Err(bad());
            }
            group_admin::word(d, "time", Some(0))?;
        }
        for key in ["nickname", "name", "source", "summary", "prompt", "title"] {
            if d.get(key).is_some() {
                let value = string(d, key, None)?;
                if matches!(key, "nickname" | "name") && value.len() > 1024 {
                    return Err(bad());
                }
            }
        }
        if d.get("nickname").is_some() && d.get("name").is_some() && d["nickname"] != d["name"] {
            return Err(bad());
        }
        preview_news(d)?;
    }
    Ok(())
}
async fn encode_tree(
    app: &App,
    r: &Record,
    group: Option<u32>,
    peer: u32,
    uid: &str,
    nodes: &[Value],
    epoch: u64,
    uploaded: &mut Vec<String>,
    upload_uid: &str,
    temporary: Option<u32>,
) -> Result<Level, Value> {
    let manager = app.manager.as_ref().unwrap();
    let root = manager.root_for(r);
    let account = manager.account(Some(r.id)).await.map_err(from_error)?;
    let now = (core::clock_micros().map_err(from_error)? / 1_000_000) as u32;
    let mut level = Level {
        raw: Vec::new(),
        extra: Vec::new(),
        previews: Vec::new(),
    };
    for node in nodes {
        let d = &node["data"];
        let (sender, nick, time, content) = if let Some(reference) = node_id(d)? {
            let m = messages::get(&root, reference).map_err(from_error)?;
            (
                id(&m, "user_id")? as u32,
                m["sender"]["nickname"]
                    .as_str()
                    .or_else(|| m["sender"]["card"].as_str())
                    .unwrap_or("")
                    .to_owned(),
                group_admin::word(&m, "time", None)? as u32,
                m["message"].clone(),
            )
        } else {
            (
                id(
                    d,
                    if d.get("user_id").is_some() {
                        "user_id"
                    } else {
                        "uin"
                    },
                )? as u32,
                string(
                    d,
                    if d.get("nickname").is_some() {
                        "nickname"
                    } else {
                        "name"
                    },
                    Some(""),
                )?
                .to_owned(),
                group_admin::word(d, "time", Some(now.into()))? as u32,
                d["content"].clone(),
            )
        };
        let nick = if nick.is_empty() {
            sender.to_string()
        } else {
            nick
        };
        if nick.len() > 1024 {
            return Err(bad());
        }
        let (elements, preview) = if let Some(children) = nested_nodes(&content) {
            let mut inner = Box::pin(encode_tree(
                app, r, group, peer, uid, children, epoch, uploaded, upload_uid, temporary,
            ))
            .await?;
            if account.status().await.generation != epoch {
                return Err(failed(100, "FORWARD_CONNECTION_CHANGED"));
            }
            let payload =
                core::forward::upload_with_actions(upload_uid, group, &inner.raw, &inner.extra)
                    .map_err(from_error)?;
            progress::checkpoint(
                json!({"delivery":"not-sent","upload_delivery":"unknown","read_stage":"forward_nested_upload"}),
            );
            let rsp = account
                .request(core::forward::SEND.into(), payload)
                .await
                .map_err(request_error)?;
            let id = core::forward::upload_response(&rsp.body).map_err(business_error)?;
            uploaded.push(id.clone());
            progress::append("uploaded_resources", json!(id));
            let key = Uuid::new_v4().to_string();
            let card = Card::new(d, group.is_some(), Some(children.len()))?;
            if let Some(news) = preview_news(d)? {
                inner.previews = news;
            }
            let xml = card.xml(&id, &key, &inner.previews);
            level.extra.push((key, inner.raw));
            level.extra.extend(inner.extra);
            (
                vec![core::message::OutgoingSegment::Xml {
                    data: xml,
                    service: 35,
                }],
                card.prompt.to_owned(),
            )
        } else {
            let mut parts = segments(&json!({"message":content}))?;
            restore_quotes(&root, &mut parts)?;
            let elements =
                media::prepare_forward(app, r, group, peer, &mut parts, sender, time, temporary)
                    .await?;
            (elements, preview::message(&parts))
        };
        level.raw.push(
            core::forward::node_with_group(uid, sender, &nick, time, &elements, group)
                .map_err(from_error)?,
        );
        if level.previews.len() < 4 {
            level.previews.push(format!("{nick}: {preview}"));
        }
    }
    Ok(level)
}
fn decode_bundle(
    root: &std::path::Path,
    owner: u32,
    bundle: &std::collections::BTreeMap<String, Vec<core::message::Message>>,
) -> Result<Vec<Value>, Value> {
    let mut resources = Vec::new();
    let messages = decode_tree(
        owner,
        bundle,
        "MultiMsg",
        &mut Vec::new(),
        &mut 0,
        &mut resources,
    )?;
    // Validate the whole graph before importing media. A malformed nested node
    // must not overwrite an already observed owner's resource context.
    for resource in resources {
        messages::save_resource(root, &resource).map_err(from_error)?;
    }
    Ok(messages)
}
fn decode_tree(
    owner: u32,
    bundle: &std::collections::BTreeMap<String, Vec<core::message::Message>>,
    key: &str,
    path: &mut Vec<String>,
    count: &mut usize,
    resources: &mut Vec<core::media::Resource>,
) -> Result<Vec<Value>, Value> {
    if path.len() >= 9 || path.iter().any(|s| s == key) {
        return Err(failed(100, "FORWARD_CYCLE_OR_DEPTH"));
    }
    path.push(key.into());
    let mut result = Vec::new();
    let rows = bundle
        .get(key)
        .ok_or_else(|| failed(100, "FORWARD_MAIN_MISSING"))?;
    for m in rows {
        *count += 1;
        if *count > 200 {
            return Err(failed(100, "FORWARD_NODE_LIMIT"));
        }
        resources.extend(m.resources_for_owner(owner));
        let mut message = json!({"message_type":m.kind,"user_id":m.sender_uin.as_deref().and_then(|u|u.parse::<u32>().ok()),"sender":{"user_id":m.sender_uin.as_deref().and_then(|u|u.parse::<u32>().ok()),"nickname":m.sender_name},"time":m.time_seconds.parse::<u32>().ok(),"message":forward_segments(&m.segments),"raw_message":m.segments.iter().map(|s|s.cq()).collect::<String>(),"completeText":m.complete_text});
        message["self_id"] = owner.into();
        message["post_type"] = "message".into();
        message["message_format"] = "array".into();
        // These identifiers belong to the downloaded node, not the owner's
        // chat index. Preserve the original wire random/id and QQ sequence.
        message["message_id"] = m
            .message_id
            .parse::<u64>()
            .map_err(|_| failed(100, "FORWARD_MESSAGE_ID_INVALID"))?
            .into();
        message["real_id"] = message["message_id"].clone();
        message["sub_type"] = if m.kind == "group" {
            "normal"
        } else if m.temporary_group_uin.is_some() {
            "group"
        } else {
            "friend"
        }
        .into();
        message["font"] = 14.into(); // The pinned OneBot forward compatibility default.
        if m.kind == "group" {
            if let Some(group) = m.group_uin.as_deref().and_then(|v| v.parse::<u32>().ok()) {
                message["group_id"] = group.into();
            }
        } else if let Some(target) = m
            .recipient_uin
            .as_deref()
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|v| *v > 0)
        {
            message["target_id"] = target.into();
        }
        if let Some(sequence) = m.sequence.parse::<u32>().ok() {
            message["message_seq"] = sequence.into();
        }
        for part in message["message"].as_array_mut().unwrap() {
            if part["type"] != "forward" {
                continue;
            }
            let child = part["data"]["name"]
                .as_str()
                .or_else(|| part["data"]["id"].as_str())
                .filter(|k| bundle.contains_key(*k))
                .map(str::to_owned);
            if let Some(child) = child {
                part["data"]["content"] =
                    decode_tree(owner, bundle, &child, path, count, resources)?.into();
            }
        }
        result.push(message);
    }
    path.pop();
    Ok(result)
}

fn forward_segments(segments: &[core::message::Segment]) -> Vec<Value> {
    segments
        .iter()
        .map(|segment| match segment {
            core::message::Segment::Source {
                sequence,
                sender,
                time,
                content,
            } => {
                let mut data =
                    json!({"id":sequence.to_string(),"seq":sequence,"qq":sender,"time":time});
                if let Some(content) = content {
                    data["message"] = forward_segments(&content.segments).into();
                }
                json!({"type":"reply","data":data})
            }
            other => json!(other),
        })
        .collect()
}

pub(super) fn custom_quote(
    part: &Value,
    sender: u32,
    time: u32,
) -> Result<Option<core::message::OutgoingSegment>, Value> {
    if part["type"] != "reply" {
        return Ok(None);
    }
    let d = &part["data"];
    if d.get("message").is_none() && d.get("seq").is_none() {
        return Ok(None);
    }
    let sequence = group_admin::word(d, "seq", Some(1))? as u32;
    let sender = group_admin::word(d, "qq", Some(sender.into()))? as u32;
    let time = group_admin::word(d, "time", Some(time.into()))? as u32;
    if sequence == 0 || sender == 0 {
        return Err(bad());
    }
    let Some(message) = d.get("message") else {
        return Ok(Some(core::message::OutgoingSegment::Reply {
            sequence,
            sender,
            time,
        }));
    };
    let parts = segments(&json!({"message":message}))?;
    if parts.iter().any(|p| p["type"] == "reply") {
        return Ok(Some(core::message::OutgoingSegment::NestedReply(
            quote_preview(part, sender, time, 0, &mut 0)?,
        )));
    }
    let mut text = String::new();
    for part in parts {
        let d = &part["data"];
        text.push_str(&match part["type"].as_str() {
            Some("text") => string(d, "text", None)?.into(),
            Some("image") => "[图片]".into(),
            Some("record") => "[语音]".into(),
            Some("video") => "[视频]".into(),
            Some("file") => "[文件]".into(),
            Some("face") => {
                group_admin::word(d, "id", None)?;
                "[表情]".into()
            }
            Some("mface") => "[表情]".into(),
            Some("forward") => "[聊天记录]".into(),
            Some("json" | "xml") => "[卡片]".into(),
            Some("markdown") => "[Markdown]".into(),
            Some("at") if d["qq"] == "all" => "@全体成员".into(),
            Some("at") => format!("@{}", id(d, "qq")?),
            _ => return Err(failed(1400, "FORWARD_QUOTE_CONTENT_UNSUPPORTED")),
        });
        if text.len() > 65536 {
            return Err(bad());
        }
    }
    if text.is_empty() || text.contains('\0') {
        return Err(bad());
    }
    Ok(Some(core::message::OutgoingSegment::QuotedReply {
        sequence,
        sender,
        time,
        text,
    }))
}
fn quote_preview(
    part: &Value,
    sender: u32,
    time: u32,
    depth: usize,
    count: &mut usize,
) -> Result<core::message::QuotePart, Value> {
    use crate::core::message::QuotePart;
    *count += 1;
    if depth > 8 || *count > 256 {
        return Err(failed(100, "FORWARD_QUOTE_DEPTH"));
    }
    let data = &part["data"];
    let seq = group_admin::word(data, "seq", Some(1))? as u32;
    let sender = group_admin::word(data, "qq", Some(sender.into()))? as u32;
    let time = group_admin::word(data, "time", Some(time.into()))? as u32;
    if seq == 0 || sender == 0 {
        return Err(bad());
    }
    let mut content = Vec::new();
    if let Some(message) = data.get("message") {
        let parts = segments(&json!({"message":message}))?;
        let mut ordinary = Vec::new();
        let flush = |parts: &mut Vec<Value>, content: &mut Vec<QuotePart>| -> Result<(), Value> {
            if !parts.is_empty() {
                let quote = json!({"type":"reply","data":{"qq":sender,"seq":seq,"time":time,"message":parts}});
                if let Some(core::message::OutgoingSegment::QuotedReply { text, .. }) =
                    custom_quote(&quote, sender, time)?
                {
                    content.push(QuotePart::Text(text));
                }
                parts.clear();
            }
            Ok(())
        };
        for part in parts {
            if part["type"] == "reply" {
                flush(&mut ordinary, &mut content)?;
                content.push(quote_preview(&part, sender, time, depth + 1, count)?);
            } else {
                ordinary.push(part);
            }
        }
        flush(&mut ordinary, &mut content)?;
        if content.is_empty() {
            return Err(bad());
        }
    }
    Ok(QuotePart::Reply {
        sequence: seq,
        sender,
        time,
        content,
    })
}

// Rehome long-message resources when forwarding an existing message. A resid
// is scoped to its original conversation; copying its card is not sufficient.
async fn rebase_parts<F, FF, U, UF>(
    mut parts: Vec<Value>,
    fetch: &F,
    upload: &U,
    path: &mut Vec<String>,
    depth: usize,
    count: &mut usize,
) -> Result<Vec<Value>, Value>
where
    F: Fn(String) -> FF,
    FF: std::future::Future<Output = Result<Value, Value>>,
    U: Fn(Vec<Value>) -> UF,
    UF: std::future::Future<Output = Result<Value, Value>>,
{
    if depth > 8 {
        return Err(failed(100, "FORWARD_CYCLE_OR_DEPTH"));
    }
    for part in &mut parts {
        if part["type"] != "forward" {
            continue;
        }
        let inline = part["data"]
            .get("content")
            .and_then(Value::as_array)
            .cloned();
        let resource = part["data"]["id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 1024)
            .ok_or_else(|| failed(100, "FORWARD_RESOURCE_MISSING"))?
            .to_owned();
        let external = inline.is_none();
        let messages = if let Some(messages) = inline {
            messages
        } else {
            if path.contains(&resource) {
                return Err(failed(100, "FORWARD_CYCLE_OR_DEPTH"));
            }
            path.push(resource.clone());
            let fetched = fetch(resource).await.map_err(|mut error| {
                if let Some(delivery) = error.get("delivery").cloned() {
                    error["read_delivery"] = delivery;
                }
                error["delivery"] = "not-sent".into();
                error
            })?;
            fetched["messages"]
                .as_array()
                .cloned()
                .ok_or_else(|| failed(100, "FORWARD_MAIN_MISSING"))?
        };
        *count += messages.len();
        if messages.is_empty() || *count > 200 {
            return Err(failed(100, "FORWARD_NODE_LIMIT"));
        }
        let mut nodes = Vec::new();
        for message in messages {
            if message["completeText"] == false {
                return Err(failed(100, "FORWARD_CONTENT_UNSUPPORTED"));
            }
            let sender = id(&message, "user_id")?;
            let time = group_admin::word(&message, "time", None)?;
            let content = message["message"].as_array().cloned().ok_or_else(bad)?;
            let content =
                Box::pin(rebase_parts(content, fetch, upload, path, depth + 1, count)).await?;
            let nickname = message["sender"]["nickname"].as_str().unwrap_or("");
            nodes.push(json!({"type":"node","data":{"user_id":sender,"nickname":nickname,"time":time,"content":content}}));
        }
        progress::checkpoint(
            json!({"delivery":"not-sent","upload_delivery":"unknown","read_stage":"forward_reupload"}),
        );
        let result = upload(nodes)
            .await
            .map_err(|error| preparation_error(error, &[]))?;
        let resource = result["res_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| failed(100, "FORWARD_RESOURCE_MISSING"))?;
        progress::append("uploaded_resources", json!(resource));
        part["data"]["id"] = resource.into();
        if let Some(data) = part["data"].as_object_mut() {
            data.remove("content");
            data.remove("name");
        }
        if external {
            path.pop();
        }
    }
    Ok(parts)
}
pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    let manager = app.manager.as_ref().unwrap();
    let root = manager.root_for(r);
    if name == "get_forward_msg" {
        let resource = resource_id(&root, p)?;
        if resource.is_empty() || resource.len() > 1024 {
            return Err(bad());
        }
        let account = manager.account(Some(r.id)).await.map_err(from_error)?;
        let uid = account.own_uid().map_err(from_error)?;
        let owner = r.uin.parse().map_err(|_| bad())?;
        let mut result = read::expand(resource, |resource| {
            let (account, uid, root) = (&account, &uid, &root);
            async move {
                let rsp = account
                    .request(
                        core::forward::RECV.into(),
                        core::forward::download_profile(r.profile, uid, &resource),
                    )
                    .await
                    .map_err(request_error)?;
                let decoded =
                    core::forward::download_bundle(&rsp.body, &resource).map_err(business_error)?;
                Ok(json!({"messages":decode_bundle(root, owner, &decoded)?}))
            }
        })
        .await?;
        resources::refresh_forward(app, r, &mut result).await;
        return Ok(result);
    }
    let upload = name.starts_with("upload_");
    let group = target_group(name, p)?;
    // ICQQ's NT path uploads by peer UID, then publishes the card using the
    // independent temporary route. The source group is never a group-chat target.
    let temporary = if group.is_none() && p.get("group_id").is_some_and(|v| v != 0 && v != "") {
        Some(id(p, "group_id")? as u32)
    } else {
        None
    };
    let peer = if let Some(g) = group {
        g
    } else if upload && p.get("user_id").is_none() {
        r.uin.parse::<u32>().map_err(|_| bad())?
    } else {
        id(p, "user_id")? as u32
    };
    if name.ends_with("single_msg") {
        progress::checkpoint(json!({"delivery":"not-sent","read_stage":"forward_prepare"}));
        let mut original =
            messages::get(&root, number(p, "message_id", None)?).map_err(from_error)?;
        if original["completeText"] == false {
            return Err(failed(100, "FORWARD_CONTENT_UNSUPPORTED"));
        }
        progress::before_send(resources::refresh_message(app, r, &mut original)).await;
        let mut parts = original["message"].as_array().cloned().ok_or_else(bad)?;
        if temporary.is_some() {
            reject_temporary_files(&json!(parts), &root, 0)?;
        }
        restore_quotes(&root, &mut parts)?;
        progress::checkpoint(json!({"delivery":"not-sent","read_stage":"forward_prepare"}));
        let parts = progress::before_send(rebase_parts(
            parts,
            &|resource| async move {
                Box::pin(execute(app, r, "get_forward_msg", &json!({"id":resource}))).await
            },
            &|nodes| async move {
                let mut params = destination(group, peer, temporary);
                params["messages"] = nodes.into();
                Box::pin(execute(app, r, "upload_forward_msg", &params)).await
            },
            &mut Vec::new(),
            0,
            &mut 0,
        ))
        .await
        .map_err(|mut error| {
            error["delivery"] = "not-sent".into();
            error
        })?;
        let mut params = destination(group, peer, temporary);
        params["message"] = parts.into();
        progress::checkpoint(json!({}));
        return Box::pin(super::execute(
            app,
            r,
            if group.is_some() {
                Handler::GroupSend
            } else {
                Handler::PrivateSend
            },
            &Value::Null,
            &params,
        ))
        .await;
    }
    if let (Some(a), Some(b)) = (p.get("messages"), p.get("message"))
        && a != b
    {
        return Err(bad());
    }
    let nodes = p
        .get("messages")
        .or_else(|| p.get("message"))
        .and_then(Value::as_array)
        .filter(|v| !v.is_empty() && v.len() <= 200)
        .ok_or_else(bad)?;
    validate_tree(nodes, &root, group.is_none(), 0, &mut 0)?;
    if temporary.is_some() {
        reject_temporary_files(&json!(nodes), &root, 0)?;
    }
    let card = Card::new(p, group.is_some(), Some(nodes.len()))?;
    let news = preview_news(p)?;
    let account = manager.account(Some(r.id)).await.map_err(from_error)?;
    let uid = account.own_uid().map_err(from_error)?;
    let upload_uid = if let Some(group) = temporary {
        operations::group_uid(app, r, peer, group.into()).await?
    } else if group.is_none() {
        operations::uid(app, r, peer).await?
    } else {
        uid.clone()
    };
    let generation = account.status().await.generation;
    let mut uploaded = Vec::new();
    progress::checkpoint(json!({"delivery":"not-sent","read_stage":"forward_prepare"}));
    let Level {
        raw,
        extra,
        mut previews,
    } = progress::before_send(encode_tree(
        app,
        r,
        group,
        peer,
        &uid,
        nodes,
        generation,
        &mut uploaded,
        &upload_uid,
        temporary,
    ))
    .await
    .map_err(|error| preparation_error(error, &uploaded))?;
    // Validate preview inputs before creating a remote resource.
    if let Some(news) = news {
        previews = news;
    }
    let probe = card.xml("probe", "probe", &previews);
    core::forward::deflated(&probe)
        .map_err(|error| preparation_error(from_error(error), &uploaded))?;
    if account.status().await.generation != generation {
        return Err(preparation_error(
            failed(100, "FORWARD_CONNECTION_CHANGED"),
            &uploaded,
        ));
    }
    let body = core::forward::upload_with_actions(&upload_uid, group, &raw, &extra)
        .map_err(|error| preparation_error(from_error(error), &uploaded))?;
    progress::checkpoint(
        json!({"delivery":"not-sent","upload_delivery":"unknown","read_stage":"forward_upload"}),
    );
    let rsp = account
        .request(core::forward::SEND.into(), body)
        .await
        .map_err(|error| preparation_error(request_error(error), &uploaded))?;
    let resource = core::forward::upload_response(&rsp.body)
        .map_err(|error| preparation_error(business_error(error), &uploaded))?;
    progress::append("uploaded_resources", json!(resource));
    if upload {
        let mut out = json!({"message_id":0,"message_id_available":false,"res_id":resource,"forward_id":resource});
        if let Some(g) = group {
            out["group_id"] = g.into();
        }
        return Ok(out);
    }
    if account.status().await.generation != generation {
        return Err(preparation_error(
            uploaded_error(failed(100, "FORWARD_CONNECTION_CHANGED"), &resource),
            &uploaded,
        ));
    }
    let message = json!([{"type":"forward","data":{"id":resource,"source":card.source,"summary":card.summary,"prompt":card.prompt,"news":previews,"count":nodes.len()}}]);
    let mut params = destination(group, peer, temporary);
    params["message"] = message;
    progress::checkpoint(
        json!({"res_id":resource,"forward_id":resource,"upload_delivery":"server-accepted"}),
    );
    let mut result = Box::pin(super::execute(
        app,
        r,
        if group.is_some() {
            Handler::GroupSend
        } else {
            Handler::PrivateSend
        },
        &Value::Null,
        &params,
    ))
    .await
    .map_err(|error| uploaded_error(error, &resource))?;
    result["res_id"] = resource.clone().into();
    result["forward_id"] = resource.into();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_news_accepts_lain_default_but_preserves_explicit_and_invalid_values() {
        for value in [json!({}), json!({"news":false})] {
            assert_eq!(preview_news(&value).unwrap(), None);
        }
        assert_eq!(preview_news(&json!({"news":[]})).unwrap(), Some(vec![]));
        assert_eq!(
            preview_news(&json!({"news":[{"text":"custom preview"}]})).unwrap(),
            Some(vec!["custom preview".into()])
        );
        for news in [
            Value::Null,
            json!(true),
            json!("false"),
            json!({"text":"wrong shape"}),
            json!([{"text":false}]),
            json!([{}]),
            json!(vec![json!({"text":"too many"}); 51]),
        ] {
            assert_eq!(
                preview_news(&json!({"news":news})).unwrap_err()["retcode"],
                1400
            );
        }
    }
    #[test]
    fn temporary_forward_upload_is_peer_scoped_and_publish_retains_source_group() {
        use core::codec::{self, blob, scalar};
        let root = tempfile::tempdir().unwrap();
        let nodes = json!([{"type":"node","data":{"user_id":42,"content":[{"type":"text","data":{"text":"hello"}},{"type":"image","data":{"file":"synthetic"}}]}}]);
        reject_temporary_files(&nodes, root.path(), 0).unwrap();
        let target = destination(None, 42, Some(30));
        assert_eq!(
            target_group("send_private_forward_msg", &target).unwrap(),
            None
        );
        assert_eq!(target_group("upload_forward_msg", &target).unwrap(), None);
        assert_eq!(target["group_id"], 30);
        assert_eq!(target["user_id"], 42);
        let node = core::forward::node(
            "u_owner",
            42,
            "sender",
            123,
            &[core::message::OutgoingSegment::Text("hello".into())],
        )
        .unwrap();
        let upload = core::forward::upload("u_peer", None, &[node]).unwrap();
        let nested = |data: &[u8], tag| {
            codec::decode(
                blob(&codec::decode(data, 128).unwrap(), tag)
                    .unwrap()
                    .unwrap(),
                128,
            )
            .unwrap()
        };
        let body = nested(&upload, 2);
        assert_eq!(scalar(&body, 1).unwrap(), Some(1));
        assert_eq!(scalar(&body, 3).unwrap(), None);
        let address = codec::decode(blob(&body, 2).unwrap().unwrap(), 16).unwrap();
        assert_eq!(blob(&address, 2).unwrap().unwrap(), b"u_peer");
        let card = core::message::encode_message(
            &core::message::Target::Temporary {
                group_uin: 30,
                uid: "u_peer".into(),
                uin: 42,
            },
            &[core::message::OutgoingSegment::Json(
                "{\"resid\":\"synthetic\"}".into(),
            )],
            1,
            2,
        )
        .unwrap();
        let route = nested(&card, 1);
        assert!(blob(&route, 1).unwrap().is_none());
        assert!(blob(&route, 2).unwrap().is_none());
        let temp = codec::decode(blob(&route, 3).unwrap().unwrap(), 16).unwrap();
        assert_eq!(scalar(&temp, 3).unwrap(), Some(30));
        assert_eq!(blob(&temp, 4).unwrap().unwrap(), b"u_peer");
        let mut files = nodes;
        files[0]["data"]["content"][1]["type"] = "file".into();
        assert_eq!(
            reject_temporary_files(&files, root.path(), 0).unwrap_err()["wording"],
            "FORWARD_TEMP_FILE_UNSUPPORTED"
        );
    }
    #[test]
    fn referenced_nodes_and_cross_chat_quotes_preserve_identity_and_order() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join(".private");
        let source = messages::insert(&root, "source", json!({"post_type":"message","message_type":"group","self_id":123,"user_id":42,"group_id":789,"message_seq":321,"time":456,"message":[{"type":"text","data":{"text":"quoted"}},{"type":"image","data":{"file":"cached"}}]}), 789).unwrap().unwrap();
        let id = source["message_id"].as_i64().unwrap();
        for data in [
            json!({"id":id}),
            json!({"message_id":id.to_string()}),
            json!({"id":id,"message_id":id.to_string()}),
        ] {
            assert_eq!(node_id(&data).unwrap(), Some(id));
            validate_tree(
                &[json!({"type":"node","data":data})],
                &root,
                false,
                0,
                &mut 0,
            )
            .unwrap();
        }
        assert!(node_id(&json!({"id":id,"message_id":id+1})).is_err());
        let mut parts = vec![
            json!({"type":"reply","data":{"id":id}}),
            json!({"type":"text","data":{"text":"next"}}),
            json!({"type":"at","data":{"qq":"all"}}),
        ];
        assert_eq!(
            outgoing(&root, 999, &parts, false).err().unwrap()["wording"],
            "REPLY_GROUP_MISMATCH"
        );
        restore_quotes(&root, &mut parts).unwrap();
        let outgoing = outgoing(&root, 999, &parts, false).unwrap();
        assert!(
            matches!(&outgoing[0], core::message::OutgoingSegment::QuotedReply {sequence:321,sender:42,time:456,text} if text == "quoted[图片]")
        );
        assert!(matches!(&outgoing[1], core::message::OutgoingSegment::Text(s) if s == "next"));
        assert!(matches!(
            &outgoing[2],
            core::message::OutgoingSegment::At { uin: 0, .. }
        ));
        core::message::encode_message(
            &core::message::Target::Group {
                group_uin: "999".into(),
            },
            &outgoing,
            1,
            1,
        )
        .unwrap();
        assert_eq!(parts[0]["data"]["id"], id);
        assert!(
            restore_quotes(
                &tmp.path().join("other"),
                &mut [json!({"type":"reply","data":{"id":id}})]
            )
            .is_err()
        );
    }
    use tong_runtime::core;

    #[test]
    fn nested_forward_quotes_preserve_source_chain_and_reject_cycles_before_upload() {
        let input = json!({"type":"reply","data":{"seq":11,"qq":42,"time":123,"message":[{"type":"text","data":{"text":"before"}},{"type":"reply","data":{"seq":12,"qq":43,"time":124,"message":"original"}},{"type":"image","data":{"file":"preview-only"}}]}});
        let quote = custom_quote(&input, 1, 1).unwrap().unwrap();
        let decoded = decoded_node(&[quote], Some(9));
        assert!(decoded.complete_text);
        let parts = forward_segments(&decoded.segments);
        assert_eq!(parts[0]["data"]["seq"], 11);
        let preview = &parts[0]["data"]["message"];
        assert_eq!(preview[0]["data"]["text"], "before");
        assert_eq!(preview[1]["data"]["qq"], 43);
        assert_eq!(preview[1]["data"]["seq"], 12);
        assert_eq!(preview[1]["data"]["message"][0]["data"]["text"], "original");
        assert_eq!(preview[2]["data"]["text"], "[图片]");
        assert!(decoded.resources.is_empty());
        let again = custom_quote(&parts[0], 1, 1).unwrap().unwrap();
        assert_eq!(
            forward_segments(&decoded_node(&[again], Some(9)).segments),
            parts
        );
        let mut nested = input;
        for _ in 0..9 {
            nested = json!({"type":"reply","data":{"seq":1,"message":[nested]}});
        }
        assert!(custom_quote(&nested, 42, 100).is_err());
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join(".private");
        let event = |parts: Value| json!({"post_type":"message","message_type":"group","self_id":1,"user_id":42,"group_id":9,"message_seq":11,"time":100,"message":parts});
        let first = messages::insert(&root, "first", event(json!([])), 9)
            .unwrap()
            .unwrap()["message_id"]
            .as_i64()
            .unwrap();
        let second = messages::insert(
            &root,
            "second",
            event(json!([{"type":"reply","data":{"id":first}}])),
            9,
        )
        .unwrap()
        .unwrap()["message_id"]
            .as_i64()
            .unwrap();
        // A decoder enrichment fills the first message with a reply to the
        // second, forming a genuine stored-index cycle before any upload.
        messages::insert(
            &root,
            "first",
            event(json!([{"type":"reply","data":{"id":second}}])),
            9,
        )
        .unwrap();
        let mut parts = vec![json!({"type":"reply","data":{"id":first}})];
        assert_eq!(
            restore_quotes(&root, &mut parts).unwrap_err()["wording"],
            "FORWARD_QUOTE_CYCLE"
        );
    }

    #[test]
    fn forward_custom_quotes_round_trip_text_metadata_and_media_preview_without_local_ids() {
        let input = json!({"type":"reply","data":{"id":"-123","qq":43,"seq":u32::MAX,"time":0,"message":[{"type":"text","data":{"text":"原文\n😀"}},{"type":"image","data":{"file":"unavailable"}},{"type":"at","data":{"qq":"all"}}]}});
        let quote = custom_quote(&input, 42, 123).unwrap().unwrap();
        let node = decoded_node(
            &[quote, core::message::OutgoingSegment::Text("answer".into())],
            Some(9),
        );
        assert!(node.complete_text);
        assert!(
            node.resources.is_empty(),
            "quote previews never upload image sources"
        );
        let parts = forward_segments(&node.segments);
        assert_eq!(parts[0]["type"], "reply");
        assert_eq!(parts[0]["data"]["seq"], u32::MAX);
        assert_eq!(parts[0]["data"]["qq"], 43);
        assert_eq!(parts[0]["data"]["time"], 0);
        assert_eq!(
            parts[0]["data"]["message"][0]["data"]["text"],
            "原文\n😀[图片]@全体成员"
        );
        assert_eq!(parts[1]["data"]["text"], "answer");
        let next = custom_quote(&parts[0], 1, 1).unwrap().unwrap();
        assert_eq!(
            forward_segments(&decoded_node(&[next], None).segments)[0],
            parts[0]
        );
        let default = custom_quote(&json!({"type":"reply","data":{"message":"quote"}}), 42, 123)
            .unwrap()
            .unwrap();
        let parts = forward_segments(&decoded_node(&[default], None).segments);
        assert_eq!(parts[0]["data"]["qq"], 42);
        assert_eq!(parts[0]["data"]["time"], 123);
        assert_eq!(parts[0]["data"]["seq"], 1);
        for data in [
            json!({"message":""}),
            json!({"message":[]}),
            json!({"message":null}),
            json!({"message":"quote","seq":0}),
            json!({"message":"quote","time":u64::from(u32::MAX)+1}),
            json!({"message":[{"type":"reply","data":{"seq":0,"message":"recursive"}}]}),
        ] {
            let node = json!({"type":"node","data":{"user_id":42,"content":[{"type":"reply","data":data}]}});
            assert!(
                validate_tree(
                    &[node],
                    tempfile::tempdir().unwrap().path(),
                    false,
                    0,
                    &mut 0
                )
                .is_err()
            );
        }
    }

    #[tokio::test]
    async fn single_forward_rehomes_nested_cards_preserving_node_identity_and_order() {
        use std::cell::RefCell;
        let uploads = RefCell::new(Vec::<Vec<Value>>::new());
        let card = |id| json!({"type":"forward","data":{"id":id,"source":"original preview"}});
        let text = |s| json!({"type":"text","data":{"text":s}});
        let parts = rebase_parts(
            vec![text("before"), card("outer"), text("after")],
            &|resource| {
                let content = if resource == "outer" { vec![text("first"),card("inner")] } else { assert_eq!(resource,"inner"); vec![text("leaf")] };
                async move { Ok(json!({"messages":[{"user_id":42,"time":123,"sender":{"nickname":"original sender"},"completeText":true,"message":content}]})) }
            },
            &|nodes| {
                uploads.borrow_mut().push(nodes);
                let id = format!("target-{}", uploads.borrow().len());
                async move { Ok(json!({"res_id":id})) }
            },
            &mut Vec::new(), 0, &mut 0,
        ).await.unwrap();
        assert_eq!(parts[0], text("before"));
        assert_eq!(parts[2], text("after"));
        assert_eq!(parts[1]["data"]["id"], "target-2");
        assert_eq!(parts[1]["data"]["source"], "original preview");
        let uploads = uploads.borrow();
        assert_eq!(uploads.len(), 2);
        assert_eq!(uploads[0][0]["data"]["content"], json!([text("leaf")]));
        assert_eq!(
            uploads[1][0]["data"]["content"][1]["data"]["id"],
            "target-1"
        );
        for nodes in uploads.iter() {
            assert_eq!(nodes[0]["data"]["user_id"], 42);
            assert_eq!(nodes[0]["data"]["time"], 123);
            assert_eq!(nodes[0]["data"]["nickname"], "original sender");
        }
    }

    #[tokio::test]
    async fn single_forward_keeps_uploaded_children_when_later_upload_fails_or_is_cancelled() {
        use std::cell::Cell;
        for mode in ["failure", "cancel", "ok"] {
            let uploads = Cell::new(0);
            let result = progress::run(Duration::from_millis(20), async { rebase_parts(
                vec![json!({"type":"forward","data":{"id":"a"}}),json!({"type":"forward","data":{"id":"b"}})],
                &|_| async { Ok(json!({"messages":[{"user_id":42,"time":123,"message":[{"type":"text","data":{"text":"hello"}}]}]})) },
                &|_| {
                    let call = uploads.get() + 1;
                    uploads.set(call);
                    async move {
                        if call == 2 {
                            match mode {
                                "cancel" => return std::future::pending().await,
                                "failure" => { let mut e=failed(100,"SYNTHETIC_DISCONNECT"); e["delivery"]="unknown".into(); return Err(e); }
                                _=>(),
                            }
                        }
                        Ok(json!({"res_id":format!("new-{call}")}))
                    }
                }, &mut Vec::new(),0,&mut 0,
            ).await.map(Value::from) }).await;
            assert_eq!(uploads.get(), 2, "never retry an unknown upload");
            if mode == "ok" {
                assert!(result.is_ok());
            } else {
                let e = result.unwrap_err();
                assert_eq!(e["uploaded_resources"], json!(["new-1"]));
                if mode == "failure" {
                    assert_eq!(e["delivery"], "not-sent");
                    assert_eq!(e["upload_delivery"], "unknown");
                } else {
                    assert_eq!(e["wording"], "ACTION_TIMEOUT");
                }
            }
        }
    }

    #[tokio::test]
    async fn single_forward_rejects_cycles_unknown_content_and_missing_sender_before_upload() {
        for mode in ["cycle", "unknown", "identity"] {
            let result = rebase_parts(
                vec![json!({"type":"forward","data":{"id":"loop"}})],
                &|_| async {
                    Ok(json!({"messages":[{"user_id":if mode=="identity" {Value::Null}else {json!(42)},"time":123,"completeText":mode!="unknown","message":[{"type":"forward","data":{"id":"loop"}}]}]}))
                },
                &|_| async { panic!("invalid source cannot create a remote resource") },
                &mut Vec::new(),0,&mut 0,
            ).await;
            assert!(result.is_err());
            if mode == "cycle" {
                assert_eq!(result.unwrap_err()["wording"], "FORWARD_CYCLE_OR_DEPTH");
            } else if mode == "unknown" {
                assert_eq!(
                    result.unwrap_err()["wording"],
                    "FORWARD_CONTENT_UNSUPPORTED"
                );
            }
        }
    }

    fn decoded_node(
        parts: &[core::message::OutgoingSegment],
        group: Option<u32>,
    ) -> core::message::Message {
        core::message::decode_forward(
            &core::forward::node_with_group("u_owner", 123, "original", 456, parts, group).unwrap(),
        )
        .unwrap()
    }
    fn link(key: &str) -> core::message::OutgoingSegment {
        core::message::OutgoingSegment::Xml {
            data: core::forward::preview("resource", key, 1, "source", "summary", "prompt", &[]),
            service: 35,
        }
    }
    fn file_resource() -> core::media::Resource {
        core::media::Resource {
            id: "synthetic-file".into(),
            kind: "file".into(),
            name: "original.bin".into(),
            size: 10,
            md5: "11".repeat(16),
            sha1: "22".repeat(20),
            index: vec![],
            info: vec![],
            group: Some(42),
            url: String::new(),
            peer: Some(42),
            file: Some(core::media::FileReference {
                peer: 42,
                hash: String::new(),
                bus: 102,
            }),
        }
    }
    #[test]
    fn nested_forward_read_keeps_original_identity_order_and_full_resource_context() {
        use core::message::OutgoingSegment as S;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join(".private/owner");
        let file = S::ForwardFile(core::file_upload::group_forward(&file_resource()).unwrap());
        let main = decoded_node(
            &[
                S::Text("before".into()),
                link("child"),
                S::Text("after".into()),
            ],
            None,
        );
        let child = decoded_node(&[S::Text("file".into()), file], Some(42));
        let bundle = std::collections::BTreeMap::from([
            ("MultiMsg".into(), vec![main]),
            ("child".into(), vec![child]),
        ]);
        let values = decode_bundle(&root, 999, &bundle).unwrap();
        assert_eq!(values[0]["self_id"], 999);
        assert_eq!(
            values[0]["sender"],
            json!({"user_id":123,"nickname":"original"})
        );
        assert_eq!(values[0]["time"], 456);
        assert_eq!(values[0]["message"][0]["data"]["text"], "before");
        assert_eq!(values[0]["message"][2]["data"]["text"], "after");
        let child = &values[0]["message"][1]["data"]["content"][0];
        assert_eq!(child["group_id"], 42);
        assert_eq!(child["message"][1]["data"]["file"], "synthetic-file");
        let saved = messages::resource(&root, "synthetic-file", Some("file")).unwrap();
        assert_eq!(saved.group, Some(42));
        assert_eq!(saved.sha1, "22".repeat(20));
        // Two siblings may reference the same action without forming a cycle.
        let mut siblings = bundle.clone();
        siblings.insert(
            "MultiMsg".into(),
            vec![decoded_node(&[link("child"), link("child")], None)],
        );
        assert_eq!(
            decode_bundle(&root, 999, &siblings).unwrap()[0]["message"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn malformed_forward_graph_never_imports_resources_and_enforces_expanded_budget() {
        use core::message::OutgoingSegment as S;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join(".private/owner");
        let node = decoded_node(
            &[
                S::ForwardFile(core::file_upload::group_forward(&file_resource()).unwrap()),
                link("MultiMsg"),
            ],
            Some(42),
        );
        let bundle = std::collections::BTreeMap::from([("MultiMsg".into(), vec![node])]);
        assert_eq!(
            decode_bundle(&root, 999, &bundle).unwrap_err()["wording"],
            "FORWARD_CYCLE_OR_DEPTH"
        );
        assert_eq!(
            messages::resource(&root, "synthetic-file", None)
                .unwrap_err()
                .code,
            "MEDIA_NOT_FOUND"
        );
        let mut deep = std::collections::BTreeMap::new();
        for i in 0..10 {
            let key = if i == 0 {
                "MultiMsg".into()
            } else {
                format!("level{i}")
            };
            deep.insert(
                key,
                vec![decoded_node(&[link(&format!("level{}", i + 1))], None)],
            );
        }
        assert_eq!(
            decode_bundle(&root, 999, &deep).unwrap_err()["wording"],
            "FORWARD_CYCLE_OR_DEPTH"
        );
        let wide = std::collections::BTreeMap::from([
            (
                "MultiMsg".into(),
                vec![decoded_node(&[link("child"), link("child")], None)],
            ),
            (
                "child".into(),
                vec![decoded_node(&[S::Text("hello".into())], None); 100],
            ),
        ]);
        assert_eq!(
            decode_bundle(&root, 999, &wide).unwrap_err()["wording"],
            "FORWARD_NODE_LIMIT"
        );
        assert_eq!(
            decode_bundle(&root, 999, &Default::default()).unwrap_err()["wording"],
            "FORWARD_MAIN_MISSING"
        );
    }

    #[test]
    fn forward_cache_supplementation_requires_both_hashes_and_video_observer_identity() {
        use core::{
            codec::{bytes as b, uint as u},
            message::OutgoingSegment as S,
        };
        for changed in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join(".private/owner");
            let mut node = decoded_node(
                &[S::ForwardFile(
                    core::file_upload::group_forward(&file_resource()).unwrap(),
                )],
                Some(42),
            );
            messages::save_resource(&root, &node.resources[0]).unwrap();
            node.resources[0].group = None;
            node.resources[0].peer = None;
            if changed {
                node.resources[0].sha1 = "33".repeat(20);
            }
            let bundle = std::collections::BTreeMap::from([("MultiMsg".into(), vec![node])]);
            decode_bundle(&root, 999, &bundle).unwrap();
            assert_eq!(
                messages::resource(&root, "synthetic-file", None)
                    .unwrap()
                    .group,
                if changed { None } else { Some(42) }
            );
        }
        for (sender, recipient, owner, expected) in [
            (123, 999, 999, Some(123)),
            (999, 123, 999, Some(123)),
            (123, 456, 999, None),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join(".private/owner");
            let video = [b(1, "old-video"), b(2, [7; 16]), b(3, "old.mp4"), u(6, 100)].concat();
            let raw = [
                b(1, [u(1, sender), u(5, recipient)].concat()),
                b(2, [u(1, 9), u(4, 1), u(5, 2), u(6, 456)].concat()),
                b(3, b(1, b(2, b(19, video)))),
            ]
            .concat();
            let node = core::message::decode_forward(&raw).unwrap();
            let bundle = std::collections::BTreeMap::from([("MultiMsg".into(), vec![node])]);
            let values = decode_bundle(&root, owner, &bundle).unwrap();
            assert_eq!(values[0]["target_id"], recipient);
            assert_eq!(
                messages::resource(&root, "old-video", None).unwrap().peer,
                expected
            );
        }
    }

    #[test]
    fn routing_and_node_preflight_reject_invalid_values_before_upload() {
        assert_eq!(
            target_group(
                "send_forward_msg",
                &json!({"message_type":"group","group_id":9})
            )
            .unwrap(),
            Some(9)
        );
        assert_eq!(
            target_group(
                "send_forward_msg",
                &json!({"message_type":"private","user_id":9})
            )
            .unwrap(),
            None
        );
        for (name, p) in [
            ("send_forward_msg", json!({"message_type":"other"})),
            ("send_forward_msg", json!({"message_type":"group"})),
            (
                "send_group_forward_msg",
                json!({"message_type":"private","group_id":9}),
            ),
            (
                "send_private_forward_msg",
                json!({"message_type":"group","user_id":9}),
            ),
        ] {
            assert!(target_group(name, &p).is_err());
        }
        let root = tempfile::tempdir().unwrap();
        let valid = json!({"type":"node","data":{"user_id":9,"nickname":"n","time":u32::MAX,"content":"hello"}});
        assert!(validate_tree(&[valid.clone()], root.path(), true, 0, &mut 0).is_ok());
        for (key, value) in [
            ("time", json!(-1)),
            ("time", json!(u64::from(u32::MAX) + 1)),
            ("nickname", json!("x".repeat(1025))),
            ("uin", json!(10)),
        ] {
            let mut node = valid.clone();
            node["data"][key] = value;
            assert!(validate_tree(&[node], root.path(), true, 0, &mut 0).is_err());
        }
        assert!(validate_tree(&vec![valid.clone(); 201], root.path(), true, 0, &mut 0).is_err());
        assert!(validate_tree(&[valid], root.path(), true, 9, &mut 0).is_err());
    }

    #[test]
    fn numeric_message_id_resolves_resource_and_stage_errors_keep_receipts() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join(".private").join("owner");
        let event = messages::insert(&root, "forward", json!({"post_type":"message","message_type":"private","user_id":9,"target_id":123,"self_id":123,"time":1,"message":[{"type":"forward","data":{"id":"resource"}}]}), 9).unwrap().unwrap();
        let index = event["message_id"].as_i64().unwrap();
        for value in [json!(index), json!(index.to_string())] {
            assert_eq!(
                resource_id(&root, &json!({"message_id":value})).unwrap(),
                "resource"
            );
        }
        assert!(resource_id(&root, &json!({"id":"direct","message_id":index})).is_err());
        assert_eq!(
            resource_id(&root, &json!({"id":"resource","message_id":index})).unwrap(),
            "resource"
        );
        let mut error = failed(100, "REQUEST_TIMEOUT");
        error["delivery"] = "unknown".into();
        let error = uploaded_error(error, "resource");
        assert_eq!(error["delivery"], "unknown");
        assert_eq!(error["upload_delivery"], "server-accepted");
        assert_eq!(error["res_id"], "resource");
        let partial = preparation_error(error, &["nested-resource".into()]);
        assert_eq!(partial["delivery"], "not-sent");
        assert_eq!(partial["uploaded_resources"], json!(["nested-resource"]));
        assert_eq!(partial["upload_delivery"], "server-accepted");
        assert_eq!(partial["upload_batch_delivery"], "partially-accepted");
        let ambiguous = messages::insert(&root,"multi-forward",json!({"message_type":"private","time":2,"message":[{"type":"forward","data":{"id":"a"}},{"type":"forward","data":{"id":"b"}}]}),9).unwrap().unwrap()["message_id"].clone();
        assert_eq!(
            resource_id(&root, &json!({"message_id":ambiguous})).unwrap_err()["wording"],
            "FORWARD_RESOURCE_AMBIGUOUS"
        );
        assert_eq!(
            resource_id(&root, &json!({"message_id":ambiguous,"id":"b"})).unwrap(),
            "b"
        );
        let mut error = failed(100, "UPLOAD_TIMEOUT");
        error["delivery"] = "not-sent".into();
        error["upload_delivery"] = "unknown".into();
        assert_eq!(preparation_error(error, &[])["upload_delivery"], "unknown");
    }
}
