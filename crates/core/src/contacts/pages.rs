use crate::{
    Error, Result, check,
    codec::borrowed::{self as codec, Field, bytes, uint},
};
use serde::Serialize;
use serde_json::{Map, Value};

pub const FRIENDS: &str = "OidbSvcTrpcTcp.0xfd4_1";
pub const MEMBERS: &str = "OidbSvcTrpcTcp.0xfe7_3";
pub const ROBOT_RANGES: &str = "OidbSvcTrpcTcp.0x496_0";

fn invalid() -> Error {
    Error {
        code: "ROSTER_PAGE_INVALID",
    }
}

fn envelope(service: u32, method: u32, body: Vec<u8>) -> Vec<u8> {
    [
        uint(1, service.into()),
        uint(2, method.into()),
        bytes(4, body),
        uint(12, 0),
    ]
    .concat()
}

fn response(data: &[u8], service: u32, method: u32) -> Result<Vec<Field<'_>>> {
    let env = codec::decode(data, 128)?;
    check(
        codec::scalar(&env, 1)?.is_none_or(|n| n == u64::from(service))
            && codec::scalar(&env, 2)?.is_none_or(|n| n == u64::from(method)),
        "ROSTER_RESPONSE_MISMATCH",
    )?;
    check(codec::scalar(&env, 3)?.unwrap_or(0) == 0, "ROSTER_REJECTED")?;
    codec::decode(codec::blob(&env, 4)?.ok_or_else(invalid)?, 65536)
}

fn children<'f, 'a>(
    fields: &'f [Field<'a>],
    tag: u32,
) -> impl Iterator<Item = Result<Vec<Field<'a>>>> + 'f {
    fields.iter().filter(move |f| f.number == tag).map(|f| {
        let codec::Value::Bytes(b) = &f.value else {
            return Err(invalid());
        };
        codec::decode(b, 1024)
    })
}

fn nested<'a>(fields: &[Field<'a>], tag: u32) -> Result<Vec<Field<'a>>> {
    codec::decode(codec::blob(fields, tag)?.unwrap_or_default(), 1024)
}
fn number(fields: &[Field<'_>], tag: u32) -> Result<u32> {
    codec::scalar(fields, tag)?
        .unwrap_or(0)
        .try_into()
        .map_err(|_| invalid())
}
fn id(fields: &[Field<'_>], tag: u32) -> Result<u32> {
    let n = number(fields, tag)?;
    check(n != 0, "ROSTER_PAGE_INVALID")?;
    Ok(n)
}
fn text(fields: &[Field<'_>], tag: u32) -> Result<String> {
    std::str::from_utf8(codec::blob(fields, tag)?.unwrap_or_default())
        .map(String::from)
        .map_err(|_| invalid())
}

pub fn friends_request(cursor: &[u8]) -> Vec<u8> {
    fn properties(kind: u64, keys: &[u64]) -> Vec<u8> {
        let packed: Vec<_> = keys.iter().copied().flat_map(codec::varint).collect();
        bytes(10001, [uint(1, kind), bytes(2, bytes(1, packed))].concat())
    }
    let props = [
        103, 102, 20002, 27394, 105, 20003, 20004, 20020, 20009, 20011, 20016, 20021, 20031, 20037,
        41756, 41757, 42241,
    ];
    let request = [
        uint(2, 300),
        uint(4, 0),
        uint(6, 1),
        uint(7, 0x7fff_ffff),
        properties(1, &props),
        properties(4, &[100, 101, 102]),
        bytes(
            10002,
            [13578, 13579, 13573, 13572, 13568]
                .into_iter()
                .flat_map(codec::varint)
                .collect::<Vec<_>>(),
        ),
        uint(10003, 4051),
    ];
    let mut body = request.concat();
    if !cursor.is_empty() {
        body.extend(bytes(5, cursor));
    }
    envelope(0xfd4, 1, body)
}

#[derive(Debug, Serialize)]
pub struct Friend {
    pub user_id: u32,
    #[serde(skip)]
    pub uid: String,
    pub nickname: String,
    pub remark: String,
    pub category_id: u32,
    #[serde(flatten)]
    pub profile: Map<String, Value>,
}
pub struct FriendCategory {
    pub id: u32,
    pub name: String,
    pub count: u32,
    pub sort: u32,
}
#[derive(Default)]
pub struct FriendRoster {
    pub friends: Vec<Friend>,
    pub categories: Vec<FriendCategory>,
}

pub fn friends_page(data: &[u8], owner: u32) -> Result<(FriendRoster, Vec<u8>)> {
    let page = response(data, 0xfd4, 1)?;
    check(
        page.is_empty()
            || page
                .iter()
                .any(|f| matches!(f.number, 2 | 3 | 6 | 7 | 8 | 101 | 102)),
        "ROSTER_PAGE_INVALID",
    )?;
    check(
        codec::scalar(&page, 7)?.is_none_or(|n| n == u64::from(owner)),
        "ROSTER_OWNER_MISMATCH",
    )?;
    let mut result = FriendRoster::default();
    for row in children(&page, 101) {
        let row = row?;
        let user_id = id(&row, 3)?;
        let mut f = Friend {
            user_id,
            uid: text(&row, 1)?,
            nickname: user_id.to_string(),
            remark: String::new(),
            category_id: number(&row, 2)?,
            profile: Map::new(),
        };
        for layer in children(&row, 10001) {
            let layer = layer?;
            if number(&layer, 1)? != 1 {
                continue;
            }
            let layer = nested(&layer, 2)?;
            for prop in children(&layer, 1) {
                let prop = prop?;
                let key = number(&prop, 1)?;
                if !matches!(key, 105 | 20037 | 20009) {
                    continue;
                }
                let value = number(&prop, 2)?;
                match key {
                    105 => f.profile.insert("level".into(), value.into()),
                    20037 => f.profile.insert("age".into(), value.into()),
                    _ => f.profile.insert(
                        "sex".into(),
                        match value {
                            1 => "male",
                            2 => "female",
                            _ => "unknown",
                        }
                        .into(),
                    ),
                };
            }
            for prop in children(&layer, 2) {
                let prop = prop?;
                let name = match number(&prop, 1)? {
                    20002 => {
                        f.nickname = text(&prop, 2)?;
                        continue;
                    }
                    103 => {
                        f.remark = text(&prop, 2)?;
                        continue;
                    }
                    102 => "long_nick",
                    20003 => "country",
                    20004 => "province",
                    20020 => "city",
                    20011 => "email",
                    20016 => "phone_num",
                    20021 => "college",
                    _ => continue,
                };
                f.profile.insert(name.into(), text(&prop, 2)?.into());
            }
        }
        result.friends.push(f);
    }
    for row in children(&page, 102) {
        let row = row?;
        result.categories.push(FriendCategory {
            id: number(&row, 1)?,
            name: text(&row, 2)?,
            count: number(&row, 3)?,
            sort: number(&row, 4)?,
        });
    }
    Ok((result, codec::blob(&page, 2)?.unwrap_or_default().to_vec()))
}

pub fn members_request(group: u32, token: &[u8]) -> Vec<u8> {
    let fields: Vec<_> = [
        10, 11, 12, 13, 16, 17, 18, 20, 21, 100, 101, 102, 103, 104, 105, 106, 107, 200, 201,
    ]
    .into_iter()
    .flat_map(|n| uint(n, 1))
    .collect();
    let mut body = [
        uint(1, group.into()),
        uint(2, 5),
        uint(3, 2),
        bytes(4, fields),
    ]
    .concat();
    if !token.is_empty() {
        body.extend(bytes(15, token));
    }
    envelope(0xfe7, 3, body)
}

fn member_card(raw: &[u8]) -> Result<String> {
    let display = |b: &[u8]| -> Result<String> {
        let s = std::str::from_utf8(b).map_err(|_| invalid())?;
        check(
            !s.bytes().any(|v| matches!(v,0..=8|11|12|14..=31|127)),
            "ROSTER_CARD_INVALID",
        )?;
        Ok(s.to_string())
    };
    if raw.contains(&0x0a)
        && let Ok(parts) = codec::decode(raw, 256)
        && parts.iter().any(|p| p.number == 1)
    {
        let mut name = Vec::new();
        for part in children(&parts, 1) {
            let p = part?;
            if codec::blob(&p, 1)?.is_none() {
                name.extend(codec::blob(&p, 2)?.unwrap_or_default());
            }
        }
        return display(&name);
    }
    display(raw)
}
#[derive(Debug)]
pub struct Member {
    pub user_id: u32,
    pub uid: String,
    pub nickname: String,
    pub card: String,
    pub title: String,
    pub title_expire_time: Option<i64>,
    pub role: &'static str,
    pub level: u32,
    pub join_time: u32,
    pub last_sent_time: u32,
    pub shut_up_timestamp: u32,
}
pub fn members_page(data: &[u8], group: u32) -> Result<(Vec<Member>, Vec<u8>)> {
    let page = response(data, 0xfe7, 3)?;
    check(
        page.is_empty()
            || page
                .iter()
                .any(|f| matches!(f.number, 1 | 2 | 3 | 5 | 6 | 15)),
        "ROSTER_PAGE_INVALID",
    )?;
    check(
        codec::scalar(&page, 1)?.is_none_or(|id| id == u64::from(group)),
        "ROSTER_GROUP_MISMATCH",
    )?;
    let mut members = Vec::new();
    for row in children(&page, 2) {
        let row = row?;
        let identity = nested(&row, 1)?;
        let card = nested(&row, 11)?;
        let role_code = number(&row, 107)?;
        // 0xfe7_3 field 107 uses Member=0, Owner=1, Admin=2 in both
        // SnowLuma FetchGroupMemberListPage and Lagrange GroupMemberPermission.
        // Do not infer another enum from the other members on a page.
        check(role_code <= 2, "ROSTER_ROLE_INVALID")?;
        members.push(Member {
            user_id: id(&identity, 4)?,
            uid: text(&identity, 2)?,
            nickname: text(&row, 10)?,
            card: member_card(codec::blob(&card, 2)?.unwrap_or_default())?,
            role: match role_code {
                1 => "owner",
                2 => "admin",
                _ => "member",
            },
            title: text(&row, 17)?,
            title_expire_time: codec::scalar(&row, 18)?
                .map(|v| {
                    let v = u32::try_from(v).map_err(|_| invalid())?;
                    Ok(if v == u32::MAX { -1 } else { i64::from(v) })
                })
                .transpose()?,
            level: number(&nested(&row, 12)?, 2)?,
            join_time: number(&row, 100)?,
            last_sent_time: number(&row, 101)?,
            shut_up_timestamp: number(&row, 102)?,
        });
    }
    Ok((
        members,
        codec::blob(&page, 15)?.unwrap_or_default().to_vec(),
    ))
}

pub fn robot_ranges_request() -> Vec<u8> {
    envelope(
        0x496,
        0,
        [uint(5, 1), uint(6, 1), uint(7, 0), uint(8, 0)].concat(),
    )
}
pub fn robot_ranges_response(data: &[u8]) -> Result<Vec<(u32, u32)>> {
    let cfg = nested(&response(data, 0x496, 0)?, 5)?;
    check(codec::scalar(&cfg, 1)?.is_some(), "ROBOT_RANGES_INVALID")?;
    let mut ranges = Vec::new();
    for entry in children(&cfg, 2) {
        let r = entry?;
        let start = id(&r, 1)?;
        let end = id(&r, 2)?;
        check(start <= end, "ROBOT_RANGES_INVALID")?;
        ranges.push((start, end));
    }
    check(!ranges.is_empty(), "ROBOT_RANGES_INVALID")?;
    Ok(ranges)
}
