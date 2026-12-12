//! Business payload for the joined-group query. Transport, owner binding and
//! authentication are the responsibility of the account connection.
use crate::{Error, Result, check, codec::borrowed as codec};
use serde::Serialize;
use std::collections::HashSet;

mod details;
mod login_days;
mod member_card;
mod pages;
pub use details::*;
pub use login_days::*;
pub use member_card::*;
pub use pages::*;

const SERVICE: u64 = 0xfe5;
const METHOD: u64 = 2;
pub const JOINED_GROUPS: &str = "OidbSvcTrpcTcp.0xfe5_2";

/// Ask for the fields exposed by the OneBot group-list action.
pub fn joined_groups_request() -> Vec<u8> {
    let info: Vec<u8> = (1..=5)
        .chain(8..=20)
        .chain(22..=32)
        .chain([5001])
        .flat_map(|n| codec::uint(n, 1))
        .collect();
    let fields = [
        codec::bytes(1, info),
        codec::bytes(2, codec::uint(3, 1)),
        codec::bytes(3, [codec::uint(5, 1), codec::uint(6, 1)].concat()),
    ]
    .concat();
    [
        codec::uint(1, SERVICE),
        codec::uint(2, METHOD),
        codec::bytes(4, codec::bytes(1, fields)),
        codec::uint(12, 1),
    ]
    .concat()
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct JoinedGroup {
    pub group_id: u32,
    pub group_name: String,
    pub group_remark: String,
    pub member_count: u32,
    pub max_member_count: u32,
    pub group_create_time: u32,
    pub group_level: u32,
    pub group_memo: String,
    pub group_description: String,
    pub group_all_shut: i32,
}

/// Compatibility flags from a verified OneBot membership role. Unknown is not
/// a regular member, and group owners also have administrator privileges.
pub fn role_flags(role: &str) -> Option<(bool, bool)> {
    match role {
        "owner" => Some((true, true)),
        "admin" => Some((false, true)),
        "member" => Some((false, false)),
        _ => None,
    }
}

fn invalid() -> Error {
    Error {
        code: "GROUP_LIST_INVALID",
    }
}
fn number(fields: &[codec::Field<'_>], tag: u32) -> Result<u32> {
    codec::scalar(fields, tag)?
        .unwrap_or(0)
        .try_into()
        .map_err(|_| invalid())
}
fn string(fields: &[codec::Field<'_>], tag: u32) -> Result<String> {
    let data = codec::blob(fields, tag)?.unwrap_or_default();
    std::str::from_utf8(data)
        .map(str::to_owned)
        .map_err(|_| invalid())
}

/// Decode atomically. Only an explicit successful payload can describe an
/// empty roster. A malformed row invalidates the whole snapshot.
pub fn joined_groups_response(
    response_command: &str,
    bytes: &[u8],
    now_seconds: u64,
) -> Result<Vec<JoinedGroup>> {
    let env = codec::decode(bytes, 128)?;
    check(
        response_command == JOINED_GROUPS
            && codec::scalar(&env, 1)?.is_none_or(|n| n == SERVICE)
            && codec::scalar(&env, 2)?.is_none_or(|n| n == METHOD),
        "GROUP_LIST_RESPONSE_MISMATCH",
    )?;
    check(
        codec::scalar(&env, 3)?.unwrap_or(0) == 0,
        "GROUP_LIST_REJECTED",
    )?;
    let body = codec::blob(&env, 4)?.ok_or_else(invalid)?;
    let fields = codec::decode(body, 65536)?;
    check(
        fields.is_empty() || fields.iter().any(|f| f.number == 2),
        "GROUP_LIST_INVALID",
    )?;
    let mut groups = Vec::new();
    let mut ids = HashSet::new();
    for entry in fields.into_iter().filter(|f| f.number == 2) {
        let codec::Value::Bytes(row) = entry.value else {
            return Err(invalid());
        };
        let row = codec::decode(row, 256)?;
        let group_id = number(&row, 3)?;
        check(group_id != 0 && ids.insert(group_id), "GROUP_LIST_INVALID")?;
        let info = codec::decode(codec::blob(&row, 4)?.unwrap_or_default(), 512)?;
        let custom = codec::decode(codec::blob(&row, 5)?.unwrap_or_default(), 256)?;
        let description = string(&info, 18)?;
        let announcement = string(&info, 30)?;
        let expiry = number(&info, 10)?;
        groups.push(JoinedGroup {
            group_id,
            group_name: string(&info, 5)?,
            group_remark: string(&custom, 3)?,
            member_count: number(&info, 4)?,
            max_member_count: number(&info, 3)?,
            group_create_time: number(&info, 2)?,
            group_level: 0,
            group_memo: if announcement.is_empty() {
                description.clone()
            } else {
                announcement
            },
            group_description: description,
            group_all_shut: if u64::from(expiry) > now_seconds {
                -1
            } else {
                0
            },
        });
    }
    Ok(groups)
}

#[cfg(test)]
mod tests {
    use super::*;
    use codec::{bytes, uint};
    fn response(body: &[u8]) -> Vec<u8> {
        [uint(1, SERVICE), uint(2, METHOD), bytes(4, body)].concat()
    }
    #[test]
    fn joined_group_request_selects_name_counts_remark_and_mute() {
        let request = joined_groups_request();
        let env = codec::decode(&request, 10).unwrap();
        assert_eq!(number(&env, 1).unwrap(), 0xfe5);
        assert_eq!(number(&env, 2).unwrap(), 2);
        assert_eq!(number(&env, 12).unwrap(), 1);
        fn nested<'a>(f: &[codec::Field<'a>], n: u32) -> Vec<codec::Field<'a>> {
            codec::decode(codec::blob(f, n).unwrap().unwrap(), 64).unwrap()
        }
        let config = nested(&nested(&env, 4), 1);
        let info = nested(&config, 1);
        for tag in [2, 3, 4, 5, 10, 18, 30] {
            assert_eq!(number(&info, tag).unwrap(), 1);
        }
        assert_eq!(number(&nested(&config, 2), 3).unwrap(), 1);
    }
    #[test]
    fn list_keeps_quiet_groups_and_separates_memo_description_and_remark() {
        let info = [
            uint(2, 25),
            uint(3, 100),
            uint(4, 7),
            bytes(5, "quiet"),
            uint(10, 110),
            bytes(18, "description"),
            bytes(30, "announcement"),
        ]
        .concat();
        let mut body = Vec::new();
        for id in 1..=230 {
            body.extend(bytes(
                2,
                [uint(3, id), bytes(4, &info), bytes(5, bytes(3, "remark"))].concat(),
            ));
        }
        let rows = joined_groups_response(JOINED_GROUPS, &response(&body), 100).unwrap();
        assert_eq!(rows.len(), 230);
        assert_eq!(
            rows[229],
            JoinedGroup {
                group_id: 230,
                group_name: "quiet".into(),
                group_remark: "remark".into(),
                member_count: 7,
                max_member_count: 100,
                group_create_time: 25,
                group_level: 0,
                group_memo: "announcement".into(),
                group_description: "description".into(),
                group_all_shut: -1
            }
        );
        assert_eq!(
            joined_groups_response(JOINED_GROUPS, &response(&body), 110).unwrap()[0].group_all_shut,
            0
        );
        body.extend(bytes(2, uint(3, 1)));
        assert_eq!(
            joined_groups_response(JOINED_GROUPS, &response(&body), 100)
                .unwrap_err()
                .code,
            "GROUP_LIST_INVALID"
        );
    }
    #[test]
    fn empty_membership_requires_a_successful_matching_envelope_and_body() {
        assert!(
            joined_groups_response(JOINED_GROUPS, &response(&[]), 0)
                .unwrap()
                .is_empty()
        );
        assert!(
            joined_groups_response(JOINED_GROUPS, &bytes(4, []), 0)
                .unwrap()
                .is_empty()
        );
        assert!(joined_groups_response("other", &bytes(4, []), 0).is_err());
        for malformed in [
            vec![],
            [uint(1, SERVICE), uint(2, METHOD)].concat(),
            [response(&[]), uint(3, 5)].concat(),
            [uint(1, SERVICE), uint(2, 1), bytes(4, [])].concat(),
            response(&bytes(2, uint(3, 0))),
            response(&bytes(2, [0xff])),
            response(&uint(99, 12)),
        ] {
            assert!(joined_groups_response(JOINED_GROUPS, &malformed, 0).is_err());
        }
    }
}
