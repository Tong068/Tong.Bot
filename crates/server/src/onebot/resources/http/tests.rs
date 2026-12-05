use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
async fn server(responses: Vec<&'static str>) -> (String, tokio::task::JoinHandle<Vec<String>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/fixture", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let mut requests = Vec::new();
        for response in responses {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                socket.read_exact(&mut byte).await.unwrap();
                request.push(byte[0]);
                assert!(request.len() < 8192);
            }
            requests.push(String::from_utf8(request).unwrap().to_lowercase());
            socket.write_all(response.as_bytes()).await.unwrap();
            socket.shutdown().await.unwrap();
        }
        requests
    });
    (url, task)
}
async fn read_all(download: &mut Download) -> Result<Vec<u8>, Value> {
    let mut all = Vec::new();
    loop {
        let chunk = download.chunk(all.len()).await?;
        if chunk.is_empty() {
            return Ok(all);
        }
        all.extend(chunk);
    }
}
#[tokio::test]
async fn unknown_length_chunks_and_empty_body_have_real_endpoints() {
    for (response, want) in [
        (
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n",
            b"abcde".as_slice(),
        ),
        (
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n0\r\n\r\n",
            b"".as_slice(),
        ),
    ] {
        let (url, task) = server(vec![response]).await;
        let mut download = Download::open(reqwest::Client::new().get(url), None)
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(download.size, None);
        assert_eq!(read_all(&mut download).await.unwrap(), want);
        assert_eq!(download.size, None);
        assert_eq!(task.await.unwrap().len(), 1);
    }
}
#[tokio::test]
async fn strong_validator_resume_requires_exact_content_identity_and_offsets() {
    for changed in [false, true] {
        let (url,task)=server(vec![
            "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nETag: \"same\"\r\nConnection: close\r\n\r\nabc",
            if changed {"HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 3-5/6\r\nETag: \"changed\"\r\nConnection: close\r\n\r\ndef"}
            else {"HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 3-5/6\r\nETag: \"same\"\r\nConnection: close\r\n\r\ndef"}]).await;
        let mut download = Download::open(reqwest::Client::new().get(url), Some(6))
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        let result = read_all(&mut download).await;
        if changed {
            assert_eq!(
                result.unwrap_err()["wording"],
                "MEDIA_HTTP_RESOURCE_CHANGED"
            );
        } else {
            assert_eq!(result.unwrap(), b"abcdef");
        }
        let requests = task.await.unwrap();
        assert!(!requests[0].contains("range:"));
        assert!(requests[1].contains("range: bytes=3-"));
        assert!(requests[1].contains("if-range: \"same\""));
    }
}
#[tokio::test]
async fn weak_validator_never_resumes_and_unrequested_partial_responses_are_rejected() {
    let (url, task) = server(vec![
        "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nETag: W/\"weak\"\r\nConnection: close\r\n\r\nabc",
    ])
    .await;
    let mut download = Download::open(reqwest::Client::new().get(url), None)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        read_all(&mut download).await.unwrap_err()["wording"],
        "MEDIA_HTTP_IO"
    );
    assert_eq!(download.retries, 0);
    task.await.unwrap();
    let (url,task)=server(vec!["HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 0-2/6\r\nConnection: close\r\n\r\nabc"]).await;
    let error = Download::open(reqwest::Client::new().get(url), None)
        .await
        .err()
        .unwrap();
    assert_eq!(error["wording"], "MEDIA_HTTP_REJECTED");
    task.await.unwrap();
}
#[tokio::test]
async fn cancelling_a_pending_read_does_not_spawn_a_resume_request() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/fixture", listener.local_addr().unwrap());
    let (ready, wait) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buffer = [0; 8192];
        let _ = socket.read(&mut buffer).await.unwrap();
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nETag: \"same\"\r\n\r\n")
            .await
            .unwrap();
        ready.send(()).unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
    });
    let mut download = Download::open(reqwest::Client::new().get(url), None)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    wait.await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(10), download.chunk(0))
            .await
            .is_err()
    );
    assert_eq!(download.retries, 0);
    drop(download);
    task.await.unwrap();
}
