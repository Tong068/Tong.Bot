use super::*;
use operations::{business_error, string};
use tong_runtime::core::{
    codec::{self, bytes as b, uint as u},
    message_actions::{nested, scalar, success, text},
};

pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    let account = app
        .manager
        .as_ref()
        .unwrap()
        .account(Some(r.id))
        .await
        .map_err(from_error)?;
    if name == "set_group_sign" {
        let body = b(
            2,
            [
                b(1, &r.uin),
                b(2, id(p, "group_id")?.to_string()),
                b(3, "9.0.90"),
            ]
            .concat(),
        );
        // Preserve the reference's case-sensitive wire command and CGI version.
        let rsp = account
            .request(
                "OidbSvcTrpcTcp.0xEB7_1".into(),
                core::oidb::request(0xeb7, 1, &body, false),
            )
            .await
            .map_err(request_error)?;
        core::oidb::response(&rsp.body, 0xeb7, 1, false).map_err(business_error)?;
        return Ok(Value::Null);
    }
    if name == "click_inline_keyboard_button" {
        let body = [
            u(3, group_admin::word(p, "bot_appid", None)?),
            u(4, group_admin::word(p, "msg_seq", None)?),
            b(5, web::param(p, "button_id")?),
            b(6, string(p, "callback_data", Some(""))?),
            u(7, 0),
            u(8, id(p, "group_id")? as u64),
            u(9, 1),
        ]
        .concat();
        let f = operations::oidb(app, r, 0x112e, 1, body, true).await?;
        let result=(||->core::Result<Value>{Ok(json!({"result":scalar(&f,3)?,"errMsg":text(&f,5)?,"status":0,"promptText":text(&f,4)?,"promptType":0,"promptIcon":0}))})().map_err(business_error)?;
        if result["result"] != 0 {
            let mut err = business_error(Error {
                code: "BUSINESS_REJECTED",
            });
            err["data"] = result;
            return Err(err);
        }
        return Ok(result);
    }
    let typ = string(p, "type", Some("bili"))?;
    let (appid, icon) = match typ {
        "" | "bili" => ("1109937557", "51f90239b78a2e4994c11215f4c4ba15_200.jpg"),
        "weibo" => ("1109224783", "35bbb44dc68e65194cfacfb206b8f1f7_200.jpg"),
        _ => return Err(bad()),
    };
    let alias = |a, b| -> Result<&str, Value> {
        let first = string(p, a, Some(""))?;
        let second = string(p, b, Some(""))?;
        Ok(if first.is_empty() { second } else { first })
    };
    let body = [
        b(2, "V1_PC_MINISDK_99.99.99_1_APP_A"),
        b(
            4,
            [
                b(2, appid),
                b(3, string(p, "title", Some(""))?),
                b(4, string(p, "desc", Some(""))?),
                b(9, alias("picUrl", "pic_url")?),
                b(11, alias("jumpUrl", "jump_url")?),
                b(12, format!("http://miniapp.gtimg.cn/public/appicon/{icon}")),
            ]
            .concat(),
        ),
    ]
    .concat();
    let rsp = account
        .request("LightAppSvc.mini_app_share.AdaptShareInfo".into(), body)
        .await
        .map_err(request_error)?;
    (||->core::Result<Value>{
        let f=codec::decode(&rsp.body,2048)?;success(&f,2)?;
        let v:Value=serde_json::from_str(&text(&nested(&f,4)?,2)?).map_err(|_|Error{code:"BUSINESS_JSON"})?;
        core::check(v.is_object()&&v["appName"].as_str().is_some_and(|s|!s.is_empty())&&v["metaData"].is_object(),"ARK_FORMAT")?;
        Ok(json!({"data":{"ver":v["ver"],"prompt":v["prompt"],"config":v["config"],"app":v["appName"],"view":v["appView"],"meta":v["metaData"],"miniappShareOrigin":3,"miniappOpenRefer":"10002"}}))
    })().map_err(business_error)
}
