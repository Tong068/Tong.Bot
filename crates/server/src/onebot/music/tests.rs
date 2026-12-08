use super::*;
use axum::{body::Body, http::StatusCode, response::IntoResponse};
use std::sync::atomic::{AtomicUsize, Ordering};
use tong_runtime::core::{
    codec,
    message::{self, Target},
};

#[test]
fn music_payload_supports_ids_and_platform_labelled_custom_cards() {
    assert_eq!(
        payload(&json!({"type":"qq","id":123})).unwrap(),
        json!({"type":"qq","id":"123"})
    );
    assert_eq!(
        payload(&json!({"type":"other-platform","id":"001"})).unwrap(),
        json!({"type":"other-platform","id":"001"})
    );
    for kind in ["custom", "163"] {
        let data = json!({"type":kind,"url":"https://example.invalid/song/1","audio":"https://example.invalid/1.mp3","title":"光 & 雨 🎵","content":"歌手"});
        assert_eq!(
            payload(&data).unwrap(),
            json!({"type":kind,"url":data["url"],"audio":data["audio"],"title":"光 & 雨 🎵","image":"","singer":"歌手"})
        );
    }
    for data in [
        json!({}),
        json!({"type":"163"}),
        json!({"type":"163","id":true}),
        json!({"type":"163","id":{}}),
        json!({"type":"custom","id":"1"}),
        json!({"type":"163","title":"x"}),
        json!({"type":"custom","url":"u","audio":"a","title":" "}),
    ] {
        assert_eq!(
            payload(&data).unwrap_err()["message"],
            "MUSIC_SEGMENT_INVALID"
        );
    }
    // ID mode takes precedence even if a platform card has a display title.
    assert_eq!(
        payload(&json!({"type":"163","id":"1","title":"hint"})).unwrap(),
        json!({"type":"163","id":"1"})
    );
}

async fn fixture(route: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        axum::serve(listener, route).await.unwrap();
    });
    (url, task)
}

#[tokio::test]
async fn music_resolves_cq_and_array_segments_preserving_signed_json_on_all_wire_routes() {
    let card = "{\"app\":\"com.tencent.structmsg\",\"view\":\"music\",\"prompt\":\"[音乐]光 & 雨 🎵\",\"meta\":{\"music\":{\"title\":\"光\",\"desc\":\"陈粒\"}},\"signature\":\"opaque+sig=\"}";
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let (url, task) = fixture(Router::new().route(
        "/card",
        post(
            move |uri: axum::http::Uri, headers: HeaderMap, Json(body): Json<Value>| {
                let seen = seen.clone();
                async move {
                    assert_eq!(uri.query(), Some("key=fixture%2Bkey"));
                    assert_eq!(headers["content-type"], "application/json");
                    assert_eq!(body, json!({"type":"163","id":"185"}));
                    seen.fetch_add(1, Ordering::SeqCst);
                    card
                }
            },
        ),
    ))
    .await;
    let tmp = tempfile::tempdir().unwrap();
    let app = open_client(Config {
        private_dir: tmp.path().join(".private/client"),
        ui_dir: tmp.path().join("ui"),
        log_messages: false,
        max_requests: 4,
    })
    .unwrap();
    app.music_settings.lock().await.music_sign_url = format!("{url}/card?key=fixture%2Bkey");
    let targets = [
        Target::Group {
            group_uin: "42".into(),
        },
        Target::Private {
            uid: "u_fixture".into(),
            uin: Some(43),
        },
        Target::Temporary {
            group_uin: 42,
            uid: "u_fixture".into(),
            uin: 43,
        },
    ];
    for message in [
        json!("[CQ:music,type=163,id=185]"),
        json!([{"type":"music","data":{"type":"163","id":185}}]),
    ] {
        let mut parts = segments(&json!({"message":message})).unwrap();
        media::validate_parts(&parts).unwrap();
        prepare(&app, &mut parts).await.unwrap();
        assert_eq!(parts, vec![json!({"type":"json","data":{"data":card}})]);
        let outgoing = outgoing(tmp.path(), 42, &parts, false).unwrap();
        for target in &targets {
            let wire = message::encode_message(target, &outgoing, 1, 2).unwrap();
            let wire = codec::decode(&wire, 32).unwrap();
            let decoded = message::decode(
                &[
                    codec::bytes(
                        1,
                        [codec::uint(1, 123), codec::bytes(8, codec::uint(1, 42))].concat(),
                    ),
                    codec::bytes(
                        2,
                        [
                            codec::uint(1, 82),
                            codec::uint(4, 1),
                            codec::uint(5, 2),
                            codec::uint(6, 100),
                        ]
                        .concat(),
                    ),
                    codec::bytes(3, codec::blob(&wire, 3).unwrap().unwrap()),
                ]
                .concat(),
            )
            .unwrap();
            assert_eq!(json!(decoded.segments)[0]["data"]["data"], card);
        }
        let node =
            core::forward::node_with_group("u_fixture", 123, "歌手", 100, &outgoing, Some(42))
                .unwrap();
        assert_eq!(
            json!(message::decode_forward(&node).unwrap().segments)[0]["data"]["data"],
            card
        );
        // Resolved cards in mixed-file batches are not signed a second time.
        prepare(&app, &mut parts).await.unwrap();
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let mut invalid = vec![
        json!({"type":"music","data":{"type":"163","id":185}}),
        json!({"type":"music","data":{"type":"163"}}),
    ];
    assert!(prepare(&app, &mut invalid).await.is_err());
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "preflight must precede all API calls"
    );
    app.close().await.unwrap();
    task.abort();
}

#[tokio::test]
async fn music_rejects_http_errors_error_envelopes_oversized_cards_and_timeouts_without_fallback() {
    let (url, task) = fixture(Router::new().route(
        "/{mode}",
        post(|Path(mode): Path<String>| async move {
            match mode.as_str() {
                "http" => (StatusCode::BAD_GATEWAY, "private upstream error").into_response(),
                "envelope" => Json(json!({"code":500,"message":"upstream failed"})).into_response(),
                "invalid" => "<html>error</html>".into_response(),
                "scalar" => "null".into_response(),
                "large" => "x".repeat(CARD_LIMIT + 1).into_response(),
                "chunked" => Body::from_stream(futures_util::stream::iter([
                    Ok::<_, std::io::Error>(vec![b'x'; CARD_LIMIT]),
                    Ok(vec![b'x'; 1]),
                ]))
                .into_response(),
                "slow" => {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    "{}".into_response()
                }
                _ => StatusCode::NOT_FOUND.into_response(),
            }
        }),
    ))
    .await;
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(500))
        .build()
        .unwrap();
    for (path, code) in [
        ("http", "MUSIC_SIGN_HTTP_REJECTED"),
        ("envelope", "MUSIC_SIGN_CARD_INVALID"),
        ("invalid", "MUSIC_SIGN_CARD_INVALID"),
        ("scalar", "MUSIC_SIGN_CARD_INVALID"),
        ("large", "MUSIC_SIGN_CARD_SIZE"),
        ("chunked", "MUSIC_SIGN_CARD_SIZE"),
        ("slow", "MUSIC_SIGN_TIMEOUT"),
    ] {
        let failure = signed_card(
            &client,
            &format!("{url}/{path}?key=private-fixture"),
            &json!({"type":"163","id":"1"}),
        )
        .await
        .unwrap_err();
        assert_eq!(failure["message"], code, "{path}");
        assert_eq!(failure["delivery"], "not-sent");
        assert!(!failure.to_string().contains("private-fixture"));
        if path == "http" {
            assert_eq!(failure["http_status"], 502);
        }
    }
    task.abort();
}
