use super::*;

#[test]
fn nt_capacity_wins_over_legacy_tier_without_inventing_population_limits() {
    let detail = json!({"group_id":678084844,"group_name":"fixture","member_count":627,"max_member_count":200});
    let nt = json!({"group_id":678084844,"group_name":"old","member_count":626,"max_member_count":1000,"group_remark":"remark"});
    let value = merge_group_detail(&detail, Some(nt)).unwrap();
    assert_eq!(value["member_count"], 627);
    assert_eq!(value["max_member_count"], 1000);
    assert_eq!(value["max_member_count_source"], "nt_group_list");
    assert_eq!(value["max_member_count_available"], true);
    assert_eq!(value["member_count_exceeds_max"], false);
    assert_eq!(value["remark_name"], "remark");
    assert_eq!(
        value["avatar_url"],
        "https://p.qlogo.cn/gh/678084844/678084844/0"
    );
    let reported = merge_group_detail(&detail, Some(json!({"max_member_count":200}))).unwrap();
    assert_eq!(
        reported["max_member_count"], 200,
        "population is not evidence for a fabricated tier"
    );
    assert_eq!(reported["member_count_exceeds_max"], true);
    let fallback = merge_group_detail(&detail, None).unwrap();
    assert_eq!(fallback["max_member_count"], 200);
    assert_eq!(fallback["max_member_count_source"], "group_detail");
    let unknown = merge_group_detail(
        &json!({"group_id":42,"group_name":"fixture","member_count":627,"max_member_count":0}),
        None,
    )
    .unwrap();
    assert_eq!(unknown["max_member_count"], 0);
    assert_eq!(unknown["max_member_count_available"], false);
}

#[test]
fn member_flags_come_from_known_roles_not_conflicting_defaults() {
    for (role, owner, admin) in [
        ("owner", true, true),
        ("admin", false, true),
        ("member", false, false),
    ] {
        let row =
            profile::member_defaults(json!({"role":role,"is_owner":!owner,"is_admin":!admin}));
        assert_eq!(row["role"], role);
        assert_eq!(row["is_owner"], owner);
        assert_eq!(row["is_admin"], admin);
    }
    for row in [json!({}), json!({"role":"unknown"})] {
        let row = profile::member_defaults(row);
        assert!(row.get("is_owner").is_none());
        assert!(row.get("is_admin").is_none());
    }
}

#[test]
fn member_list_keeps_all_627_members_including_user_and_bot_with_unsigned_ids() {
    let members: Vec<_> = (0..627)
        .map(|index| core::contacts::Member {
            user_id: match index {
                0 => 2339890945,
                1 => 3457153885,
                _ => 100000 + index,
            },
            uid: format!("u_{index}"),
            nickname: "昵称".into(),
            card: "名片".into(),
            title: String::new(),
            title_expire_time: None,
            role: match index {
                0 => "owner",
                1 => "admin",
                _ => "member",
            },
            level: 1,
            join_time: 100,
            last_sent_time: 101,
            shut_up_timestamp: 0,
        })
        .collect();
    let value = member_list(678084844, &members, &[]);
    let rows = value.as_array().unwrap();
    assert_eq!(rows.len(), 627);
    for (id, role, owner, admin) in [
        (2339890945u64, "owner", true, true),
        (3457153885u64, "admin", false, true),
    ] {
        let row = rows
            .iter()
            .find(|row| row["user_id"].as_u64() == Some(id))
            .unwrap();
        assert_eq!(row["group_id"], 678084844);
        assert_eq!(row["role"], role);
        assert_eq!(row["is_owner"], owner);
        assert_eq!(row["is_admin"], admin);
    }
    assert!(
        rows.iter()
            .skip(2)
            .all(|row| row["role"] == "member" && row["is_admin"] == false)
    );
}
