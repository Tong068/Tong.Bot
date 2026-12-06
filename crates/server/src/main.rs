use clap::Parser;
use std::{net::IpAddr, path::PathBuf};
use tong_server::{Config, open_client, router};

#[derive(Parser)]
#[command(
    version,
    about = "Tong.Bot native Rust service using Tong protocol client and external signing API"
)]
struct Args {
    #[arg(long, env = "TONG_BOT_HOST", default_value = "127.0.0.1")]
    host: IpAddr,
    #[arg(long, env = "TONG_BOT_PORT", default_value_t = 8080)]
    port: u16,
    #[arg(long, env = "TONG_BOT_DATA", default_value = ".")]
    data_dir: PathBuf,
    #[arg(long, env = "TONG_BOT_WEB_DIR", default_value = "web/dist")]
    ui_dir: PathBuf,
    #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
    log_messages: bool,
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let _logs = tong_runtime::logging::init().expect("logging initialization");
    let args = Args::parse();
    let result = serve(args).await;
    if let Err(error) = result {
        tracing::error!(operation = "failure", code = error.code);
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    }
}

async fn serve(args: Args) -> tong_runtime::core::Result<std::process::ExitCode> {
    use tong_runtime::core::{self, Error};

    let data = std::path::absolute(&args.data_dir).map_err(|_| Error {
        code: "PRIVATE_PATH_REQUIRED",
    })?;
    let private = |name: &str| data.join(".private").join(name);
    let mut config = Config {
        private_dir: private("tong-client"),
        ui_dir: args.ui_dir,
        log_messages: args.log_messages,
        max_requests: 32,
    };
    config.private_dir = tong_runtime::store::private_directory(&config.private_dir)?;
    // An explicit data root is private runtime state. The default `.` keeps
    // its existing permissions so starting from a project directory does not
    // chmod the working tree.
    if std::env::var_os("TONG_BOT_DATA").is_some() || args.data_dir != PathBuf::from(".") {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700))
                .map_err(|_| Error { code: "STATE_IO" })?;
        }
    }
    let app = open_client(config)?;
    tong_server::onebot_net::restore(&app)
        .await
        .map_err(|error| Error { code: error.0 })?;

    let listener = tokio::net::TcpListener::bind((args.host, args.port))
        .await
        .map_err(|_| Error {
            code: "LISTEN_FAILED",
        })?;
    let address = listener.local_addr().map_err(|_| Error {
        code: "LISTEN_FAILED",
    })?;
    tracing::info!(operation="startup",code="TONG_BOT_READY",version=env!("CARGO_PKG_VERSION"),role="tong-bot",backend="native-rust",host=%address,signing_service="external-api-only",default_qq_profile=core::PROFILE,qq_profiles=?[core::profile::Profile::Linux.id(),core::profile::Profile::Mac.id()],host_os=std::env::consts::OS,host_arch=std::env::consts::ARCH);
    let close = app.clone();
    let stop = app.stop.clone();
    axum::serve(listener, router(app))
        .with_graceful_shutdown(async move {
            tokio::select! { _ = shutdown() => {}, _ = stop.cancelled() => {} }
            if let Err(error) = close.close().await {
                tracing::error!(operation = "shutdown", code = error.code);
            }
        })
        .await
        .map_err(|_| Error {
            code: "HTTP_SERVE_FAILED",
        })?;
    Ok(std::process::ExitCode::SUCCESS)
}

async fn shutdown() {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("signal");
        tokio::select! { _ = terminate.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
