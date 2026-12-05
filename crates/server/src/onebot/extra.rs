use super::*;
use operations::{business_error, oidb_form, string};
use tong_runtime::core::{
    codec::{self, bytes as b, uint as u},
    message_actions::{nested, rows, scalar, success, text},
};

pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    if matches!(name, "set_qq_avatar" | "set_group_portrait") {
        let group = if name == "set_group_portrait" {
            Some(id(p, "group_id")? as u32)
        } else {
            None
        };
        let data = media::load_image(app, r, media::source(p, "file")?).await?;
        let image = core::media::image(&data).map_err(from_error)?;
        let extend = group.map_or_else(Vec::new, |g| {
            [u(1, 101), u(2, g.into()), b(3, u(1, 1)), u(5, 3), u(6, 1)].concat()
        });
        media::highway(
            app,
            r,
            if group.is_some() { 3000 } else { 90 },
            &image,
            &data,
            &extend,
        )
        .await?;
        return Ok(Value::Null);
    }
    if name == "get_group_todo_list" {
        return todos(app, r, p).await;
    }
    let group = p
        .get("group_id")
        .map(|_| id(p, "group_id").map(|v| v as u32))
        .transpose()?;
    let user = p
        .get("user_id")
        .map(|_| id(p, "user_id").map(|v| v as u32))
        .transpose()?;
    if group.is_some() == user.is_some() {
        return Err(bad());
    }
    if name == "send_tuwen_ark" {
        let target = group.or(user).unwrap();
        let jump = string(p, "jump_url", None)?;
        let preview = string(
            p,
            "preview_url",
            Some(
                "https://tangram-1251316161.file.myqcloud.com/files/20210721/e50a8e37e08f29bf1ffc7466e1950690.png",
            ),
        )?;
        for value in [jump, preview].iter().filter(|s| !s.is_empty()) {
            if !reqwest::Url::parse(value)
                .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
            {
                return Err(bad());
            }
        }
        let body = [
            b(
                1,
                [
                    u(1, 100446242),
                    u(2, 1),
                    u(3, 0),
                    b(5, u(1, 1)),
                    u(11, target.into()),
                    b(
                        12,
                        [
                            u(1, 1),
                            b(10, string(p, "title", None)?),
                            b(11, string(p, "desc", None)?),
                            b(12, string(p, "summary", Some("[分享]"))?),
                            b(13, jump),
                            b(14, preview),
                        ]
                        .concat(),
                    ),
                ]
                .concat(),
            ),
            b(
                2,
                [u(1, u64::from(group.is_some())), u(2, target.into())].concat(),
            ),
        ]
        .concat();
        let f = oidb_form(app, r, (0xdc2, 34), body, true, false).await?;
        let result = rows(&f, 1).map_err(business_error)?;
        if result.is_empty() {
            return Err(business_error(Error {
                code: "ARK_DELIVERY_RESULT_MISSING",
            }));
        }
        for result in result {
            success(&result, 4).map_err(business_error)?;
        }
        return Ok(Value::Null);
    }
    let ark = if let Some(group) = group {
        let f = oidb_form(
            app,
            r,
            (0x8b7, 5),
            [u(1, 1), u(2, group.into()), u(5, 1)].concat(),
            true,
            true,
        )
        .await?;
        success(&f, 1).map_err(business_error)?;
        text(&f, 5).map_err(business_error)?
    } else {
        let user = user.unwrap();
        let phone = string(p, "phone_number", Some(""))?;
        let f=oidb_form(app,r,(0x12b6,0),[u(1,user.into()),b(2,if phone.is_empty(){"-"}else{phone}),b(3,format!("mqqapi://card/show_pslcard?src_type=internal&source=sharecard&version=1&uin={user}"))].concat(),true,false).await?;
        text(&f, 1).map_err(business_error)?
    };
    if !serde_json::from_str::<Value>(&ark).is_ok_and(|v| v.is_object()) {
        return Err(business_error(Error {
            code: "ARK_RESPONSE_INVALID",
        }));
    }
    Ok(
        if matches!(name, "share_group_ex" | "send_group_ark_share") {
            json!(ark)
        } else {
            json!({"arkMsg":ark})
        },
    )
}
async fn todos(app: &App, r: &Record, p: &Value) -> Result<Value, Value> {
    let group = id(p, "group_id")? as u32;
    let f = oidb_form(
        app,
        r,
        (0x9474, 0),
        [u(1, group.into()), u(2, 1)].concat(),
        true,
        false,
    )
    .await?;
    let rows = rows(&f, 1).map_err(business_error)?;
    if rows.len() > 1000 {
        return Err(failed(100, "TODO_COUNT_LIMIT"));
    }
    let manager = app.manager.as_ref().unwrap();
    let root = manager.root_for(r);
    let account = manager.account(Some(r.id)).await.map_err(from_error)?;
    let mut result = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for row in rows {
        if scalar(&row, 4).map_err(business_error)? != 0 {
            continue;
        }
        let source = text(&row, 3).map_err(business_error)?;
        let (sequence, random) = source
            .split_once('_')
            .ok_or_else(|| failed(100, "TODO_IDENTITY_INVALID"))?;
        let sequence = sequence
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| failed(100, "TODO_IDENTITY_INVALID"))?;
        let random = random
            .parse::<i64>()
            .ok()
            .filter(|n| *n >= i64::from(i32::MIN) && *n <= i64::from(u32::MAX))
            .ok_or_else(|| failed(100, "TODO_IDENTITY_INVALID"))?;
        if !seen.insert(sequence) {
            return Err(failed(100, "TODO_DUPLICATE"));
        }
        let common = codec::blob(&row, 20)
            .map_err(business_error)?
            .map(|v| codec::decode(v, 128))
            .transpose()
            .map_err(business_error)?
            .unwrap_or_default();
        if let Some(jump) = codec::blob(&common, 2).map_err(business_error)? {
            let jump = codec::decode(jump, 32).map_err(business_error)?;
            if let Some(param) = codec::blob(&jump, 3)
                .map_err(business_error)?
                .filter(|v| !v.is_empty())
            {
                let v: Value =
                    serde_json::from_slice(param).map_err(|_| failed(100, "TODO_JUMP_INVALID"))?;
                if v["seq"].as_u64() != Some(sequence.into())
                    || v["random"].as_i64() != Some(random)
                {
                    return Err(failed(100, "TODO_IDENTITY_MISMATCH"));
                }
            }
        }
        let msg = if let Some(m) =
            messages::by_group_sequence(&root, group, sequence).map_err(from_error)?
        {
            m
        } else {
            account.history_slot().await;
            let rsp = account
                .request(
                    core::history::GROUP.into(),
                    core::history::group_request(group, sequence, sequence).map_err(from_error)?,
                )
                .await
                .map_err(request_error)?;
            let messages = core::history::group_response(&rsp.body, group, sequence, sequence)
                .map_err(business_error)?;
            let m = messages
                .first()
                .ok_or_else(|| failed(100, "TODO_MESSAGE_UNAVAILABLE"))?;
            messages::history_message(&root, &r.uin, m).map_err(from_error)?
        };
        if msg["message_random"].as_u64() != Some(random as u32 as u64) {
            return Err(failed(100, "TODO_IDENTITY_MISMATCH"));
        }
        let summary = if codec::blob(&common, 1).map_err(business_error)?.is_some() {
            text(&nested(&common, 1).map_err(business_error)?, 3).map_err(business_error)?
        } else if codec::blob(&row, 12).map_err(business_error)?.is_some() {
            text(&nested(&row, 12).map_err(business_error)?, 2).map_err(business_error)?
        } else {
            String::new()
        };
        result.push(json!({"message_id":msg["message_id"],"message_seq":sequence,"message_random":random,"message":msg["message"],"text":summary,"create_time":scalar(&common,3).map_err(business_error)?,"update_time":scalar(&common,4).map_err(business_error)?}));
    }
    Ok(json!(result))
}
