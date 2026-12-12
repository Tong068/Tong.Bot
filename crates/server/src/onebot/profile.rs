use serde_json::{Value, json};
use time::{Date, Month, OffsetDateTime};

pub(super) async fn login<F, Fut>(
    user: u32,
    online: bool,
    nickname: Option<String>,
    fetch: F,
) -> Result<Value, Value>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Value, Value>>,
{
    if !online {
        return Err(super::failed(100, "ACCOUNT_OFFLINE"));
    }
    let nickname = match nickname.filter(|name| !name.is_empty()) {
        Some(name) => name,
        None => {
            let profile = fetch().await?;
            if profile["user_id"].as_u64() != Some(user.into()) {
                return Err(super::failed(100, "PROFILE_OWNER_MISMATCH"));
            }
            profile["nickname"]
                .as_str()
                .filter(|name| !name.is_empty())
                .ok_or_else(|| super::failed(100, "LOGIN_NICKNAME_UNAVAILABLE"))?
                .to_owned()
        }
    };
    Ok(json!({"user_id":user,"nickname":nickname}))
}

/// A secondary service must not erase an already authenticated profile. Keep
/// its failure distinct from a successful profile with an invented day count.
pub(super) async fn with_login_days<F, Fut>(
    profile: Value,
    user: u32,
    fetch: F,
) -> Result<Value, Value>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Option<u32>, Value>>,
{
    if profile["user_id"].as_u64() != Some(user.into()) {
        return Err(super::failed(100, "PROFILE_OWNER_MISMATCH"));
    }
    let mut profile = stranger_defaults(profile);
    let checkpoint = json!({"data":profile,"partial":true,"read_stage":"login_days"});
    super::progress::checkpoint(checkpoint.clone());
    if let Some(days) = fetch()
        .await
        .map_err(|e| super::progress::preserve(e, &checkpoint))?
    {
        profile["login_days"] = days.into();
    }
    Ok(profile)
}

pub(super) async fn with_member_profile<F, Fut>(
    mut member: Value,
    group: u32,
    user: u32,
    fetch: F,
) -> Result<Value, Value>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Value, Value>>,
{
    if member["group_id"] != group || member["user_id"] != user {
        return Err(super::failed(100, "MEMBER_IDENTITY_MISMATCH"));
    }
    let fields = json!({"data":member,"partial":true,"read_stage":"member_profile"});
    super::progress::checkpoint(fields.clone());
    let profile = fetch()
        .await
        .map_err(|e| super::progress::preserve(e, &fields))?;
    if profile["user_id"] != user {
        return Err(super::progress::preserve(
            super::failed(100, "PROFILE_OWNER_MISMATCH"),
            &fields,
        ));
    }
    for key in [
        "sex",
        "age",
        "qidian_master_flag",
        "qidian_crew_flag",
        "qidian_crew_flag_2",
        "qq_level",
    ] {
        if let Some(value) = profile.get(key) {
            member[key] = value.clone();
        }
    }
    if let Some(city) = profile["city"].as_str() {
        member["area"] = city.into();
    }
    if let Some(age) = profile["reg_time"]
        .as_i64()
        .and_then(|t| account_age(t, OffsetDateTime::now_utc()))
    {
        member["qage"] = age.into();
    }
    Ok(member)
}

pub(super) async fn with_member_card<F, Fut>(
    mut member: Value,
    group: u32,
    user: u32,
    fetch: F,
) -> Result<Value, Value>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<super::core::contacts::MemberCard, Value>>,
{
    if member["group_id"] != group || member["user_id"] != user {
        return Err(super::failed(100, "MEMBER_IDENTITY_MISMATCH"));
    }
    let fields = json!({"data":member,"partial":true,"read_stage":"member_card"});
    super::progress::checkpoint(fields.clone());
    let card = match fetch().await {
        Ok(card) => card,
        Err(e) if e["wording"] == "MEMBER_CARD_NOT_FOUND" => {
            // An authenticated NT roster already proves membership. Some
            // groups are absent from this older supplemental service.
            member["member_card_available"] = false.into();
            member["member_card_error"] = "MEMBER_CARD_NOT_FOUND".into();
            return Ok(member);
        }
        Err(e) => return Err(super::progress::preserve(e, &fields)),
    };
    if card.user_id != user {
        return Err(super::progress::preserve(
            super::failed(100, "MEMBER_IDENTITY_MISMATCH"),
            &fields,
        ));
    }
    // Expiry belongs to a particular title. Two services may race with an
    // administrator changing it; never attach the old expiry to the new title.
    if member.get("title_expire_time").is_none()
        && card.title_expire_time.is_some()
        && card.title.as_deref().unwrap_or("") != member["title"].as_str().unwrap_or("")
    {
        return Err(super::progress::preserve(
            super::failed(100, "MEMBER_TITLE_MISMATCH"),
            &fields,
        ));
    }
    if let Some(value) = card.card_changeable {
        member["card_changeable"] = value.into();
    }
    member["member_card_available"] = true.into();
    if member.get("title_expire_time").is_none()
        && let Some(value) = card.title_expire_time
    {
        member["title_expire_time"] = value.into();
    }
    Ok(member)
}

/// Compatibility defaults are applied only to final API output, after genuine
/// profile/card enrichment. They are not persisted as observed QQ data.
pub(super) fn member_defaults(mut member: Value) -> Value {
    if let Some(fields) = member.as_object_mut() {
        if let Some((is_owner, is_admin)) = fields
            .get("role")
            .and_then(Value::as_str)
            .and_then(super::core::contacts::role_flags)
        {
            fields.insert("is_owner".into(), is_owner.into());
            fields.insert("is_admin".into(), is_admin.into());
        }
        let mut unknown = Vec::new();
        for (name, value) in [
            ("sex", json!("unknown")),
            ("age", json!(0)),
            ("area", json!("")),
            ("unfriendly", json!(false)),
            ("card_changeable", json!(false)),
            ("title_expire_time", json!(0)),
        ] {
            if !fields.contains_key(name) {
                unknown.push(name);
                fields.insert(name.into(), value);
            }
        }
        if !unknown.is_empty() {
            fields.insert("unknown_fields".into(), json!(unknown));
        }
    }
    member
}

/// The OneBot profile contract requires these compatibility fields even when
/// the remote profile omits the corresponding property. Keep this normalization
/// at the action boundary so roster lookups can still represent unknown fields
/// as absent.
pub(super) fn stranger_defaults(mut profile: Value) -> Value {
    if let Some(fields) = profile.as_object_mut() {
        for (name, value) in [
            ("nickname", json!("")),
            ("remark", json!("")),
            ("sex", json!("unknown")),
            ("age", json!(0)),
            ("long_nick", json!("")),
            ("status", json!(0)),
            ("extStatus", json!(0)),
            ("ext_status", json!(0)),
            ("batteryStatus", json!(0)),
            ("customStatus", Value::Null),
            ("customStatusDescInfo", json!("")),
            ("qidian_master_flag", json!(0)),
            ("qidian_crew_flag", json!(0)),
            ("qidian_crew_flag_2", json!(0)),
            ("qidian_enterprise_name", json!("")),
        ] {
            fields.entry(name).or_insert(value);
        }
    }
    profile
}

/// Completed UTC calendar years, including the registration time of day.
/// A leap-day anniversary rolls over to March 1 in a non-leap year, as in
/// the reference's Date.setUTCFullYear contract.
pub(super) fn account_age(registered: i64, now: OffsetDateTime) -> Option<i32> {
    if registered <= 0 {
        return None;
    }
    let registered = OffsetDateTime::from_unix_timestamp(registered).ok()?;
    let now = now.to_offset(time::UtcOffset::UTC);
    if registered > now {
        return None;
    }
    let anniversary = Date::from_calendar_date(now.year(), registered.month(), registered.day())
        .or_else(|error| {
            if registered.month() == Month::February && registered.day() == 29 {
                Date::from_calendar_date(now.year(), Month::March, 1)
            } else {
                Err(error)
            }
        })
        .ok()?
        .with_time(registered.time())
        .assume_utc();
    Some(now.year() - registered.year() - i32::from(anniversary > now))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn unavailable_legacy_card_never_erases_verified_nt_membership_or_invents_extensions() {
        let member = json!({"group_id":30,"user_id":42,"role":"member","title":"fresh","title_expire_time":123});
        let result = with_member_card(member.clone(), 30, 42, || async {
            Err(super::super::failed(100, "MEMBER_CARD_NOT_FOUND"))
        })
        .await
        .unwrap();
        for key in ["group_id", "user_id", "role", "title", "title_expire_time"] {
            assert_eq!(result[key], member[key]);
        }
        assert_eq!(result["member_card_available"], false);
        assert!(result.get("card_changeable").is_none());
        assert!(result.get("unfriendly").is_none());
    }
    #[tokio::test]
    async fn member_card_preserves_roster_and_profile_across_failure_cancel_and_conflicts() {
        let member = json!({"group_id":30,"user_id":42,"card":"verified","role":"admin","title":"title","age":20});
        for mode in [
            "ok",
            "absent",
            "denied",
            "timeout",
            "wrong_user",
            "wrong_title",
        ] {
            let value = super::super::progress::run(
                std::time::Duration::from_millis(10),
                with_member_card(member.clone(), 30, 42, || async {
                    if mode == "timeout" {
                        return std::future::pending().await;
                    }
                    if mode == "denied" {
                        return Err(super::super::failed(100, "MEMBER_CARD_REJECTED"));
                    }
                    Ok(super::super::core::contacts::MemberCard {
                        user_id: if mode == "wrong_user" { 43 } else { 42 },
                        card_changeable: (mode != "absent").then_some(false),
                        title: Some(
                            if mode == "wrong_title" {
                                "old title"
                            } else {
                                "title"
                            }
                            .into(),
                        ),
                        title_expire_time: (mode != "absent").then_some(-1),
                    })
                }),
            )
            .await;
            if matches!(mode, "ok" | "absent") {
                let value = value.unwrap();
                for key in ["card", "role", "title", "age"] {
                    assert_eq!(value[key], member[key]);
                }
                assert!(value.get("unfriendly").is_none());
                if mode == "ok" {
                    assert_eq!(value["card_changeable"], false);
                    assert_eq!(value["title_expire_time"], -1);
                } else {
                    assert!(value.get("card_changeable").is_none());
                    assert!(value.get("title_expire_time").is_none());
                }
            } else {
                let error = value.unwrap_err();
                assert_eq!(error["data"], member);
                assert_eq!(error["read_stage"], "member_card");
                assert_eq!(error["partial"], true);
            }
        }
        assert!(
            with_member_card(member, 31, 42, || async {
                panic!("wrong group must fail before request")
            })
            .await
            .is_err()
        );
    }
    #[tokio::test]
    async fn member_profile_keeps_verified_roster_on_failure_timeout_and_identity_conflict() {
        let member =
            json!({"group_id":30,"user_id":42,"role":"admin","card":"fixture","title":"title"});
        for mode in ["ok", "denied", "wrong", "timeout"] {
            let value=super::super::progress::run(std::time::Duration::from_millis(10),with_member_profile(member.clone(),30,42,||async {
                match mode {
                    "denied"=>Err(super::super::failed(100,"PROFILE_PRIVATE")),
                    "timeout"=>std::future::pending().await,
                    "wrong"=>Ok(json!({"user_id":43,"sex":"male","age":100})),
                    _=>Ok(json!({"user_id":42,"sex":"female","age":20,"city":"city","role":"owner","card":"wrong source"})),
                }
            })).await;
            if mode == "ok" {
                let value = value.unwrap();
                assert_eq!(value["sex"], "female");
                assert_eq!(value["role"], "admin");
                assert_eq!(value["card"], "fixture");
                assert_eq!(value["area"], "city");
                assert!(value.get("card_changeable").is_none());
            } else {
                let error = value.unwrap_err();
                assert_eq!(error["data"], member);
                assert_eq!(error["read_stage"], "member_profile");
                assert_eq!(error["partial"], true);
            }
        }
        assert!(
            with_member_profile(member, 31, 42, || async {
                panic!("unbound member must not fetch")
            })
            .await
            .is_err()
        );
    }
    #[tokio::test]
    async fn secondary_profile_service_keeps_success_zero_offline_and_identity_separate() {
        let profile = json!({"user_id":42,"nickname":"fixture","labels":["tag"]});
        for days in [None, Some(0), Some(365)] {
            let value = with_login_days(profile.clone(), 42, || async { Ok(days) })
                .await
                .unwrap();
            assert_eq!(value["user_id"], 42);
            assert_eq!(value["labels"], json!(["tag"]));
            match days {
                Some(days) => assert_eq!(value["login_days"], days),
                None => assert!(value.get("login_days").is_none()),
            }
        }
        let error = with_login_days(profile, 43, || async {
            panic!("wrong owner must fail before secondary lookup")
        })
        .await
        .unwrap_err();
        assert_eq!(error["wording"], "PROFILE_OWNER_MISMATCH");
        assert!(error["data"].is_null());
    }

    #[tokio::test]
    async fn secondary_profile_rejection_and_cancellation_preserve_received_fields() {
        for timeout in [false, true] {
            let result = super::super::progress::run(
                std::time::Duration::from_millis(10),
                with_login_days(
                    json!({"user_id":42,"nickname":"fixture","labels":["tag"]}),
                    42,
                    || async {
                        if timeout {
                            std::future::pending::<()>().await;
                        }
                        Err(super::super::failed(100, "LOGIN_DAYS_USER_MISSING"))
                    },
                ),
            )
            .await
            .unwrap_err();
            assert_eq!(
                result["wording"],
                if timeout {
                    "ACTION_TIMEOUT"
                } else {
                    "LOGIN_DAYS_USER_MISSING"
                }
            );
            assert_eq!(result["data"]["nickname"], "fixture");
            assert_eq!(result["data"]["labels"], json!(["tag"]));
            assert!(result["data"].get("login_days").is_none());
            assert_eq!(result["partial"], true);
            assert_eq!(result["read_stage"], "login_days");
        }
    }
    #[tokio::test]
    async fn login_uses_authenticated_name_or_matching_profile() {
        let value = login(42, true, Some("ticket name".into()), || async {
            panic!("ticket nickname needs no profile request")
        })
        .await
        .unwrap();
        assert_eq!(value, json!({"user_id":42,"nickname":"ticket name"}));
        for nickname in [None, Some(String::new())] {
            let value = login(42, true, nickname, || async {
                Ok(json!({"user_id":42,"nickname":"profile name"}))
            })
            .await
            .unwrap();
            assert_eq!(value, json!({"user_id":42,"nickname":"profile name"}));
        }
        let error = login(42, false, Some("stale".into()), || async {
            panic!("offline login must not refresh")
        })
        .await
        .unwrap_err();
        assert_eq!(error["wording"], "ACCOUNT_OFFLINE");
    }

    #[tokio::test]
    async fn login_rejects_mismatched_missing_and_failed_profile_without_fabrication() {
        for (profile, code) in [
            (
                json!({"user_id":43,"nickname":"other"}),
                "PROFILE_OWNER_MISMATCH",
            ),
            (json!({"nickname":"unbound"}), "PROFILE_OWNER_MISMATCH"),
            (json!({"user_id":42}), "LOGIN_NICKNAME_UNAVAILABLE"),
            (
                json!({"user_id":42,"nickname":""}),
                "LOGIN_NICKNAME_UNAVAILABLE",
            ),
        ] {
            assert_eq!(
                login(42, true, None, || async { Ok(profile) })
                    .await
                    .unwrap_err()["wording"],
                code
            );
        }
        let error = login(42, true, None, || async {
            Err(super::super::failed(100, "PROFILE_DENIED"))
        })
        .await
        .unwrap_err();
        assert_eq!(error["wording"], "PROFILE_DENIED");
        let error = super::super::progress::run(
            std::time::Duration::from_millis(10),
            login(42, true, None, || std::future::pending()),
        )
        .await
        .unwrap_err();
        assert_eq!(error["wording"], "ACTION_TIMEOUT");
        assert!(error["data"].is_null());
    }
    fn date(value: &str) -> OffsetDateTime {
        OffsetDateTime::parse(value, &time::format_description::well_known::Rfc3339).unwrap()
    }
    #[test]
    fn registration_anniversary_uses_utc_date_and_time_not_year_difference() {
        let registered = date("2000-12-01T12:30:00Z").unix_timestamp();
        for (now, expected) in [
            ("2026-01-01T00:00:00Z", 25),
            ("2026-12-01T12:29:59Z", 25),
            ("2026-12-01T12:30:00Z", 26),
            ("2026-12-01T20:29:59+08:00", 25),
            ("2026-12-01T20:30:00+08:00", 26),
        ] {
            assert_eq!(account_age(registered, date(now)), Some(expected));
        }
        assert_eq!(account_age(registered, date("1999-12-31T23:59:59Z")), None);
        assert_eq!(account_age(0, date("2026-01-01T00:00:00Z")), None);
        assert_eq!(account_age(i64::MAX, date("2026-01-01T00:00:00Z")), None);
    }
    #[test]
    fn leap_day_anniversary_rolls_to_march_in_non_leap_year() {
        let registered = date("2000-02-29T12:00:00Z").unix_timestamp();
        for (now, expected) in [
            ("2025-02-28T23:59:59Z", 24),
            ("2025-03-01T11:59:59Z", 24),
            ("2025-03-01T12:00:00Z", 25),
            ("2024-02-29T11:59:59Z", 23),
            ("2024-02-29T12:00:00Z", 24),
        ] {
            assert_eq!(account_age(registered, date(now)), Some(expected));
        }
    }

    #[test]
    fn stranger_defaults_fill_only_contract_compatibility_fields() {
        let profile = stranger_defaults(json!({
            "user_id": 12345,
            "nickname": "Known",
            "sex": "female",
            "labels": ["creator"],
            "login_days": 365
        }));
        assert_eq!(profile["nickname"], "Known");
        assert_eq!(profile["remark"], "");
        assert_eq!(profile["sex"], "female");
        assert_eq!(profile["age"], 0);
        assert_eq!(profile["long_nick"], "");
        assert_eq!(profile["batteryStatus"], 0);
        assert_eq!(profile["customStatus"], Value::Null);
        assert_eq!(profile["qidian_crew_flag_2"], 0);
        assert_eq!(profile["qidian_enterprise_name"], "");
        assert_eq!(profile["labels"], json!(["creator"]));
        assert_eq!(profile["login_days"], 365);
    }
}
