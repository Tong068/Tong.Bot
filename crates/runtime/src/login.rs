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
pub(crate) use easy::resume;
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
    status: Arc<Mutex<crate::account::Status>>,
) -> Result<(Session, Option<crate::remote::Context>)> {
    check(
        !cfg!(feature = "synthetic-peer"),
        "SYNTHETIC_LOGIN_DISABLED",
    )?;
    let device = crate::device::Device::load(store)?;
    let guid: [u8; 16] = hex::decode(&device.device_id).unwrap().try_into().unwrap();
    let family = family().await?;
    let mut signer = crate::remote::cancellable(cancel, endpoint.open(&device, "0")).await?;
    let result=async {
        let mut keys = login::fresh_keys()?;
        let mut conn = Connection::connect("msfwifi.3g.qq.com:8080", 1, None, cancel)
            .await
            .map_err(|e| Error { code: e.code })?;
        signer.connected(&conn).await?;
        let mut started = core::clock_micros()? / 1_000_000;
        let mut oicq_seq = 0u16;
        let mut mode = 2;
        alive(&conn,&device.device_id,started,&mut mode,cancel).await?;
        let begin=tokio::time::Instant::now();let epoch=core::clock_micros()?/1000;
        let fetch=exchange(&conn,&mut signer,&keys,&device.device_id,started,family,0,0x812,&mut oicq_seq,&mut mode,"qr_fetch",&login::qr_transport(&login::qr_fetch(&guid,&device.device_name,537403759)?,started as u32)?,cancel).await?;
        let code=login::decode_qr(&fetch)?;signer.login_completed(json!({"kind":"qr_available"})).await?;store.write("qrcode.png",&code.image)?;
        *qr.lock().await=Some(QrImage{image:code.image.clone(),expires_at:epoch+code.expires as u64*1000});
        login_state(&status,&events,"waiting-for-scan","QR_READY").await;
        let (uin,tickets)=loop{tokio::select!{_=cancel.cancelled()=>return Err(Error{code:"ABORTED"}),_=tokio::time::sleep(Duration::from_secs(code.interval as u64))=>{}}
            check(begin.elapsed()<Duration::from_secs(code.expires as u64),"QR_EXPIRED")?;
            if conn.idle().await>Duration::from_secs(10){alive(&conn,&device.device_id,started,&mut mode,cancel).await?;}
            let body=login::qr_transport(&login::qr_poll(&code.signature)?,(core::clock_micros()?/1_000_000) as u32)?;
            let reply=exchange(&conn,&mut signer,&keys,&device.device_id,started,family,0,0x812,&mut oicq_seq,&mut mode,"qr_poll",&body,cancel).await?;
            match login::decode_poll(&reply)? {login::Poll::Confirmed{uin,tickets}=>{signer.login_completed(json!({"kind":"qr_confirmed","uin":uin})).await?;break (uin,tickets)},login::Poll::Expired=>{signer.login_completed(json!({"kind":"qr_expired"})).await?;return Err(Error{code:"QR_EXPIRED"})},login::Poll::Cancelled=>{signer.login_completed(json!({"kind":"rejected"})).await?;return Err(Error{code:"QR_CANCELLED"})},login::Poll::Confirmation=>{signer.login_completed(json!({"kind":"qr_waiting"})).await?;login_state(&status,&events,"waiting-for-confirmation","QR_SCANNED").await;},login::Poll::Waiting=>{signer.login_completed(json!({"kind":"qr_waiting"})).await?;}}
        };
        // Same cold signer, new independently generated login ECDH and TCP connection.
        check(expected_uin == "0" || uin.to_string()==expected_uin,"LOGIN_ACCOUNT_MISMATCH")?;
        if let Some(existing)=store.read("session-state.json")?{check(Session::parse(&existing)?.uin==uin.to_string(),"SESSION_BINDING_MISMATCH")?;}
        *qr.lock().await=None;login_state(&status,&events,"authenticating","A1_STARTED").await;conn.close().await;keys=login::fresh_keys()?;oicq_seq=0;
        conn=Connection::connect("msfwifi.3g.qq.com:8080",2,None,cancel).await.map_err(|e|Error{code:e.code})?;signer.connected(&conn).await?;started=core::clock_micros()?/1_000_000;alive(&conn,&device.device_id,started,&mut mode,cancel).await?;
        let body=login::a1(uin,537403759,&guid,&device.device_name,&tickets)?;
        let reply=exchange(&conn,&mut signer,&keys,&device.device_id,started,family,uin,0x810,&mut oicq_seq,&mut mode,"a1",&body,cancel).await?;
        let key=tickets.get(&0x1e).unwrap().as_slice().try_into().map_err(|_|Error{code:"A1_KEY_LENGTH"})?;let issued=login::decode_a1(&reply,key)?;
        let s=Session{schema:1,format:"Tong/session/v1".into(),profile:core::PROFILE.into(),phase:"tickets-issued".into(),device_id:device.device_id.clone(),device_name:device.device_name.clone(),sso_app_id:537403759,uin:uin.to_string(),authenticated:false,registered:false,
            d2:hex::encode(&issued.tickets[&0x143]),d2_key:hex::encode(&issued.tickets[&0x305]),tgt:hex::encode(&issued.tickets[&0x10a]),ticket_tlvs:issued.tickets.into_iter().map(|(k,v)|(k.to_string(),hex::encode(v))).collect(),outer_tlvs:issued.outer.into_iter().map(|(k,v)|(k.to_string(),hex::encode(v))).collect(),signing_mode:Some(mode),issued_at:Some(time::OffsetDateTime::now_utc().format(&time::format_description::well_known::Rfc3339).map_err(|_|Error{code:"CLOCK_FORMAT"})?),verified_at:None};
        let bytes=serde_json::to_vec(&s).unwrap();Session::parse(&bytes)?;signer.login_completed(json!({"kind":"succeeded","uin":uin,"uid":s.uid()?})).await?;signer.initialize_account().await?;store.write("session-state.json",&bytes)?;tracing::info!(operation="login",state="tickets-issued",code="TICKETS_ISSUED");conn.close().await;Ok(s)
    }.await;
    *qr.lock().await = None;
    if result.is_ok() {
        return result.map(|session| (session, Some(signer)));
    }
    signer.close().await;
    result.map(|session| (session, None))
}
async fn alive(
    c: &Connection,
    device: &str,
    started: u64,
    mode: &mut u8,
    cancel: &CancellationToken,
) -> Result<()> {
    let seq = c.sequence().map_err(|e| Error { code: e.code })?;
    let r = c
        .exchange(
            seq,
            sso::ALIVE,
            sso::alive(seq, device, started, None)?,
            Duration::from_secs(3),
            cancel,
        )
        .await
        .map_err(|e| Error { code: e.code })?;
    sso::check_alive(&r)?;
    sso::observe_policy(mode, &r.reserve)
}
#[allow(clippy::too_many_arguments)]
async fn exchange(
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
    check(!cancel.is_cancelled(), "ABORTED")?;
    pump(c, signer, device, started, family, cancel).await?;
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
    let inner = login::oicq(body, command, oq, uin, keys)?;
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
    let reserve = sso::reserve(device, started, None, true)?;
    let frame = sso::encode_login(
        &sso::Request {
            command: name,
            sequence: seq,
            body: &inner,
            app_id: 537403759,
            device,
            reserve: &reserve,
            family,
        },
        &signature,
    )?;
    let r = signer
        .exchange_signed(c, None, seq, name, frame, Duration::from_secs(15), cancel)
        .await
        .map_err(|e| Error { code: e.code })?;
    check(
        r.return_code == 0 && r.error_message.is_empty() && r.error_trailer.is_empty(),
        "LOGIN_SSO_REJECTED",
    )?;
    sso::observe_policy(mode, &r.reserve)?;
    login::decode_oicq(&r.body, command, oq, uin, keys)
}

/// One serial SDK task on the live cold QQ connection, including anonymous O3.
async fn pump(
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
        let reserve = sso::reserve(device, started, None, true)?;
        let wire = sso::encode_sign_task(
            &sso::Request {
                command: &p.command,
                sequence: seq,
                body: &p.body,
                app_id: 537403759,
                device,
                reserve: &reserve,
                family,
            },
            uin,
            &p.signature,
        )?;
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
            .map_err(|e| Error { code: e.code })?;
        check(
            r.encryption == 2 && r.uin == uin.to_string(),
            "SIGNING_CALLBACK_BINDING",
        )?;
        signer.submit(&p, &r).await
    }
    .await;
    if result.is_err() {
        signer.unresolved().await?;
    }
    result
}

async fn login_state(
    status: &Arc<Mutex<crate::account::Status>>,
    events: &crate::Events,
    state: &str,
    code: &str,
) {
    let mut status = status.lock().await;
    status.state = state.into();
    status.code = code.into();
    events.publish("account", serde_json::json!(*status));
    tracing::info!(operation = "login", state, code);
}
