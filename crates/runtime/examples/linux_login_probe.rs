//! Opt-in real QQ validation. All state and QR images stay under the supplied .private directory.
//! Does not expose OneBot or invoke messaging/profile mutation APIs.
use std::{path::PathBuf, time::Duration};
use tong_runtime::{
    Events,
    account::{Account, Session},
    core::profile::Profile,
    device::Device,
    remote::Endpoint,
    store::Store,
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Enable only the explicitly sanitized wire-rejection event, never account logs.
    tracing_subscriber::fmt()
        .with_env_filter("off,tong_validation=warn")
        .with_ansi(false)
        .init();
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 4 {
        return Err("usage: linux_login_probe PROFILE .private/DIRECTORY SIGN_URL (TONG_ACCESS_TOKEN required)".into());
    }
    let profile = Profile::parse(&args[1])?;
    if !profile.is_linux() {
        return Err("Linux profile required".into());
    }
    let root = PathBuf::from(&args[2]);
    let endpoint = Endpoint::new_tong(&args[3], &std::env::var("TONG_ACCESS_TOKEN")?)?;
    endpoint.capabilities_for(profile).await?;
    let store = Store::acquire(&root)?;
    if store.read("device.json")?.is_none() {
        store.write(
            "device.json",
            &serde_json::to_vec(&Device::generate_profile(profile, "6.8.0")?)?,
        )?;
    }
    let saved = store
        .read("session-state.json")?
        .map(|b| Session::parse(&b))
        .transpose()?;
    drop(store);
    let account = Account::for_profile(
        if let Some(ref saved) = saved {
            Account::with_remote(
                root.clone(),
                Events::new(),
                false,
                endpoint,
                saved.uin.clone(),
            )
        } else {
            Account::with_remote_pending(root.clone(), Events::new(), false, endpoint)
        },
        profile,
    );
    if saved.is_some() {
        account.start().await?;
    } else {
        account.start_qr().await?;
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(300);
    let mut last = String::new();
    let mut qr_expiry = 0;
    let mut online_at = None;
    let mut passed = false;
    while tokio::time::Instant::now() < deadline {
        let status = account.status().await;
        let line = serde_json::json!({"profile":profile,"state":status.state,"code":status.code,
            "online":status.online,"registered":status.registered,"token_ready":status.token_ready,
            "heartbeat_count":status.heartbeat_count,"transport_heartbeat_count":status.transport_heartbeat_count,
            "restoring":saved.is_some()}).to_string();
        if line != last {
            println!("{line}");
            last = line;
        }
        if let Ok(qr) = account.qr().await
            && qr.expires_at != qr_expiry
        {
            tong_runtime::store::write_private(&root, "qr.png", &qr.image)?;
            qr_expiry = qr.expires_at;
            println!(
                "{}",
                serde_json::json!({"qr_available":true,"expires_at_ms":qr_expiry})
            );
        }
        if !status.running {
            break;
        }
        if status.online && status.registered && status.token_ready {
            let start = online_at.get_or_insert_with(tokio::time::Instant::now);
            if start.elapsed() >= Duration::from_secs(65) && status.heartbeat_count > 0 {
                passed = true;
                break;
            }
        } else {
            online_at = None;
        }
        tokio::select! { _ = tokio::time::sleep(Duration::from_secs(1)) => {}, _ = tokio::signal::ctrl_c() => break }
    }
    account.stop().await?;
    if !passed {
        return Err("real QQ validation incomplete; inspect stable status code above".into());
    }
    println!(
        "{}",
        serde_json::json!({"profile":profile,"result":"online-maintained","restored":saved.is_some()})
    );
    Ok(())
}
