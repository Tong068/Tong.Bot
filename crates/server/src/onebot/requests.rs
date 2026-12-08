use super::*;
mod resolution;
use operations::{business_error, oidb_form, string};
use tong_runtime::core::{
    codec::{self, bytes, uint},
    message_actions::{nested, rows, scalar, text},
};
#[derive(Clone)]
struct Request {
    seq: u64,
    group: u32,
    typ: u64,
    state: u64,
    filtered: bool,
    trans: Vec<u8>,
    target: String,
    invitor: String,
    view: Value,
}
struct RequestPage {
    items: Vec<Request>,
    next_cursor: Value,
}
fn page_limit(items: &[Request], cursor: InboxCursor) -> Value {
    let mut error = failed(100, "REQUEST_PAGE_LIMIT");
    error["next_cursor"] = cursor_value(cursor);
    error["data"] = json!({"items":items.iter().map(|q| &q.view).collect::<Vec<_>>(),"next_cursor":error["next_cursor"]});
    error
}
#[derive(Clone, Copy)]
struct RequestFilter {
    group: Option<u32>,
    only_pending: bool,
}
impl RequestFilter {
    fn includes(self, request: &Request) -> bool {
        self.group.is_none_or(|group| group == request.group)
            && (!self.only_pending || request.state == 1)
    }
}
type InboxCursor = (Option<u64>, Option<u64>);
fn cursor_value((normal, filtered): InboxCursor) -> Value {
    json!({"normal":normal.map(|n| n.to_string()),"filtered":filtered.map(|n| n.to_string())})
}
fn cursor_part(p: &Value, key: &str) -> Result<Option<u64>, Value> {
    match p.get("cursor").and_then(|v| v.get(key)) {
        None => Ok(Some(0)),
        Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .or_else(|| v.as_str()?.parse().ok())
            .map(Some)
            .ok_or_else(bad),
    }
}
fn starts(p: &Value) -> Result<InboxCursor, Value> {
    if let Some(cursor) = p.get("cursor")
        && (!cursor.is_object()
            || cursor
                .as_object()
                .unwrap()
                .keys()
                .any(|key| !matches!(key.as_str(), "normal" | "filtered")))
    {
        return Err(bad());
    }
    Ok((cursor_part(p, "normal")?, cursor_part(p, "filtered")?))
}
fn query_cursor(
    p: &Value,
    owner: &str,
    filtered: bool,
) -> Result<(InboxCursor, Option<String>, String), Value> {
    use sha2::Digest;
    let group = p.get("group_id").map(|_| id(p, "group_id")).transpose()?;
    let pending = boolean(p, "only_pending", false)?;
    let scope = hex::encode(sha2::Sha256::digest(
        json!([owner, filtered, group, pending])
            .to_string()
            .as_bytes(),
    ));
    let mut params = p.clone();
    let mut cards = None;
    if let Some(cursor) = params.get_mut("cursor") {
        let object = cursor.as_object_mut().ok_or_else(bad)?;
        if let Some(value) = object.remove("scope")
            && value != scope
        {
            return Err(failed(1400, "REQUEST_CURSOR_SCOPE_MISMATCH"));
        }
        if let Some(value) = object.remove("cards") {
            cards = Some(match value {
                Value::Null => None,
                Value::String(s) if s.len() <= 512 => Some(s),
                _ => return Err(bad()),
            });
        }
    }
    let inbox = starts(&params)?;
    let cards = if filtered {
        None
    } else {
        cards.unwrap_or_else(|| (inbox == (Some(0), Some(0))).then(String::new))
    };
    Ok((inbox, cards, scope))
}
fn invitation_page(
    mut cards: Vec<Value>,
    after: Option<&str>,
    count: usize,
) -> (Vec<Value>, Option<String>) {
    let Some(after) = after else {
        return (vec![], None);
    };
    cards.sort_by(|a, b| a["flag"].as_str().cmp(&b["flag"].as_str()));
    cards.retain(|v| v["flag"].as_str().is_some_and(|flag| flag > after));
    let more = cards.len() > count;
    cards.truncate(count);
    let next = if more {
        cards
            .last()
            .and_then(|v| v["flag"].as_str())
            .map(str::to_owned)
    } else {
        None
    };
    (cards, next)
}
impl Request {
    fn subtype(&self) -> &str {
        if self.typ == 1 { "add" } else { "invite" }
    }
    fn flag(&self) -> String {
        format!(
            "slreq:1:{}:{}:{}:{}",
            self.seq,
            self.group,
            self.typ,
            u8::from(self.filtered)
        )
    }
}
fn parse_page(f: &[codec::Field], asked: u64, filtered: bool) -> core::Result<Vec<Request>> {
    let mut out = Vec::new();
    let rows = rows(f, 1)?;
    core::check(rows.len() <= asked as usize, "REQUEST_LIST_LIMIT")?;
    for f in rows {
        let typ = scalar(&f, 2)?;
        if !matches!(typ, 1 | 2 | 22) {
            continue;
        }
        let group = nested(&f, 4)?;
        let group_id = scalar(&group, 1)?;
        let seq = scalar(&f, 1)?;
        core::check(
            group_id > 0 && group_id <= u32::MAX.into() && seq > 0,
            "REQUEST_ID_INVALID",
        )?;
        let mut view = json!({"group_id":group_id,"group_name":text(&group,2)?,"request_id":seq,"message":text(&f,10)?,"checked":scalar(&f,3)?!=1});
        if seq > 9_007_199_254_740_991 {
            view["request_id"] = seq.to_string().into();
        }
        let mut uids = Vec::new();
        for (name, tag) in [("target", 5), ("invitor", 6), ("operator", 7)] {
            let person = codec::blob(&f, tag)?
                .map(|b| codec::decode(b, 64))
                .transpose()?
                .unwrap_or_default();
            let (uin, uid) = match codec::unique(&person, 1)? {
                Some(codec::Value::UInt(u)) => (*u, String::new()),
                Some(codec::Value::Bytes(b)) => {
                    let value = String::from_utf8(b.clone()).map_err(|_| Error {
                        code: "BUSINESS_UTF8",
                    })?;
                    if !value.is_empty() && value.bytes().all(|c| c.is_ascii_digit()) {
                        (
                            value.parse::<u64>().map_err(|_| Error {
                                code: "REQUEST_ID_INVALID",
                            })?,
                            String::new(),
                        )
                    } else {
                        (0, value)
                    }
                }
                None => (0, String::new()),
                _ => {
                    return Err(Error {
                        code: "BUSINESS_FORMAT",
                    });
                }
            };
            core::check(uin <= u32::MAX.into(), "REQUEST_ID_INVALID")?;
            view[format!("{name}_uin")] = uin.into();
            if !uid.is_empty() {
                view[format!("{name}_uid")] = uid.clone().into();
            }
            view[format!("{name}_nick")] = text(&person, 2)?.into();
            view[format!("{name}_status")] = if uin > 0 { "known" } else { "unknown" }.into();
            uids.push(uid);
        }
        let actor = if typ == 2 { "invitor" } else { "target" };
        view["requester_uin"] = view[format!("{actor}_uin")].clone();
        view["requester_nick"] = view[format!("{actor}_nick")].clone();
        let mut req = Request {
            seq,
            group: group_id as u32,
            typ,
            state: scalar(&f, 3)?,
            filtered,
            trans: codec::blob(&f, 14)?.unwrap_or_default().to_vec(),
            target: uids[0].clone(),
            invitor: uids[1].clone(),
            view,
        };
        req.view["flag"] = req.flag().into();
        out.push(req);
    }
    Ok(out)
}
fn read_checkpoint(items: &[Request], cursor: InboxCursor) -> Value {
    let cursor = cursor_value(cursor);
    json!({"data":{"items":items.iter().map(|q| &q.view).collect::<Vec<_>>(),
        "next_cursor":cursor,"partial":true},"next_cursor":cursor})
}
async fn scan<F, Fut, E, Enriched>(
    count: u64,
    filtered_only: bool,
    starts: InboxCursor,
    filter: Option<RequestFilter>,
    mut fetch: F,
    mut enrich: E,
    mut checkpoint: impl FnMut(Value),
) -> Result<RequestPage, Value>
where
    F: FnMut(bool, u64, u64) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<codec::Field>, Value>>,
    E: FnMut(Vec<Request>) -> Enriched,
    Enriched: std::future::Future<Output = Vec<Request>>,
{
    let started = std::time::Instant::now();
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut next_starts = starts;
    checkpoint(read_checkpoint(&out, next_starts));
    let result = async {
        for filtered in [false, true] {
            if filtered_only && !filtered {
                continue;
            }
            let Some(mut cursor) = (if filtered { starts.1 } else { starts.0 }) else {
                continue;
            };
            let mut cursors = std::collections::HashSet::from([cursor]);
            let mut pages = 0;
            let begin = out.len();
            loop {
                pages += 1;
                if pages > 100 || started.elapsed() > Duration::from_secs(60) {
                    return Err(page_limit(&out, next_starts));
                }
                let asked = (count - (out.len() - begin) as u64).min(100);
                let fields = fetch(filtered, cursor, asked).await?;
                let mut page = parse_page(&fields, asked, filtered).map_err(business_error)?;
                let end = codec::scalar(&fields, 4).map_err(business_error)?;
                if end.is_some_and(|v| v > 1) {
                    return Err(failed(100, "REQUEST_END_INVALID"));
                }
                let next = codec::scalar(&fields, 2)
                    .map_err(business_error)?
                    .unwrap_or(0);
                if end == Some(0) && next == 0 {
                    return Err(failed(100, "REQUEST_CURSOR_STALLED"));
                }
                let next = if end == Some(1) { 0 } else { next };
                if next != 0 && !cursors.insert(next) {
                    return Err(failed(100, "REQUEST_CURSOR_STALLED"));
                }
                let mut page_flags = std::collections::HashSet::new();
                for req in &page {
                    if seen.contains(&req.flag()) || !page_flags.insert(req.flag()) {
                        return Err(failed(100, "REQUEST_DUPLICATE"));
                    }
                }
                seen.extend(page_flags);
                page.retain(|req| filter.is_none_or(|filter| filter.includes(req)));
                for req in &mut page {
                    req.view["filtered"] = filtered.into();
                }
                if filtered {
                    next_starts.1 = (next != 0).then_some(next);
                } else {
                    next_starts.0 = (next != 0).then_some(next);
                }
                // Publish valid identities before optional UID enrichment; cancellation
                // can retain unknown UINs without losing the already received page.
                let offset = out.len();
                out.extend(page.iter().cloned());
                checkpoint(read_checkpoint(&out, next_starts));
                out.splice(offset.., enrich(page).await);
                checkpoint(read_checkpoint(&out, next_starts));
                if next == 0 || (out.len() - begin) as u64 >= count {
                    if count == 10000 && next != 0 {
                        return Err(page_limit(&out, next_starts));
                    }
                    break;
                }
                cursor = next;
            }
        }
        Ok(())
    }
    .await;
    result.map_err(|error| progress::preserve(error, &read_checkpoint(&out, next_starts)))?;
    Ok(RequestPage {
        items: out,
        next_cursor: cursor_value(next_starts),
    })
}
// Wire operation fields remain explicit at this protocol boundary.
#[allow(clippy::too_many_arguments)]
async fn list(
    app: &App,
    r: &Record,
    count: u64,
    uin_form: bool,
    filtered_only: bool,
    starts: InboxCursor,
    filter: Option<RequestFilter>,
    scope: Option<(&str, Option<&str>)>,
) -> Result<RequestPage, Value> {
    if starts.1.is_none() && (filtered_only || starts.0.is_none()) {
        return Ok(RequestPage {
            items: vec![],
            next_cursor: cursor_value((None, None)),
        });
    }
    let account = app
        .manager
        .as_ref()
        .unwrap()
        .account(Some(r.id))
        .await
        .map_err(from_error)?;
    let generation = account.status().await.generation;
    scan(
        count,
        filtered_only,
        starts,
        filter,
        |filtered, cursor, asked| {
            let account = &account;
            async move {
                if account.status().await.generation != generation {
                    return Err(failed(100, "REQUEST_CONNECTION_CHANGED"));
                }
                oidb_form(
                    app,
                    r,
                    (0x10c0, if filtered { 2 } else { 1 }),
                    [uint(1, asked), uint(2, cursor)].concat(),
                    true,
                    uin_form,
                )
                .await
            }
        },
        |mut page| async move {
            let uids = page
                .iter()
                .flat_map(|req| {
                    ["target", "invitor", "operator"]
                        .into_iter()
                        .filter_map(|name| {
                            (req.view[format!("{name}_uin")] == 0)
                                .then(|| {
                                    req.view[format!("{name}_uid")].as_str().map(str::to_owned)
                                })
                                .flatten()
                        })
                })
                .collect();
            let resolved =
                profile_like::resolve_users(uids, Duration::from_secs(15), |uid| async move {
                    operations::uin(app, r, &uid).await
                })
                .await;
            for req in &mut page {
                for name in ["target", "invitor", "operator"] {
                    if req.view[format!("{name}_uin")] != 0 {
                        continue;
                    }
                    if let Some(uid) = req.view[format!("{name}_uid")].as_str() {
                        match resolved.get(uid) {
                            Some(Ok(uin)) => {
                                req.view[format!("{name}_uin")] = (*uin).into();
                                req.view[format!("{name}_status")] = "known".into();
                            }
                            result => {
                                req.view[format!("{name}_resolution_error")] = result
                                    .and_then(|v| v.as_ref().err())
                                    .map_or(json!("REQUEST_UID_RESOLUTION_TIMEOUT"), |e| {
                                        e["wording"].clone()
                                    });
                            }
                        }
                    }
                }
                let actor = if req.typ == 2 { "invitor" } else { "target" };
                req.view["requester_uin"] = req.view[format!("{actor}_uin")].clone();
            }
            page
        },
        |fields| {
            if let Some((scope, cards)) = scope {
                progress::checkpoint(scoped_error(fields, scope, cards));
            }
        },
    )
    .await
}

async fn approve_once(
    app: &App,
    r: &Record,
    request: &Request,
    approve: bool,
    reason: &str,
) -> Result<Value, Value> {
    let manager = app.manager.as_ref().unwrap();
    let account = manager.account(Some(r.id)).await.map_err(from_error)?;
    if !account.status().await.online {
        let mut e = failed(100, "ACCOUNT_OFFLINE");
        e["delivery"] = "not-sent".into();
        return Err(e);
    }
    approve_resolved(
        &manager.root_for(r),
        request,
        approve,
        reason,
        |method, body| async move {
            let response = account
                .request(format!("OidbSvcTrpcTcp.0x10c8_{method}"), body)
                .await
                .map_err(request_error)?;
            Ok(response.body)
        },
    )
    .await
}
async fn approve_resolved<F, Fut>(
    root: &std::path::Path,
    request: &Request,
    approve: bool,
    reason: &str,
    send: F,
) -> Result<Value, Value>
where
    F: FnOnce(u32, Vec<u8>) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<u8>, Value>>,
{
    let method = if request.filtered { 2 } else { 1 };
    let mut info = [
        uint(1, request.seq),
        uint(2, request.typ),
        uint(3, request.group.into()),
        bytes(4, if reason.is_empty() { " " } else { reason }),
    ]
    .concat();
    if !request.trans.is_empty() {
        info.extend(bytes(7, &request.trans));
    }
    let body = [uint(1, if approve { 1 } else { 2 }), bytes(2, info)].concat();
    single_use::execute(root, &request.flag(), || async {
        // Once a write can start, no read continuation may classify it as not-sent.
        progress::checkpoint(json!({}));
        let response = send(method, core::oidb::request(0x10c8, method, &body, true)).await?;
        // OIDB uses protobuf's default zero result; a body is not required for this ACK.
        core::oidb::response(&response, 0x10c8, method, false).map_err(business_error)?;
        if request.typ == 2 && !request.filtered {
            messages::group_invite_handled(root, request.group, request.seq).map_err(|e| {
                let mut error = from_error(e);
                error["delivery"] = "server-accepted".into();
                error
            })?;
        }
        Ok(Value::Null)
    })
    .await
}
fn page_result(items: Vec<Value>, cursor: Value, metadata: bool) -> Value {
    if metadata {
        let more = !cursor["normal"].is_null()
            || !cursor["filtered"].is_null()
            || !cursor["cards"].is_null();
        json!({"requests":items,"next_cursor":cursor,"has_more":more})
    } else {
        items.into()
    }
}
fn scoped_error(mut error: Value, scope: &str, cards: Option<&str>) -> Value {
    if error["next_cursor"].is_object() {
        error["next_cursor"]["scope"] = scope.into();
        error["next_cursor"]["cards"] = json!(cards);
        error["data"]["next_cursor"] = error["next_cursor"].clone();
    }
    error
}
pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    let metadata = boolean(p, "with_metadata", false)?;
    let filtered = matches!(
        name,
        "get_group_ignored_notifies" | "get_group_ignore_add_request"
    );
    let (starts, cards_after, scope) = query_cursor(p, &r.uin, filtered)?;
    if matches!(
        name,
        "get_group_ignored_notifies" | "get_group_ignore_add_request"
    ) {
        let page = list(
            app,
            r,
            100,
            true,
            true,
            (None, starts.1),
            None,
            Some((&scope, None)),
        )
        .await
        .map_err(|e| scoped_error(e, &scope, None))?;
        let mut next_cursor = page.next_cursor;
        next_cursor["cards"] = Value::Null;
        next_cursor["scope"] = scope.into();
        let items = page
            .items
            .into_iter()
            .map(|q| {
                let mut row = q.view;
                row["next_cursor"] = next_cursor.clone();
                row["actor"] = row["operator_uin"].clone();
                for key in [
                    "target_uin",
                    "target_nick",
                    "target_status",
                    "invitor_status",
                    "operator_uin",
                    "operator_nick",
                    "operator_status",
                ] {
                    row.as_object_mut().unwrap().remove(key);
                }
                if name == "get_group_ignore_add_request" {
                    row.as_object_mut().unwrap().remove("flag");
                    row.as_object_mut().unwrap().remove("requester_uin");
                }
                row
            })
            .collect::<Vec<_>>();
        return Ok(page_result(items, next_cursor, metadata));
    }
    if name == "get_group_system_msg" {
        let count = number(p, "count", Some(50))?;
        if !(1..=100).contains(&count) {
            return Err(bad());
        }
        let group = p.get("group_id").map(|_| id(p, "group_id")).transpose()?;
        let pending = boolean(p, "only_pending", false)?;
        let mut page = list(
            app,
            r,
            count as u64,
            true,
            false,
            starts,
            Some(RequestFilter {
                group: group.map(|value| value as u32),
                only_pending: pending,
            }),
            Some((&scope, cards_after.as_deref())),
        )
        .await
        .map_err(|e| scoped_error(e, &scope, cards_after.as_deref()))?;
        let mut result: Vec<Value> = page.items.into_iter().map(|q| q.view).collect();
        let mut next_card = None;
        if cards_after.is_some() {
            let root = app.manager.as_ref().unwrap().root_for(r);
            let cards = messages::group_invites(&root, r.uin.parse().map_err(|_| bad())?)
                .map_err(from_error)?
                .into_iter()
                .filter(|v| group.is_none_or(|g| v["group_id"] == g))
                .collect();
            let (cards, next) = invitation_page(cards, cards_after.as_deref(), count as usize);
            next_card = next;
            for card in cards {
                if !result.iter().any(|row| row["flag"] == card["flag"]) {
                    let mut card = card;
                    card["next_cursor"] = page.next_cursor.clone();
                    result.push(card);
                }
            }
        }
        page.next_cursor["cards"] = json!(next_card);
        page.next_cursor["scope"] = scope.into();
        for row in &mut result {
            row["next_cursor"] = page.next_cursor.clone();
        }
        return Ok(page_result(result, page.next_cursor, metadata));
    }
    let flag = string(p, "flag", None)?;
    let parts: Vec<_> = flag.split(':').collect();
    if let (Some(a), Some(b)) = (p.get("sub_type"), p.get("type"))
        && a != b
    {
        return Err(bad());
    }
    let sub = string(
        p,
        if p.get("sub_type").is_some() {
            "sub_type"
        } else {
            "type"
        },
        Some("add"),
    )?;
    if !matches!(sub, "add" | "invite") {
        return Err(bad());
    }
    let approve = boolean(p, "approve", true)?;
    let reason = string(p, "reason", Some(""))?;
    let positive = |s: &str| s.parse::<u64>().ok().filter(|n| *n > 0).ok_or_else(bad);
    let canonical = parts.first() == Some(&"slreq");
    let legacy = matches!(parts.first(), Some(&"add" | &"invite"));
    let tuple = if canonical {
        if parts.len() != 6 || parts[1] != "1" || !matches!(parts[5], "0" | "1") {
            return Err(bad());
        }
        Some((
            positive(parts[2])?,
            positive(parts[3])?,
            positive(parts[4])?,
            parts[5] == "1",
        ))
    } else {
        None
    };
    if legacy && (parts.len() != 3 || parts[0] != sub || parts[2].is_empty()) {
        return Err(bad());
    }
    let seq = if !canonical && !legacy {
        Some(positive(flag)?)
    } else {
        None
    };
    let legacy_group = if legacy {
        Some(positive(parts[1])?)
    } else {
        None
    };
    let resolution_cursor = p
        .get("resolution_cursor")
        .map(|value| {
            value
                .as_str()
                .filter(|value| uuid::Uuid::parse_str(value).is_ok())
                .ok_or_else(bad)
        })
        .transpose()?;
    let mut seed = Vec::new();
    if sub == "invite" && resolution_cursor.is_none() {
        let root = app.manager.as_ref().unwrap().root_for(r);
        let cards = messages::group_invites(&root, r.uin.parse().map_err(|_| bad())?)
            .map_err(from_error)?;
        let matching: Vec<_> = cards
            .iter()
            .filter(|card| {
                if let Some((sequence, group, typ, filtered)) = tuple {
                    typ == 2
                        && !filtered
                        && card["group_id"] == group
                        && card["request_id"]
                            .as_str()
                            .and_then(|s| s.parse::<u64>().ok())
                            == Some(sequence)
                } else if let Some(sequence) = seq {
                    card["request_id"]
                        .as_str()
                        .and_then(|s| s.parse::<u64>().ok())
                        == Some(sequence)
                } else {
                    legacy_group == card["group_id"].as_u64() && card["invitor_uid"] == parts[2]
                }
            })
            .collect();
        if matching.len() > 1 {
            return Err(failed(100, "GROUP_REQUEST_AMBIGUOUS"));
        }
        for card in matching {
            let group = card["group_id"].as_u64().unwrap();
            let sequence = card["request_id"]
                .as_str()
                .unwrap()
                .parse::<u64>()
                .map_err(|_| bad())?;
            seed.push(Request {
                seq: sequence,
                group: group as u32,
                typ: 2,
                state: 1,
                filtered: false,
                trans: Vec::new(),
                target: String::new(),
                invitor: card["invitor_uid"].as_str().unwrap_or_default().into(),
                view: card.clone(),
            });
        }
    }
    let account = app
        .manager
        .as_ref()
        .unwrap()
        .account(Some(r.id))
        .await
        .map_err(from_error)?;
    let generation = account.status().await.generation;
    use sha2::Digest;
    let scope = hex::encode(sha2::Sha256::digest(
        json!([
            app.manager.as_ref().unwrap().root_for(r),
            r.id,
            r.uin,
            generation,
            flag,
            sub,
            approve,
            reason
        ])
        .to_string()
        .as_bytes(),
    ));
    let q = resolution::resolve(
        &scope,
        resolution_cursor,
        seed,
        |q| {
            q.state == 1
                && q.subtype() == sub
                && if let Some((seq, g, typ, filtered)) = tuple {
                    q.seq == seq
                        && u64::from(q.group) == g
                        && q.typ == typ
                        && q.filtered == filtered
                } else if let Some(seq) = seq {
                    q.seq == seq
                } else {
                    Some(u64::from(q.group)) == legacy_group
                        && if sub == "add" {
                            q.target == parts[2]
                        } else {
                            q.invitor == parts[2]
                        }
                }
        },
        |filtered, cursor, asked| {
            let account = &account;
            async move {
                let status = account.status().await;
                if !status.online || status.generation != generation {
                    return Err(failed(100, "REQUEST_CONNECTION_CHANGED"));
                }
                oidb_form(
                    app,
                    r,
                    (0x10c0, if filtered { 2 } else { 1 }),
                    [uint(1, asked), uint(2, cursor)].concat(),
                    true,
                    !legacy,
                )
                .await
            }
        },
        100,
    )
    .await?;
    if account.status().await.generation != generation {
        let mut error = failed(100, "REQUEST_CONNECTION_CHANGED");
        error["delivery"] = "not-sent".into();
        return Err(error);
    }
    approve_once(app, r, &q, approve, reason).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn approval_preserves_request_identity_transaction_and_once_only_outcomes() {
        for filtered in [false, true] {
            for typ in [1, 2, 22] {
                for mode in [
                    "accepted",
                    "default-zero",
                    "rejected",
                    "mismatch",
                    "malformed",
                    "cancel",
                    "transport",
                ] {
                    let tmp = tempfile::tempdir().unwrap();
                    let root = tmp.path().join(".private/owner");
                    let request = Request {
                        seq: u64::MAX,
                        group: 42,
                        typ,
                        state: 1,
                        filtered,
                        trans: b"transaction".to_vec(),
                        target: String::new(),
                        invitor: String::new(),
                        view: Value::Null,
                    };
                    let result = progress::run(Duration::from_millis(10), async {
                        progress::checkpoint(json!({"delivery":"not-sent","resolution_cursor":"stale","read_stage":"approval_lookup"}));
                        approve_resolved(&root, &request, !filtered, if filtered {"reason"} else {""}, |method, wire| async move {
                            assert_eq!(method, if filtered {2} else {1});
                            let env = codec::decode(&wire, 128).unwrap();
                            assert_eq!(scalar(&env, 1).unwrap(), 0x10c8);
                            assert_eq!(scalar(&env, 2).unwrap(), u64::from(method));
                            assert_eq!(scalar(&env, 12).unwrap(), 1);
                            let body = nested(&env, 4).unwrap();
                            assert_eq!(scalar(&body, 1).unwrap(), if filtered {2} else {1});
                            let info = nested(&body, 2).unwrap();
                            assert_eq!(scalar(&info, 1).unwrap(), u64::MAX);
                            assert_eq!(scalar(&info, 2).unwrap(), typ);
                            assert_eq!(scalar(&info, 3).unwrap(), 42);
                            assert_eq!(text(&info, 4).unwrap(), if filtered {"reason"} else {" "});
                            assert_eq!(codec::blob(&info, 7).unwrap().unwrap(), b"transaction");
                            match mode {
                                "cancel" => return std::future::pending().await,
                                "transport" => { let mut e = failed(100, "SSO_IO"); e["delivery"] = "unknown".into(); return Err(e); },
                                "malformed" => return Ok(vec![0x80]),
                                _ => {}
                            }
                            Ok([uint(1, if mode == "mismatch" {0x10c9} else {0x10c8}), uint(2, method.into()),
                                if mode == "default-zero" {vec![]} else {uint(3, if mode == "rejected" {7} else {0})}].concat())
                        }).await
                    }).await;
                    let accepted = matches!(mode, "accepted" | "default-zero");
                    if accepted {
                        assert_eq!(result.unwrap(), Value::Null);
                    } else {
                        let error = result.unwrap_err();
                        assert_eq!(
                            error["delivery"],
                            if mode == "rejected" {
                                "server-rejected"
                            } else {
                                "unknown"
                            }
                        );
                        assert!(error.get("resolution_cursor").is_none());
                        assert!(error.get("read_stage").is_none());
                    }
                    if mode == "rejected" {
                        approve_resolved(&root, &request, true, "", |method, _| async move {
                            Ok([uint(1, 0x10c8), uint(2, method.into()), uint(3, 0)].concat())
                        })
                        .await
                        .unwrap();
                    } else {
                        let error = approve_resolved(&root, &request, false, "", |_, _| async {
                            panic!("must not replay approval")
                        })
                        .await
                        .unwrap_err();
                        assert_eq!(
                            error["previous_delivery"],
                            if accepted {
                                "server-accepted"
                            } else {
                                "unknown"
                            }
                        );
                    }
                }
            }
        }
    }
    pub(super) fn wire_page(sequences: &[u64], next: u64, end: u64) -> Vec<codec::Field> {
        codec::decode(
            &[
                sequences
                    .iter()
                    .flat_map(|seq| {
                        bytes(
                            1,
                            [uint(1, *seq), uint(2, 1), uint(3, 1), bytes(4, uint(1, 42))].concat(),
                        )
                    })
                    .collect::<Vec<_>>(),
                uint(2, next),
                uint(4, end),
            ]
            .concat(),
            4096,
        )
        .unwrap()
    }
    #[tokio::test]
    async fn nonempty_dual_inboxes_cross_empty_pages_and_resume_without_restarting_finished_box() {
        let mut calls = Vec::new();
        let page = scan(
            2,
            false,
            (Some(0), Some(0)),
            None,
            |filtered, cursor, asked| {
                calls.push((filtered, cursor, asked));
                std::future::ready(Ok(match (filtered, cursor) {
                    (false, 0) => wire_page(&[1], 10, 0),
                    (false, 10) => wire_page(&[], 20, 0),
                    (false, 20) => wire_page(&[2], 30, 0),
                    (true, 0) => wire_page(&[3], 0, 1),
                    _ => panic!("unexpected page"),
                }))
            },
            std::future::ready,
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(
            calls,
            vec![(false, 0, 2), (false, 10, 1), (false, 20, 1), (true, 0, 2)]
        );
        assert_eq!(page.items.len(), 3);
        assert_eq!(
            page.items.iter().map(|r| r.filtered).collect::<Vec<_>>(),
            [false, false, true]
        );
        for req in &page.items {
            assert_eq!(req.view["flag"], req.flag());
            assert_eq!(req.view["filtered"], req.filtered);
        }
        let value = page_result(
            page.items.iter().map(|r| r.view.clone()).collect(),
            page.next_cursor.clone(),
            true,
        );
        assert_eq!(value["has_more"], true);
        let starts = starts(&json!({"cursor":page.next_cursor})).unwrap();
        let next = scan(
            2,
            false,
            starts,
            None,
            |filtered, cursor, _| {
                assert!(!filtered, "finished filtered inbox must stay finished");
                assert_eq!(cursor, 30);
                std::future::ready(Ok(wire_page(&[], 0, 1)))
            },
            std::future::ready,
            |_| {},
        )
        .await
        .unwrap();
        let value = page_result(Vec::new(), next.next_cursor, true);
        assert_eq!(value["has_more"], false);
        assert_eq!(value["requests"], json!([]));
        assert!(value["next_cursor"]["normal"].is_null());
        assert!(value["next_cursor"]["filtered"].is_null());
    }
    #[tokio::test]
    async fn second_inbox_failure_keeps_normal_end_and_filtered_retry_position() {
        let mut calls = Vec::new();
        let error = scan(
            2,
            false,
            (Some(0), Some(0)),
            None,
            |filtered, cursor, _| {
                calls.push((filtered, cursor));
                let value = if filtered {
                    Err(failed(100, "SYNTHETIC_READ_FAILURE"))
                } else {
                    Ok(wire_page(&[1, 2], 0, 1))
                };
                async move { value }
            },
            |page| async move { page },
            |_| {},
        )
        .await
        .err()
        .unwrap();
        assert_eq!(calls, vec![(false, 0), (true, 0)]);
        assert_eq!(error["data"]["items"].as_array().unwrap().len(), 2);
        assert_eq!(error["next_cursor"], json!({"normal":null,"filtered":"0"}));
        let result = scan(
            2,
            false,
            (None, Some(0)),
            None,
            |filtered, _, _| {
                assert!(filtered, "the completed normal inbox must not restart");
                async { Ok(wire_page(&[3], 0, 1)) }
            },
            |page| async move { page },
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(result.items.len(), 1);
        assert_eq!(result.next_cursor, json!({"normal":null,"filtered":null}));
    }
    #[tokio::test]
    async fn invalid_request_page_is_atomic_and_retains_the_previous_cursor() {
        for kind in ["duplicate", "stalled", "end", "oversized"] {
            let mut calls = 0;
            let error = scan(
                3,
                true,
                (None, Some(0)),
                None,
                |_, cursor, _| {
                    calls += 1;
                    let fields = if calls == 1 {
                        wire_page(&[1], 9, 0)
                    } else {
                        assert_eq!(cursor, 9);
                        match kind {
                            "duplicate" => wire_page(&[2, 1], 10, 0),
                            "stalled" => wire_page(&[2], 9, 0),
                            "end" => wire_page(&[2], 0, 0),
                            _ => wire_page(&[2, 3, 4], 0, 1),
                        }
                    };
                    async move { Ok(fields) }
                },
                |page| async move { page },
                |_| {},
            )
            .await
            .err()
            .unwrap();
            assert_eq!(calls, 2);
            assert_eq!(error["data"]["items"].as_array().unwrap().len(), 1);
            assert_eq!(error["next_cursor"]["filtered"], "9");
        }
    }
    #[tokio::test]
    async fn cancellation_during_identity_enrichment_keeps_valid_page_and_scope() {
        let error = progress::run(Duration::from_millis(10), async {
            scan(
                2,
                true,
                (None, Some(0)),
                None,
                |_, _, _| async { Ok(wire_page(&[1], 9, 0)) },
                |_| std::future::pending(),
                |fields| progress::checkpoint(scoped_error(fields, "synthetic-scope", None)),
            )
            .await?;
            Ok(Value::Null)
        })
        .await
        .unwrap_err();
        assert_eq!(error["data"]["items"][0]["target_status"], "unknown");
        assert_eq!(error["data"]["next_cursor"], error["next_cursor"]);
        assert_eq!(
            error["next_cursor"],
            json!({"normal":null,"filtered":"9","cards":null,"scope":"synthetic-scope"})
        );
    }
    #[test]
    fn invitation_continuation_survives_deletion_and_binds_query_scope() {
        let cards = vec![
            json!({"flag":"a"}),
            json!({"flag":"b"}),
            json!({"flag":"c"}),
        ];
        let (page, next) = invitation_page(cards, Some(""), 2);
        assert_eq!(page.len(), 2);
        assert_eq!(next.as_deref(), Some("b"));
        let (page, next) = invitation_page(vec![json!({"flag":"c"})], Some("b"), 2);
        assert_eq!(page.len(), 1);
        assert!(next.is_none());
        let (_, _, scope) = query_cursor(&json!({"group_id":42}), "10", false).unwrap();
        let cursor = json!({"normal":null,"filtered":null,"cards":"b","scope":scope});
        assert!(query_cursor(&json!({"group_id":42,"cursor":cursor}), "10", false).is_ok());
        assert!(query_cursor(&json!({"group_id":43,"cursor":cursor}), "10", false).is_err());
        assert!(query_cursor(&json!({"group_id":42,"cursor":cursor}), "11", false).is_err());
        assert_eq!(page_result(vec![], cursor, true)["has_more"], true);
    }

    #[test]
    fn request_cursor_is_directly_round_trippable_without_integer_loss() {
        let next = cursor_value((Some(u64::MAX), Some(42)));
        assert_eq!(next, json!({"normal":u64::MAX.to_string(),"filtered":"42"}));
        assert_eq!(
            starts(&json!({"cursor":next})).unwrap(),
            (Some(u64::MAX), Some(42))
        );
        assert_eq!(starts(&json!({})).unwrap(), (Some(0), Some(0)));
        assert_eq!(
            starts(&json!({"cursor":{"filtered":"9"}})).unwrap(),
            (Some(0), Some(9))
        );
    }

    #[test]
    fn exhausted_inbox_does_not_restart_when_other_inbox_continues() {
        let next = cursor_value((None, Some(42)));
        assert_eq!(next, json!({"normal":null,"filtered":"42"}));
        assert_eq!(starts(&json!({"cursor":next})).unwrap(), (None, Some(42)));
        let end = cursor_value((None, None));
        assert_eq!(starts(&json!({"cursor":end})).unwrap(), (None, None));
    }

    #[test]
    fn request_cursor_rejects_fractional_and_unknown_positions() {
        for input in [
            json!({"cursor":null}),
            json!({"cursor":{"normal":1.5}}),
            json!({"cursor":{"filtered":"-1"}}),
            json!({"cursor":{"other":"1"}}),
            json!({"cursor":{"normal":"18446744073709551616"}}),
        ] {
            assert!(starts(&input).is_err(), "{input}");
        }
    }

    #[test]
    fn system_message_filters_are_applied_before_page_size_is_consumed() {
        let request = |group, state| Request {
            seq: 1,
            group,
            typ: 1,
            state,
            filtered: false,
            trans: Vec::new(),
            target: String::new(),
            invitor: String::new(),
            view: json!({}),
        };
        let only_group_pending = RequestFilter {
            group: Some(20),
            only_pending: true,
        };
        assert!(!only_group_pending.includes(&request(10, 1)));
        assert!(!only_group_pending.includes(&request(20, 2)));
        assert!(only_group_pending.includes(&request(20, 1)));
    }
}
