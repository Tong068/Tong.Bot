use super::*;
use sha2::Digest;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tong_runtime::core::{
    file_upload as wire,
    media::Image,
    message_actions::{nested, scalar},
};
pub(super) struct Staged {
    pub file: tokio::fs::File,
    pub path: tempfile::TempPath,
    pub info: Image,
    pub head_md5: Vec<u8>,
}
pub(super) async fn stage(
    app: &App,
    r: &Record,
    source: &str,
    name: &str,
) -> Result<Staged, Value> {
    let root = app.manager.as_ref().unwrap().root_for(r);
    let input = resources::Reader::source(app, r, source).await?;
    stage_reader(&root, input, name).await
}
async fn stage_reader(
    root: &std::path::Path,
    mut input: resources::Reader,
    name: &str,
) -> Result<Staged, Value> {
    let name = if name.trim().is_empty() {
        input.name.clone()
    } else {
        name.to_owned()
    };
    if name.len() > 1024 || name.contains(['\0', '/', '\\']) {
        return Err(bad());
    }
    let (file, path) = tempfile::NamedTempFile::new_in(root)
        .map_err(|_| failed(100, "MEDIA_FILE_IO"))?
        .into_parts();
    let mut file = tokio::fs::File::from_std(file);
    let mut md5 = md5::Md5::new();
    let mut head = md5::Md5::new();
    let mut sha1 = sha1::Sha1::new();
    let mut size = 0;
    while let Some(chunk) = input.read(65536).await? {
        if size < wire::HEAD_MD5_BYTES {
            head.update(&chunk[..chunk.len().min(wire::HEAD_MD5_BYTES - size)]);
        }
        size += chunk.len();
        md5.update(&chunk);
        sha1.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
    }
    if size == 0 {
        return Err(failed(100, "FILE_EMPTY"));
    }
    file.flush()
        .await
        .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
    file.rewind()
        .await
        .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
    Ok(Staged {
        file,
        path,
        info: Image {
            size: size as u32,
            md5: md5.finalize().to_vec(),
            sha1: sha1.finalize().to_vec(),
            name,
            width: 0,
            height: 0,
            format: 0,
        },
        head_md5: head.finalize().to_vec(),
    })
}
pub(super) async fn upload(
    app: &App,
    r: &Record,
    command: u32,
    staged: &mut Staged,
    extend: &[u8],
    generation: u64,
) -> Result<(), Value> {
    let account = app
        .manager
        .as_ref()
        .unwrap()
        .account(Some(r.id))
        .await
        .map_err(from_error)?;
    let response = account
        .request("HttpConn.0x6ff_501".into(), core::media::session_request())
        .await
        .map_err(request_error)?;
    let session =
        core::media::session_response(&response.body).map_err(operations::business_error)?;
    let mut server = 0;
    static HTTP: std::sync::OnceLock<Result<reqwest::Client, reqwest::Error>> =
        std::sync::OnceLock::new();
    let client = HTTP
        .get_or_init(|| {
            reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(3))
                .timeout(Duration::from_secs(30))
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .build()
        })
        .as_ref()
        .map_err(|_| failed(100, "HIGHWAY_HTTP_IO"))?;
    let mut offset = 0;
    let mut sequence = 1;
    while offset < staged.info.size as usize {
        let status = account.status().await;
        if !status.online || status.generation != generation {
            return Err(failed(100, "FILE_CONNECTION_CHANGED"));
        }
        let mut chunk = vec![0; (staged.info.size as usize - offset).min(1024 * 1024)];
        staged
            .file
            .read_exact(&mut chunk)
            .await
            .map_err(|_| failed(100, "MEDIA_FILE_IO"))?;
        let frame = core::media::frame(
            &core::media::FrameContext {
                uin: &r.uin,
                command,
                image: &staged.info,
                ticket: &session.ticket,
                extend,
            },
            sequence,
            offset,
            &chunk,
        );
        let chunk_len = chunk.len();
        drop(chunk);
        let response = highway::post(client, &session.servers, &mut server, &r.uin, frame).await?;
        core::media::acknowledgment(
            &media::bounded(response, 1024 * 1024).await?,
            staged.info.size,
            offset,
            chunk_len,
            sequence,
        )
        .map_err(operations::business_error)?;
        offset += chunk_len;
        sequence += 1;
    }
    Ok(())
}
pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    run(app, r, name, p, false, None).await.map(|v| v.0)
}
pub(super) async fn send_segment(
    app: &App,
    r: &Record,
    group: Option<u32>,
    peer: u32,
    part: &Value,
) -> Result<Value, Value> {
    let mut part = part.clone();
    progress::checkpoint(json!({"delivery":"not-sent","read_stage":"file_prepare"}));
    let outgoing = progress::before_send(prepare_segment(app, r, group, peer, &mut part)).await?;
    send_prepared(app, r, group, peer, &part, outgoing).await
}
async fn send_prepared(
    app: &App,
    r: &Record,
    group: Option<u32>,
    peer: u32,
    part: &Value,
    outgoing: core::message::OutgoingSegment,
) -> Result<Value, Value> {
    use tong_runtime::account::OwnerPush;
    let manager = app.manager.as_ref().unwrap();
    let root = manager.root_for(r);
    let account = manager.account(Some(r.id)).await.map_err(from_error)?;
    let epoch = account.status().await.generation;
    let mut rx = account.owner_pushes();
    let file_id = part["data"]["file"].as_str().ok_or_else(bad)?;
    let resource = messages::resource(&root, file_id, Some("file")).map_err(from_error)?;
    if resource.group != group || resource.file.as_ref().is_none_or(|f| f.peer != peer) {
        return Err(failed(100, "FILE_TARGET_INVALID"));
    }
    let Some(group) = group else {
        let request_id = Uuid::new_v4().to_string();
        let target = core::message::Target::Private {
            uid: operations::uid(app, r, peer).await?,
            uin: Some(peer),
        };
        progress::checkpoint(json!({}));
        let receipt = account
            .send_segments(target, vec![outgoing], request_id.clone())
            .await
            .map_err(request_error)?;
        if receipt.delivery != "server-accepted" {
            let mut error = failed(100, receipt.reason);
            error["delivery"] = receipt.delivery.into();
            return Err(error);
        }
        let sender = local_sender(&account, r.uin.parse::<u32>().map_err(|_| bad())?).await;
        let event = json!({"post_type":"message_sent","message_type":"private","sub_type":"friend","self_id":r.uin.parse::<u32>().map_err(|_|bad())?,"user_id":r.uin.parse::<u32>().map_err(|_|bad())?,"sender":sender,"target_id":peer,"time":receipt.time_seconds,"message_seq":receipt.message_sequence.as_deref().and_then(|s|s.parse::<u32>().ok()),"nt_sequence":receipt.message_sequence.as_deref().and_then(|s|s.parse::<u32>().ok()),"client_sequence":receipt.client_sequence,"message_random":receipt.random,"message":[part],"raw_message":raw_output(std::slice::from_ref(part)),"font":0});
        let saved = messages::insert(&root, &request_id, event, peer.into())
            .map_err(|e| {
                let mut error = from_error(e);
                error["delivery"] = "server-accepted".into();
                error
            })?
            .ok_or_else(accepted_index_conflict)?;
        return Ok(json!({"message_id":saved["message_id"],"delivery":"server-accepted"}));
    };
    let publish = wire::publish_file(group, file_id, resource.file.as_ref().unwrap().bus)
        .map_err(from_error)?;
    let random = scalar(
        &nested(
            &nested(&core::codec::decode(&publish, 64).map_err(from_error)?, 5)
                .map_err(from_error)?,
            3,
        )
        .map_err(from_error)?,
        3,
    )
    .map_err(from_error)?;
    progress::checkpoint(json!({}));
    operations::oidb_form(app, r, (0x6d9, 4), publish, false, false).await?;
    progress::checkpoint(
        json!({"delivery":"unknown","published":true,"file_id":file_id,"read_stage":"file_receipt"}),
    );
    let outcome=tokio::time::timeout(Duration::from_secs(20),async{
        loop{
            let status=account.status().await;
            if status.generation!=epoch||!status.online{return Err("FILE_CONNECTION_CHANGED");}
            tokio::select!{event=rx.recv()=>{let (generation,push)=event.map_err(|_|"FILE_RECEIPT_GAP")?;if generation!=epoch{return Err("FILE_CONNECTION_CHANGED");}
                if let OwnerPush::Message(m)=push&&m["group_id"]==peer&&m["user_id"]==r.uin.parse::<u32>().unwrap()
                    &&m["message_random"]==random
                    &&m["message"].as_array().is_some_and(|p|p.iter().any(|p|p["type"]=="file"&&p["data"]["file"]==file_id)){
                    let id=m["message_id"].as_i64().ok_or("MESSAGE_INDEX_INVALID")?;
                    messages::claim_receipt(&root,id).map_err(|e|e.code)?;return Ok(json!({"message_id":id,"delivery":"server-accepted"}));
                }
            },_=tokio::time::sleep(Duration::from_millis(200))=>{}}
        }
    }).await.unwrap_or(Err("FILE_RECEIPT_TIMEOUT"));
    outcome.map_err(|code| {
        let mut e = failed(100, code);
        e["delivery"] = "unknown".into();
        e["file_id"] = file_id.into();
        e["published"] = true.into();
        e
    })
}
#[derive(Debug, PartialEq)]
enum MixedBatch {
    Ordinary(Vec<Value>),
    File,
}
fn preparation_error(mut error: Value, uploaded: &[String]) -> Value {
    // Upload/finalization precedes publication. Keep these stages independent.
    if let Some(delivery) = error.get("delivery").cloned() {
        error["upload_delivery"] = delivery;
    }
    error["delivery"] = "not-sent".into();
    if !uploaded.is_empty() {
        error["uploaded_resources"] = json!(uploaded);
        error["upload_batch_delivery"] = "partially-accepted".into();
    }
    error
}
fn mixed_batches(parts: Vec<Value>) -> Result<(Vec<MixedBatch>, Vec<Value>), Value> {
    let mut batches = Vec::new();
    let mut files = Vec::new();
    let mut ordinary = Vec::new();
    for part in parts {
        if part["type"] == "file" {
            if !ordinary.is_empty() {
                batches.push(MixedBatch::Ordinary(std::mem::take(&mut ordinary)));
            }
            files.push(part);
            batches.push(MixedBatch::File);
        } else if !(part["type"] == "text" && part["data"]["text"] == "") {
            ordinary.push(part);
        }
    }
    if files.len() > 32 {
        return Err(failed(100, "FILE_COUNT_LIMIT"));
    }
    if !ordinary.is_empty() {
        batches.push(MixedBatch::Ordinary(ordinary));
    }
    Ok((batches, files))
}
pub(super) async fn send_mixed(
    app: &App,
    r: &Record,
    group: Option<u32>,
    peer: u32,
    parts: Vec<Value>,
) -> Result<Value, Value> {
    progress::checkpoint(json!({"delivery":"not-sent","read_stage":"file_prepare"}));
    let manager = app.manager.as_ref().unwrap();
    let root = manager.root_for(r);
    let account = manager.account(Some(r.id)).await.map_err(from_error)?;
    let generation = account.status().await.generation;
    let (mut batches, files) = mixed_batches(parts)?;
    for batch in &batches {
        if let MixedBatch::Ordinary(parts) = batch {
            media::validate_parts(parts)?;
            let plain: Vec<_> = parts
                .iter()
                .filter(|p| {
                    !matches!(
                        p["type"].as_str(),
                        Some("image" | "record" | "video" | "music")
                    )
                })
                .cloned()
                .collect();
            if !plain.is_empty() {
                outgoing(&root, peer.into(), &plain, group.is_none())?;
            }
        }
    }
    for batch in &mut batches {
        if let MixedBatch::Ordinary(parts) = batch {
            music::prepare(app, parts).await?;
        }
    }
    // Validate every local file before any upload or chat publication.
    let mut staged_files = Vec::new();
    for file in files {
        let source = file["data"]["file"]
            .as_str()
            .or_else(|| file["data"]["url"].as_str())
            .or_else(|| file["data"]["file_id"].as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(bad)?;
        let staged = stage(app, r, source, file["data"]["name"].as_str().unwrap_or("")).await?;
        staged_files.push((file, staged));
    }
    let mut prepared = Vec::new();
    let mut uploaded = Vec::new();
    for (mut file, staged) in staged_files {
        let encoded =
            progress::before_send(prepare_staged(app, r, group, peer, &mut file, Some(staged)))
                .await
                .map_err(|e| preparation_error(e, &uploaded))?;
        uploaded.push(file["data"]["file"].as_str().ok_or_else(bad)?.to_owned());
        progress::append("uploaded_resources", file["data"]["file"].clone());
        // Both bus102 and bus104 use their own 0x6d9 publication. They never
        // share a PbSendMsg payload with the neighboring ordinary batch.
        prepared.push((file, encoded));
    }
    let mut prepared = prepared.into_iter();
    let batches = batches
        .into_iter()
        .map(|batch| {
            let file = matches!(batch, MixedBatch::File)
                .then(|| prepared.next().expect("one prepared file per batch"));
            (batch, file)
        })
        .collect();
    let result = send_batches(
        batches,
        |(batch, file)| {
            let account = &account;
            async move {
                if account.status().await.generation != generation {
                    return Err(failed(100, "FILE_CONNECTION_CHANGED"));
                }
                let sent = match batch {
                    MixedBatch::Ordinary(parts) => {
                        let (handler, params) = if group.is_some() {
                            (Handler::GroupSend, json!({"group_id":peer,"message":parts}))
                        } else {
                            (
                                Handler::PrivateSend,
                                json!({"user_id":peer,"message":parts}),
                            )
                        };
                        Box::pin(super::execute(app, r, handler, &Value::Null, &params)).await?
                    }
                    MixedBatch::File => {
                        let (part, encoded) = file.unwrap();
                        send_prepared(app, r, group, peer, &part, encoded).await?
                    }
                };
                Ok(sent)
            }
        },
        Duration::from_secs(260),
    )
    .await;
    result.map_err(|mut error: Value| {
        error["uploaded_resources"] = json!(uploaded);
        error["upload_delivery"] = "server-accepted".into();
        error
    })
}
async fn send_batches<B, F, Fut>(
    batches: Vec<B>,
    mut send: F,
    budget: Duration,
) -> Result<Value, Value>
where
    F: FnMut(B) -> Fut,
    Fut: std::future::Future<Output = Result<Value, Value>>,
{
    let mut completed = Vec::new();
    let result=tokio::time::timeout(budget,async {
        for batch in batches {
            let sent=send(batch).await?;
            let Some(id)=sent["message_id"].as_i64().filter(|id|*id!=0 && i32::try_from(*id).is_ok()) else {
                let mut error=failed(100,"MESSAGE_RECEIPT_ID_MISSING");
                error["delivery"]="server-accepted".into();
                error["data"]=sent;
                return Err(error);
            };
            completed.push(id);
            progress::append("completed_message_ids",json!(id));
        }
        Ok(json!({"message_id":completed.last(),"message_ids":completed,"delivery":"server-accepted"}))
    }).await.unwrap_or_else(|_|Err(progress::timeout("MIXED_SEND_TIMEOUT")));
    result.map_err(|mut error| {
        error["failed_batch"] = completed.len().into();
        if !completed.is_empty() {
            error["completed_message_ids"] = json!(completed);
            error["batch_delivery"] = "partially-accepted".into();
        }
        error
    })
}
pub(super) async fn prepare_segment(
    app: &App,
    r: &Record,
    group: Option<u32>,
    peer: u32,
    part: &mut Value,
) -> Result<core::message::OutgoingSegment, Value> {
    prepare_staged(app, r, group, peer, part, None).await
}
async fn prepare_staged(
    app: &App,
    r: &Record,
    group: Option<u32>,
    peer: u32,
    part: &mut Value,
    staged: Option<Staged>,
) -> Result<core::message::OutgoingSegment, Value> {
    let source = part["data"]["file"]
        .as_str()
        .or_else(|| part["data"]["url"].as_str())
        .or_else(|| part["data"]["file_id"].as_str())
        .ok_or_else(bad)?;
    // Pass the owner's index key through staging; resolving to a bare URL here
    // loses the original name, length and hashes needed before re-upload.
    let params = json!({"file":source,"name":part["data"]["name"].as_str().unwrap_or(""),"group_id":group,"user_id":peer});
    let (meta, out) = run(
        app,
        r,
        if group.is_some() {
            "upload_group_file"
        } else {
            "upload_private_file"
        },
        &params,
        true,
        staged,
    )
    .await?;
    part["data"] = json!({"file":meta["file_id"],"name":meta["name"],"file_size":meta["size"]});
    out.ok_or_else(|| failed(100, "FILE_UPLOAD_INCOMPLETE"))
}
async fn run(
    app: &App,
    r: &Record,
    name: &str,
    p: &Value,
    prepare_only: bool,
    staged: Option<Staged>,
) -> Result<(Value, Option<core::message::OutgoingSegment>), Value> {
    let group = if name == "upload_group_file" {
        Some(id(p, "group_id")? as u32)
    } else {
        None
    };
    let peer = if let Some(g) = group {
        g
    } else {
        id(p, "user_id")? as u32
    };
    let source = media::source(p, "file")?;
    let name = operations::string(p, "name", Some(""))?;
    let transfer = boolean(p, "upload_file", true)?;
    let manager = app.manager.as_ref().unwrap();
    let root = manager.root_for(r);
    let account = manager.account(Some(r.id)).await.map_err(from_error)?;
    let generation = account.status().await.generation;
    let mut staged = if let Some(staged) = staged {
        staged
    } else {
        stage(app, r, source, name).await?
    };
    let uid = if group.is_none() {
        operations::uid(app, r, peer).await?
    } else {
        String::new()
    };
    let own_uid = account.own_uid().map_err(from_error)?;
    if prepare_only {
        media::upload_started();
    } else {
        progress::checkpoint(json!({"upload_delivery":"unknown","read_stage":"file_upload"}));
    }
    let negotiation = if let Some(g) = group {
        let folder = operations::string(p, "folder", Some(""))?;
        let folder = if folder.is_empty() {
            operations::string(p, "folder_id", Some("/"))?
        } else {
            folder
        };
        let folder = if folder.is_empty() { "/" } else { folder };
        let mut bus = 102;
        let mut response = operations::oidb_form(
            app,
            r,
            (0x6d6, 0),
            wire::group_request(&staged.info, g, folder, bus),
            true,
            true,
        )
        .await?;
        let status = scalar(
            &nested(&response, 1).map_err(operations::business_error)?,
            1,
        )
        .map_err(operations::business_error)? as u32 as i32;
        if matches!(status, -403 | -9801 | -98090) {
            bus = 104;
            response = operations::oidb_form(
                app,
                r,
                (0x6d6, 0),
                wire::group_request(&staged.info, g, folder, bus),
                true,
                true,
            )
            .await?;
        }
        wire::group_response(&response, bus).map_err(operations::business_error)?
    } else {
        let response = operations::oidb_form(
            app,
            r,
            (0xe37, 1700),
            wire::private_request(&staged.info, &own_uid, &uid, &staged.head_md5),
            true,
            false,
        )
        .await?;
        wire::private_response(&response).map_err(operations::business_error)?
    };
    if !transfer {
        return Ok((
            json!({"file_id":negotiation.id,"uploaded":negotiation.exists,"published":false}),
            None,
        ));
    }
    if !negotiation.exists {
        let extend = wire::extend(
            &staged.info,
            &negotiation,
            r.uin.parse().map_err(|_| bad())?,
            group,
        );
        upload(
            app,
            r,
            if group.is_some() { 71 } else { 95 },
            &mut staged,
            &extend,
            generation,
        )
        .await?;
    }
    progress::uploaded(&negotiation.id, "bytes");
    if account.status().await.generation != generation {
        return Err(failed(100, "FILE_CONNECTION_CHANGED"));
    }
    let resource = core::media::Resource {
        id: negotiation.id.clone(),
        kind: "file".into(),
        name: staged.info.name.clone(),
        size: staged.info.size.into(),
        md5: hex::encode(&staged.info.md5),
        sha1: hex::encode(&staged.info.sha1),
        index: vec![],
        info: vec![],
        group,
        url: String::new(),
        file: Some(core::media::FileReference {
            peer,
            hash: negotiation.hash.clone(),
            bus: negotiation.bus,
        }),
        peer: Some(peer),
    };
    messages::save_resource(&root, &resource).map_err(from_error)?;
    let meta = json!({"file_id":negotiation.id,"name":resource.name,"size":resource.size});
    if let Some(g) = group {
        progress::uploaded(&negotiation.id, "complete");
        if prepare_only {
            return Ok((
                meta,
                Some(core::message::OutgoingSegment::ForwardFile(
                    wire::group_forward(&resource).map_err(from_error)?,
                )),
            ));
        }
        let publish = wire::publish(g, &negotiation).map_err(from_error)?;
        let random = scalar(
            &nested(
                &nested(&core::codec::decode(&publish, 64).map_err(from_error)?, 5)
                    .map_err(from_error)?,
                3,
            )
            .map_err(from_error)?,
            3,
        )
        .map_err(from_error)?;
        operations::oidb_form(app, r, (0x6d9, 4), publish, false, false).await?;
        Ok((
            json!({"file_id":negotiation.id,"busid":negotiation.bus,"uploaded":true,"published":true,"publication_random":random}),
            None,
        ))
    } else {
        let finalized = operations::oidb_form(
            app,
            r,
            (0xe37, 800),
            wire::finalize(&own_uid, &uid, &negotiation),
            true,
            false,
        )
        .await?;
        let extra = wire::private_extra(&staged.info, &negotiation, &own_uid, &uid, &finalized)
            .map_err(operations::business_error)?;
        progress::uploaded(&negotiation.id, "complete");
        if prepare_only {
            return Ok((
                meta,
                Some(core::message::OutgoingSegment::PrivateFile(extra)),
            ));
        }
        let request_id = Uuid::new_v4().to_string();
        let receipt = account
            .send_segments(
                core::message::Target::Private {
                    uid,
                    uin: Some(peer),
                },
                vec![core::message::OutgoingSegment::PrivateFile(extra)],
                request_id.clone(),
            )
            .await
            .map_err(request_error)?;
        if receipt.delivery != "server-accepted" {
            let mut e = failed(100, receipt.reason);
            e["delivery"] = receipt.delivery.into();
            return Err(e);
        }
        let parts = json!([{"type":"file","data":{"file":negotiation.id,"name":staged.info.name,"file_size":staged.info.size}}]);
        let sender = local_sender(&account, r.uin.parse::<u32>().map_err(|_| bad())?).await;
        let event = json!({"post_type":"message_sent","message_type":"private","sub_type":"friend","self_id":r.uin.parse::<u32>().map_err(|_|bad())?,"user_id":r.uin.parse::<u32>().map_err(|_|bad())?,"sender":sender,"target_id":peer,"time":receipt.time_seconds,"message_seq":receipt.message_sequence.as_deref().and_then(|s|s.parse::<u32>().ok()),"nt_sequence":receipt.message_sequence.as_deref().and_then(|s|s.parse::<u32>().ok()),"client_sequence":receipt.client_sequence,"message_random":receipt.random,"message":parts,"raw_message":format!("[CQ:file,file={}]",negotiation.id),"font":0});
        let saved = messages::insert(&root, &request_id, event, peer.into())
            .map_err(|e| {
                let mut e = from_error(e);
                e["delivery"] = "server-accepted".into();
                e
            })?
            .ok_or_else(accepted_index_conflict)?;
        Ok((
            json!({"file_id":negotiation.id,"message_id":saved["message_id"],"uploaded":true,"published":true}),
            None,
        ))
    }
}
fn accepted_index_conflict() -> Value {
    let mut error = failed(100, "MESSAGE_INDEX_CONFLICT");
    error["delivery"] = "server-accepted".into();
    error
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn receive_headers(socket: &mut tokio::net::TcpStream) {
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            request.push(socket.read_u8().await.unwrap());
            assert!(request.len() <= 8192);
        }
    }

    #[tokio::test]
    async fn indexed_file_staging_preserves_name_and_checks_identity_before_upload() {
        for mode in 0..4 {
            let root = tempfile::tempdir().unwrap();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/opaque", listener.local_addr().unwrap());
            let task = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                receive_headers(&mut socket).await;
                socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nabcdef",
                    )
                    .await
                    .unwrap();
            });
            let mut resource = core::media::Resource {
                id: "source-file".into(),
                kind: "file".into(),
                name: "original.txt".into(),
                size: 6,
                md5: hex::encode(md5::Md5::digest(b"abcdef")),
                sha1: hex::encode(sha1::Sha1::digest(b"abcdef")),
                index: vec![],
                info: vec![],
                group: Some(42),
                url,
                file: None,
                peer: None,
            };
            match mode {
                1 => resource.md5 = "00".repeat(16),
                2 => resource.sha1 = "00".repeat(20),
                3 => resource.size = 7,
                _ => (),
            }
            let result = match resources::Reader::from_resource(resource, None).await {
                Ok(reader) => stage_reader(root.path(), reader, "").await,
                Err(error) => Err(error),
            };
            if mode == 0 {
                let mut staged = result.unwrap_or_else(|e| panic!("{e}"));
                assert_eq!(staged.info.name, "original.txt");
                assert_eq!(staged.info.size, 6);
                assert_eq!(staged.info.md5, md5::Md5::digest(b"abcdef").to_vec());
                assert_eq!(staged.head_md5, staged.info.md5);
                let mut bytes = Vec::new();
                staged.file.read_to_end(&mut bytes).await.unwrap();
                assert_eq!(bytes, b"abcdef");
            } else {
                let error = result
                    .err()
                    .expect("changed bytes must not reach negotiation");
                assert!(
                    matches!(
                        error["wording"].as_str(),
                        Some("MEDIA_INTEGRITY_FAILED" | "MEDIA_HTTP_SIZE_MISMATCH")
                    ),
                    "{error}"
                );
            }
            task.await.unwrap();
            assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
        }
    }

    #[tokio::test]
    async fn cancelled_file_staging_removes_partial_bytes_without_retry() {
        let root = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/opaque", listener.local_addr().unwrap());
        let (release, wait) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            receive_headers(&mut socket).await;
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nETag: \"same\"\r\n\r\nabc")
                .await
                .unwrap();
            let _ = wait.await;
            assert!(
                tokio::time::timeout(Duration::from_millis(20), listener.accept())
                    .await
                    .is_err()
            );
        });
        let reader = resources::Reader::from_resource(
            core::media::Resource {
                id: "source-file".into(),
                kind: "file".into(),
                name: "original.txt".into(),
                size: 6,
                md5: String::new(),
                sha1: String::new(),
                index: vec![],
                info: vec![],
                group: Some(42),
                url,
                file: None,
                peer: None,
            },
            None,
        )
        .await
        .unwrap_or_else(|e| panic!("{e}"));
        assert!(
            tokio::time::timeout(
                Duration::from_millis(20),
                stage_reader(root.path(), reader, "")
            )
            .await
            .is_err()
        );
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
        release.send(()).unwrap();
        task.await.unwrap();
    }
    #[tokio::test]
    async fn ordered_mixed_deliveries_keep_each_id_and_stop_at_failure_or_cancellation() {
        for mode in 0..3 {
            let calls = std::cell::RefCell::new(Vec::new());
            let result = progress::run(
                Duration::from_secs(1),
                send_batches(
                    vec!["text", "file102", "image", "file104", "voice", "video"],
                    |kind| {
                        calls.borrow_mut().push(kind);
                        let id = calls.borrow().len() as i64;
                        async move {
                            if kind == "file104" && mode != 0 {
                                if mode == 2 {
                                    std::future::pending::<()>().await;
                                }
                                let mut error = failed(100, "SYNTHETIC_REJECTED");
                                error["delivery"] = "server-rejected".into();
                                return Err(error);
                            }
                            Ok(json!({"message_id":id}))
                        }
                    },
                    Duration::from_millis(10),
                ),
            )
            .await;
            if mode == 0 {
                let value = result.unwrap();
                assert_eq!(value["message_ids"], json!([1, 2, 3, 4, 5, 6]));
                assert_eq!(value["message_id"], 6);
            } else {
                let error = result.unwrap_err();
                assert_eq!(*calls.borrow(), ["text", "file102", "image", "file104"]);
                assert_eq!(error["completed_message_ids"], json!([1, 2, 3]));
                assert_eq!(error["failed_batch"], 3);
                assert_eq!(error["batch_delivery"], "partially-accepted");
                assert_eq!(
                    error["delivery"],
                    if mode == 1 {
                        "server-rejected"
                    } else {
                        "unknown"
                    }
                );
            }
        }
        let error = send_batches(
            vec![0],
            |_| async { Ok(json!({"delivery":"server-accepted"})) },
            Duration::from_secs(1),
        )
        .await
        .unwrap_err();
        assert_eq!(error["wording"], "MESSAGE_RECEIPT_ID_MISSING");
        assert_eq!(error["delivery"], "server-accepted");
        assert!(error.get("completed_message_ids").is_none());
    }
    #[test]
    fn preparation_failure_distinguishes_chat_and_upload_delivery() {
        let mut error = failed(100, "SYNTHETIC_UPLOAD_TIMEOUT");
        error["delivery"] = "unknown".into();
        let error = preparation_error(error, &["synthetic-resource".into()]);
        assert_eq!(error["delivery"], "not-sent");
        assert_eq!(error["upload_delivery"], "unknown");
        assert_eq!(error["upload_batch_delivery"], "partially-accepted");
        assert_eq!(error["uploaded_resources"], json!(["synthetic-resource"]));
        for bus in [102, 104] {
            let wire = wire::publish_file(42, "synthetic-resource", bus).unwrap();
            let f = core::codec::decode(&wire, 64).unwrap();
            let file = nested(&nested(&f, 5).unwrap(), 3).unwrap();
            assert_eq!(scalar(&file, 1).unwrap(), u64::from(bus));
        }
    }
    #[test]
    fn mixed_batches_preserve_segment_order_and_skip_empty_text_only() {
        let text = |s| json!({"type":"text","data":{"text":s}});
        let file = |s| json!({"type":"file","data":{"file":s}});
        let image = json!({"type":"image","data":{"file":"synthetic-image"}});
        let (batches, files) = mixed_batches(vec![
            text(""),
            file("a"),
            text(""),
            file("b"),
            text("first"),
            image.clone(),
            file("c"),
            text(" "),
        ])
        .unwrap();
        assert_eq!(files, vec![file("a"), file("b"), file("c")]);
        assert_eq!(
            batches,
            vec![
                MixedBatch::File,
                MixedBatch::File,
                MixedBatch::Ordinary(vec![text("first"), image]),
                MixedBatch::File,
                MixedBatch::Ordinary(vec![text(" ")]),
            ]
        );
        assert!(mixed_batches(vec![file("a"); 32]).is_ok());
        assert_eq!(
            mixed_batches(vec![file("a"); 33]).unwrap_err()["wording"],
            "FILE_COUNT_LIMIT"
        );
        // A missing text field is still passed to preflight validation.
        assert_eq!(
            mixed_batches(vec![json!({"type":"text"})]).unwrap().0.len(),
            1
        );
    }
    #[test]
    fn accepted_file_is_not_reported_as_unsent_on_index_conflict() {
        assert_eq!(accepted_index_conflict()["delivery"], "server-accepted");
    }
}
