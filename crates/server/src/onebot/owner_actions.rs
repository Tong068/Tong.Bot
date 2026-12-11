use super::*;
async fn recent_snapshot<F, Fut>(previous: Value, fetch: F) -> Result<Value, Value>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Value, Value>>,
{
    let fields = json!({"data":previous,"partial":true,"stale":true,"read_stage":"recent_sync"});
    progress::checkpoint(fields.clone());
    fetch()
        .await
        .map_err(|error| progress::preserve(error, &fields))
}
fn recent_parameters(p: &Value) -> Result<(u32, bool, bool), Value> {
    let count = number(p, "count", Some(10))?;
    if !(0..=1000).contains(&count) {
        return Err(bad());
    }
    let no_cache = boolean(p, "no_cache", false)?;
    let local_only = boolean(p, "local_only", false)?;
    if no_cache && local_only {
        return Err(bad());
    }
    Ok((count as u32, no_cache, local_only))
}
fn lifecycle_delay(name: &str, p: &Value) -> Result<Duration, Value> {
    let delay = number(p, "delay", Some(0))?;
    let limit = if name == "set_restart" { 60_000 } else { 60 };
    if !(0..=limit).contains(&delay) {
        return Err(bad());
    }
    Ok(if name == "set_restart" {
        Duration::from_millis(delay as u64)
    } else {
        Duration::from_secs(delay as u64)
    })
}

pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    let manager = app.manager.as_ref().unwrap();
    let root = manager.root_for(r);
    match name {
        "nc_get_packet_status" => Ok(manager
            .account(Some(r.id))
            .await
            .map_err(from_error)?
            .packet_status()
            .await),
        "get_recent_contact" => {
            let (count, no_cache, local_only) = recent_parameters(p)?;
            let metadata = boolean(p, "with_metadata", false)?;
            let response = |contacts: Vec<Value>,
                            scope: &str,
                            unsupported: Option<u64>,
                            skipped: Option<core::sso::sync::Skipped>| {
                if metadata {
                    json!({"contacts":contacts,"scope":scope,"snapshot_available":unsupported.is_some(),"sync_unsupported_entries":unsupported,"sync_skipped":skipped})
                } else {
                    json!(contacts)
                }
            };
            if count == 0 {
                return Ok(response(Vec::new(), "not_queried", None, None));
            }
            if local_only {
                return Ok(response(
                    messages::run(root.clone(), move |root| {
                        messages::recent_local(root, count)
                    })
                    .await
                    .map_err(from_error)?,
                    "owner_local_index",
                    None,
                    None,
                ));
            }
            let (previous, unsupported, skipped) = messages::run(root.clone(), move |root| {
                messages::recent_with_details(root, count)
            })
            .await
            .map_err(from_error)?;
            recent_snapshot(
                response(
                    previous,
                    "previous_snapshot_and_local_index",
                    unsupported,
                    skipped,
                ),
                || async {
                    manager
                        .account(Some(r.id))
                        .await
                        .map_err(from_error)?
                        .sync_recent(no_cache)
                        .await
                        .map_err(request_error)?;
                    let (contacts, unsupported, skipped) =
                        messages::run(root.clone(), move |root| {
                            messages::recent_with_details(root, count)
                        })
                        .await
                        .map_err(from_error)?;
                    Ok(response(
                        contacts,
                        "server_first_view_and_local_index",
                        unsupported,
                        skipped,
                    ))
                },
            )
            .await
        }
        "request_decrypt_key" => {
            use tokio::io::AsyncReadExt;
            use tong_runtime::core::{
                codec::bytes as b,
                message_actions::{nested, text},
            };
            let source = operations::string(p, "db_path", None)?;
            let path = tokio::fs::canonicalize(source)
                .await
                .map_err(|_| failed(100, "DATABASE_FILE_UNAVAILABLE"))?;
            let owner = tokio::fs::canonicalize(&root)
                .await
                .map_err(|_| failed(100, "DATABASE_FILE_UNAVAILABLE"))?;
            if !path.starts_with(owner) {
                return Err(failed(100, "DATABASE_OWNER_PATH_REQUIRED"));
            }
            let mut file = tokio::fs::File::open(path)
                .await
                .map_err(|_| failed(100, "DATABASE_FILE_UNAVAILABLE"))?;
            let mut header = [0; 0xaf];
            file.read_exact(&mut header)
                .await
                .map_err(|_| failed(100, "DATABASE_HEADER_INVALID"))?;
            let salt = std::str::from_utf8(&header[0x2f..0xaf])
                .map_err(|_| failed(100, "DATABASE_SALT_INVALID"))?;
            if !salt.bytes().all(|v| v.is_ascii_hexdigit()) {
                return Err(failed(100, "DATABASE_SALT_INVALID"));
            }
            let fields = operations::oidb_form(
                app,
                r,
                (0xcde, 2),
                b(2, b(1, salt.to_ascii_lowercase())),
                true,
                false,
            )
            .await?;
            let key = text(&nested(&fields, 2).map_err(operations::business_error)?, 1)
                .map_err(operations::business_error)?;
            if key.is_empty() || key.len() > 512 {
                return Err(failed(100, "DATABASE_KEY_MISSING"));
            }
            Ok(json!({"db_key":key}))
        }
        "set_restart" | "bot_exit" => {
            let delay = lifecycle_delay(name, p)?;
            let restart = name == "set_restart";
            if restart {
                std::env::current_exe()
                    .map_err(|_| failed(100, "RESTART_EXECUTABLE_UNAVAILABLE"))?;
            }
            if app
                .lifecycle
                .compare_exchange(
                    false,
                    true,
                    std::sync::atomic::Ordering::SeqCst,
                    std::sync::atomic::Ordering::SeqCst,
                )
                .is_err()
            {
                return Err(failed(100, "LIFECYCLE_ALREADY_PENDING"));
            }
            if restart {
                let mut ids = Vec::new();
                for record in manager.records().await {
                    if manager
                        .active_status(&record)
                        .await
                        .is_some_and(|s| s.running)
                    {
                        ids.push(record.id);
                    }
                }
                *app.restart_accounts.lock().await = Some(ids);
            }
            let stop = app.stop.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(250) + delay).await;
                stop.cancel();
            });
            Ok(Value::Null)
        }
        _ => Err(bad()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn failed_or_cancelled_refresh_retains_the_previous_snapshot_without_claiming_freshness()
    {
        for cancel in [false, true] {
            let error=progress::run(Duration::from_millis(10),recent_snapshot(json!({"contacts":[{"peerUin":"42"}],"scope":"previous_snapshot_and_local_index","snapshot_available":true}),||async {
                if cancel {std::future::pending::<()>().await;}
                Err(failed(100,"SYNC_REJECTED"))
            })).await.unwrap_err();
            assert_eq!(error["data"]["contacts"][0]["peerUin"], "42");
            assert_eq!(error["stale"], true);
            assert_eq!(error["partial"], true);
            assert_eq!(error["read_stage"], "recent_sync");
        }
        let value = recent_snapshot(json!([]), || async { Ok(json!([{"peerUin":"43"}])) })
            .await
            .unwrap();
        assert_eq!(value, json!([{"peerUin":"43"}]));
    }

    #[test]
    fn recent_contact_options_validate_before_zero_count_shortcut() {
        assert_eq!(recent_parameters(&json!({})).unwrap(), (10, false, false));
        assert_eq!(
            recent_parameters(&json!({"count":0,"no_cache":true})).unwrap(),
            (0, true, false)
        );
        assert_eq!(
            recent_parameters(&json!({"count":10,"local_only":true})).unwrap(),
            (10, false, true)
        );
        for input in [
            json!({"count":-1}),
            json!({"count":1001}),
            json!({"count":0,"no_cache":"sometimes"}),
            json!({"count":0,"local_only":1}),
            json!({"count":10,"no_cache":true,"local_only":true}),
        ] {
            assert!(recent_parameters(&input).is_err(), "{input}");
        }
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    #[test]
    fn restart_delay_is_milliseconds_and_exit_keeps_its_extension_unit() {
        assert_eq!(
            lifecycle_delay("set_restart", &json!({"delay":2000})).unwrap(),
            Duration::from_secs(2)
        );
        assert_eq!(
            lifecycle_delay("set_restart", &json!({})).unwrap(),
            Duration::ZERO
        );
        assert_eq!(
            lifecycle_delay("bot_exit", &json!({"delay":2})).unwrap(),
            Duration::from_secs(2)
        );
        for delay in [json!(-1), json!(60001), Value::Null, json!(1.5)] {
            assert!(lifecycle_delay("set_restart", &json!({"delay":delay})).is_err());
        }
    }
}
