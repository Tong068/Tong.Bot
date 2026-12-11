use super::*;
use operations::{business_error, group_uid, oidb, oidb_form, string};
use tong_runtime::core::{
    codec::{self, bytes, uint},
    message_actions::{nested, rows, scalar, success, text},
};
pub(super) fn word(p: &Value, key: &str, default: Option<i64>) -> Result<u64, Value> {
    let n = number(p, key, default)?;
    if !(0..=u32::MAX.into()).contains(&n) {
        return Err(bad());
    }
    Ok(n as u64)
}
fn require(ok: bool) -> Result<(), Value> {
    if ok {
        Ok(())
    } else {
        Err(business_error(Error {
            code: "BUSINESS_RESPONSE_MISMATCH",
        }))
    }
}
fn leave_body(group: u32, p: &Value) -> Result<Vec<u8>, Value> {
    if boolean(p, "is_dismiss", false)? {
        // The NT leave service is not an authenticated dissolve operation.
        // Never silently ignore a destructive standard parameter.
        return Err(failed(100, "GROUP_DISMISS_UNSUPPORTED"));
    }
    Ok(uint(1, u64::from(group)))
}

async fn detail(app: &App, r: &Record, g: u32) -> Result<Vec<codec::Field>, Value> {
    let a = app
        .manager
        .as_ref()
        .unwrap()
        .account(Some(r.id))
        .await
        .map_err(from_error)?;
    let body = core::contacts::group_detail_request(g);
    let rsp = a
        .request(core::contacts::GROUP_DETAIL.into(), body)
        .await
        .map_err(request_error)?;
    core::contacts::group_detail_fields(&rsp.body, g).map_err(business_error)
}
pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    if matches!(
        name,
        "get_group_tags" | "add_group_tag" | "delete_group_tag"
    ) {
        let class = word(p, "group_class", None)?;
        let mut body = uint(1, class);
        if name != "get_group_tags" {
            let s = string(p, "name", None)?;
            if s.is_empty() {
                return Err(bad());
            }
            body.extend(bytes(2, s));
        }
        let f = oidb(
            app,
            r,
            match name {
                "get_group_tags" => 0x967c,
                "add_group_tag" => 0x967d,
                _ => 0x967e,
            },
            0,
            body,
            name == "get_group_tags",
        )
        .await?;
        if name != "get_group_tags" {
            return Ok(Value::Null);
        }
        let parse = || -> core::Result<_> {
            Ok(
                json!({"tags":rows(&f,1)?.iter().map(|t|Ok(json!({"id":scalar(t,1)?,"name":text(t,2)?,"type":scalar(t,3)?}))).collect::<core::Result<Vec<_>>>()?}),
            )
        };
        return parse().map_err(business_error);
    }
    let g = id(p, "group_id")? as u32;
    let (service, method, body, uin_form) = match name {
        "set_group_leave" => (0x1097, 1, leave_body(g, p)?, false),
        "set_group_kick" | "set_group_kick_members" => {
            let users = if name == "set_group_kick" {
                vec![id(p, "user_id")? as u32]
            } else {
                let vs = p["user_id"]
                    .as_array()
                    .filter(|v| !v.is_empty() && v.len() <= 100)
                    .ok_or_else(bad)?;
                vs.iter()
                    .map(|v| {
                        integer(v)
                            .filter(|n| *n > 0 && *n <= u32::MAX.into())
                            .map(|n| n as u32)
                            .ok_or_else(bad)
                    })
                    .collect::<Result<Vec<_>, _>>()?
            };
            let mut unique = std::collections::HashSet::new();
            if !users.iter().all(|u| unique.insert(*u)) {
                return Err(bad());
            }
            let reject = boolean(p, "reject_add_request", false)?;
            let mut body = uint(1, u64::from(g));
            let mut targets = Vec::new();
            for u in users {
                let uid = group_uid(app, r, u, u64::from(g)).await?;
                body.extend(bytes(3, &uid));
                targets.push(uid);
            }
            body.extend([uint(4, reject.into()), bytes(5, []), uint(12, 0)].concat());
            let f = oidb(app, r, 0x8a0, 1, body, true).await?;
            let parse = || -> core::Result<()> {
                core::check(
                    codec::scalar(&f, 1)?.is_none_or(|n| n == u64::from(g)),
                    "GROUP_RESPONSE_MISMATCH",
                )?;
                let results = rows(&f, 2)?;
                core::check(results.len() == targets.len(), "KICK_CONFIRMATION_MISSING")?;
                for t in targets {
                    let rs: Vec<_> = results
                        .iter()
                        .filter(|row| text(row, 2) == Ok(t.clone()))
                        .collect();
                    core::check(rs.len() == 1, "KICK_TARGET_MISMATCH")?;
                    success(rs[0], 1)?;
                }
                Ok(())
            };
            parse().map_err(business_error)?;
            return Ok(Value::Null);
        }
        "set_group_add_option" => {
            let mode = word(p, "add_type", Some(0))?;
            let mode = if mode == 55 { 5 } else { mode };
            let mut settings = uint(16, mode);
            if matches!(mode, 4 | 5) {
                settings.extend(bytes(30, string(p, "group_question", Some(""))?));
                settings.extend(bytes(
                    31,
                    if mode == 4 {
                        string(p, "group_answer", Some(""))?
                    } else {
                        ""
                    },
                ));
            }
            (
                0x89a,
                0,
                [uint(1, u64::from(g)), bytes(2, settings), uint(12, 0)].concat(),
                false,
            )
        }
        "set_group_search" => {
            let mut settings = Vec::new();
            for (key, tag) in [("no_finger_open", 35), ("no_code_finger_open", 36)] {
                if p.get(key).is_some() {
                    settings.extend(uint(tag, word(p, key, None)?));
                }
            }
            if settings.is_empty() {
                return Err(bad());
            }
            (
                0x89a,
                0,
                [uint(1, u64::from(g)), bytes(2, settings), uint(12, 0)].concat(),
                false,
            )
        }
        "set_group_new_member_history_visibility" => {
            if p.get("visible").is_none() {
                return Err(bad());
            }
            (
                0x89a,
                0,
                [
                    uint(1, u64::from(g)),
                    bytes(
                        2,
                        [
                            uint(42, if boolean(p, "visible", false)? { 4 } else { 0 }),
                            uint(43, 4),
                        ]
                        .concat(),
                    ),
                ]
                .concat(),
                false,
            )
        }
        "set_group_member_invite_policy" | "set_group_member_permissions" => {
            let mut changes = Vec::new();
            let mut allow_invite = None;
            if name == "set_group_member_invite_policy" {
                let bits = match string(p, "policy", None)? {
                    "disabled" => 0x04000000,
                    "require_approval" => 0,
                    "no_approval" => 0x00100000,
                    "no_approval_under_100" => 0x02000000,
                    _ => return Err(bad()),
                };
                changes.push((0x06100000, bits));
                allow_invite = Some(bits != 0x04000000);
            } else {
                for (key, mask) in [
                    ("allow_member_upload_album", 1),
                    ("allow_member_temporary_session", 0x10000),
                    ("allow_member_create_group", 0x8000),
                ] {
                    if p.get(key).is_some() {
                        changes.push((mask, if boolean(p, key, false)? { 0 } else { mask }));
                    }
                }
                if changes.is_empty() {
                    return Err(bad());
                }
            }
            let f = detail(app, r, g).await?;
            let mut flag = scalar(&f, 56).map_err(business_error)?;
            for (completed, (mask, bits)) in changes.into_iter().enumerate() {
                flag = (flag & !mask) | bits;
                let mut settings = [uint(23, flag), uint(24, mask)].concat();
                if let Some(v) = allow_invite {
                    settings.extend(uint(29, v.into()));
                }
                oidb(
                    app,
                    r,
                    0x89a,
                    0,
                    [uint(1, u64::from(g)), bytes(2, settings)].concat(),
                    false,
                )
                .await
                .map_err(|mut error| {
                    if completed > 0 {
                        error["completed_steps"] = completed.into();
                    }
                    error
                })?;
            }
            return Ok(Value::Null);
        }
        "set_group_robot_add_option" => {
            let mut ext = Vec::new();
            for (key, tag) in [("robot_member_switch", 29), ("robot_member_examine", 30)] {
                if p.get(key).is_some() {
                    ext.extend(uint(tag, word(p, key, None)?));
                }
            }
            if ext.is_empty() {
                return Err(bad());
            }
            let f = oidb_form(
                app,
                r,
                (0xf00, 3),
                [
                    uint(1, u64::from(g)),
                    bytes(2, [uint(1, u64::from(g)), bytes(2, ext)].concat()),
                ]
                .concat(),
                false,
                true,
            )
            .await?;
            success(&f, 2).map_err(business_error)?;
            require(
                codec::scalar(&f, 1)
                    .map_err(business_error)?
                    .is_none_or(|n| n == u64::from(g)),
            )?;
            return Ok(Value::Null);
        }
        "get_group_admin_settings" => {
            let f = detail(app, r, g).await?;
            let ext = oidb_form(
                app,
                r,
                (0xef0, 1),
                [
                    uint(1, u64::from(g)),
                    bytes(2, [uint(29, 1), uint(30, 1)].concat()),
                ]
                .concat(),
                true,
                true,
            )
            .await?;
            let parse = || -> core::Result<_> {
                let rows = rows(&ext, 1)?;
                core::check(
                    rows.len() == 1 && scalar(&rows[0], 1)? == u64::from(g),
                    "GROUP_RESPONSE_MISMATCH",
                )?;
                success(&rows[0], 2)?;
                let ext = nested(&rows[0], 3)?;
                let flag = scalar(&f, 56)?;
                let history = scalar(&f, 101)?;
                Ok(
                    json!({"add_type":scalar(&f,7)?,"group_question":text(&f,24)?,"group_answer":text(&f,25)?,"no_finger_open":scalar(&f,82)?,"no_code_finger_open":scalar(&f,83)?,"robot_member_switch":scalar(&ext,29)?,"robot_member_examine":scalar(&ext,30)?,"new_member_history_visible":history==1||history&4!=0,"member_invite_policy":if flag&0x04000000!=0{"disabled"}else if flag&0x02000000!=0{"no_approval_under_100"}else if flag&0x00100000!=0{"no_approval"}else{"require_approval"},"allow_member_upload_album":flag&1==0,"allow_member_temporary_session":flag&0x10000==0,"allow_member_create_group":flag&0x8000==0}),
                )
            };
            return parse().map_err(business_error);
        }
        "set_group_admin_permissions" => {
            let u = id(p, "user_id")?;
            let mut perms = Vec::new();
            if p.get("kick_member").is_some() {
                let on = boolean(p, "kick_member", false)?;
                let limit = if on {
                    word(p, "kick_member_per_day", None)?
                } else {
                    0
                };
                if ![0, 5, 10, 20, 50, 100, 200].contains(&limit) {
                    return Err(bad());
                }
                perms.extend(bytes(
                    3,
                    [
                        uint(1, 1),
                        uint(2, if on { 1 } else { 2 }),
                        if on { bytes(3, uint(1, limit)) } else { vec![] },
                    ]
                    .concat(),
                ));
            }
            if p.get("recall_member_message").is_some() {
                perms.extend(bytes(
                    3,
                    [
                        uint(1, 2),
                        uint(
                            2,
                            if boolean(p, "recall_member_message", false)? {
                                1
                            } else {
                                2
                            },
                        ),
                    ]
                    .concat(),
                ));
            }
            if perms.is_empty() {
                return Err(bad());
            }
            (
                0x9c1c,
                2,
                [uint(1, u64::from(g)), uint(2, u as u64), perms].concat(),
                false,
            )
        }
        "set_group_admin_receive_verify" => {
            let u = id(p, "user_id")? as u64;
            if p.get("enable").is_none() {
                return Err(bad());
            }
            let f = oidb_form(
                app,
                r,
                (0x904, 1),
                [
                    uint(1, u64::from(g)),
                    bytes(
                        2,
                        [
                            uint(1, u),
                            uint(2, 1),
                            uint(3, boolean(p, "enable", false)?.into()),
                        ]
                        .concat(),
                    ),
                ]
                .concat(),
                true,
                true,
            )
            .await?;
            let parse = || -> core::Result<()> {
                core::check(scalar(&f, 1)? == u64::from(g), "GROUP_RESPONSE_MISMATCH")?;
                let result = nested(&f, 2)?;
                let ids = core::codec::repeated_uint(&result, 1)?;
                core::check(ids.contains(&u), "ADMIN_CONFIRMATION_MISSING")
            };
            parse().map_err(business_error)?;
            return Ok(Value::Null);
        }
        "get_group_admin_permissions" => {
            return permissions(app, r, g, id(p, "user_id")? as u32).await;
        }
        _ => return Err(failed(100, "ACTION_BACKEND_UNAVAILABLE")),
    };
    oidb_form(app, r, (service, method), body, false, uin_form).await?;
    Ok(Value::Null)
}
async fn permissions(app: &App, r: &Record, g: u32, u: u32) -> Result<Value, Value> {
    let f = oidb_form(
        app,
        r,
        (0x9164, 2),
        [
            uint(1, u64::from(g)),
            uint(2, u64::from(u)),
            bytes(4, bytes(52, [1])),
        ]
        .concat(),
        true,
        true,
    )
    .await?;
    let parse = || -> core::Result<Value> {
        core::check(scalar(&f, 1)? == u64::from(g), "GROUP_RESPONSE_MISMATCH")?;
        let ms = rows(&f, 3)?;
        let ms: Vec<_> = ms
            .iter()
            .filter(|m| scalar(m, 1) == Ok(u64::from(u)))
            .collect();
        core::check(ms.len() == 1, "ADMIN_TARGET_MISMATCH")?;
        let mut out = json!({"group_id":g,"user_id":u,"recall_member_message":null,"kick_member":null,"kick_member_per_day":null});
        let ext = codec::blob(ms[0], 3)?
            .map(|b| codec::decode(b, 128))
            .transpose()?
            .unwrap_or_default();
        let perms = codec::blob(&ext, 52)?
            .map(|b| codec::decode(b, 128))
            .transpose()?
            .unwrap_or_default();
        let mut seen = std::collections::HashSet::new();
        for item in rows(&perms, 1)? {
            let id = scalar(&item, 1)?;
            if !matches!(id, 1 | 2) {
                continue;
            }
            let value = scalar(&item, 2)?;
            core::check(value <= 2 && seen.insert(id), "ADMIN_PERMISSION_INVALID")?;
            out[if id == 1 {
                "kick_member"
            } else {
                "recall_member_message"
            }] = if value == 0 {
                Value::Null
            } else {
                json!(value == 1)
            };
            if id == 1 && value == 1 {
                let extra = codec::blob(&item, 3)?
                    .map(|b| codec::decode(b, 16))
                    .transpose()?
                    .unwrap_or_default();
                out["kick_member_per_day"] = scalar(&extra, 1)?.into();
            }
        }
        Ok(out)
    };
    let mut out = parse().map_err(business_error)?;
    let uid = group_uid(app, r, u, u64::from(g)).await?;
    let f = oidb(
        app,
        r,
        0xfe7,
        4,
        [
            uint(1, u64::from(g)),
            uint(2, 3),
            uint(3, 0),
            bytes(4, uint(104, 1)),
            bytes(5, bytes(2, &uid)),
        ]
        .concat(),
        true,
    )
    .await?;
    let parse = || -> core::Result<Value> {
        core::check(scalar(&f, 1)? == u64::from(g), "GROUP_RESPONSE_MISMATCH")?;
        let ms = rows(&f, 2)?;
        let ms: Vec<_> = ms
            .iter()
            .filter(|m| nested(m, 1).and_then(|n| text(&n, 2)) == Ok(uid.clone()))
            .collect();
        core::check(ms.len() == 1, "ADMIN_TARGET_MISMATCH")?;
        let identity = nested(ms[0], 1)?;
        core::check(
            codec::scalar(&identity, 4)?.is_none_or(|v| v == u64::from(u)),
            "ADMIN_TARGET_MISMATCH",
        )?;
        Ok(codec::scalar(ms[0], 104)?
            .map(|n| json!(n & 64 == 0))
            .unwrap_or(Value::Null))
    };
    out["receive_verify"] = parse().map_err(business_error)?;
    Ok(out)
}
