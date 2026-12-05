//! Weiyun collector envelope. The pinned wrapper writes separate uint32 fields:
//! client version 0x5f5e164f, client type 0x610, platform 4, ticket type 27.
//! Authentication is the owner's domain ticket; framing is 20130329/0001.
use super::*;
use base64::Engine;
use tong_runtime::core::{
    codec::{self, Field, bytes as b, uint as u},
    message_actions::{nested, rows, scalar, text},
};
fn envelope(head: &[u8], body: &[u8]) -> Vec<u8> {
    [
        vec![0x20, 0x13, 3, 0x29, 0, 1],
        ((16 + head.len() + body.len()) as u32)
            .to_be_bytes()
            .to_vec(),
        (body.len() as u32).to_be_bytes().to_vec(),
        vec![0, 0],
        head.to_vec(),
        body.to_vec(),
    ]
    .concat()
}
fn response(
    data: &[u8],
    owner: u64,
    sequence: u64,
    operation: u32,
) -> core::Result<(String, Vec<Field>)> {
    core::check(
        data.len() > 16 && data[..6] == [0x20, 0x13, 3, 0x29, 0, 1],
        "COLLECTION_ENVELOPE",
    )?;
    let total = u32::from_be_bytes(data[6..10].try_into().unwrap()) as usize;
    let size = u32::from_be_bytes(data[10..14].try_into().unwrap()) as usize;
    core::check(
        total == data.len() && data[14..16] == [0, 0] && size > 0 && size < total - 16,
        "COLLECTION_ENVELOPE",
    )?;
    let head = codec::decode(&data[16..total - size], 128)?;
    core::check(
        codec::scalar(&head, 1)? == Some(owner)
            && codec::scalar(&head, 2)? == Some(sequence)
            && codec::scalar(&head, 3)? == Some(2)
            && codec::scalar(&head, 4)? == Some(operation.into()),
        "COLLECTION_RESPONSE_MISMATCH",
    )?;
    core::check(
        codec::scalar(&head, 101)?.is_some(),
        "COLLECTION_ACK_MISSING",
    )?;
    core::check(scalar(&head, 101)? == 0, "BUSINESS_REJECTED")?;
    Ok((
        text(&head, 102)?,
        nested(
            &nested(&codec::decode(&data[total - size..], 1024)?, 2)?,
            operation,
        )?,
    ))
}
// Scalar defaults below are protobuf defaults in the public collection contract.
// Required item identity, author and modifyTime are checked separately.
fn map(f: &[Field], spec: &[(u32, &str, u8)]) -> core::Result<Value> {
    let mut out = serde_json::Map::new();
    for &(tag, name, kind) in spec {
        let value = match kind {
            0 => text(f, tag)?.into(),
            1 => scalar(f, tag)?.into(),
            2 => scalar(f, tag)?.to_string().into(),
            3 => (scalar(f, tag)? != 0).into(),
            4 => base64::engine::general_purpose::STANDARD
                .encode(codec::blob(f, tag)?.unwrap_or_default())
                .into(),
            5 => {
                let field = f.iter().find(|f| f.number == tag);
                let n = match field {
                    None => 0.0,
                    Some(Field {
                        value: codec::Value::Fixed64(raw),
                        ..
                    }) => f64::from_le_bytes(*raw),
                    _ => {
                        return Err(Error {
                            code: "COLLECTION_FORMAT",
                        });
                    }
                };
                core::check(n.is_finite(), "COLLECTION_FORMAT")?;
                json!(n)
            }
            100.. => rows(f, tag)?
                .iter()
                .map(|row| map(row, schema(kind - 100)))
                .collect::<core::Result<Vec<_>>>()?
                .into(),
            _ => match codec::blob(f, tag)? {
                None => Value::Null,
                Some(bytes) => map(&codec::decode(bytes, 2048)?, schema(kind))?,
            },
        };
        out.insert(name.into(), value);
    }
    Ok(out.into())
}
fn schema(kind: u8) -> &'static [(u32, &'static str, u8)] {
    match kind {
        10 => &[
            (1, "type", 1),
            (2, "numId", 2),
            (3, "strId", 0),
            (4, "groupId", 2),
            (5, "groupName", 0),
            (6, "uid", 0),
        ],
        11 => &[
            (1, "url", 0),
            (2, "field2", 4),
            (3, "field3", 4),
            (4, "field4", 0),
            (5, "field5", 0),
            (6, "field6", 1),
            (7, "field7", 1),
            (8, "field8", 1),
            (9, "field9", 1),
            (10, "author", 10),
            (11, "field11", 0),
        ],
        12 => &[
            (1, "field1", 1),
            (2, "field2", 2),
            (3, "field3", 1),
            (4, "field4", 0),
            (5, "field5", 0),
            (6, "field6", 2),
            (7, "field7", 4),
            (8, "field8", 4),
            (9, "field9", 1),
            (10, "field10", 0),
        ],
        13 => &[(1, "text", 0), (2, "truncated", 3)],
        14 => &[
            (1, "title", 0),
            (2, "subTitle", 0),
            (3, "brief", 0),
            (4, "picList", 111),
            (5, "contentType", 1),
            (6, "originalUri", 0),
            (7, "publisher", 0),
            (8, "richMediaVersion", 1),
        ],
        15 => &[(1, "picList", 111), (2, "field2", 0)],
        16 => &[(1, "field1", 1), (2, "field2", 0), (3, "field3", 0)],
        17 => &[
            (1, "field1", 0),
            (2, "field2", 1),
            (3, "field3", 1),
            (10, "field10", 1),
            (20, "field20", 1),
            (21, "picture", 11),
            (30, "field30", 1),
            (31, "file", 12),
        ],
        18 => &[(1, "first", 12), (2, "second", 12)],
        19 => &[
            (1, "name", 0),
            (2, "latitude", 5),
            (3, "longitude", 5),
            (4, "altitude", 5),
            (5, "field5", 0),
            (6, "field6", 0),
        ],
        20 => &[
            (1, "url", 0),
            (2, "title", 0),
            (3, "publisher", 0),
            (4, "brief", 0),
            (5, "picList", 111),
            (6, "contentType", 1),
            (7, "field7", 0),
        ],
        21 => &[
            (1, "textSummary", 13),
            (2, "linkSummary", 20),
            (3, "gallerySummary", 15),
            (4, "audioSummary", 16),
            (5, "videoSummary", 17),
            (6, "fileSummary", 18),
            (7, "locationSummary", 19),
            (8, "richMediaSummary", 14),
        ],
        22 => &[
            (1, "cid", 0),
            (2, "type", 1),
            (3, "status", 1),
            (4, "author", 10),
            (5, "bid", 1),
            (8, "category", 1),
            (9, "createTime", 2),
            (10, "collectTime", 2),
            (11, "modifyTime", 2),
            (12, "sequence", 2),
            (18, "shareUrl", 0),
            (20, "customGroupId", 1),
            (21, "securityBeat", 3),
            (15, "summary", 21),
        ],
        _ => unreachable!(),
    }
}
async fn fetch(app: &App, r: &Record, p: &Value) -> Result<Value, Value> {
    let count = number(p, "count", Some(50))?;
    let category = number(p, "category", Some(0))?;
    if !(1..=500).contains(&count) || !(0..=u32::MAX as i64).contains(&category) {
        return Err(bad());
    }
    let owner = r.uin.parse::<u64>().map_err(|_| bad())?;
    let scope = json!({"category":category});
    let resumed = pagination::read(r, "get_collection_list", &scope, p)?;
    let mut cursor = u64::MAX;
    let mut skip = std::collections::HashSet::<String>::new();
    if let Some(position) = resumed {
        cursor = position["timestamp"]
            .as_str()
            .and_then(|s| s.parse().ok())
            .filter(|n| *n > 0)
            .ok_or_else(bad)?;
        let ids = position["skip"]
            .as_array()
            .filter(|a| a.len() <= 500)
            .ok_or_else(bad)?;
        for id in ids {
            skip.insert(
                id.as_str()
                    .filter(|s| !s.is_empty() && s.len() <= 1024)
                    .ok_or_else(bad)?
                    .to_owned(),
            );
        }
    }
    let account = app
        .manager
        .as_ref()
        .unwrap()
        .account(Some(r.id))
        .await
        .map_err(from_error)?;
    let web = web::Session::new(account, &r.uin, "weiyun.com")
        .await
        .map_err(request_error)?;
    let ticket = web.domain_ticket().await.map_err(request_error)?;
    let headers = [
        (
            "Cookie",
            format!("uin={};vt=27;vi={};appid=5004", r.uin, ticket.as_str()),
        ),
        ("Range", "bytes=0-".into()),
    ];
    let mut seen = std::collections::HashSet::new();
    let mut matched = Vec::new();
    let mut has_more = true;
    let mut err_msg = String::new();
    let mut continuation = Value::Null;
    for sequence in 1..=100 {
        let head = [
            u(1, owner),
            u(2, sequence),
            u(3, 1),
            u(4, 20000),
            u(5, 0x5f5e164f),
            u(6, 0x610),
            u(7, 4),
            u(10, 27),
            b(11, ticket.as_str()),
            u(14, 8),
            u(15, 9),
        ]
        .concat();
        let body = b(
            1,
            b(
                20000,
                [
                    u(1, 0),
                    u(2, 0),
                    u(3, 0),
                    u(4, cursor),
                    u(5, 2),
                    u(6, 0),
                    u(7, 50),
                    u(8, 1),
                    u(9, 0),
                ]
                .concat(),
            ),
        );
        let bytes = web
            .request_binary(
                reqwest::Method::POST,
                "https://collector.weiyun.com/collector.fcg",
                Some(envelope(&head, &body)),
                "application/octet-stream",
                &headers,
                16 * 1024 * 1024,
            )
            .await
            .map_err(request_error)?;
        let (message, page) =
            response(&bytes, owner, sequence, 20000).map_err(operations::business_error)?;
        err_msg = message;
        has_more = scalar(&page, 3).map_err(operations::business_error)? == 0;
        let mut next = u64::MAX;
        let page_rows = rows(&page, 1).map_err(operations::business_error)?;
        let mut boundary = Vec::new();
        for (index, row) in page_rows.iter().enumerate() {
            let id = text(row, 1).map_err(operations::business_error)?;
            let time = scalar(row, 11).map_err(operations::business_error)?;
            if id.is_empty()
                || time == 0
                || codec::blob(row, 4)
                    .map_err(operations::business_error)?
                    .is_none()
            {
                return Err(failed(100, "COLLECTION_ITEM_INCOMPLETE"));
            }
            if time < next {
                boundary.clear();
                next = time;
            }
            if time == next {
                boundary.push(id.clone());
            }
            if !skip.insert(id.clone()) || !seen.insert(id) {
                continue;
            }
            if category == 0
                || scalar(row, 8).map_err(operations::business_error)? == category as u64
            {
                let mut value = map(row, schema(22)).map_err(operations::business_error)?;
                if value["summary"].is_null() {
                    value["summary"] = map(&[], schema(21)).map_err(operations::business_error)?;
                }
                matched.push(value);
            }
            if matched.len() == count as usize {
                has_more = has_more || index + 1 < page_rows.len();
                if has_more {
                    // Revisit this page, skipping exactly its already consumed IDs.
                    // This preserves rows sharing the same modifyTime at a page cut.
                    let mut ids: Vec<_> = skip.iter().cloned().collect();
                    ids.sort();
                    continuation = pagination::next(
                        r,
                        "get_collection_list",
                        scope.clone(),
                        json!({"timestamp":cursor.to_string(),"skip":ids}),
                    );
                }
                break;
            }
        }
        if matched.len() == count as usize || !has_more {
            break;
        }
        if next >= cursor {
            return Err(failed(100, "COLLECTION_CURSOR_STALLED"));
        }
        cursor = next;
        skip = boundary.into_iter().collect();
        if sequence == 100 {
            let mut ids: Vec<_> = skip.iter().cloned().collect();
            ids.sort();
            continuation = pagination::next(
                r,
                "get_collection_list",
                scope.clone(),
                json!({"timestamp":cursor.to_string(),"skip":ids}),
            );
        }
    }
    let bottom = matched
        .iter()
        .filter_map(|v| v["modifyTime"].as_str()?.parse::<u64>().ok())
        .min()
        .unwrap_or(0);
    Ok(
        json!({"errCode":0,"errMsg":err_msg,"collectionSearchList":{"collectionItemList":matched,"hasMore":has_more,"bottomTimeStamp":bottom.to_string(),"next_cursor":continuation}}),
    )
}
/// The reference action has no working input contract. This explicit local
/// extension uses the pinned wrapper's collector operations 20004/20008.
/// Its author is always the current owner; callers cannot impersonate an author.
fn create_payload(
    p: &Value,
    owner: u64,
    uid: &str,
    now: u64,
) -> Result<(u32, String, Vec<u8>), Value> {
    let kind = operations::string(p, "type", Some("link"))?;
    if !matches!(kind, "link" | "location")
        || p.get("author").is_some()
        || p.get("user_id").is_some()
    {
        return Err(bad());
    }
    let (operation, summary) = if kind == "link" {
        let url = operations::string(p, "url", None)?;
        let parsed = reqwest::Url::parse(url).map_err(|_| bad())?;
        if url.len() > 8192
            || !matches!(parsed.scheme(), "https" | "http")
            || parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
        {
            return Err(bad());
        }
        let title = operations::string(p, "title", None)?;
        let brief = operations::string(p, "brief", Some(""))?;
        let publisher = operations::string(p, "publisher", Some(""))?;
        if title.trim().is_empty()
            || title.len() > 4096
            || brief.len() > 16384
            || publisher.len() > 1024
        {
            return Err(bad());
        }
        (
            20004,
            [
                b(1, url),
                b(2, title),
                b(3, publisher),
                b(4, brief),
                u(6, 0),
                b(7, ""),
            ]
            .concat(),
        )
    } else {
        let name = operations::string(p, "name", None)?;
        let address = operations::string(p, "address", Some(""))?;
        let note = operations::string(p, "note", Some(""))?;
        let latitude = p["latitude"].as_f64().ok_or_else(bad)?;
        let longitude = p["longitude"].as_f64().ok_or_else(bad)?;
        let altitude = p
            .get("altitude")
            .map_or(Some(0.0), Value::as_f64)
            .ok_or_else(bad)?;
        if name.trim().is_empty()
            || name.len() > 4096
            || address.len() > 8192
            || note.len() > 16384
            || !(-90.0..=90.0).contains(&latitude)
            || !(-180.0..=180.0).contains(&longitude)
            || !altitude.is_finite()
        {
            return Err(bad());
        }
        let double = |tag: u64, value: f64| {
            [codec::varint((tag << 3) | 1), value.to_le_bytes().to_vec()].concat()
        };
        (
            20008,
            [
                b(1, name),
                double(2, latitude),
                double(3, longitude),
                double(4, altitude),
                b(5, address),
                b(6, note),
            ]
            .concat(),
        )
    };
    let group = number(p, "custom_group_id", Some(0))?;
    if !(0..=u32::MAX as i64).contains(&group) {
        return Err(bad());
    }
    if owner == 0 || owner > u32::MAX.into() || !uid.starts_with("u_") || now == 0 {
        return Err(bad());
    }
    // EncodeCollectionCommonInfo: bid, category, author, createTime,
    // sequence, bizkey, appId, customGroupId. Times/sequences are uint64 ms.
    let common = [
        u(1, 1),
        u(2, 1),
        b(3, [u(1, 1), u(2, owner), b(6, uid)].concat()),
        u(4, now),
        u(5, now),
        b(6, ""),
        u(9, 0),
        u(10, group as u64),
    ]
    .concat();
    let mut content = [b(1, common), b(2, summary)].concat();
    if kind == "location" {
        content.extend(b(3, []));
    }
    let body = b(1, b(operation, content));
    Ok((operation, kind.to_owned(), body))
}
fn create_receipt(raw: &[u8], owner: u64, operation: u32, kind: &str) -> Result<Value, Value> {
    let (message, fields) =
        response(raw, owner, 1, operation).map_err(operations::business_error)?;
    let cid = text(&fields, 1).map_err(operations::business_error)?;
    let sequence = scalar(&fields, 2).map_err(operations::business_error)?;
    if cid.is_empty() || cid.len() > 1024 || sequence == 0 {
        return Err(operations::business_error(Error {
            code: "COLLECTION_CREATE_RECEIPT_MISSING",
        }));
    }
    Ok(json!({"errCode":0,"errMsg":message,"cid":cid,"sequence":sequence.to_string(),"type":kind}))
}
async fn create_exchange<F, Fut>(
    owner: u64,
    operation: u32,
    kind: &str,
    body: Vec<u8>,
    send: F,
) -> Result<Value, Value>
where
    F: FnOnce(Vec<u8>) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<u8>, Value>>,
{
    progress::checkpoint(json!({}));
    let raw = send(body).await?;
    create_receipt(&raw, owner, operation, kind)
}
async fn create(
    app: &App,
    r: &Record,
    p: &Value,
    started: &std::sync::atomic::AtomicBool,
) -> Result<Value, Value> {
    let owner = r.uin.parse::<u64>().map_err(|_| bad())?;
    // Preflight the entire input before acquiring credentials or creating remote state.
    create_payload(p, owner, "u_preflight", 1)?;
    let uid = operations::uid(app, r, owner as u32).await?;
    let now = core::clock_micros().map_err(from_error)? / 1000;
    let (operation, kind, body) = create_payload(p, owner, &uid, now)?;
    let account = app
        .manager
        .as_ref()
        .unwrap()
        .account(Some(r.id))
        .await
        .map_err(from_error)?;
    let web = web::Session::new(account, &r.uin, "weiyun.com")
        .await
        .map_err(request_error)?;
    let ticket = web.domain_ticket().await.map_err(request_error)?;
    let head = [
        u(1, owner),
        u(2, 1),
        u(3, 1),
        u(4, operation.into()),
        u(5, 0x5f5e164f),
        u(6, 0x610),
        u(7, 4),
        u(10, 27),
        b(11, ticket.as_str()),
        u(14, 8),
        u(15, 9),
    ]
    .concat();
    started.store(true, std::sync::atomic::Ordering::SeqCst);
    create_exchange(owner, operation, &kind, body, |body| async move {
        web.request_binary(
            reqwest::Method::POST,
            "https://collector.weiyun.com/collector.fcg",
            Some(envelope(&head, &body)),
            "application/octet-stream",
            &[
                (
                    "Cookie",
                    format!("uin={};vt=27;vi={};appid=5004", r.uin, ticket.as_str()),
                ),
                ("Range", "bytes=0-".into()),
            ],
            1024 * 1024,
        )
        .await
        .map_err(request_error)
    })
    .await
}
pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    let started = std::sync::atomic::AtomicBool::new(false);
    tokio::time::timeout(Duration::from_secs(60), async {
        if name == "create_collection" {
            create(app, r, p, &started).await
        } else {
            fetch(app, r, p).await
        }
    })
    .await
    .map_err(|_| operation_timeout(started.load(std::sync::atomic::Ordering::SeqCst)))?
}

fn operation_timeout(started: bool) -> Value {
    let mut error = failed(100, "COLLECTION_OPERATION_TIMEOUT");
    error["delivery"] = if started { "unknown" } else { "not-sent" }.into();
    error
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn link_and_location_create_preserve_owner_payload_receipts_and_unknown_outcomes() {
        for (owner, p, operation) in [
            (
                42,
                json!({"url":"https://example.invalid/a?b=1","title":"link","brief":"brief","custom_group_id":7}),
                20004,
            ),
            (
                43,
                json!({"type":"location","name":"place","latitude":-12.5,"longitude":123.25,"altitude":-3.0,"address":"address","note":"note"}),
                20008,
            ),
        ] {
            for mode in [
                "ok",
                "rejected",
                "wrong-owner",
                "missing",
                "transport",
                "cancel",
            ] {
                let uid = format!("u_{owner}");
                let (op, kind, body) = create_payload(&p, owner, &uid, 123456789).unwrap();
                assert_eq!(op, operation);
                let fields = codec::decode(&body, 128).unwrap();
                let content = nested(&nested(&fields, 1).unwrap(), operation).unwrap();
                let common = nested(&content, 1).unwrap();
                let author = nested(&common, 3).unwrap();
                assert_eq!(scalar(&author, 2).unwrap(), owner);
                assert_eq!(text(&author, 6).unwrap(), uid);
                assert_eq!(scalar(&common, 4).unwrap(), 123456789);
                assert_eq!(scalar(&common, 5).unwrap(), 123456789);
                let summary = nested(&content, 2).unwrap();
                if operation == 20004 {
                    assert_eq!(text(&summary, 1).unwrap(), p["url"].as_str().unwrap());
                    assert_eq!(text(&summary, 2).unwrap(), "link");
                    assert_eq!(scalar(&common, 10).unwrap(), 7);
                } else {
                    for (tag, n) in [(2, -12.5), (3, 123.25), (4, -3.0)] {
                        let f = summary.iter().find(|f| f.number == tag).unwrap();
                        let codec::Value::Fixed64(raw) = f.value else {
                            panic!()
                        };
                        assert_eq!(f64::from_le_bytes(raw), n);
                    }
                    assert_eq!(codec::blob(&content, 3).unwrap(), Some(&[][..]));
                }
                let calls = std::cell::Cell::new(0);
                let result = progress::run(
                    Duration::from_millis(10),
                    create_exchange(owner, operation, &kind, body, |_| {
                        calls.set(calls.get() + 1);
                        async move {
                            if mode == "cancel" {
                                return std::future::pending().await;
                            }
                            if mode == "transport" {
                                return Err(operations::business_error(Error {
                                    code: "SYNTHETIC_IO",
                                }));
                            }
                            let head = [
                                u(
                                    1,
                                    if mode == "wrong-owner" {
                                        owner + 1
                                    } else {
                                        owner
                                    },
                                ),
                                u(2, 1),
                                u(3, 2),
                                u(4, operation.into()),
                                u(101, if mode == "rejected" { 9 } else { 0 }),
                            ]
                            .concat();
                            let result = if mode == "missing" {
                                vec![]
                            } else {
                                [b(1, "synthetic-cid"), u(2, u64::MAX)].concat()
                            };
                            Ok(envelope(&head, &b(2, b(operation, result))))
                        }
                    }),
                )
                .await;
                assert_eq!(calls.get(), 1, "unknown results must not retry");
                if mode == "ok" {
                    let value = result.unwrap();
                    assert_eq!(value["cid"], "synthetic-cid");
                    assert_eq!(value["sequence"], u64::MAX.to_string());
                    assert_eq!(value["type"], kind);
                } else {
                    assert_eq!(
                        result.unwrap_err()["delivery"],
                        if mode == "rejected" {
                            "server-rejected"
                        } else {
                            "unknown"
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn create_timeout_and_missing_receipt_do_not_claim_not_sent() {
        assert_eq!(operation_timeout(false)["delivery"], "not-sent");
        assert_eq!(operation_timeout(true)["delivery"], "unknown");
        assert_eq!(
            operations::business_error(Error {
                code: "COLLECTION_CREATE_RECEIPT_MISSING"
            })["delivery"],
            "unknown"
        );
    }

    #[test]
    fn response_requires_matching_owner_operation_and_ack() {
        let header =
            |owner, code| [u(1, owner), u(2, 1), u(3, 2), u(4, 20004), u(101, code)].concat();
        let body = b(
            2,
            b(20004, [b(1, "synthetic-cid"), u(2, u64::MAX)].concat()),
        );
        let good = envelope(&header(42, 0), &body);
        let (_, fields) = response(&good, 42, 1, 20004).unwrap();
        assert_eq!(scalar(&fields, 2).unwrap(), u64::MAX);
        assert_eq!(
            response(&good, 43, 1, 20004).unwrap_err().code,
            "COLLECTION_RESPONSE_MISMATCH"
        );
        assert_eq!(
            response(&envelope(&header(42, 7), &body), 42, 1, 20004)
                .unwrap_err()
                .code,
            "BUSINESS_REJECTED"
        );
        assert!(response(&[], 42, 1, 20004).is_err());
    }
}
