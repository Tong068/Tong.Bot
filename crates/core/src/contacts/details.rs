use crate::{
    Error, Result, check,
    codec::{self, Field, bytes, uint},
    oidb,
};
use serde_json::{Map, Value, json};
pub const PROFILE: &str = "OidbSvcTrpcTcp.0xfe1_2";
pub const QIDIAN_CORP: &str = "trpc.basic.corp.Datacard.SsoCorpInfo";
pub fn qidian_corp_response(data: &[u8]) -> Result<Option<Value>> {
    let fields = codec::decode(data, 128)?;
    if text(&fields, 2)?.is_empty() {
        return Ok(None);
    }
    let mut value = json!({});
    for (tag, key) in [
        (2, "name"),
        (3, "intro"),
        (4, "website"),
        (5, "slogan"),
        (6, "address"),
        (7, "phone"),
        (8, "email"),
    ] {
        if codec::blob(&fields, tag)?.is_some() {
            value[key] = text(&fields, tag)?.into();
        }
    }
    Ok(Some(value))
}
pub const GROUP_DETAIL: &str = "OidbSvcTrpcTcp.0x88d_0";
fn nested(f: &[Field], n: u32) -> Result<Vec<Field>> {
    codec::decode(
        codec::blob(f, n)?.ok_or(Error {
            code: "CONTACT_BODY_MISSING",
        })?,
        4096,
    )
}
fn number(f: &[Field], n: u32) -> Result<u32> {
    codec::scalar(f, n)?
        .unwrap_or(0)
        .try_into()
        .map_err(|_| Error {
            code: "CONTACT_NUMBER_INVALID",
        })
}
fn text(f: &[Field], n: u32) -> Result<String> {
    String::from_utf8(codec::blob(f, n)?.unwrap_or_default().to_vec()).map_err(|_| Error {
        code: "CONTACT_TEXT_INVALID",
    })
}
fn profile_labels(data: &[u8]) -> Result<serde_json::Value> {
    let fields = codec::decode(data, 4096)?;
    let mut labels = Vec::new();
    for field in fields.iter().filter(|field| field.number == 1) {
        let codec::Value::Bytes(row) = &field.value else {
            return Err(Error {
                code: "PROFILE_PROPERTY_INVALID",
            });
        };
        let row = codec::decode(row, 32)?;
        labels.push(text(&row, 4)?);
    }
    Ok(labels.into())
}
pub fn profile_request(uin: u32) -> Vec<u8> {
    profile_request_with(uint(1, uin.into()), true)
}
pub fn profile_request_uid(uid: &str) -> Result<Vec<u8>> {
    check(
        uid.starts_with("u_")
            && uid.len() <= 128
            && uid
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
        "PROFILE_IDENTITY_INVALID",
    )?;
    Ok(profile_request_with(bytes(1, uid), false))
}
fn profile_request_with(mut b: Vec<u8>, uin_form: bool) -> Vec<u8> {
    for n in [
        101, 102, 103, 105, 107, 20002, 27394, 20009, 20031, 20020, 20003, 20004, 20026, 27372,
        27406, 20037, 41756, 41757, 42241, 40410, 42031, 20011, 20016, 20021, 104,
    ] {
        b.extend(bytes(3, uint(1, n)));
    }
    oidb::request(0xfe1, 2, &b, uin_form)
}
pub fn profile_response_uid(data: &[u8], uid: &str) -> Result<Value> {
    let row = nested(&oidb::response(data, 0xfe1, 2, true)?, 1)?;
    check(text(&row, 1)? == uid, "PROFILE_OWNER_MISMATCH")?;
    let uin = number(&row, 3)?;
    check(uin > 0, "PROFILE_UIN_MISSING")?;
    profile_response(data, uin)
}
pub fn profile_response(data: &[u8], uin: u32) -> Result<Value> {
    let row = nested(&oidb::response(data, 0xfe1, 2, true)?, 1)?;
    check(
        codec::scalar(&row, 3)?.is_none_or(|v| v == u64::from(uin)),
        "PROFILE_OWNER_MISMATCH",
    )?;
    let props = nested(&row, 2)?;
    let mut numbers = std::collections::HashMap::new();
    let mut strings = std::collections::HashMap::new();
    for f in props.iter().filter(|f| matches!(f.number, 1 | 2)) {
        let codec::Value::Bytes(b) = &f.value else {
            return Err(Error {
                code: "PROFILE_PROPERTY_INVALID",
            });
        };
        let p = codec::decode(b, 32)?;
        let key = number(&p, 1)?;
        let fresh = if f.number == 1 {
            numbers.insert(key, number(&p, 2)?).is_none()
        } else {
            strings
                .insert(key, codec::blob(&p, 2)?.unwrap_or_default().to_vec())
                .is_none()
        };
        check(fresh, "PROFILE_DUPLICATE_PROPERTY")?;
    }
    // Fixed 54395 UIN-form replies can echo UIN as varint in tag 1.
    // UID-form replies use a string there. A numeric echo is not a UID.
    let identity = match codec::unique(&row, 1)? {
        None => String::new(),
        Some(codec::Value::UInt(n)) => {
            check(*n == u64::from(uin), "PROFILE_OWNER_MISMATCH")?;
            String::new()
        }
        Some(codec::Value::Bytes(_)) => text(&row, 1)?,
        _ => {
            return Err(Error {
                code: "PROFILE_IDENTITY_INVALID",
            });
        }
    };
    let mut out = json!({"user_id":uin});
    if !identity.is_empty() {
        out["uid"] = identity.into();
    }
    for (key, name) in [
        (20002, "nickname"),
        (103, "remark"),
        (27394, "qid"),
        (102, "long_nick"),
        (20003, "country"),
        (20004, "province"),
        (20020, "city"),
        (20011, "email"),
        (20016, "phone_num"),
        (20021, "college"),
    ] {
        if let Some(b) = strings.get(&key) {
            out[name] = String::from_utf8(b.clone())
                .map_err(|_| Error {
                    code: "CONTACT_TEXT_INVALID",
                })?
                .into();
        }
    }
    for (key, name) in [
        (105, "level"),
        (20037, "age"),
        (20026, "reg_time"),
        (42031, "qidian_master_flag"),
        (40410, "qidian_crew_flag"),
    ] {
        if let Some(n) = numbers.get(&key) {
            out[name] = (*n).into();
        }
    }
    if let Some(n) = numbers.get(&20009) {
        out["sex"] = match n {
            1 => "male",
            2 => "female",
            _ => "unknown",
        }
        .into();
    }
    if out.get("level").is_some() {
        out["qq_level"] = out["level"].clone();
        out["qqLevel"] = out["level"].clone();
    }
    if let Some(status) = numbers.get(&27372).copied() {
        let extended = if status <= 10 {
            0
        } else {
            (status & 0xff00) + ((status >> 16) & 0xff)
        };
        out["status"] = if status <= 10 { status * 10 } else { 10 }.into();
        out["ext_status"] = extended.into();
        out["extStatus"] = extended.into();
    }
    if let Some(b) = strings.get(&27406) {
        let f = codec::decode(b, 32)?;
        let wording = text(&f, 2)?;
        out["customStatus"] = json!({"faceId":number(&f,1)?,"wording":wording});
        out["customStatusDescInfo"] = wording.into();
    }
    if let Some(b) = strings.get(&20031)
        && b.len() == 4
    {
        let year = u16::from_be_bytes([b[0], b[1]]);
        let month = b[2];
        let day = b[3];
        let leap = year == 0
            || (year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)));
        let max = match month {
            2 if leap => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            _ => 0,
        };
        if year <= 9999 && day > 0 && day <= max {
            if year > 0 {
                out["birthday_year"] = year.into();
            }
            out["birthday_month"] = month.into();
            out["birthday_day"] = day.into();
        }
    }
    if let Some(&flags) = numbers.get(&41756) {
        out["is_qq_vip"] = (flags & 1 != 0).into();
        out["is_years_vip"] = (flags & 2 != 0).into();
        out["is_vip"] = (flags & 256 != 0).into();
    }
    if let Some(level) = numbers.get(&41757) {
        let bits = level & 0xfff;
        if bits != 0 {
            out["vip_level"] = (33 - bits.leading_zeros()).into();
        } else if numbers.get(&41756).is_some_and(|f| f & 259 != 0)
            || numbers.get(&42241) == Some(&1)
        {
            out["vip_level"] = 1.into();
        } else if numbers.contains_key(&41756) && numbers.contains_key(&42241) {
            out["vip_level"] = 0.into();
        }
    }
    if let Some(b) = strings.get(&101) {
        let avatar = codec::decode(b, 64)?;
        let url = text(&avatar, 5)?;
        if !url.is_empty() {
            out["avatar"] = (url + "640").into();
        }
    }
    if let Some(b) = strings.get(&107) {
        let f = codec::decode(b, 128)?;
        if codec::blob(&f, 3)?.is_some() {
            let lists = nested(&f, 3)?;
            let mut icons = json!({"open":[],"closed":[]});
            if codec::blob(&lists, 2)?.is_some() {
                icons["jump_url"] = text(&lists, 2)?.into();
            }
            for (tag, key) in [(3, "open"), (4, "closed")] {
                let mut rows = Vec::new();
                for entry in lists.iter().filter(|f| f.number == tag) {
                    let codec::Value::Bytes(b) = &entry.value else {
                        return Err(Error {
                            code: "PROFILE_PROPERTY_INVALID",
                        });
                    };
                    let f = codec::decode(b, 64)?;
                    let mut v = Map::new();
                    for (n, k) in [(1, "type"), (4, "level"), (5, "flag"), (9, "is_big")] {
                        if let Some(n) = codec::scalar(&f, n)? {
                            v.insert(k.into(), json!(n as i32));
                        }
                    }
                    for (n, k) in [(6, "icon_url"), (7, "deluxe_icon_url"), (8, "jump_url")] {
                        if codec::blob(&f, n)?.is_some() {
                            v.insert(k.into(), text(&f, n)?.into());
                        }
                    }
                    rows.push(Value::Object(v));
                }
                icons[key] = rows.into();
            }
            out["privilege_icons"] = icons;
        }
    }
    if let Some(labels) = strings.get(&104) {
        out["labels"] = profile_labels(labels)?;
    }
    Ok(out)
}
pub fn group_detail_request(group: u32) -> Vec<u8> {
    let mut flags: Vec<u8> = [1, 2, 5, 6, 7, 10, 21, 22, 23, 45, 46, 56, 101, 82, 83]
        .into_iter()
        .flat_map(|n| uint(n, 1))
        .collect();
    for n in [15, 16, 24, 25, 29] {
        flags.extend(bytes(n, []));
    }
    oidb::request(
        0x88d,
        0,
        &[
            uint(1, 537099973),
            bytes(2, [uint(1, group.into()), bytes(2, flags)].concat()),
        ]
        .concat(),
        false,
    )
}
pub fn group_detail_response(data: &[u8], group: u32, now: u64) -> Result<Value> {
    let f = group_detail_fields(data, group)?;
    let mut out = json!({"group_id":group});
    // D88DGroupInfo.1 is an unsigned UIN in the legacy schema, but NT
    // responses can carry a UID string. Keep the two identity namespaces.
    match codec::unique(&f, 1)? {
        Some(codec::Value::UInt(value)) => {
            let owner = u32::try_from(*value).map_err(|_| Error {
                code: "CONTACT_NUMBER_INVALID",
            })?;
            if owner > 0 {
                out["owner_id"] = owner.into();
            }
        }
        Some(codec::Value::Bytes(_)) => {
            let uid = text(&f, 1)?;
            if !uid.is_empty() {
                out["owner_uid"] = uid.into();
            }
        }
        None => {}
        _ => {
            return Err(Error {
                code: "PROTO_WIRE_MISMATCH",
            });
        }
    }
    for (tag, name) in [
        (15, "group_name"),
        (16, "group_memo"),
        (24, "question"),
        (25, "answer"),
    ] {
        if codec::blob(&f, tag)?.is_some() {
            out[name] = text(&f, tag)?.into();
        }
    }
    for (tag, name) in [
        (6, "member_count"),
        (5, "max_member_count"),
        (2, "group_create_time"),
        (10, "group_level"),
        (7, "add_type"),
        (22, "last_sequence"),
        (23, "last_message_time"),
        (29, "max_admin_count"),
        (45, "shut_up_timestamp"),
        (46, "shut_up_me_timestamp"),
        (56, "privilege_flag"),
        (101, "group_flag_ext4"),
        (82, "no_finger_open"),
        (83, "no_code_finger_open"),
    ] {
        if let Some(value) = codec::scalar(&f, tag)? {
            out[name] = value.into();
        }
    }
    if let Some(timestamp) = codec::scalar(&f, 45)? {
        out["shut_up_all_timestamp"] = timestamp.into();
        out["group_all_shut"] = if timestamp > now { -1 } else { 0 }.into();
    }
    Ok(out)
}

/// 54395 checks both the batch error body (tag 2) and each item's return
/// code (1/2). An OIDB success envelope alone cannot authorize using its flags.
pub fn group_detail_fields(data: &[u8], group: u32) -> Result<Vec<Field>> {
    let body = oidb::response(data, 0x88d, 0, true)?;
    check(
        codec::blob(&body, 2)?.is_none_or(|b| b.is_empty()),
        "GROUP_DETAIL_REJECTED",
    )?;
    let row = nested(&body, 1)?;
    let code = codec::scalar(&row, 1)?;
    check(
        code.is_none_or(|v| v == u64::from(group)),
        "GROUP_DETAIL_MISMATCH",
    )?;
    check(number(&row, 2)? == 0, "GROUP_DETAIL_REJECTED")?;
    let f = nested(&row, 3)?;
    let internal_uin = codec::scalar(&f, 21)?;
    // D88DRspGroupInfo.1 is the public group code, whereas
    // D88DGroupInfo.21 is the legacy internal UIN. Older groups do not share
    // those identifiers. Validate each in its own namespace.
    check(
        internal_uin.is_none_or(|v| v == group_internal_uin(group)),
        "GROUP_DETAIL_MISMATCH",
    )?;
    check(
        group > 0 && (code.is_some() || internal_uin.is_some()),
        "GROUP_DETAIL_IDENTITY_MISSING",
    )?;
    Ok(f)
}

fn group_internal_uin(code: u32) -> u64 {
    let prefix = u64::from(code / 1_000_000);
    let offset = match prefix {
        0..=10 => 202,
        11..=19 => 469,
        20..=66 => 2080,
        67..=156 => 1943,
        157..=209 => 1990,
        210..=309 => 3890,
        310..=335 => 3490,
        336..=386 => 2265,
        387..=499 => 3490,
        _ => 0,
    };
    (prefix + offset) * 1_000_000 + u64::from(code % 1_000_000)
}
