use super::*;

pub(super) async fn run<R, W, F>(
    owner: &str,
    tid: &str,
    p: &Value,
    read: R,
    write: W,
) -> Result<Value, Value>
where
    R: std::future::Future<Output = Result<Value, Value>>,
    W: FnOnce(Vec<(&'static str, String)>) -> F,
    F: std::future::Future<Output = Result<Value, Value>>,
{
    let (right, targets) = rights(p)?;
    progress::checkpoint(json!({"delivery":"not-sent","read_stage":"qzone_right_detail"}));
    let prepare = async {
        let detail = read.await?;
        let mut body = update_payload(&detail, owner, tid)?;
        body.push(("ugc_right", right.clone()));
        if !targets.is_empty() {
            body.push(("allow_uins", targets));
        }
        Ok::<_, Value>(body)
    }
    .await;
    let body = prepare.map_err(|mut e| {
        e["delivery"] = "not-sent".into();
        e
    })?;
    progress::checkpoint(json!({}));
    let value = write(body).await?;
    success(&value)?;
    // The CGI may acknowledge without echoing ugc_right (reference contract).
    // An explicit contradictory echo must never be replaced with our input.
    let confirmed = value
        .get("ugc_right")
        .map(uint)
        .transpose()?
        .unwrap_or(right.parse().unwrap());
    if confirmed.to_string() != right {
        let mut error = failed(100, "QZONE_RIGHT_MISMATCH");
        error["delivery"] = "server-accepted".into();
        error["data"] = json!({"ugc_right":confirmed});
        return Err(error);
    }
    Ok(json!({"ugc_right":confirmed}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn full_detail_update_preserves_text_images_and_boundaries_on_http_peer() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let writes = Arc::new(AtomicUsize::new(0));
        let counter = writes.clone();
        let router = axum::Router::new()
            .route("/detail", axum::routing::get(|| async {
                axum::Json(json!({"tid":"synthetic","uin":42,"content":"short","conlist":[{"con":"  full\n"},{"con":"body  "}],"richtype":1,"pic":[{"pic_id":",album,loc","height":10,"width":20,"smallurl":"https://example.invalid/a?bo=a%2Bb"}]}))
            }))
            .route("/update", axum::routing::post(move |axum::Form(form): axum::Form<HashMap<String,String>>| {
                counter.fetch_add(1, Ordering::SeqCst);
                async move {
                    assert_eq!(form["tid"], "synthetic");
                    assert_eq!(form["hostuin"], "42");
                    assert_eq!(form["con"], "  full\nbody  ");
                    assert_eq!(form["richval"], ",album,loc,loc,22,10,20,,0,0");
                    assert_eq!(form["pic_bo"], "a+b\ta+b");
                    assert_eq!(form["ugc_right"], "16");
                    assert_eq!(form["allow_uins"], "71|72");
                    axum::Json(json!({"code":0,"subcode":0}))
                }
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let client = reqwest::Client::new();
        let client = &client;
        let result = run(
            "42",
            "synthetic",
            &json!({"ugc_right":16,"target_uins":[71,72,71]}),
            async {
                Ok(client
                    .get(format!("http://{address}/detail"))
                    .send()
                    .await
                    .unwrap()
                    .json()
                    .await
                    .unwrap())
            },
            |body| async move {
                Ok(client
                    .post(format!("http://{address}/update"))
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .body(web::form(&body))
                    .send()
                    .await
                    .unwrap()
                    .json()
                    .await
                    .unwrap())
            },
        )
        .await
        .unwrap();
        assert_eq!(result, json!({"ugc_right":16}));
        assert_eq!(writes.load(Ordering::SeqCst), 1);
        server.abort();
    }
    #[tokio::test]
    async fn rejected_read_rich_media_cancel_and_unknown_write_never_retry_or_claim_success() {
        for mode in [
            "read-reject",
            "read-cancel",
            "rich",
            "write-reject",
            "write-cancel",
            "missing-ack",
            "mismatch",
        ] {
            let calls = std::cell::Cell::new(0);
            let error = progress::run(Duration::from_millis(10), run("42", "synthetic", &json!({"ugc_right":64}), async {
                if mode == "read-cancel" { return std::future::pending().await; }
                if mode == "read-reject" { return Err(web::error(Error{code:"WEB_BUSINESS_REJECTED"})); }
                Ok(json!({"tid":"synthetic","uin":42,"content":"preserve","richtype":if mode=="rich"{3}else{0}}))
            }, |_| {
                calls.set(calls.get()+1);
                async move {
                    if mode=="write-cancel" { return std::future::pending().await; }
                    Ok(match mode {
                        "write-reject"=>json!({"code":5}),
                        "missing-ack"=>json!({}),
                        _=>json!({"code":0,"ugc_right":1})
                    })
                }
            })).await.unwrap_err();
            let preparation = matches!(mode, "read-reject" | "read-cancel" | "rich");
            assert_eq!(calls.get(), usize::from(!preparation));
            assert_eq!(
                error["delivery"],
                if preparation {
                    "not-sent"
                } else if mode == "write-reject" {
                    "server-rejected"
                } else if mode == "mismatch" {
                    "server-accepted"
                } else {
                    "unknown"
                }
            );
            if mode == "mismatch" {
                assert_eq!(error["data"]["ugc_right"], 1);
            }
            if mode == "rich" {
                assert_eq!(error["wording"], "QZONE_UPDATE_RICHTYPE_UNSUPPORTED");
            }
        }
    }
}
