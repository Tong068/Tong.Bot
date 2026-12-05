//! One explicitly authorized own-space post. No arbitrary writes, retry,
//! comments, likes, public visibility, or destructive cleanup are exposed.
use super::*;

#[derive(Default)]
pub(super) struct State {
    attempted: bool,
}
fn outcome(stage: &str, result: &Value) -> Value {
    let code = result["wording"].as_str().filter(|s| {
        s.len() <= 96
            && s.bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    });
    json!({"operation":"qzone_self_test","stage":stage,"ok":result["status"]=="ok","code":code,"delivery":result["delivery"],"no_retry":true})
}
impl State {
    pub(super) async fn run(&mut self, app: &Arc<App>, owner: &Record) -> Value {
        if std::env::var("TONG_PROBE_QZONE_SELF_TEST").as_deref() != Ok("1") {
            return json!({"operation":"qzone_self_test","code":"EXPLICIT_WRITE_SCOPE_REQUIRED"});
        }
        if std::mem::replace(&mut self.attempted, true) {
            return json!({"operation":"qzone_self_test","code":"TEST_ALREADY_ATTEMPTED_NO_RETRY"});
        }
        let marker = format!("Tong.Bot API 验证（仅自己可见） {}", Uuid::new_v4());
        // Static synthetic pixel, containing no account or personal data.
        let image = "base64://iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAIAAABLbSncAAAAEUlEQVR4nGOQy9uCFTEMLQkAHRlQAfrYTbIAAAAASUVORK5CYII=";
        let result=last(app.clone(),owner.clone(),json!({"action":"send_qzone_msg","params":{"content":marker,"ugc_right":64,"images":[image]}})).await;
        let publish = outcome("publish", &result);
        println!("{publish}");
        if result["delivery"] == "not-sent" {
            return json!({"operation":"qzone_self_test","stage":"publish_not_sent","publish":publish,"posts_created":0,"no_retry":true});
        }
        let Some(tid) = result["data"]["tid"].as_str().filter(|s| !s.is_empty()) else {
            // A timed-out post may exist. Read once by our unique marker;
            // never issue another publish, even if eventual consistency hides it.
            let list = last(
                app.clone(),
                owner.clone(),
                json!({"action":"get_qzone_msg_list","params":{"num":20,"pos":0}}),
            )
            .await;
            let found = list["data"]["msglist"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|v| v["content"] == marker)
                .count();
            return json!({"operation":"qzone_self_test","stage":"publish_unknown_readback","publish":publish,"lookup_ok":list["status"]=="ok","matching_posts":found,"no_retry":true});
        };
        let session = match web::session(app, owner, "qzone.qq.com").await {
            Ok(session) => session,
            Err(e) => return outcome("readback_session", &e),
        };
        let before = match qzone::detail(&session, &owner.uin, tid, &json!({"num":1})).await {
            Ok(v) => v,
            Err(e) => return outcome("before", &e),
        };
        let images = before["pic"].as_array().map_or(0, Vec::len);
        if before["content"] != marker
            || images != 1
            || web::uint(&before["ugc_right"]).ok() != Some(64)
        {
            return json!({"operation":"qzone_self_test","stage":"before","code":"CONTENT_OR_PRIVATE_RIGHT_UNVERIFIED","no_retry":true});
        }
        let update = last(
            app.clone(),
            owner.clone(),
            json!({"action":"set_qzone_msg_right","params":{"tid":tid,"ugc_right":64}}),
        )
        .await;
        println!("{}", outcome("update_private_right", &update));
        let after = match qzone::detail(&session, &owner.uin, tid, &json!({"num":1})).await {
            Ok(v) => v,
            Err(e) => return outcome("after", &e),
        };
        let keys = |v: &Value| {
            v["pic"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|p| p["pic_id"].clone())
                .collect::<Vec<_>>()
        };
        json!({"operation":"qzone_self_test","stage":"verified","publish_ok":result["status"]=="ok","update_ok":update["status"]=="ok","content_preserved":before["content"]==after["content"],"images_preserved":keys(&before)==keys(&after),"private_right":web::uint(&after["ugc_right"]).ok()==Some(64),"posts_created":1,"rights_requests":1,"retained_private_test_post":true,"no_retry":true})
    }
}
