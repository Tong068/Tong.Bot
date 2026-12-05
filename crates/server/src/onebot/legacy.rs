//! Real compatibility services for actions left as placeholders by the reference.
//! Legacy transport/service availability remains a separate fixed-version limit.
//! Wire facts: pinned MsgUrlCheckWorker and the independently documented legacy
//! OIDB/Web contracts, recorded with revision/license/hashes in the research notes.
use super::*;
use tong_runtime::core::{
    codec::{self, Field, bytes as b, uint as u},
    message_actions::{nested, rows, scalar, text},
};

async fn request(
    app: &App,
    r: &Record,
    cmd: &str,
    operation: (u32, u32),
    body: Vec<u8>,
    read: bool,
) -> Result<Vec<Field>, Value> {
    let account = app
        .manager
        .as_ref()
        .unwrap()
        .account(Some(r.id))
        .await
        .map_err(from_error)?;
    exchange(operation, body, read, |body| async move {
        account
            .request(cmd.into(), body)
            .await
            .map(|reply| reply.body)
            .map_err(request_error)
    })
    .await
}
async fn exchange<F, Fut>(
    operation: (u32, u32),
    body: Vec<u8>,
    read: bool,
    send: F,
) -> Result<Vec<Field>, Value>
where
    F: FnOnce(Vec<u8>) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<u8>, Value>>,
{
    let (service, method) = operation;
    if !read {
        progress::checkpoint(json!({}));
    }
    let reply = send([u(1, service.into()), u(2, method.into()), b(4, body)].concat()).await?;
    response(&reply, service, method, read)
}
fn response(body: &[u8], service: u32, method: u32, read: bool) -> Result<Vec<Field>, Value> {
    if !read {
        let envelope = codec::decode(body, 128).map_err(operations::business_error)?;
        if codec::scalar(&envelope, 3)
            .map_err(operations::business_error)?
            .is_none()
        {
            return Err(operations::business_error(Error {
                code: "LEGACY_ACK_MISSING",
            }));
        }
    }
    core::oidb::response(body, service, method, read).map_err(operations::business_error)
}
fn http_url(value: &str) -> Result<(), Value> {
    let url = reqwest::Url::parse(value).map_err(|_| bad())?;
    if value.len() > 8192
        || !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(bad());
    }
    Ok(())
}
fn anonymous_switch_body(group: u32, enable: bool) -> Vec<u8> {
    [group.to_be_bytes().to_vec(), vec![u8::from(enable)]].concat()
}
pub(super) fn anonymous_identity(p: &Value) -> Result<(String, String), Value> {
    let anonymous = p.get("anonymous");
    if anonymous.is_some_and(|v| !v.is_object()) {
        return Err(bad());
    }
    let mut supplied = Vec::new();
    for value in [
        p.get("anonymous_flag"),
        p.get("flag"),
        anonymous.and_then(|value| value.get("flag")),
    ]
    .into_iter()
    .flatten()
    {
        supplied.push(value.as_str().ok_or_else(bad)?);
    }
    if supplied.windows(2).any(|values| values[0] != values[1]) {
        return Err(bad());
    }
    // OneBot's numeric event id is not the opaque CGI identity in flag.
    let numeric_id = anonymous
        .and_then(|value| value.get("id"))
        .is_some_and(Value::is_number);
    if numeric_id {
        if anonymous.unwrap()["id"].as_u64().is_none_or(|n| n == 0) {
            return Err(bad());
        }
        if supplied.is_empty() {
            return Err(failed(100, "ANONYMOUS_FLAG_REQUIRED"));
        }
    }
    let (id, name) = if let Some(flag) = supplied.first() {
        flag.split_once('|').ok_or_else(bad)?
    } else {
        (
            anonymous
                .and_then(|value| value.get("id"))
                .and_then(Value::as_str)
                .ok_or_else(bad)?,
            anonymous
                .and_then(|value| value.get("name"))
                .and_then(Value::as_str)
                .ok_or_else(bad)?,
        )
    };
    if id.is_empty() || name.is_empty() || id.len() > 4096 || name.len() > 1024 {
        return Err(bad());
    }
    if let Some(anonymous) = anonymous
        && (anonymous
            .get("id")
            .is_some_and(|value| !value.is_number() && value.as_str() != Some(id))
            || anonymous
                .get("name")
                .is_some_and(|value| value.as_str() != Some(name)))
    {
        return Err(bad());
    }
    Ok((id.to_owned(), name.to_owned()))
}
fn validate_anonymous_ban_response(value: &Value) -> Result<(), Value> {
    core::web::success(value, &["retcode"]).map_err(web::error)?;
    core::web::success(value, &["cgicode"]).map_err(web::error)?;
    Ok(())
}
pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    if matches!(
        name,
        "set_group_anonymous" | "set_group_anonymous_ban" | "_set_model_show"
    ) {
        progress::checkpoint(json!({"delivery":"not-sent","read_stage":"legacy_preparation"}));
    }
    match name {
        "check_url_safely" => {
            let url = operations::string(p, "url", None)?;
            http_url(url)?;
            // The pinned worker emits only URL list and optional QQ destination.
            let f = request(
                app,
                r,
                "OidbSvc.0xbcb_0",
                (0xbcb, 0),
                b(10, b(1, url)),
                true,
            )
            .await?;
            let rows = rows(&nested(&f, 10).map_err(operations::business_error)?, 1)
                .map_err(operations::business_error)?;
            if rows.len() != 1 {
                return Err(failed(100, "URL_CHECK_RESULT_MISSING"));
            }
            let row = &rows[0];
            if text(row, 1).map_err(operations::business_error)? != url {
                return Err(failed(100, "URL_CHECK_IDENTITY_MISMATCH"));
            }
            let jump = text(row, 4).map_err(operations::business_error)?;
            let umr = codec::scalar(row, 7).map_err(operations::business_error)?;
            let level = if !jump.is_empty() {
                3
            } else if umr == Some(2) {
                1
            } else {
                2
            };
            Ok(
                json!({"level":level,"url":url,"result":scalar(row,2).map_err(operations::business_error)?,"jump_result":scalar(row,3).map_err(operations::business_error)?,"service_level":scalar(row,5).map_err(operations::business_error)?,"umr_type":umr}),
            )
        }
        ".get_word_slices" => {
            let content = operations::string(p, "content", None)?;
            if content.trim().is_empty() || content.len() > 32768 {
                return Err(bad());
            }
            let owner = r.uin.parse::<u64>().map_err(|_| bad())?;
            let nonce =
                u64::from_be_bytes(core::random().map_err(from_error)?) & 0x7fffffffffffffff;
            let f = request(
                app,
                r,
                "OidbSvc.0xd79",
                (0xd79, 1),
                [
                    u(1, nonce),
                    u(2, owner),
                    u(3, 0),
                    b(4, content),
                    b(6, core::QUA),
                ]
                .concat(),
                true,
            )
            .await?;
            let parse = || -> core::Result<Vec<String>> {
                core::message_actions::success(&f, 1)?;
                core::check(
                    codec::scalar(&f, 2)?.is_none_or(|v| v == nonce)
                        && codec::scalar(&f, 3)?.is_none_or(|v| v == owner),
                    "WORD_SLICE_IDENTITY_MISMATCH",
                )?;
                core::check(scalar(&f, 4)? == 0, "WORD_SLICE_COMPRESSION_UNSUPPORTED")?;
                let words = nested(&f, 5)?;
                let mut out = Vec::new();
                for field in words.iter().filter(|f| f.number == 1) {
                    let codec::Value::Bytes(raw) = &field.value else {
                        return Err(Error {
                            code: "WORD_SLICE_FORMAT",
                        });
                    };
                    let word = std::str::from_utf8(raw).map_err(|_| Error {
                        code: "WORD_SLICE_FORMAT",
                    })?;
                    core::check(
                        !word.is_empty() && word.len() <= 32768 && out.len() < 8192,
                        "WORD_SLICE_FORMAT",
                    )?;
                    out.push(word.to_owned());
                }
                core::check(!out.is_empty(), "WORD_SLICE_RESULT_MISSING")?;
                Ok(out)
            };
            Ok(json!({"slices":parse().map_err(operations::business_error)?}))
        }
        "set_group_anonymous" => {
            let group = id(p, "group_id")? as u32;
            let enable = boolean(p, "enable", true)?;
            request(
                app,
                r,
                "OidbSvc.0x568_22",
                (0x568, 22),
                anonymous_switch_body(group, enable),
                false,
            )
            .await?;
            Ok(Value::Null)
        }
        "set_group_anonymous_ban" => {
            let group = id(p, "group_id")?;
            let seconds = number(p, "duration", Some(1800))?;
            if !(0..=2592000).contains(&seconds) {
                return Err(bad());
            }
            let (anonymous_id, nick) = anonymous_identity(p)?;
            let web = web::session(app, r, "qqweb.qq.com").await?;
            let token = web.token(true).map_err(from_error)?.to_string();
            progress::checkpoint(json!({}));
            let value = web::fetch(
                &web,
                "https://qqweb.qq.com/c/anonymoustalk/blacklist",
                &[
                    ("anony_id", anonymous_id),
                    ("anony_nick", nick.into()),
                    ("group_code", group.to_string()),
                    ("seconds", seconds.to_string()),
                    ("bkn", token),
                ],
                true,
            )
            .await?;
            validate_anonymous_ban_response(&value)?;
            Ok(Value::Null)
        }
        "_get_model_show" | "_set_model_show" => model(app, r, name, p).await,
        _ => Err(failed(100, "ACTION_BACKEND_UNAVAILABLE")),
    }
}
fn escaped(value: &str) -> String {
    web::form(&[("v", value.into())])
        .strip_prefix("v=")
        .unwrap()
        .replace('+', "%20")
}
fn model_payload(uin: u64, model: &str, display: &str, write: bool) -> Value {
    let operation = if write { "13031" } else { "13030" };
    json!({operation:{"req":{"lUin":uin,"sModel":escaped(model),"iAppType":0,"sIMei":"","bShowInfo":true,"sModelShow":escaped(display),"bRecoverDefault":write&&display.is_empty()}}})
}
fn model_result<'a>(value: &'a Value, operation: &str) -> Result<&'a Value, Value> {
    if value.get("ecode").is_some() {
        core::web::success(value, &["ecode"]).map_err(web::error)?;
    }
    let result = value.get(operation).ok_or_else(|| {
        web::error(Error {
            code: "MODEL_RESULT_MISSING",
        })
    })?;
    core::web::success(result, &["code", "ret"]).map_err(web::error)?;
    if let Some(code) = result["data"].get("ret") {
        core::web::success(&json!({"ret":code}), &["ret"]).map_err(web::error)?;
    }
    Ok(result)
}
async fn model(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    let model = operations::string(p, "model", None)?;
    let display = operations::string(p, "model_show", Some(""))?;
    if model.trim().is_empty() || model.len() > 512 || display.len() > 512 {
        return Err(bad());
    }
    let write = name == "_set_model_show";
    let operation = if write { "13031" } else { "13030" };
    // Desktop owns no IMEI. An empty value is sent explicitly; no mobile device
    // identity or another account's identifier is synthesized or borrowed.
    let data = model_payload(
        r.uin.parse::<u64>().map_err(|_| bad())?,
        model,
        display,
        write,
    );
    let web = web::session(app, r, "vip.qq.com").await?;
    let token = web.token(false).map_err(from_error)?.to_string();
    if write {
        progress::checkpoint(json!({}));
    }
    let value = web::fetch(
        &web,
        "https://proxy.vip.qq.com/cgi-bin/srfentry.fcgi",
        &[
            (
                "ts",
                (core::clock_micros().map_err(from_error)? / 1000).to_string(),
            ),
            ("daid", "18".into()),
            ("g_tk", token),
            ("pt4_token", "".into()),
            ("data", data.to_string()),
        ],
        false,
    )
    .await?;
    let result = model_result(&value, operation)?;
    if write {
        return Ok(Value::Null);
    }
    let items = web::list(&result["data"]["rsp"]["vItemList"], false)?;
    if items.len() > 1000 {
        return Err(failed(100, "MODEL_RESULT_LIMIT"));
    }
    let mut variants = Vec::new();
    for item in items {
        let display = web::nonempty(&item["sModelShow"])?;
        let paid = match &item["bNeedPay"] {
            Value::Bool(v) => *v,
            v if v == 0 => false,
            v if v == 1 => true,
            _ => return Err(failed(100, "MODEL_RESULT_FORMAT")),
        };
        variants.push(json!({"model_show":display,"need_pay":paid}));
    }
    Ok(json!([{"variants":variants}]))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn anonymous_exchange_checks_wire_and_keeps_denial_timeout_cancel_without_replay() {
        for enable in [false, true] {
            for mode in ["ok", "denied", "missing", "transport", "cancel"] {
                let calls = std::cell::Cell::new(0);
                let result = progress::run(Duration::from_millis(10), async {
                    exchange(
                        (0x568, 22),
                        anonymous_switch_body(42, enable),
                        false,
                        |wire| {
                            calls.set(calls.get() + 1);
                            async move {
                                let fields = codec::decode(&wire, 32).unwrap();
                                assert_eq!(scalar(&fields, 1).unwrap(), 0x568);
                                assert_eq!(scalar(&fields, 2).unwrap(), 22);
                                assert_eq!(
                                    codec::blob(&fields, 4).unwrap().unwrap(),
                                    [0, 0, 0, 42, u8::from(enable)]
                                );
                                if mode == "cancel" {
                                    return std::future::pending().await;
                                }
                                if mode == "transport" {
                                    let mut e = failed(100, "SSO_IO");
                                    e["delivery"] = "unknown".into();
                                    return Err(e);
                                }
                                let mut raw = [u(1, 0x568), u(2, 22)].concat();
                                if mode != "missing" {
                                    raw.extend(u(3, if mode == "denied" { 1 } else { 0 }));
                                }
                                Ok(raw)
                            }
                        },
                    )
                    .await?;
                    Ok(Value::Null)
                })
                .await;
                assert_eq!(calls.get(), 1);
                if mode == "ok" {
                    assert_eq!(result.unwrap(), Value::Null);
                } else {
                    assert_eq!(
                        result.unwrap_err()["delivery"],
                        if mode == "denied" {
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
    fn anonymous_switch_serializes_group_and_enable_without_fake_ack() {
        assert_eq!(anonymous_switch_body(0x01020304, true), [1, 2, 3, 4, 1]);
        assert_eq!(anonymous_switch_body(0x01020304, false), [1, 2, 3, 4, 0]);
    }

    #[test]
    fn anonymous_identity_aliases_must_agree_and_resolve_to_same_target() {
        assert_eq!(
            anonymous_identity(
                &json!({"anonymous":{"id":42,"name":"masked","flag":"opaque-id|masked"}})
            )
            .unwrap(),
            ("opaque-id".into(), "masked".into())
        );
        assert_eq!(
            anonymous_identity(&json!({"anonymous":{"id":42,"name":"masked"}})).unwrap_err()["wording"],
            "ANONYMOUS_FLAG_REQUIRED"
        );
        for input in [
            json!({"anonymous":{"id":"anon-id","name":"masked"}}),
            json!({"anonymous_flag":"anon-id|masked"}),
            json!({"flag":"anon-id|masked","anonymous":{"id":"anon-id","name":"masked"}}),
        ] {
            assert_eq!(
                anonymous_identity(&input).unwrap(),
                ("anon-id".into(), "masked".into())
            );
        }
        for input in [
            json!({"flag":"anon-id|masked","anonymous_flag":"other|masked"}),
            json!({"flag":"anon-id|masked","anonymous":{"id":"other","name":"masked"}}),
            json!({"flag":"|masked"}),
            json!({"anonymous":{"id":"anon-id"}}),
            json!({"flag":1}),
            json!({"flag":"anon-id|masked","anonymous":"malformed"}),
        ] {
            assert!(anonymous_identity(&input).is_err(), "{input}");
        }
    }

    #[test]
    fn anonymous_ban_refuses_missing_or_rejected_remote_acknowledgements() {
        assert!(validate_anonymous_ban_response(&json!({"retcode":0,"cgicode":0})).is_ok());
        assert!(validate_anonymous_ban_response(&json!({"retcode":0})).is_err());
        assert!(validate_anonymous_ban_response(&json!({"retcode":0,"cgicode":-1})).is_err());
    }

    #[test]
    fn legacy_write_requires_ack_and_preserves_unknown_or_rejected_delivery() {
        let missing = [u(1, 0x568), u(2, 22)].concat();
        let error = response(&missing, 0x568, 22, false).unwrap_err();
        assert_eq!(error["message"], "LEGACY_ACK_MISSING");
        assert_eq!(error["delivery"], "unknown");
        let rejected = [missing.clone(), u(3, 1)].concat();
        assert_eq!(
            response(&rejected, 0x568, 22, false).unwrap_err()["delivery"],
            "server-rejected"
        );
        assert!(response(&[missing, u(3, 0)].concat(), 0x568, 22, false).is_ok());
    }

    #[test]
    fn model_write_uses_owner_desktop_identity_and_checks_remote_result() {
        let payload = model_payload(12345678, "Linux & PC", "Custom / name", true);
        let request = &payload["13031"]["req"];
        assert_eq!(request["lUin"], 12345678);
        assert_eq!(request["iAppType"], 0);
        assert_eq!(request["sIMei"], "");
        assert_eq!(request["sModel"], "Linux%20%26%20PC");
        assert_eq!(request["sModelShow"], "Custom%20%2F%20name");
        assert_eq!(request["bRecoverDefault"], false);
        assert_eq!(
            model_payload(12345678, "Linux", "", true)["13031"]["req"]["bRecoverDefault"],
            true
        );
        assert!(
            model_result(
                &json!({"13031":{"code":0,"ret":0,"data":{"ret":0}}}),
                "13031"
            )
            .is_ok()
        );
        assert!(
            model_result(
                &json!({"13031":{"code":0,"ret":0,"data":{"ret":7}}}),
                "13031"
            )
            .is_err()
        );
        assert!(model_result(&json!({}), "13031").is_err());
    }
}
