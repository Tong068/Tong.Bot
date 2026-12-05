use super::*;
fn receipt(v: &Value, reply: bool) -> Result<String, Value> {
    // This CGI may omit both numeric codes on success. A complete upload
    // handle is its acknowledgement; any supplied nonzero code still wins.
    if v.get("code").is_some() || v.get("subcode").is_some() {
        success(v)?;
    }
    let d = &v["data"];
    let album = nonempty(&d["albumid"])?;
    let loc = nonempty(&d["lloc"])?;
    if [album, loc]
        .iter()
        .any(|s| s.contains([',', '\t', '\r', '\n']))
    {
        return Err(error(Error {
            code: "QZONE_IMAGE_FORMAT",
        }));
    }
    let url = nonempty(&d["url"])?;
    let parsed = reqwest::Url::parse(url).map_err(|_| {
        error(Error {
            code: "QZONE_IMAGE_FORMAT",
        })
    })?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(error(Error {
            code: "QZONE_IMAGE_FORMAT",
        }));
    }
    progress::uploaded(&format!("qzone:{album}:{loc}"), "complete");
    if reply {
        return Ok(url.into());
    }
    let typ = uint(d.get("type").unwrap_or(&json!(0)))?;
    let h = uint(d.get("height").unwrap_or(&json!(0)))?;
    let w = uint(d.get("width").unwrap_or(&json!(0)))?;
    Ok(format!(",{album},{loc},{loc},{typ},{h},{w},,{h},{w}"))
}
pub(super) async fn run<F, Fut>(
    sources: Vec<String>,
    reply: bool,
    mut upload: F,
) -> Result<String, Value>
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = Result<Value, Value>>,
{
    let mut out = Vec::new();
    // Publishing/commenting has not started. An interrupted image upload may
    // have a side effect, so only its upload_delivery is unknown.
    progress::checkpoint(
        json!({"delivery":"not-sent","upload_delivery":"unknown","read_stage":"qzone_image_upload"}),
    );
    for source in sources {
        let value = upload(source).await.map_err(|mut error| {
            error["upload_delivery"] = error["delivery"].as_str().unwrap_or("unknown").into();
            error["delivery"] = "not-sent".into();
            error
        })?;
        out.push(receipt(&value, reply).map_err(|mut error| {
            error["upload_delivery"] = if success(&value).is_ok() {
                "server-accepted"
            } else if success(&value).is_err_and(|v| v["wording"] == "WEB_BUSINESS_REJECTED") {
                "server-rejected"
            } else {
                "unknown"
            }
            .into();
            error["delivery"] = "not-sent".into();
            error
        })?);
    }
    // The next await may publish. Never leave a read/preparation checkpoint
    // that would incorrectly classify an interrupted write as not sent.
    progress::checkpoint(json!({}));
    Ok(out.join("\t"))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn uploaded(n: &str) -> Value {
        json!({"code":0,"data":{"albumid":"album","lloc":n,"url":format!("https://img.invalid/{n}"),"type":1,"width":20,"height":10}})
    }
    #[tokio::test]
    async fn upload_handle_without_numeric_code_is_real_ack_but_missing_or_denied_handle_is_not() {
        let mut value = uploaded("one");
        value.as_object_mut().unwrap().remove("code");
        let result = run(vec!["fixture".into()], false, |_| {
            std::future::ready(Ok(value.clone()))
        })
        .await
        .unwrap();
        assert_eq!(result, ",album,one,one,1,10,20,,10,20");
        for (value, delivery) in [
            (json!({}), "unknown"),
            (json!({"code":7,"data":value["data"]}), "server-rejected"),
            (
                json!({"code":0,"data":{"albumid":"a","lloc":"b"}}),
                "server-accepted",
            ),
        ] {
            let e = run(vec!["fixture".into()], false, |_| {
                std::future::ready(Ok(value.clone()))
            })
            .await
            .unwrap_err();
            assert_eq!(e["delivery"], "not-sent");
            assert_eq!(e["upload_delivery"], delivery);
        }
    }
    #[tokio::test]
    async fn multiple_images_keep_order_and_confirmed_receipts_on_later_failure_or_timeout() {
        let result = run(vec!["a".into(), "b".into()], false, |n| async move {
            Ok(uploaded(&n))
        })
        .await
        .unwrap();
        assert_eq!(
            result,
            ",album,a,a,1,10,20,,10,20\t,album,b,b,1,10,20,,10,20"
        );
        assert_eq!(
            run(vec!["a".into()], true, |n| async move { Ok(uploaded(&n)) })
                .await
                .unwrap(),
            "https://img.invalid/a"
        );
        for timeout in [false, true] {
            let error = progress::run(Duration::from_millis(10), async {
                run(vec!["a".into(), "b".into()], false, |n| async move {
                    if n == "b" {
                        if timeout {
                            std::future::pending::<()>().await;
                        }
                        return Err(error(Error {
                            code: "WEB_BUSINESS_REJECTED",
                        }));
                    }
                    Ok(uploaded(&n))
                })
                .await
                .map(Value::String)
            })
            .await
            .unwrap_err();
            assert_eq!(error["delivery"], "not-sent");
            assert_eq!(error["uploaded_resources"], json!(["qzone:album:a"]));
            assert_eq!(
                error["upload_delivery"],
                if timeout {
                    "unknown"
                } else {
                    "server-rejected"
                }
            );
            assert_eq!(error["upload_batch_delivery"], "partially-accepted");
        }
        let error = progress::run(Duration::from_millis(10), async {
            run(vec!["a".into()], false, |n| async move { Ok(uploaded(&n)) }).await?;
            std::future::pending().await
        })
        .await
        .unwrap_err();
        assert_eq!(
            error["delivery"], "unknown",
            "post preparation can send a write"
        );
    }
}
