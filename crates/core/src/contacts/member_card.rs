//! Supplemental member fields from group_member_card. The request is bound to
//! the group by the authenticated SSO sequence; the response also names the UIN.
use crate::{Error, Result, check, codec};

pub const MEMBER_CARD: &str = "group_member_card.get_group_member_card_info";

#[derive(Debug, PartialEq, Eq)]
pub struct MemberCard {
    pub user_id: u32,
    pub card_changeable: Option<bool>,
    pub title: Option<String>,
    pub title_expire_time: Option<i64>,
}

pub fn member_card_request(group: u32, user: u32) -> Result<Vec<u8>> {
    check(group > 0 && user > 0, "MEMBER_IDENTITY_INVALID")?;
    Ok([
        codec::uint(1, group.into()),
        codec::uint(2, user.into()),
        codec::uint(3, 1),
        codec::uint(4, 1),
        codec::uint(5, 1),
    ]
    .concat())
}

pub fn member_card_response(data: &[u8], user: u32) -> Result<MemberCard> {
    let envelope = codec::decode(data, 128)?;
    let row = codec::blob(&envelope, 3)?.ok_or(Error {
        code: "MEMBER_CARD_MISSING",
    })?;
    let row = codec::decode(row, 4096)?;
    check(
        codec::scalar(&row, 1)? == Some(user.into()) && user > 0,
        "MEMBER_IDENTITY_MISMATCH",
    )?;
    check(
        codec::scalar(&row, 2)?.unwrap_or(0) == 0,
        "MEMBER_CARD_REJECTED",
    )?;
    // A zero/absent role is the service's missing-member response. Do not
    // manufacture defaults from it or overwrite the independently read roster.
    check(
        codec::scalar(&row, 27)?.unwrap_or(0) > 0,
        "MEMBER_CARD_NOT_FOUND",
    )?;
    let card_changeable = codec::scalar(&row, 21)?
        .map(|v| {
            check(v <= 1, "MEMBER_CARD_INVALID")?;
            Ok(v == 1)
        })
        .transpose()?;
    let title = codec::blob(&row, 31)?
        .map(|v| {
            String::from_utf8(v.to_vec()).map_err(|_| Error {
                code: "MEMBER_CARD_INVALID",
            })
        })
        .transpose()?;
    let title_expire_time = codec::scalar(&row, 32)?
        .map(|v| {
            let v = u32::try_from(v).map_err(|_| Error {
                code: "MEMBER_CARD_INVALID",
            })?;
            Ok(if v == u32::MAX { -1 } else { i64::from(v) })
        })
        .transpose()?;
    Ok(MemberCard {
        user_id: user,
        card_changeable,
        title,
        title_expire_time,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use codec::{bytes, uint};
    fn reply(extra: Vec<u8>) -> Vec<u8> {
        bytes(3, [uint(1, 42), uint(27, 1), extra].concat())
    }
    #[test]
    fn request_and_response_preserve_permission_presence_and_title_expiry() {
        let request = codec::decode(&member_card_request(30, 42).unwrap(), 5).unwrap();
        for (tag, value) in [(1, 30), (2, 42), (3, 1), (4, 1), (5, 1)] {
            assert_eq!(codec::scalar(&request, tag).unwrap(), Some(value));
        }
        for (permission, expiry, expected) in
            [(0, 0, 0), (1, 1900000000, 1900000000), (1, u32::MAX, -1)]
        {
            let value = member_card_response(
                &reply(
                    [
                        uint(21, permission),
                        bytes(31, "title"),
                        uint(32, expiry.into()),
                    ]
                    .concat(),
                ),
                42,
            )
            .unwrap();
            assert_eq!(
                value,
                MemberCard {
                    user_id: 42,
                    card_changeable: Some(permission == 1),
                    title: Some("title".into()),
                    title_expire_time: Some(expected)
                }
            );
        }
        let value = member_card_response(&reply(vec![]), 42).unwrap();
        assert_eq!(value.card_changeable, None);
        assert_eq!(value.title_expire_time, None);
        assert_eq!(value.title, None);
    }
    #[test]
    fn malformed_denied_missing_and_conflicting_member_are_not_success() {
        for data in [
            vec![],
            bytes(3, uint(1, 42)),
            bytes(3, [uint(1, 43), uint(27, 1)].concat()),
            reply(uint(2, 5)),
            reply(uint(21, 2)),
            reply(uint(32, u32::MAX as u64 + 1)),
            reply([uint(21, 0), uint(21, 1)].concat()),
            reply(bytes(31, [0xff])),
            [reply(vec![]), reply(vec![])].concat(),
        ] {
            assert!(member_card_response(&data, 42).is_err());
        }
    }
}
