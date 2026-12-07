use super::*;
use std::future::Future;

pub(super) async fn open_connection(
    profile: core::profile::Profile,
    address: &str,
    cancel: &CancellationToken,
    open: impl Future<Output = Result<crate::remote::Context>>,
) -> Result<(crate::remote::Context, Connection)> {
    open_connection_at(profile, address, 1, cancel, open).await
}

pub(super) async fn open_connection_at(
    profile: core::profile::Profile,
    address: &str,
    generation: u64,
    cancel: &CancellationToken,
    open: impl Future<Output = Result<crate::remote::Context>>,
) -> Result<(crate::remote::Context, Connection)> {
    open_connection_with_key(profile, address, generation, None, cancel, open).await
}

pub(super) async fn open_connection_with_key(
    profile: core::profile::Profile,
    address: &str,
    generation: u64,
    key: Option<[u8; 16]>,
    cancel: &CancellationToken,
    open: impl Future<Output = Result<crate::remote::Context>>,
) -> Result<(crate::remote::Context, Connection)> {
    let (mut signer, mut conn) =
        prepare(open, connect_at(profile, address, generation, key, cancel)).await?;
    // Slow signing can outlive the peer's anonymous idle timeout. Refresh only
    // this unused socket, before attaching the owner or sending any QQ packet.
    if conn.cancelled().is_cancelled() || conn.idle().await > Duration::from_secs(10) {
        conn.close().await;
        conn = match connect_at(profile, address, generation, key, cancel).await {
            Ok(conn) => conn,
            Err(error) => {
                signer.close().await;
                return Err(error);
            }
        };
    }
    Ok((signer, conn))
}

/// Opening the signing owner and the QQ socket are independent. No QQ packet
/// is sent until both are ready and the owner has attached to that socket.
pub(super) async fn prepare(
    open: impl Future<Output = Result<crate::remote::Context>>,
    connect: impl Future<Output = Result<Connection>>,
) -> Result<(crate::remote::Context, Connection)> {
    tokio::pin!(open, connect);
    tokio::select! {
        signer = &mut open => {
            let mut signer = signer?;
            match connect.await {
                Ok(conn) => Ok((signer, conn)),
                Err(error) => {
                    signer.close().await;
                    Err(error)
                }
            }
        }
        conn = &mut connect => {
            let conn = conn?;
            match open.await {
                Ok(signer) => Ok((signer, conn)),
                Err(error) => {
                    conn.close().await;
                    Err(error)
                }
            }
        }
    }
    // If opening an owner is still pending when TCP fails, its existing
    // abandoned-consumer cleanup reconciles creation and releases that owner.
}

pub(super) async fn timed<T>(
    profile: core::profile::Profile,
    phase: &str,
    future: impl Future<Output = Result<T>>,
) -> Result<T> {
    let start = tokio::time::Instant::now();
    let result = future.await;
    tracing::debug!(
        operation = "login-timing",
        profile = profile.id(),
        phase,
        elapsed_ms = start.elapsed().as_millis() as u64,
        code = result.as_ref().err().map_or("OK", |error| error.code),
    );
    result
}

#[cfg(test)]
pub(super) async fn connect(
    profile: core::profile::Profile,
    address: &str,
    cancel: &CancellationToken,
) -> Result<Connection> {
    connect_at(profile, address, 1, None, cancel).await
}

async fn connect_at(
    profile: core::profile::Profile,
    address: &str,
    generation: u64,
    key: Option<[u8; 16]>,
    cancel: &CancellationToken,
) -> Result<Connection> {
    timed(profile, "tcp_connect", async {
        Connection::connect(address, generation, key, cancel)
            .await
            .map_err(|error| Error { code: error.code })
    })
    .await
}
