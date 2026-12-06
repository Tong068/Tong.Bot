//! Explicit local acceptance driver. Uses the real server, account and send path.
//! No credentials, packets, account identifiers or incoming messages in evidence.
use std::{io::Write, path::Path, time::Duration};
use tong_runtime::core::{self, Error, check, profile::Profile};

const GROUP: u32 = 1043469453;
const TEXT: &str = "Tong.Bot Mac 协议验收测试";

fn evidence(path: &Path, value: &serde_json::Value) -> core::Result<()> {
    // Each evidence name is single assignment, including the pre-send intent.
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|_| Error {
            code: "ACCEPTANCE_EVIDENCE_EXISTS_OR_IO",
        })?;
    file.write_all(value.to_string().as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|_| Error { code: "STATE_IO" })
}

async fn reconcile_before_recovery(
    account: &tong_runtime::account::Account,
    control: &Path,
) -> core::Result<()> {
    use tong_runtime::roster::{Kind, Snapshot};
    let original: serde_json::Value = serde_json::from_slice(
        &std::fs::read(control.join("send-started.json"))
            .map_err(|_| Error { code: "STATE_IO" })?,
    )
    .map_err(|_| Error {
        code: "ACCEPTANCE_EVIDENCE_INVALID",
    })?;
    let proof: serde_json::Value = serde_json::from_slice(
        &std::fs::read(control.join("not-written-reconciliation.json"))
            .map_err(|_| Error { code: "STATE_IO" })?,
    )
    .map_err(|_| Error {
        code: "ACCEPTANCE_EVIDENCE_INVALID",
    })?;
    check(
        proof["requestId"] == original["requestId"]
            && proof["oldProcessExited"] == true
            && proof["sentPackets"] == 3
            && proof["reason"] == "sign-future-stalled-before-business-dispatch",
        "ACCEPTANCE_RECONCILIATION_REQUIRED",
    )?;
    let since = original["timeMicros"].as_u64().ok_or(Error {
        code: "ACCEPTANCE_EVIDENCE_INVALID",
    })? / 1_000_000;
    let detail = account.roster(Kind::GroupDetail(GROUP), true, None).await?;
    let Snapshot::Detail(detail) = &*detail else {
        return Err(Error {
            code: "ACCEPTANCE_GROUP_DETAIL",
        });
    };
    let mut end = detail["last_sequence"]
        .as_u64()
        .filter(|v| *v > 0 && *v <= u32::MAX as u64)
        .ok_or(Error {
            code: "HISTORY_SEQUENCE_MISSING",
        })? as u32;
    let mut scanned = 0;
    let mut matches = 0;
    let mut covered = false;
    for _ in 0..12 {
        let start = end.saturating_sub(29).max(1);
        account.history_slot().await;
        let reply = account
            .request(
                core::history::GROUP.into(),
                core::history::group_request(GROUP, start, end)?,
            )
            .await
            .map_err(|e| Error { code: e.code })?;
        check(reply.return_code == 0, "HISTORY_SSO_REJECTED")?;
        let rows = core::history::group_response(&reply.body, GROUP, start, end)?;
        for m in rows {
            let seconds = m.time_seconds.parse::<u64>().map_err(|_| Error {
                code: "HISTORY_FORMAT",
            })?;
            scanned += 1;
            if seconds + 3 < since {
                covered = true;
            }
            if seconds + 3 >= since && m.text == TEXT {
                matches += 1;
            }
        }
        if covered || start == 1 {
            covered = true;
            break;
        }
        end = start - 1;
    }
    evidence(
        &control.join("pre-send-history.json"),
        &serde_json::json!({"group":GROUP,"scanned":scanned,"matchingMessages":matches,"coveredAttemptWindow":covered,"source":"qq-group-history"}),
    )?;
    check(
        covered && matches == 0,
        "ACCEPTANCE_RECONCILIATION_UNSETTLED",
    )
}

async fn send_once(
    account: &tong_runtime::account::Account,
    control: &Path,
    recovery: bool,
) -> core::Result<()> {
    if recovery {
        reconcile_before_recovery(account, control).await?;
    }
    let prefix = if recovery { "send-recovery" } else { "send" };
    let state = account.status().await;
    check(
        state.online
            && state.registered
            && state.heartbeat_count > 0
            && state.verified_at.is_some(),
        "ACCEPTANCE_NOT_ONLINE",
    )?;
    let request_id = uuid::Uuid::new_v4().to_string();
    // This durable create_new MUST finish before calling the send chain. Any
    // crash, unknown outcome or rerun retains the marker and forbids a resend.
    evidence(
        &control.join(format!("{prefix}-started.json")),
        &serde_json::json!({
            "state":"initiated","group":GROUP,"text":TEXT,"requestId":request_id,
            "generation":state.generation,"heartbeatCount":state.heartbeat_count,
            "verifiedAt":state.verified_at,"timeMicros":core::clock_micros()?,
        }),
    )?;
    let result = tokio::time::timeout(
        Duration::from_secs(90),
        account.send(
            core::message::SendText {
                target: core::message::Target::Group {
                    group_uin: GROUP.to_string(),
                },
                text: TEXT.into(),
            },
            request_id,
        ),
    )
    .await
    .unwrap_or(Err(tong_runtime::transport::RequestError {
        code: "ACCEPTANCE_SEND_TIMEOUT",
        delivery: tong_runtime::transport::Delivery::Unknown,
    }));
    let receipt = match result {
        Ok(receipt) => receipt,
        Err(e) => {
            evidence(
                &control.join(format!("{prefix}-result.json")),
                &serde_json::json!({"code":e.code,"delivery":format!("{:?}",e.delivery)}),
            )?;
            tracing::warn!(operation="mac-acceptance-send",code=e.code,delivery=?e.delivery);
            return Ok(());
        }
    };
    evidence(
        &control.join(format!("{prefix}-result.json")),
        &serde_json::to_value(&receipt).unwrap(),
    )?;
    tracing::info!(operation="mac-acceptance-send",delivery=receipt.delivery,code=receipt.reason,message_sequence=?receipt.message_sequence);
    if let Some(sequence) = receipt
        .message_sequence
        .as_deref()
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|s| *s > 0)
    {
        let reconciliation = async {
            account.history_slot().await;
            check(account.status().await.generation == state.generation,"HISTORY_CONNECTION_CHANGED")?;
            let reply = account.request(core::history::GROUP.into(),core::history::group_request(GROUP,sequence,sequence)?).await.map_err(|e|Error {code:e.code})?;
            check(reply.return_code == 0,"HISTORY_SSO_REJECTED")?;
            let rows=core::history::group_response(&reply.body,GROUP,sequence,sequence)?;
            let own_uid=account.own_uid()?;
            let matches=rows.iter().filter(|m|m.sender_uid.as_deref()==Some(own_uid.as_str()) && m.text==TEXT && m.complete_text).count();
            Ok::<_, Error>(serde_json::json!({"source":"qq-group-history","sequence":sequence,"matchingMessages":matches,"verified":matches==1}))
        }.await;
        let result = reconciliation.unwrap_or_else(
            |e| serde_json::json!({"source":"qq-group-history","verified":false,"code":e.code}),
        );
        evidence(&control.join("history-result.json"), &result)?;
        tracing::info!(
            operation = "mac-acceptance-history",
            verified = result["verified"].as_bool().unwrap_or(false)
        );
    }
    Ok(())
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let _logs = tong_runtime::logging::init().expect("logging");
    if let Err(e) = run().await {
        tracing::error!(operation = "mac-acceptance", code = e.code);
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

async fn run() -> core::Result<()> {
    check(
        std::env::var("TONG_MAC_ACCEPTANCE").as_deref() == Ok("local-authorized"),
        "ACCEPTANCE_OPT_IN_REQUIRED",
    )?;
    let root = std::env::current_dir().map_err(|_| Error { code: "STATE_IO" })?;
    let control = root.join(".private/mac-acceptance");
    std::fs::create_dir_all(&control).map_err(|_| Error { code: "STATE_IO" })?;
    let app = tong_server::open_client(tong_server::Config {
        private_dir: root.join(".private/tong-client"),
        ui_dir: root.join("web/dist"),
        log_messages: false,
        max_requests: 32,
    })?;
    let manager = app.manager.as_ref().unwrap().clone();
    // Reconcile valid tickets with the registry before creating the runtime owner.
    manager.snapshot().await;
    let records = manager.records().await;
    let mac = records
        .iter()
        .filter(|r| r.profile == Profile::Mac)
        .collect::<Vec<_>>();
    check(mac.len() == 1, "ACCEPTANCE_SINGLE_MAC_REQUIRED")?;
    let id = mac[0].id;
    let has_session =
        tong_runtime::store::read_private(&manager.root_for(mac[0]), "session-state.json")?
            .is_some();
    let account = manager.account(Some(id)).await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080")
        .await
        .map_err(|_| Error {
            code: "LISTEN_FAILED",
        })?;
    let router = tong_server::router(app.clone());
    let cancel = app.stop.clone();
    let server = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(cancel.cancelled_owned())
            .await
    });
    tracing::info!(
        operation = "mac-acceptance",
        code = "LOCAL_SERVER_READY",
        profile = Profile::Mac.id()
    );
    let result = async {
        if std::env::var("TONG_MAC_ACCEPTANCE_LOGIN").as_deref() == Ok("device-confirm") {
            account.confirm_device().await?;
        } else if std::env::var("TONG_MAC_ACCEPTANCE_LOGIN").as_deref() == Ok("renew-qr") {
            account.renew_qr().await?;
        } else {
            manager.start(Some(id), !has_session).await?;
        }
        let mut previous = String::new();
        let mut qr_saved = false;
        let recovery =
            std::env::var("TONG_MAC_ACCEPTANCE_RECOVERY").as_deref() == Ok("reconcile-not-written");
        let mut send_checked = control
            .join(if recovery {
                "send-recovery-started.json"
            } else {
                "send-started.json"
            })
            .exists();
        loop {
            let s = account.status().await;
            let state = serde_json::json!({"state":s.state,"code":s.code,"online":s.online,
                "registered":s.registered,"tokenReady":s.token_ready,"generation":s.generation,
                "heartbeatCount":s.heartbeat_count,"verifiedAt":s.verified_at})
            .to_string();
            if state != previous {
                tracing::info!(operation="mac-acceptance", state=%s.state, code=%s.code,
                    online=s.online, registered=s.registered, generation=s.generation,
                    heartbeat_count=s.heartbeat_count);
                std::fs::write(control.join("status.json"), &state)
                    .map_err(|_| Error { code: "STATE_IO" })?;
                previous = state;
            }
            if control.join("shutdown").exists() || app.stop.is_cancelled() {
                break;
            }
            if !qr_saved && let Ok(qr) = account.qr().await {
                let path = control.join(format!("qr-{}.png", core::clock_micros()?));
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(path)
                    .map_err(|_| Error { code: "STATE_IO" })?;
                file.write_all(&qr.image)
                    .and_then(|_| file.sync_all())
                    .map_err(|_| Error { code: "STATE_IO" })?;
                qr_saved = true;
            }
            // Keep the real management page available after a rejected attempt.
            // No automatic login retry; only explicit UI actions can restart it.
            if s.online && !send_checked && control.join("send-authorized").exists() {
                send_checked = true;
                send_once(&account, &control, recovery).await?;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Ok(())
    }
    .await;
    app.stop.cancel();
    let closed = app.close().await;
    drop(account);
    drop(manager);
    let _ = tokio::time::timeout(Duration::from_secs(5), server).await;
    result.and(closed)
}

#[test]
fn durable_intent_cannot_be_reused_after_a_crash_or_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("send-started.json");
    let intent = serde_json::json!({"state":"initiated","group":GROUP,"text":TEXT});
    evidence(&path, &intent).unwrap();
    assert!(evidence(&path, &intent).is_err());
    assert_eq!(std::fs::read_to_string(path).unwrap(), intent.to_string());
}
