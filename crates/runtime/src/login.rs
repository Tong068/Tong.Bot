use crate::{
    account::Session,
    core::{self, Error, Result, check, login, sso},
    store::Store,
    transport::Connection,
};
use serde::Serialize;
use serde_json::json;
use std::{sync::Arc, time::Duration};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
mod easy;
mod password;
mod prepare;
mod saved;
mod verification;
pub(crate) use easy::resume;
pub(crate) use easy::{DeviceUi, resume_device};
pub(crate) use password::{Credentials, perform_password};
pub(crate) use saved::restore;
pub(crate) use verification::Verification;
pub use verification::{Answer, Challenge};
/// A prepared socket with a D2 decoder, held at the EasyLogin or Alive reply
/// until the account installs its observer. Saved tickets still require
/// registration and a validated heartbeat; this socket is not online proof.
pub(crate) struct ReadyConnection {
    pub conn: Connection,
    pub started: u64,
    pub family: u8,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QrImage {
    pub image: Vec<u8>,
    pub expires_at: u64,
}
pub async fn family() -> Result<u8> {
    if cfg!(feature = "synthetic-peer") {
        return Ok(1); // The fixture runs on IPv4 loopback.
    }
    let mut bits = 0;
    for (bind, target, bit) in [
        ("0.0.0.0:0", "8.8.8.8:20480", 1),
        ("[::]:0", "[2000::]:20480", 2),
    ] {
        if let Ok(s) = tokio::net::UdpSocket::bind(bind).await
            && s.connect(target).await.is_ok()
        {
            bits |= bit
        }
    }
    Ok(bits)
}
pub async fn perform(
    store: &Store,
    endpoint: &crate::remote::Endpoint,
    expected_uin: &str,
    cancel: &CancellationToken,
    qr: Arc<Mutex<Option<QrImage>>>,
    events: crate::Events,
    status: Arc<std::sync::Mutex<crate::account::Status>>,
) -> Result<(Session, Option<crate::remote::Context>)> {
    perform_on(
        store,
        endpoint,
        expected_uin,
        cancel,
        qr,
        events,
        status,
        "msfwifi.3g.qq.com:8080",
        login::fresh_keys,
    )
    .await
}
type LoginOwner = crate::manager::identity::Lease;
type OwnedLogin = (Session, Option<crate::remote::Context>, Option<LoginOwner>);

#[allow(clippy::too_many_arguments)]
pub(crate) async fn perform_with_identity(
    store: &Store,
    endpoint: &crate::remote::Endpoint,
    expected_uin: &str,
    cancel: &CancellationToken,
    qr: Arc<Mutex<Option<QrImage>>>,
    events: crate::Events,
    status: Arc<std::sync::Mutex<crate::account::Status>>,
    owner: Option<LoginOwner>,
) -> Result<OwnedLogin> {
    perform_inner(
        store,
        endpoint,
        expected_uin,
        cancel,
        qr,
        events,
        status,
        "msfwifi.3g.qq.com:8080",
        login::fresh_keys,
        owner,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn perform_on(
    store: &Store,
    endpoint: &crate::remote::Endpoint,
    expected_uin: &str,
    cancel: &CancellationToken,
    qr: Arc<Mutex<Option<QrImage>>>,
    events: crate::Events,
    status: Arc<std::sync::Mutex<crate::account::Status>>,
    address: &str,
    keys: fn() -> Result<login::LoginKeys>,
) -> Result<(Session, Option<crate::remote::Context>)> {
    perform_inner(
        store,
        endpoint,
        expected_uin,
        cancel,
        qr,
        events,
        status,
        address,
        keys,
        None,
    )
    .await
    .map(|(session, signer, _)| (session, signer))
}

#[allow(clippy::too_many_arguments)]
async fn perform_inner(
    store: &Store,
    endpoint: &crate::remote::Endpoint,
    expected_uin: &str,
    cancel: &CancellationToken,
    qr: Arc<Mutex<Option<QrImage>>>,
    events: crate::Events,
    status: Arc<std::sync::Mutex<crate::account::Status>>,
    address: &str,
    keys: fn() -> Result<login::LoginKeys>,
    owner: Option<LoginOwner>,
) -> Result<OwnedLogin> {
    check(
        !cfg!(feature = "synthetic-peer"),
        "SYNTHETIC_LOGIN_DISABLED",
    )?;
    let mut device = crate::device::Device::load(store)?;
    let profile = core::profile::Profile::parse(&device.profile)?;
    let family = family().await?;
    // Only explicit renewal reaches QR with saved tickets. Keep that validated
    // Mac owner identity; a new instance still starts anonymously. Never borrow
    // another profile's tickets or an identity supplied only by the UI.
    let qr_uin = if profile == core::profile::Profile::Mac {
        match store.read("session-state.json")? {
            Some(bytes) => {
                let saved = Session::parse(&bytes)?;
                check(
                    saved.profile == device.profile
                        && saved.device_id == device.device_id
                        && saved.device_name == device.device_name
                        && (expected_uin == "0" || saved.uin == expected_uin),
                    "SESSION_BINDING_MISMATCH",
                )?;
                saved.uin.parse::<u32>().map_err(|_| Error {
                    code: "SESSION_STATE_FORMAT",
                })?
            }
            None => 0,
        }
    } else {
        0
    };
    let (mut signer, mut conn) = prepare::open_connection(
        profile,
        address,
        cancel,
        prepare::timed(
            profile,
            "signer_open",
            crate::remote::cancellable(cancel, async {
                if qr_uin == 0 {
                    endpoint.open(&device, "0").await
                } else {
                    endpoint.open_mac_qr_renewal(&device, qr_uin).await
                }
            }),
        ),
    )
    .await?;
    let mut permit = owner;
    let result=async {
        if let Some(guid)=signer.mac_guid() {device.bind_sdk_guid(store,guid)?;}
        let guid: [u8;16]=hex::decode(&device.device_id).map_err(|_|Error{code:"DEVICE_STATE_INVALID"})?.try_into().map_err(|_|Error{code:"DEVICE_STATE_INVALID"})?;
        let key_source=keys;
        let mut keys = key_source()?;
        signer.connected(&conn).await?;
        let mut started = core::clock_micros()? / 1_000_000;
        let mut oicq_seq = 0u16;
        let mut mode = 2;
        alive(profile,qr_uin,&conn,&device.device_id,started,&mut mode,cancel).await?;
        let begin=tokio::time::Instant::now();let epoch=core::clock_micros()?/1000;
        let fetch=exchange(profile,&conn,&mut signer,&keys,&device.device_id,started,family,qr_uin,0x812,&mut oicq_seq,&mut mode,"qr_fetch",&login::qr_transport_profile(profile,&login::qr_fetch_for_account(profile,&guid,&device.device_name,profile.sub_app_id(),qr_uin)?,started as u32)?,cancel).await?;
        let code=login::decode_qr_profile(profile,&fetch).inspect_err(|error| {
            if profile == core::profile::Profile::Mac {
                tracing::warn!(operation="mac-login", profile=profile.id(), phase="qr_fetch", command="wtlogin.trans_emp", connection_generation=conn.generation(), decode_layer="qr", code=error.code);
                match login::mac_qr_metadata_shape(&fetch) {
                    Ok(fields) => for field in fields {
                        tracing::warn!(operation="mac-login", profile=profile.id(), phase="qr_fetch", command="wtlogin.trans_emp", connection_generation=conn.generation(), decode_layer=field.layer, field_number=field.number, wire_type=field.wire, length=field.length, code=error.code);
                    },
                    Err(shape_error) => tracing::warn!(operation="mac-login", decode_layer="qr.shape", code=shape_error.code),
                }
            }
        })?;signer.login_completed(json!({"kind":"qr_available"})).await?;store.write("qrcode.png",&code.image)?;
        *qr.lock().await=Some(QrImage{image:code.image.clone(),expires_at:epoch+code.expires as u64*1000});
        login_state(&status,&events,"waiting-for-scan","QR_READY").await;
        let (uin,tickets)=loop{tokio::select!{_=cancel.cancelled()=>return Err(Error{code:"ABORTED"}),_=tokio::time::sleep(Duration::from_secs(code.interval as u64))=>{}}
            check(begin.elapsed()<Duration::from_secs(code.expires as u64),"QR_EXPIRED")?;
            // Cold anonymous reports must also progress while the user scans.
            // The owner controls due times/backoff; token_ready is not report completion.
            if signer.is_mac(){pump(profile,&conn,&mut signer,&device.device_id,started,family,cancel).await?;}
            if conn.idle().await>Duration::from_secs(10){alive(profile,qr_uin,&conn,&device.device_id,started,&mut mode,cancel).await?;}
            let body=login::qr_transport_profile(profile,&login::qr_poll_for_account(profile,&code.signature,qr_uin)?,(core::clock_micros()?/1_000_000) as u32)?;
            let reply=exchange(profile,&conn,&mut signer,&keys,&device.device_id,started,family,qr_uin,0x812,&mut oicq_seq,&mut mode,"qr_poll",&body,cancel).await?;
            match login::decode_poll_profile(profile,&reply)? {
                login::Poll::Confirmed { uin, tickets } => {
                    let confirmed = uin.to_string();
                    check((qr_uin == 0 || qr_uin == uin) && (expected_uin == "0" || expected_uin == confirmed), "LOGIN_ACCOUNT_MISMATCH")?;
                    if let Some(lease) = &mut permit {
                        crate::remote::cancellable(cancel, lease.confirm(&confirmed)).await?;
                    }
                    signer.login_completed(json!({"kind":"qr_confirmed","uin":uin})).await?;
                    break (uin, tickets);
                }
                login::Poll::Expired=>{signer.login_completed(json!({"kind":"qr_expired"})).await?;return Err(Error{code:"QR_EXPIRED"})},
                login::Poll::Cancelled=>{signer.login_completed(json!({"kind":"rejected"})).await?;return Err(Error{code:"QR_CANCELLED"})},
                login::Poll::Confirmation=>{signer.login_completed(json!({"kind":"qr_waiting"})).await?;login_state(&status,&events,"waiting-for-confirmation","QR_SCANNED").await;},
                login::Poll::Waiting=>{signer.login_completed(json!({"kind":"qr_waiting"})).await?;}
            }
        };
        // Same cold signer, new independently generated login ECDH and TCP connection.
        check(expected_uin == "0" || uin.to_string()==expected_uin,"LOGIN_ACCOUNT_MISMATCH")?;
        if let Some(existing)=store.read("session-state.json")?{check(Session::parse(&existing)?.uin==uin.to_string(),"SESSION_BINDING_MISMATCH")?;}
        events.set_log_uin(&uin.to_string());*qr.lock().await=None;login_state(&status,&events,"authenticating","A1_STARTED").await;conn.close().await;keys=key_source()?;oicq_seq=0;
        conn=prepare::timed(profile,"a1_tcp_connect",async {Connection::connect(address,2,None,cancel).await.map_err(|e|Error{code:e.code})}).await?;signer.connected(&conn).await?;started=core::clock_micros()?/1_000_000;alive(profile,uin,&conn,&device.device_id,started,&mut mode,cancel).await?;
        let body=login::a1_profile(profile,uin,profile.sub_app_id(),&guid,&device.device_name,&tickets)?;
        let reply=exchange(profile,&conn,&mut signer,&keys,&device.device_id,started,family,uin,0x810,&mut oicq_seq,&mut mode,"a1",&body,cancel).await?;
        let key=tickets.get(&0x1e).unwrap().as_slice().try_into().map_err(|_|Error{code:"A1_KEY_LENGTH"})?;let issued=login::decode_a1(&reply,key)?;
        let s=Session{schema:1,format:"Tong/session/v1".into(),profile:profile.id().into(),phase:"tickets-issued".into(),device_id:device.device_id.clone(),device_name:device.device_name.clone(),sso_app_id:profile.sub_app_id(),uin:uin.to_string(),authenticated:false,registered:false,
            d2:hex::encode(&issued.tickets[&0x143]),d2_key:hex::encode(&issued.tickets[&0x305]),tgt:hex::encode(&issued.tickets[&0x10a]),ticket_tlvs:issued.tickets.into_iter().map(|(k,v)|(k.to_string(),hex::encode(v))).collect(),outer_tlvs:issued.outer.into_iter().map(|(k,v)|(k.to_string(),hex::encode(v))).collect(),signing_mode:Some(mode),issued_at:Some(time::OffsetDateTime::now_utc().format(&time::format_description::well_known::Rfc3339).map_err(|_|Error{code:"CLOCK_FORMAT"})?),verified_at:None};
        let bytes=serde_json::to_vec(&s).unwrap();Session::parse(&bytes)?;signer.login_completed(json!({"kind":"succeeded","uin":uin,"uid":s.uid()?})).await?;signer.initialize_account().await?;store.write("session-state.json",&bytes)?;tracing::info!(operation="login",state="tickets-issued",code="TICKETS_ISSUED");conn.close().await;Ok(s)
    }.await;
    *qr.lock().await = None;
    if result.is_ok() {
        return result.map(|session| (session, Some(signer), permit));
    }
    signer.close().await;
    result.map(|session| (session, None, permit))
}
async fn alive(
    profile: core::profile::Profile,
    uin: u32,
    c: &Connection,
    device: &str,
    started: u64,
    mode: &mut u8,
    cancel: &CancellationToken,
) -> Result<()> {
    let seq = c.sequence().map_err(|e| Error { code: e.code })?;
    mac_phase_started(profile, "alive", sso::ALIVE, c, seq);
    let r = c
        .exchange(
            seq,
            sso::ALIVE,
            if profile == core::profile::Profile::Mac {
                sso::alive_mac(seq, device, started, None, uin)?
            } else {
                sso::alive_for(profile, seq, device, started, None)?
            },
            Duration::from_secs(3),
            cancel,
        )
        .await
        .map_err(|e| mac_transport_error(profile, "alive", sso::ALIVE, c, seq, e))?;
    if profile == core::profile::Profile::Mac {
        sso::check_alive_mac(&r, uin)
    } else {
        sso::check_alive(&r)
    }?;
    if profile == core::profile::Profile::Mac {
        Ok(())
    } else {
        sso::observe_policy(mode, &r.reserve)
    }
}
#[allow(clippy::too_many_arguments)]
async fn exchange(
    profile: core::profile::Profile,
    c: &Connection,
    signer: &mut crate::remote::Context,
    keys: &login::LoginKeys,
    device: &str,
    started: u64,
    family: u8,
    uin: u32,
    command: u16,
    oicq_seq: &mut u16,
    mode: &mut u8,
    operation: &str,
    body: &[u8],
    cancel: &CancellationToken,
) -> Result<Vec<u8>> {
    prepare::timed(profile, operation, async {
    check(!cancel.is_cancelled(), "ABORTED")?;
    if signer.is_mac() {
        ensure_mac_security(profile, c, signer, device, started, family, cancel)
            .await
            .inspect_err(|e| {
                tracing::warn!(operation = "mac-login", phase = "security", code = e.code);
            })?;
    } else {
        pump(profile, c, signer, device, started, family, cancel).await?;
    }
    let seq = c.sequence().map_err(|e| Error { code: e.code })?;
    let oq = *oicq_seq;
    *oicq_seq = oicq_seq.checked_add(1).ok_or(Error {
        code: "OICQ_SEQUENCE_EXHAUSTED",
    })?;
    let name = if command == 0x812 {
        "wtlogin.trans_emp"
    } else {
        "wtlogin.login"
    };
    let inner = login::oicq_profile(profile, body, command, oq, uin, keys)?;
    let signature = crate::remote::cancellable(
        cancel,
        signer.sign_login(
            operation,
            uin,
            name,
            &inner,
            seq,
            &uuid::Uuid::new_v4().to_string(),
        ),
    )
    .await?;
    if command == 0x810 {
        c.finish_after(seq);
    }
    let reserve = sso::reserve_for(profile, device, started, None, true)?;
    let frame = sso::encode_login_with_uin(
        &sso::Request {
            command: name,
            sequence: seq,
            body: &inner,
            app_id: profile.sub_app_id(),
            device,
            reserve: &reserve,
            family,
        },
        uin,
        &signature,
    )?;
    mac_phase_started(profile, operation, name, c, seq);
    let r = signer
        .exchange_signed(c, None, seq, name, frame, Duration::from_secs(15), cancel)
        .await
        .map_err(|e| mac_transport_error(profile, operation, name, c, seq, e))?;
    check(
        r.return_code == 0 && r.error_message.is_empty() && r.error_trailer.is_empty(),
        "LOGIN_SSO_REJECTED",
    )?;
    if profile == core::profile::Profile::Linux {
        sso::observe_policy(mode, &r.reserve)?;
    }
    login::decode_oicq_profile(profile, &r.body, command, oq, uin, keys).inspect_err(|error| {
        if profile == core::profile::Profile::Mac {
            // Only the three public discriminator bytes; never dump a packet,
            // server key, decrypted QR material or account/ticket data.
            let header = r.body.get(13..16).filter(|_| r.body.first() == Some(&2));
            tracing::warn!(operation="mac-login", phase=operation, decode_layer="oicq", code=error.code,
                response_flag=?header.map(|h|h[0]), response_encryption=?header.map(|h|h[1]),
                response_state=?header.map(|h|h[2]));
        }
    })
    }).await
}

/// One serial SDK task on the live cold QQ connection, including anonymous O3.
async fn pump(
    profile: core::profile::Profile,
    c: &Connection,
    signer: &mut crate::remote::Context,
    device: &str,
    started: u64,
    family: u8,
    cancel: &CancellationToken,
) -> Result<()> {
    if !signer.task_ready() {
        return Ok(());
    }
    let seq = c.sequence().map_err(|e| Error { code: e.code })?;
    let Some(p) = crate::remote::cancellable(cancel, signer.next(seq)).await? else {
        return Ok(());
    };
    let result = async {
        let uin = signer.transport_uin()?;
        let reserve = sso::reserve_for(profile, device, started, None, true)?;
        let wire = sso::encode_sign_task(
            &sso::Request {
                command: &p.command,
                sequence: seq,
                body: &p.body,
                app_id: profile.sub_app_id(),
                device,
                reserve: &reserve,
                family,
            },
            uin,
            &p.signature,
        )?;
        let phase = if p.kind == crate::remote::TaskKind::Report {
            "report"
        } else {
            "security"
        };
        mac_phase_started(profile, phase, &p.command, c, seq);
        let r = signer
            .exchange_signed(
                c,
                Some(&p),
                seq,
                &p.command,
                wire,
                Duration::from_secs(15),
                cancel,
            )
            .await
            .map_err(|e| mac_transport_error(profile, phase, &p.command, c, seq, e))?;
        check(
            r.encryption == 2 && r.uin == uin.to_string(),
            "SIGNING_CALLBACK_BINDING",
        )?;
        signer.submit(&p, &r).await
    }
    .await;
    if result.is_err() {
        if profile == core::profile::Profile::Mac {
            tracing::warn!(
                operation = "mac-sdk-task",
                command = %p.command,
                code = result.as_ref().err().unwrap().code
            );
        }
        signer.unresolved().await?;
    }
    result
}

fn mac_phase_started(
    profile: core::profile::Profile,
    phase: &str,
    command: &str,
    c: &Connection,
    seq: u32,
) {
    if profile == core::profile::Profile::Mac {
        tracing::info!(
            operation = "mac-login",
            phase,
            command,
            sequence = seq,
            connection_generation = c.generation(),
            code = "QQ_EXCHANGE_STARTED"
        );
    }
}
fn mac_transport_error(
    profile: core::profile::Profile,
    phase: &str,
    command: &str,
    c: &Connection,
    seq: u32,
    error: crate::transport::RequestError,
) -> Error {
    if profile == core::profile::Profile::Linux {
        return Error { code: error.code };
    }
    // HTTP ambiguity retains SIGNING_HTTP_OUTCOME_UNKNOWN. Only a QQ reply
    // timeout gets a phase-specific code; delivery remains visible in safe logs.
    let code = if error.code == "REQUEST_TIMEOUT" {
        match phase {
            "alive" => "MAC_ALIVE_TIMEOUT",
            "security" => "MAC_SECURITY_TIMEOUT",
            "report" => "MAC_REPORT_TIMEOUT",
            "qr_fetch" => "MAC_QR_FETCH_TIMEOUT",
            "qr_poll" => "MAC_QR_POLL_TIMEOUT",
            "a1" => "MAC_A1_TIMEOUT",
            "key_exchange" => "MAC_KEY_EXCHANGE_TIMEOUT",
            "easy_login" => "MAC_EASY_LOGIN_TIMEOUT",
            "device_login" => "MAC_DEVICE_LOGIN_TIMEOUT",
            _ => error.code,
        }
    } else {
        error.code
    };
    tracing::warn!(operation="mac-login", phase, command, sequence=seq,
        connection_generation=c.generation(), code, cause=error.code, delivery=?error.delivery);
    Error { code }
}

async fn login_state(
    status: &Arc<std::sync::Mutex<crate::account::Status>>,
    events: &crate::Events,
    state: &str,
    code: &str,
) {
    let mut status = status.lock().unwrap();
    status.state = state.into();
    status.code = code.into();
    events.publish("account", serde_json::json!(*status));
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn ensure_mac_security(
    profile: core::profile::Profile,
    c: &Connection,
    signer: &mut crate::remote::Context,
    device: &str,
    started: u64,
    family: u8,
    cancel: &CancellationToken,
) -> Result<()> {
    // Bounded config/token advancement. A progress snapshot never skips actual authentication.
    for _ in 0..4 {
        if signer.token_ready() {
            return Ok(());
        }
        if !signer.task_ready() {
            break;
        }
        pump(profile, c, signer, device, started, family, cancel).await?;
    }
    check(
        signer.token_ready(),
        "SECURITY_AUTHENTICATED_TOKEN_UNAVAILABLE",
    )
}

#[cfg(test)]
#[path = "login/mac_tests.rs"]
mod mac_tests;

#[cfg(test)]
#[path = "login/prepare_tests.rs"]
mod prepare_tests;
