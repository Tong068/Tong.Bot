//! Business actions share the account's raw dispatch, with independent OIDB validation.
use super::*;
use tong_runtime::core::codec::{self, bytes, uint};

pub(super) fn string<'a>(
    p: &'a Value,
    key: &str,
    default: Option<&'a str>,
) -> Result<&'a str, Value> {
    let s = match p.get(key) {
        None => default.ok_or_else(bad)?,
        Some(v) => v.as_str().ok_or_else(bad)?,
    };
    if s.len() > 65536 {
        return Err(bad());
    }
    Ok(s)
}
pub(super) async fn uid(app: &App, record: &Record, user: u32) -> Result<String, Value> {
    let manager = app.manager.as_ref().unwrap();
    if record.uin.parse::<u32>().ok() == Some(user) {
        return manager
            .account(Some(record.id))
            .await
            .map_err(from_error)?
            .own_uid()
            .map_err(from_error);
    }
    if let Ok(uid) = messages::uid_for(&manager.root_for(record), user)
        && valid_uid(&uid)
    {
        return Ok(uid);
    }
    let friends = manager
        .roster(record, Kind::Friends, false, Some(user))
        .await
        .map_err(from_error)?;
    if let Snapshot::Friends(roster) = &*friends
        && let Some(friend) = roster
            .friends
            .iter()
            .find(|f| f.user_id == user && valid_uid(&f.uid))
    {
        return Ok(friend.uid.clone());
    }
    let s = app
        .manager
        .as_ref()
        .unwrap()
        .roster(record, Kind::Profile(user), false, Some(user))
        .await
        .map_err(from_error)?;
    let Snapshot::Detail(v) = &*s else {
        unreachable!()
    };
    let uid = v["uid"]
        .as_str()
        .filter(|v| valid_uid(v))
        .ok_or_else(|| failed(100, "USER_UID_UNAVAILABLE"))?;
    Ok(uid.into())
}
fn valid_uid(v: &str) -> bool {
    v.starts_with("u_")
        && (3..=128).contains(&v.len())
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}
pub(super) async fn uin(app: &App, record: &Record, uid: &str) -> Result<u32, Value> {
    if !valid_uid(uid) {
        return Err(failed(100, "PROFILE_IDENTITY_INVALID"));
    }
    let manager = app.manager.as_ref().unwrap();
    let root = manager.root_for(record);
    let account = manager.account(Some(record.id)).await.map_err(from_error)?;
    if account.own_uid().map_err(from_error)? == uid {
        return record.uin.parse().map_err(|_| bad());
    }
    if let Some(uin) = messages::uin_for(&root, uid).map_err(from_error)? {
        return Ok(uin);
    }
    let reply = account
        .request(
            core::contacts::PROFILE.into(),
            core::contacts::profile_request_uid(uid).map_err(from_error)?,
        )
        .await
        .map_err(request_error)?;
    let profile = core::contacts::profile_response_uid(&reply.body, uid).map_err(business_error)?;
    let uin = profile["user_id"].as_u64().ok_or_else(bad)? as u32;
    messages::remember_identity(&root, uid, uin).map_err(from_error)?;
    Ok(uin)
}
pub(super) async fn group_uid(
    app: &App,
    record: &Record,
    user: u32,
    group: u64,
) -> Result<String, Value> {
    let members = app
        .manager
        .as_ref()
        .unwrap()
        .roster(record, Kind::Members(group as u32), false, Some(user))
        .await
        .map_err(from_error)?;
    if let Snapshot::Members { members, .. } = &*members
        && let Some(member) = members
            .iter()
            .find(|m| m.user_id == user && valid_uid(&m.uid))
    {
        return Ok(member.uid.clone());
    }
    uid(app, record, user).await
}
pub(super) fn business_error(e: Error) -> Value {
    let rejected = matches!(
        e.code,
        "BUSINESS_REJECTED" | "OIDB_REJECTED" | "HISTORY_REJECTED" | "GROUP_DETAIL_REJECTED"
    );
    let mut v = from_error(e);
    v["delivery"] = if rejected {
        "server-rejected"
    } else {
        "unknown"
    }
    .into();
    v
}
pub(super) async fn oidb(
    app: &App,
    record: &Record,
    service: u32,
    method: u32,
    body: Vec<u8>,
    read: bool,
) -> Result<Vec<codec::Field>, Value> {
    oidb_form(app, record, (service, method), body, read, false).await
}
pub(super) async fn oidb_form(
    app: &App,
    record: &Record,
    command: (u32, u32),
    body: Vec<u8>,
    read: bool,
    uin_form: bool,
) -> Result<Vec<codec::Field>, Value> {
    let (service, method) = command;
    let a = app
        .manager
        .as_ref()
        .unwrap()
        .account(Some(record.id))
        .await
        .map_err(from_error)?;
    let r = a
        .request(
            format!("OidbSvcTrpcTcp.0x{service:x}_{method}"),
            core::oidb::request(service, method, &body, uin_form),
        )
        .await
        .map_err(request_error)?;
    core::oidb::response(&r.body, service, method, read).map_err(|e| {
        let code = e.code;
        let mut v = from_error(e);
        v["delivery"] = if code == "OIDB_REJECTED" {
            "server-rejected"
        } else {
            "unknown"
        }
        .into();
        v
    })
}
pub(super) async fn execute(
    app: &App,
    record: &Record,
    name: &str,
    p: &Value,
) -> Result<Value, Value> {
    let group = || id(p, "group_id").map(|v| v as u64);
    let user = || id(p, "user_id").map(|v| v as u32);
    let (service, method, body) = match name {
        "delete_friend" => (
            0x126b,
            0,
            bytes(
                1,
                [
                    bytes(1, uid(app, record, user()?).await?),
                    bytes(
                        2,
                        [
                            uint(1, 130),
                            uint(2, 109),
                            bytes(3, [uint(1, 8), uint(2, 8), uint(3, 50)].concat()),
                        ]
                        .concat(),
                    ),
                    uint(3, boolean(p, "block", false)?.into()),
                    uint(4, 1),
                ]
                .concat(),
            ),
        ),
        "set_friends_category" => {
            let u = id(p, "uin")? as u32;
            if p.get("categoryId").is_some() == p.get("categoryName").is_some() {
                return Err(bad());
            }
            let category = if p.get("categoryId").is_some() {
                group_admin::word(p, "categoryId", None)?
            } else {
                let name = string(p, "categoryName", None)?;
                let s = app
                    .manager
                    .as_ref()
                    .unwrap()
                    .roster(record, Kind::Friends, false, None)
                    .await
                    .map_err(from_error)?;
                let Snapshot::Friends(f) = &*s else {
                    unreachable!()
                };
                let matches: Vec<_> = f.categories.iter().filter(|c| c.name == name).collect();
                if matches.len() != 1 {
                    return Err(failed(100, "FRIEND_CATEGORY_NOT_UNIQUE"));
                }
                matches[0].id.into()
            };
            (
                0x1255,
                0,
                [bytes(1, uid(app, record, u).await?), uint(2, category)].concat(),
            )
        }
        "set_qq_profile" | "set_self_longnick" => {
            let mut body = uint(1, record.uin.parse().unwrap());
            if name == "set_self_longnick" {
                let s = string(
                    p,
                    if p.get("longNick").is_some() {
                        "longNick"
                    } else {
                        "long_nick"
                    },
                    None,
                )?;
                body.extend(bytes(2, [uint(1, 102), bytes(2, s)].concat()));
            } else {
                for (key, tag) in [("nickname", 20002), ("personal_note", 102)] {
                    if p.get(key).is_some() {
                        body.extend(bytes(
                            2,
                            [uint(1, tag), bytes(2, string(p, key, None)?)].concat(),
                        ));
                    }
                }
                if p.get("sex").is_some() {
                    let sex = group_admin::word(p, "sex", None)?;
                    if sex > 2 {
                        return Err(bad());
                    }
                    body.extend(bytes(3, [uint(1, 20009), uint(2, sex)].concat()));
                }
                if p.get("nickname").is_none()
                    && p.get("personal_note").is_none()
                    && p.get("sex").is_none()
                {
                    return Ok(Value::Null);
                }
            }
            oidb(app, record, 0x112a, 2, body, false).await?;
            return Ok(if name == "set_self_longnick" {
                json!({})
            } else {
                Value::Null
            });
        }
        "set_input_status" => {
            let typ = group_admin::word(p, "event_type", Some(0))?;
            oidb(
                app,
                record,
                0xcd4,
                1,
                bytes(
                    1,
                    [
                        bytes(1, uid(app, record, user()?).await?),
                        uint(2, 0),
                        uint(3, typ),
                    ]
                    .concat(),
                ),
                false,
            )
            .await?;
            return Ok(json!({}));
        }
        "set_online_status" | "set_diy_online_status" => {
            let body = if name == "set_diy_online_status" {
                [
                    uint(1, 10),
                    uint(2, 2000),
                    uint(3, 0),
                    bytes(
                        4,
                        [
                            uint(1, group_admin::word(p, "face_id", None)?),
                            bytes(2, string(p, "wording", Some(""))?),
                            uint(3, group_admin::word(p, "face_type", Some(1))?),
                        ]
                        .concat(),
                    ),
                ]
                .concat()
            } else {
                [
                    uint(1, group_admin::word(p, "status", None)?),
                    uint(2, group_admin::word(p, "ext_status", Some(0))?),
                    uint(3, group_admin::word(p, "battery_status", Some(100))?),
                ]
                .concat()
            };
            let account = app
                .manager
                .as_ref()
                .unwrap()
                .account(Some(record.id))
                .await
                .map_err(from_error)?;
            let rsp = account
                .request(
                    "trpc.qq_new_tech.status_svc.StatusService.SetStatus".into(),
                    body,
                )
                .await
                .map_err(request_error)?;
            let f = codec::decode(&rsp.body, 128).map_err(business_error)?;
            core::message_actions::success(&f, 1).map_err(business_error)?;
            let message = core::message_actions::text(&f, 2).map_err(business_error)?;
            if !message.is_empty() && message != "set status success" {
                return Err(business_error(Error {
                    code: "BUSINESS_REJECTED",
                }));
            }
            return Ok(Value::Null);
        }
        "translate_en2zh" => {
            let words = p["words"]
                .as_array()
                .filter(|v| v.len() <= 100)
                .ok_or_else(bad)?;
            let words = words
                .iter()
                .map(|w| w.as_str().filter(|s| s.len() <= 65536).ok_or_else(bad))
                .collect::<Result<Vec<_>, _>>()?;
            if words.is_empty() {
                return Ok(json!({"words":[]}));
            }
            let f = oidb(
                app,
                record,
                0x990,
                2,
                [
                    bytes(
                        2,
                        [
                            bytes(1, "en"),
                            bytes(2, "zh"),
                            words.iter().flat_map(|w| bytes(3, w)).collect(),
                        ]
                        .concat(),
                    ),
                    uint(10, 1),
                    uint(12, 1),
                ]
                .concat(),
                true,
            )
            .await?;
            let parse = || -> core::Result<Value> {
                let f = core::message_actions::nested(&f, 2)?;
                core::message_actions::success(&f, 1)?;
                let translated = f
                    .iter()
                    .filter(|f| f.number == 6)
                    .map(|f| match &f.value {
                        codec::Value::Bytes(b) => String::from_utf8(b.clone()).map_err(|_| Error {
                            code: "BUSINESS_UTF8",
                        }),
                        _ => Err(Error {
                            code: "BUSINESS_FORMAT",
                        }),
                    })
                    .collect::<core::Result<Vec<_>>>()?;
                core::check(
                    translated.len() == words.len(),
                    "TRANSLATION_COUNT_MISMATCH",
                )?;
                Ok(json!({"words":translated}))
            };
            return parse().map_err(business_error);
        }
        "set_friend_add_request" => {
            let flag = string(p, "flag", None)?;
            if flag.is_empty()
                || flag.len() > 128
                || !flag
                    .bytes()
                    .all(|v| v.is_ascii_alphanumeric() || b"_-".contains(&v))
            {
                return Err(bad());
            }
            let target = if flag.bytes().all(|b| b.is_ascii_digit()) {
                uid(app, record, flag.parse().map_err(|_| bad())?).await?
            } else {
                flag.into()
            };
            let approve = boolean(p, "approve", true)?;
            let remark = string(p, "remark", Some(""))?;
            oidb(
                app,
                record,
                0xb5d,
                44,
                [uint(1, if approve { 3 } else { 5 }), bytes(2, &target)].concat(),
                false,
            )
            .await?;
            if approve && !remark.is_empty() {
                friend_remark(app, record, &target, None, remark)
                    .await
                    .map_err(|mut error| {
                        error["completed_operations"] = json!(["set_friend_add_request"]);
                        error
                    })?;
            }
            return Ok(Value::Null);
        }
        "send_like" => {
            let user = user()?;
            let times = number(p, "times", Some(1))?;
            if !(1..=20).contains(&times) {
                return Err(bad());
            }
            (
                0x7e5,
                104,
                [
                    bytes(11, uid(app, record, user).await?),
                    uint(12, 71),
                    uint(13, times as u64),
                ]
                .concat(),
            )
        }
        "set_group_remark" => (
            0xf16,
            1,
            [
                bytes(
                    1,
                    [uint(1, group()?), bytes(3, string(p, "remark", None)?)].concat(),
                ),
                uint(12, 0),
            ]
            .concat(),
        ),
        "set_friend_remark" => {
            let user = user()?;
            let remark = string(p, "remark", None)?;
            let target = uid(app, record, user).await?;
            friend_remark(app, record, &target, Some(user), remark).await?;
            return Ok(Value::Null);
        }
        "get_group_at_all_remain" => {
            let f = oidb(
                app,
                record,
                0x8a7,
                0,
                [
                    uint(1, 1),
                    uint(2, 2),
                    uint(3, 1),
                    uint(4, record.uin.parse().unwrap()),
                    uint(5, group()?),
                    uint(12, 0),
                ]
                .concat(),
                true,
            )
            .await?;
            let n = |tag| {
                codec::scalar(&f, tag)
                    .map(|n| n.unwrap_or(0))
                    .map_err(from_error)
            };
            return Ok(
                json!({"can_at_all":n(6)?!=0,"remain_at_all_count_for_group":n(3)?,"remain_at_all_count_for_uin":n(2)?}),
            );
        }
        "friend_poke" | "group_poke" | "send_poke" => {
            let user = user()?;
            let g = if name == "group_poke" || (name == "send_poke" && p.get("group_id").is_some())
            {
                group()?
            } else {
                0
            };
            let target = if name == "friend_poke" {
                p.get("target_id")
                    .map_or(Ok(user), |_| id(p, "target_id").map(|v| v as u32))?
            } else {
                user
            };
            (
                0xed3,
                1,
                [
                    uint(1, target.into()),
                    uint(2, g),
                    uint(5, if g == 0 { user.into() } else { 0 }),
                    uint(6, 0),
                ]
                .concat(),
            )
        }
        "set_group_name" => (
            0x89a,
            15,
            [
                uint(1, group()?),
                bytes(2, bytes(3, string(p, "group_name", Some(""))?)),
            ]
            .concat(),
        ),
        "set_group_whole_ban" => (
            0x89a,
            0,
            [
                uint(1, group()?),
                bytes(
                    2,
                    uint(
                        17,
                        if boolean(p, "enable", true)? {
                            u32::MAX.into()
                        } else {
                            0
                        },
                    ),
                ),
            ]
            .concat(),
        ),
        "set_group_ban" => {
            let group = group()?;
            let user = user()?;
            let duration = number(p, "duration", Some(1800))?;
            if !(0..=30 * 86400).contains(&duration) {
                return Err(bad());
            }
            (
                0x1253,
                1,
                [
                    uint(1, group),
                    uint(2, 1),
                    bytes(
                        3,
                        [
                            bytes(1, group_uid(app, record, user, group).await?),
                            uint(2, duration as u64),
                        ]
                        .concat(),
                    ),
                ]
                .concat(),
            )
        }
        "set_group_admin" => {
            let group = group()?;
            let user = user()?;
            let enable = boolean(p, "enable", true)?;
            (
                0x1096,
                1,
                [
                    uint(1, group),
                    bytes(2, group_uid(app, record, user, group).await?),
                    uint(3, enable.into()),
                ]
                .concat(),
            )
        }
        "set_group_card" | "set_group_special_title" => {
            let group = group()?;
            let user = user()?;
            let text = string(
                p,
                if name == "set_group_card" {
                    "card"
                } else {
                    "special_title"
                },
                Some(""),
            )?;
            let target = bytes(1, group_uid(app, record, user, group).await?);
            let (method, payload) = if name == "set_group_card" {
                (3, [target, bytes(8, text)].concat())
            } else {
                (
                    2,
                    [target, bytes(5, text), uint(6, u64::MAX), bytes(7, text)].concat(),
                )
            };
            (0x8fc, method, [uint(1, group), bytes(3, payload)].concat())
        }
        _ => return Err(failed(100, "ACTION_BACKEND_UNAVAILABLE")),
    };
    oidb(app, record, service, method, body, false).await?;
    Ok(Value::Null)
}
async fn friend_remark(
    app: &App,
    record: &Record,
    target: &str,
    user: Option<u32>,
    remark: &str,
) -> Result<(), Value> {
    let body = [
        bytes(1, [bytes(1, bytes(7, target)), bytes(2, remark)].concat()),
        uint(2, 0),
    ]
    .concat();
    let f = oidb(app, record, 0x912e, 0, body, true).await?;
    (|| -> core::Result<()> {
        if let Some(b) = codec::blob(&f, 3)? {
            let e = codec::decode(b, 32)?;
            core::check(codec::scalar(&e, 2)?.unwrap_or(0) == 0, "OIDB_REJECTED")?;
            return Err(Error {
                code: "FRIEND_REMARK_INVALID",
            });
        }
        let result = codec::decode(
            codec::blob(&f, 1)?.ok_or(Error {
                code: "FRIEND_REMARK_INVALID",
            })?,
            32,
        )?;
        let person = codec::decode(
            codec::blob(&result, 1)?.ok_or(Error {
                code: "FRIEND_REMARK_INVALID",
            })?,
            32,
        )?;
        core::check(
            codec::blob(&person, 7)? == Some(target.as_bytes())
                && codec::scalar(&person, 3)?
                    .is_none_or(|n| user.is_none_or(|u| n == u64::from(u)))
                && codec::blob(&result, 2)?.unwrap_or_default() == remark.as_bytes(),
            "FRIEND_REMARK_MISMATCH",
        )
    })()
    .map_err(business_error)
}
