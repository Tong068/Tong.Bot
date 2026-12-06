use super::*;
use tokio::{io::AsyncReadExt, sync::oneshot};
#[path = "../../tests/support/macos.rs"]
#[allow(dead_code)]
mod fixture;

#[tokio::test]
async fn tcp_failure_during_owner_creation_reconciles_and_releases_it() {
    let f = fixture::fixture().await;
    let endpoint = crate::remote::Endpoint::new_tong(&f.url, "fixture").unwrap();
    let device =
        crate::device::Device::generate_profile(core::profile::Profile::Mac, "fixture").unwrap();
    f.state.lock().unwrap().delay = Some("create".into());
    let connect = async {
        loop {
            if !f.state.lock().unwrap().calls.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        Err(Error {
            code: "CONNECT_FAILED",
        })
    };
    let result = tokio::time::timeout(
        Duration::from_secs(3),
        prepare::prepare(endpoint.open(&device, "0"), connect),
    )
    .await
    .unwrap();
    assert_eq!(result.err().unwrap().code, "CONNECT_FAILED");
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if f.state.lock().unwrap().closed {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    // The fixture observes the server close before the client consumes its
    // receipt and releases the local owner fence.
    let mut signer = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match endpoint.open(&device, "0").await {
                Err(e) if e.code == "SIGNING_OWNER_UNRESOLVED" => tokio::task::yield_now().await,
                result => break result.unwrap(),
            }
        }
    })
    .await
    .unwrap();
    signer.close().await;
}

#[tokio::test]
async fn slow_signing_replaces_a_closed_unused_socket_before_login() {
    let f = fixture::fixture().await;
    let endpoint = crate::remote::Endpoint::new_tong(&f.url, "fixture").unwrap();
    let device =
        crate::device::Device::generate_profile(core::profile::Profile::Mac, "fixture").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let cancel = CancellationToken::new();
    let (closed, ready) = oneshot::channel();
    let open = async {
        ready.await.unwrap();
        // Let the transport reader observe EOF while signing is still busy.
        tokio::time::sleep(Duration::from_millis(50)).await;
        endpoint.open(&device, "0").await
    };
    let peer = async {
        let (peer, _) = listener.accept().await.unwrap();
        drop(peer);
        closed.send(()).unwrap();
        let (mut peer, _) = listener.accept().await.unwrap();
        assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
    };
    let login = async {
        let (mut signer, conn) =
            prepare::open_connection(core::profile::Profile::Mac, &address, &cancel, open)
                .await
                .unwrap();
        assert!(!conn.cancelled().is_cancelled());
        signer.close().await;
        conn.close().await;
    };
    tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(login, peer);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn signing_and_tcp_prepare_concurrently_without_sending_login_packets() {
    let f = fixture::fixture().await;
    let endpoint = crate::remote::Endpoint::new_tong(&f.url, "fixture").unwrap();
    let device =
        crate::device::Device::generate_profile(core::profile::Profile::Mac, "fixture").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let cancel = CancellationToken::new();
    let (connected, ready) = oneshot::channel();
    let open = async {
        // A serial implementation would deadlock here. Owner creation may
        // finish later than TCP, but that socket must remain silent meanwhile.
        ready.await.unwrap();
        endpoint.open(&device, "0").await
    };
    let connect = async {
        let conn = prepare::connect(core::profile::Profile::Mac, &address, &cancel).await?;
        connected.send(()).unwrap();
        Ok(conn)
    };
    let (mut signer, conn) =
        tokio::time::timeout(Duration::from_secs(3), prepare::prepare(open, connect))
            .await
            .unwrap()
            .unwrap();
    let (mut peer, _) = listener.accept().await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(30), peer.read_u8())
            .await
            .is_err()
    );
    signer.close().await;
    conn.close().await;
    assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
}

#[tokio::test]
async fn failed_tcp_preparation_closes_an_acquired_signing_owner() {
    let f = fixture::fixture().await;
    let endpoint = crate::remote::Endpoint::new_tong(&f.url, "fixture").unwrap();
    let device =
        crate::device::Device::generate_profile(core::profile::Profile::Mac, "fixture").unwrap();
    let (opened, ready) = oneshot::channel();
    let open = async {
        let signer = endpoint.open(&device, "0").await?;
        opened.send(()).unwrap();
        Ok(signer)
    };
    let connect = async {
        ready.await.unwrap();
        Err(Error {
            code: "CONNECT_FAILED",
        })
    };
    assert_eq!(
        prepare::prepare(open, connect).await.err().unwrap().code,
        "CONNECT_FAILED"
    );
    // An immediate restart must not encounter the previous owner's lease.
    let mut signer = endpoint.open(&device, "0").await.unwrap();
    signer.close().await;
}

#[tokio::test]
async fn failed_signing_preparation_closes_the_preconnected_socket() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let cancel = CancellationToken::new();
    let (connected, ready) = oneshot::channel();
    let open = async {
        ready.await.unwrap();
        Err(Error {
            code: "SIGNING_UNAUTHORIZED",
        })
    };
    let connect = async {
        let conn = prepare::connect(core::profile::Profile::Mac, &address, &cancel).await?;
        connected.send(()).unwrap();
        Ok(conn)
    };
    assert_eq!(
        prepare::prepare(open, connect).await.err().unwrap().code,
        "SIGNING_UNAUTHORIZED"
    );
    let (mut peer, _) = listener.accept().await.unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), peer.read(&mut [0]))
            .await
            .unwrap()
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn cancellation_releases_preconnected_socket_while_signing_is_pending() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let cancel = CancellationToken::new();
    let prepare = prepare::prepare(
        crate::remote::cancellable(&cancel, std::future::pending()),
        prepare::connect(core::profile::Profile::Mac, &address, &cancel),
    );
    let peer = async {
        let (mut peer, _) = listener.accept().await.unwrap();
        cancel.cancel();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), peer.read(&mut [0]))
                .await
                .unwrap()
                .unwrap(),
            0
        );
    };
    let (result, ()) = tokio::join!(prepare, peer);
    assert_eq!(result.err().unwrap().code, "ABORTED");
}
