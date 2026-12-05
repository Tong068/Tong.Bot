use super::*;
pub(super) async fn run<U, UF, S, SF>(
    self_uin: &str,
    owner: &str,
    name: &str,
    p: &Value,
    upload: U,
    send: S,
) -> Result<Value, Value>
where
    U: FnOnce(bool) -> UF,
    UF: std::future::Future<Output = Result<String, Value>>,
    S: FnOnce(&'static str, Vec<(&'static str, String)>) -> SF,
    SF: std::future::Future<Output = Result<Value, Value>>,
{
    let referrer = format!("https://user.qzone.qq.com/{self_uin}");
    let tid = if name == "comment_qzone" {
        param(p, "tid")?
    } else {
        ""
    };
    match name {
        "send_qzone_msg" => {
            let rich = upload(false).await?;
            let (right, targets) = rights(p)?;
            let mut body = vec![
                ("syn_tweet_verson", "1".into()),
                ("paramstr", "1".into()),
                ("pic_template", "".into()),
                ("richtype", if rich.is_empty() { "" } else { "1" }.into()),
                ("richval", rich),
                ("special_url", "".into()),
                ("subrichtype", "".into()),
                ("con", param(p, "content")?.into()),
                ("feedversion", "1".into()),
                ("ver", "1".into()),
                ("ugc_right", right),
                ("to_sign", "0".into()),
                ("who", "1".into()),
                ("hostuin", self_uin.to_owned()),
                ("code_version", "1".into()),
                ("format", "json".into()),
                ("qzreferrer", referrer),
            ];
            if !targets.is_empty() {
                body.push(("allow_uins", targets));
            }
            progress::checkpoint(json!({}));
            let v = send("emotion_cgi_publish_v6", body).await?;
            success(&v)?;
            publish_receipt(&v)
        }
        "comment_qzone" => {
            let mut content = param(p, "content")?.to_owned();
            if p.get("comment_id").is_some() {
                let parent = param(p, "comment_id")?;
                let parent_uin = id(p, "comment_uin")?;
                if p.get("reply_uin").is_some() {
                    let who = id(p, "reply_uin")?;
                    let nick = param(p, "reply_name")?
                        .trim()
                        .replace('%', "%25")
                        .replace(',', "%2C")
                        .replace('}', "%7D");
                    content = format!("@{{uin:{who},nick:{nick},auto:1}} {content}");
                }
                progress::checkpoint(json!({}));
                let v = send(
                    "emotion_cgi_addreply_ugc",
                    vec![
                        ("uin", self_uin.to_owned()),
                        ("hostUin", owner.to_owned()),
                        ("hostuin", self_uin.to_owned()),
                        ("topicId", format!("{owner}_{tid}")),
                        ("commentId", parent.into()),
                        ("commentUin", parent_uin.to_string()),
                        ("content", content),
                        ("inCharset", "utf-8".into()),
                        ("outCharset", "utf-8".into()),
                        ("ref", "".into()),
                        ("code_version", "1".into()),
                        ("format", "fs".into()),
                        ("qzreferrer", format!("https://user.qzone.qq.com/{owner}")),
                    ],
                )
                .await?;
                success(&v)?;
                return Ok(
                    json!({"comment_id":confirmed_id(&v["data"]["id"])?,"parent_comment_id":parent,"parent_comment_uin":parent_uin}),
                );
            }
            let rich = upload(true).await?;
            progress::checkpoint(json!({}));
            let v = send(
                "emotion_cgi_re_feeds",
                vec![
                    ("qzreferrer", referrer),
                    ("inCharset", "utf-8".into()),
                    ("outCharset", "utf-8".into()),
                    ("hostUin", owner.to_owned()),
                    ("format", "json".into()),
                    ("ref", "feeds".into()),
                    ("topicId", format!("{owner}_{tid}__1")),
                    ("feedsType", "100".into()),
                    ("private", "0".into()),
                    ("paramstr", "1".into()),
                    ("richtype", if rich.is_empty() { "" } else { "1" }.into()),
                    ("richval", rich),
                    ("isSignIn", "".into()),
                    ("uin", self_uin.to_owned()),
                    ("content", content),
                    ("plat", "qzone".into()),
                    ("source", "ic".into()),
                    ("platformid", "52".into()),
                ],
            )
            .await?;
            success(&v)?;
            Ok(json!({"comment_id":comment_receipt(&v)?}))
        }
        _ => Err(bad()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[tokio::test]
    async fn publishing_and_comments_use_real_forms_and_distinct_targets_on_http_peer() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        let router =
            axum::Router::new().route(
                "/{path}",
                axum::routing::post(
                    move |axum::extract::Path(path): axum::extract::Path<String>,
                          axum::Form(form): axum::Form<
                        std::collections::HashMap<String, String>,
                    >| {
                        let calls = counted.clone();
                        async move {
                            calls.fetch_add(1, Ordering::SeqCst);
                            let result = match path.as_str() {
                                "emotion_cgi_publish_v6" => {
                                    assert_eq!(form["hostuin"], "42");
                                    assert_eq!(form["con"], "  text & + 中文\n");
                                    assert_eq!(form["ugc_right"], "128");
                                    assert_eq!(form["allow_uins"], "71|72");
                                    assert_eq!(form["richtype"], "1");
                                    assert_eq!(form["richval"], "image-a\timage-b");
                                    json!({"code":0,"tid":"new-post","now":123})
                                }
                                "emotion_cgi_re_feeds" => {
                                    assert_eq!(form["uin"], "42");
                                    assert_eq!(form["hostUin"], "71");
                                    assert_eq!(form["topicId"], "71_post__1");
                                    assert_eq!(form["richval"], "image-a\timage-b");
                                    json!({"code":0,"commentid":"new-comment"})
                                }
                                "emotion_cgi_addreply_ugc" => {
                                    assert_eq!(form["uin"], "42");
                                    assert_eq!(form["hostUin"], "71");
                                    assert_eq!(form["hostuin"], "42");
                                    assert_eq!(form["topicId"], "71_post");
                                    assert_eq!(form["commentId"], "0");
                                    assert_eq!(form["commentUin"], "72");
                                    assert_eq!(
                                        form["content"],
                                        "@{uin:73,nick:A%25%2C%7D,auto:1} reply"
                                    );
                                    assert!(!form.contains_key("richval"));
                                    json!({"code":0,"data":{"id":"new-reply"}})
                                }
                                _ => panic!("unexpected CGI"),
                            };
                            axum::Json(result)
                        }
                    },
                ),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        for (name, p, expected) in [
            (
                "send_qzone_msg",
                json!({"content":"  text & + 中文\n","ugc_right":128,"target_uins":[71,72,71]}),
                json!({"tid":"new-post","time":123}),
            ),
            (
                "comment_qzone",
                json!({"tid":"post","content":"comment"}),
                json!({"comment_id":"new-comment"}),
            ),
            (
                "comment_qzone",
                json!({"tid":"post","content":"reply","comment_id":"0","comment_uin":72,"reply_uin":73,"reply_name":"A%,}"}),
                json!({"comment_id":"new-reply","parent_comment_id":"0","parent_comment_uin":72}),
            ),
        ] {
            let result = run(
                "42",
                "71",
                name,
                &p,
                |reply| {
                    assert!(p.get("comment_id").is_none(), "reply cannot upload");
                    assert_eq!(reply, name == "comment_qzone");
                    std::future::ready(Ok("image-a\timage-b".into()))
                },
                |path, body| async move {
                    let v = reqwest::Client::new()
                        .post(format!("http://{address}/{path}"))
                        .header("Content-Type", "application/x-www-form-urlencoded")
                        .body(web::form(&body))
                        .send()
                        .await
                        .unwrap()
                        .json::<Value>()
                        .await
                        .unwrap();
                    Ok(v)
                },
            )
            .await
            .unwrap();
            assert_eq!(result, expected);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        server.abort();
    }

    #[tokio::test]
    async fn write_failures_and_cancellation_retain_uploads_without_retry_or_false_success() {
        for mode in [
            "denied",
            "transport",
            "cancel",
            "missing",
            "accepted-incomplete",
        ] {
            let calls = std::cell::Cell::new(0);
            let error = progress::run(
                Duration::from_millis(10),
                run(
                    "42",
                    "42",
                    "send_qzone_msg",
                    &json!({"content":"text"}),
                    |_| async {
                        progress::uploaded("qzone:album:a", "complete");
                        progress::checkpoint(json!({"delivery":"not-sent"}));
                        Ok("uploaded-a".into())
                    },
                    |_, _| {
                        calls.set(calls.get() + 1);
                        async move {
                            match mode {
                                "denied" => Ok(json!({"code":7})),
                                "transport" => Err(error(Error {
                                    code: "WEB_TRANSPORT",
                                })),
                                "cancel" => std::future::pending().await,
                                "accepted-incomplete" => {
                                    Ok(json!({"code":0,"tid":"accepted-post"}))
                                }
                                _ => Ok(json!({"code":0})),
                            }
                        }
                    },
                ),
            )
            .await
            .unwrap_err();
            assert_eq!(calls.get(), 1);
            assert_eq!(error["uploaded_resources"], json!(["qzone:album:a"]));
            assert_eq!(
                error["delivery"],
                match mode {
                    "denied" => "server-rejected",
                    "accepted-incomplete" => "server-accepted",
                    _ => "unknown",
                }
            );
            if mode == "accepted-incomplete" {
                assert_eq!(error["data"]["tid"], "accepted-post");
            }
        }
    }
}
