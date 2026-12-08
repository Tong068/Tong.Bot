//! Select a reachable upload endpoint without replaying an ambiguous write.
use super::*;

pub(super) async fn post(
    client: &reqwest::Client,
    servers: &[(String, u16)],
    selected: &mut usize,
    uin: &str,
    frame: Vec<u8>,
) -> Result<reqwest::Response, Value> {
    if servers.is_empty() {
        return Err(failed(100, "HIGHWAY_SERVER_MISSING"));
    }
    let body = Bytes::from(frame);
    for attempt in 0..servers.len() {
        let index = (*selected + attempt) % servers.len();
        let (host, port) = &servers[index];
        let response = client
            .post(format!(
                "http://{host}:{port}/cgi-bin/httpconn?htcmd=0x6FF0087&uin={uin}"
            ))
            .header("Accept-Encoding", "identity")
            .body(body.clone())
            .send()
            .await;
        match response {
            Ok(response) => {
                *selected = index;
                return Ok(response);
            }
            // Only a failed connection guarantees that no upload body was sent.
            // Response timeouts, rejected responses and lost ACKs are not retried.
            Err(error) if error.is_connect() => continue,
            Err(_) => break,
        }
    }
    let mut error = failed(100, "HIGHWAY_HTTP_IO");
    error["delivery"] = "unknown".into();
    Err(error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn client() -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(1))
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap()
    }
    async fn receive(socket: &mut tokio::net::TcpStream) -> Vec<u8> {
        let mut result = Vec::new();
        loop {
            let mut buffer = [0; 1024];
            let n = socket.read(&mut buffer).await.unwrap();
            assert!(n > 0);
            result.extend_from_slice(&buffer[..n]);
            if result.ends_with(b"frame") {
                return result;
            }
        }
    }
    #[tokio::test]
    async fn unreachable_first_endpoint_falls_back_and_keeps_successful_endpoint() {
        let unavailable = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let unavailable_port = unavailable.local_addr().unwrap().port();
        let available = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let available_port = available.local_addr().unwrap().port();
        drop(unavailable);
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut socket, _) = available.accept().await.unwrap();
                let request = receive(&mut socket).await;
                assert!(request.starts_with(b"POST /cgi-bin/httpconn?htcmd=0x6FF0087&uin=123 "));
                socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    )
                    .await
                    .unwrap();
            }
        });
        let endpoints = vec![
            ("127.0.0.1".into(), unavailable_port),
            ("127.0.0.1".into(), available_port),
        ];
        let mut selected = 0;
        let client = client();
        for _ in 0..2 {
            assert_eq!(
                post(&client, &endpoints, &mut selected, "123", b"frame".to_vec())
                    .await
                    .unwrap()
                    .text()
                    .await
                    .unwrap(),
                "ok"
            );
            assert_eq!(selected, 1);
        }
        server.await.unwrap();
    }
    #[tokio::test]
    async fn received_upload_is_never_replayed_on_rejection_or_lost_response() {
        for reject in [false, true] {
            let first = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let spare = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoints = vec![
                ("127.0.0.1".into(), first.local_addr().unwrap().port()),
                ("127.0.0.1".into(), spare.local_addr().unwrap().port()),
            ];
            let server = tokio::spawn(async move {
                let (mut socket, _) = first.accept().await.unwrap();
                receive(&mut socket).await;
                if reject {
                    socket.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                }
            });
            let result = post(&client(), &endpoints, &mut 0, "123", b"frame".to_vec()).await;
            if reject {
                assert_eq!(result.unwrap().status(), 503);
            } else {
                assert_eq!(result.unwrap_err()["delivery"], "unknown");
            }
            server.await.unwrap();
            assert!(
                tokio::time::timeout(Duration::from_millis(50), spare.accept())
                    .await
                    .is_err()
            );
        }
    }
}
