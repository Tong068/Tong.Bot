//! Detail is independently readable; membership-list availability is supplemental.
use super::*;

async fn resolve<D, G>(group: u32, detail: D, groups: G, budget: Duration) -> Result<Value, Value>
where
    D: std::future::Future<Output = Result<Arc<Snapshot>, Error>>,
    G: std::future::Future<Output = Result<Arc<Snapshot>, Error>>,
{
    let detail = async {
        let snapshot = detail.await?;
        let Snapshot::Detail(value) = &*snapshot else {
            return Err(Error {
                code: "GROUP_DETAIL_INVALID",
            });
        };
        if value["group_id"].as_u64() != Some(group.into()) {
            return Err(Error {
                code: "GROUP_DETAIL_MISMATCH",
            });
        }
        progress::checkpoint(
            json!({"data":{"detail":value,"partial":true},"read_stage":"group_list_enrichment"}),
        );
        Ok(snapshot)
    };
    let (detail, groups) = tokio::join!(detail, tokio::time::timeout(budget, groups));
    let detail = detail.map_err(from_error)?;
    let Snapshot::Detail(detail) = &*detail else {
        unreachable!()
    };
    let groups = groups.unwrap_or(Err(Error {
        code: "GROUP_LIST_TIMEOUT",
    }));
    let base = match &groups {
        Ok(snapshot) => {
            let Snapshot::Groups(rows) = &**snapshot else {
                unreachable!()
            };
            rows.iter().find(|g| g.group_id == group).map(|g| json!(g))
        }
        Err(_) => None,
    };
    let mut result = merge_group_detail(detail, base).map_err(|mut error| {
        error["data"] = json!({"detail":detail,"partial":true});
        if let Err(cause) = &groups {
            error["data"]["group_list_error"] = cause.code.into();
        }
        error
    })?;
    result["group_list_available"] = groups.is_ok().into();
    if let Err(error) = groups {
        result["group_list_error"] = error.code.into();
    }
    Ok(result)
}

/// Resolve only a verified numeric owner. Failure of this supplemental read
/// preserves the complete group detail and explicitly marks owner availability.
async fn enrich_owner<F, Fut>(mut value: Value, fetch: F, budget: Duration) -> Value
where
    F: FnOnce(Option<String>) -> Fut,
    Fut: std::future::Future<Output = Result<u32, Value>>,
{
    if value["owner_id"]
        .as_u64()
        .is_some_and(|id| id > 0 && id <= u32::MAX.into())
    {
        value["owner_id_available"] = true.into();
        return value;
    }
    if let Some(fields) = value.as_object_mut() {
        fields.remove("owner_id");
    }
    let uid = value["owner_uid"]
        .as_str()
        .filter(|uid| !uid.is_empty())
        .map(str::to_owned);
    progress::checkpoint(json!({"data":value,"partial":true,"read_stage":"group_owner"}));
    let result = tokio::time::timeout(budget, fetch(uid))
        .await
        .unwrap_or_else(|_| Err(failed(100, "GROUP_OWNER_TIMEOUT")));
    match result {
        Ok(owner) if owner > 0 => {
            value["owner_id"] = owner.into();
            value["owner_id_available"] = true.into();
        }
        result => {
            value["owner_id_available"] = false.into();
            value["owner_error"] = result
                .err()
                .and_then(|error| error["wording"].as_str().map(str::to_owned))
                .unwrap_or_else(|| "GROUP_OWNER_UNAVAILABLE".into())
                .into();
        }
    }
    value
}

fn owner_from_members(snapshot: &Snapshot, uid: Option<&str>) -> Result<u32, Value> {
    let Snapshot::Members { members, .. } = snapshot else {
        return Err(failed(100, "GROUP_OWNER_ROSTER_INVALID"));
    };
    let mut owners = members
        .iter()
        .filter(|member| uid.map_or(member.role == "owner", |uid| member.uid == uid));
    let owner = owners
        .next()
        .ok_or_else(|| failed(100, "GROUP_OWNER_UNAVAILABLE"))?;
    if owner.user_id == 0 || owners.next().is_some() {
        return Err(failed(100, "GROUP_OWNER_IDENTITY_CONFLICT"));
    }
    Ok(owner.user_id)
}

pub(super) async fn execute(app: &App, record: &Record, p: &Value) -> Result<Value, Value> {
    let group = id(p, "group_id")? as u32;
    let refresh = boolean(p, "no_cache", false)?;
    let manager = app.manager.as_ref().unwrap();
    let result = resolve(
        group,
        manager.roster(record, Kind::GroupDetail(group), refresh, Some(group)),
        manager.roster(record, Kind::Groups, refresh, Some(group)),
        Duration::from_secs(10),
    )
    .await;
    match result {
        Ok(value) => Ok(enrich_owner(
            value,
            |uid| async move {
                if let Some(uid) = uid {
                    if let Some(snapshot) = manager
                        .cached_roster(record, Kind::Members(group), None)
                        .await
                    {
                        match owner_from_members(snapshot.as_ref(), Some(&uid)) {
                            Ok(owner) => return Ok(owner),
                            Err(error) if error["wording"] != "GROUP_OWNER_UNAVAILABLE" => {
                                return Err(error);
                            }
                            Err(_) => {}
                        }
                    }
                    operations::uin(app, record, &uid).await
                } else {
                    let snapshot = manager
                        .roster(record, Kind::Members(group), refresh, None)
                        .await
                        .map_err(from_error)?;
                    owner_from_members(snapshot.as_ref(), None)
                }
            },
            Duration::from_secs(3),
        )
        .await),
        Err(error) if !refresh && error["wording"] == "ACCOUNT_OFFLINE" => {
            messages::observed(&manager.root_for(record), "group", group.into(), 0)
                .map_err(from_error)
        }
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn detail() -> Arc<Snapshot> {
        Arc::new(Snapshot::Detail(
            json!({"group_id":42,"group_name":"fixture","member_count":1,"max_member_count":200}),
        ))
    }
    #[tokio::test]
    async fn complete_detail_is_retained_if_outer_deadline_cancels_supplement() {
        let error = progress::run(
            Duration::from_millis(10),
            resolve(
                42,
                async { Ok(detail()) },
                std::future::pending(),
                Duration::from_secs(10),
            ),
        )
        .await
        .unwrap_err();
        assert_eq!(error["wording"], "ACTION_TIMEOUT");
        assert_eq!(error["data"]["detail"]["group_id"], 42);
        assert_eq!(error["data"]["detail"]["member_count"], 1);
        assert_eq!(error["data"]["partial"], true);
        assert_eq!(error["read_stage"], "group_list_enrichment");
    }

    #[tokio::test]
    async fn matching_detail_is_required_even_when_list_can_fill_standard_fields() {
        let error = resolve(
            43,
            async { Ok(detail()) },
            async { Ok(Arc::new(Snapshot::Groups(vec![]))) },
            Duration::from_secs(1),
        )
        .await
        .unwrap_err();
        assert_eq!(error["wording"], "GROUP_DETAIL_MISMATCH");
    }
    #[tokio::test]
    async fn independent_detail_survives_list_failure_and_timeout() {
        for timeout in [false, true] {
            let out = resolve(
                42,
                async { Ok(detail()) },
                async {
                    if timeout {
                        std::future::pending::<()>().await;
                    }
                    Err(Error {
                        code: "GROUP_LIST_REJECTED",
                    })
                },
                Duration::from_millis(5),
            )
            .await
            .unwrap();
            assert_eq!(out["member_count"], 1);
            assert_eq!(out["group_list_available"], false);
            assert_eq!(
                out["group_list_error"],
                if timeout {
                    "GROUP_LIST_TIMEOUT"
                } else {
                    "GROUP_LIST_REJECTED"
                }
            );
            assert!(out.get("group_remark").is_none());
        }
    }
    #[tokio::test]
    async fn missing_detail_fields_and_remote_rejection_remain_failures() {
        let error = resolve(
            42,
            async { Ok(Arc::new(Snapshot::Detail(json!({"group_id":42})))) },
            async {
                Err(Error {
                    code: "GROUP_LIST_REJECTED",
                })
            },
            Duration::from_secs(1),
        )
        .await
        .unwrap_err();
        assert_eq!(error["wording"], "GROUP_DETAIL_FIELDS_UNAVAILABLE");
        assert_eq!(error["data"]["detail"], json!({"group_id":42}));
        let error = resolve(
            42,
            async {
                Err(Error {
                    code: "GROUP_DETAIL_REJECTED",
                })
            },
            async { Ok(Arc::new(Snapshot::Groups(vec![]))) },
            Duration::from_secs(1),
        )
        .await
        .unwrap_err();
        assert_eq!(error["wording"], "GROUP_DETAIL_REJECTED");
    }
}

#[cfg(test)]
mod owner_tests {
    use super::*;
    fn roster(roles: &[(u32, &str, &'static str)]) -> Snapshot {
        Snapshot::Members {
            members: roles
                .iter()
                .map(|(id, uid, role)| core::contacts::Member {
                    user_id: *id,
                    uid: (*uid).into(),
                    role,
                    nickname: String::new(),
                    card: String::new(),
                    title: String::new(),
                    title_expire_time: None,
                    level: 0,
                    join_time: 0,
                    last_sent_time: 0,
                    shut_up_timestamp: 0,
                })
                .collect(),
            robot_ranges: Arc::new([]),
        }
    }
    #[tokio::test]
    async fn real_numeric_owner_does_not_need_another_lookup() {
        let result = enrich_owner(
            json!({"group_id":42,"owner_id":2339890945u64}),
            |_| async { panic!("a numeric owner must not trigger a lookup") },
            Duration::from_millis(10),
        )
        .await;
        assert_eq!(result["owner_id"], 2339890945u64);
        assert_eq!(result["owner_id_available"], true);
    }
    #[tokio::test]
    async fn uid_owner_is_resolved_in_its_own_namespace() {
        let result = enrich_owner(
            json!({"group_id":42,"owner_uid":"u_owner"}),
            |uid| async move {
                assert_eq!(uid.as_deref(), Some("u_owner"));
                Ok(2339890945)
            },
            Duration::from_millis(10),
        )
        .await;
        assert_eq!(result["owner_id"], 2339890945u64);
        assert_eq!(result["owner_uid"], "u_owner");
        assert_eq!(result["owner_id_available"], true);
    }
    #[test]
    fn member_owner_requires_one_matching_identity_not_the_first_admin() {
        let rows = roster(&[
            (3457153885, "u_bot", "admin"),
            (2339890945, "u_owner", "owner"),
        ]);
        assert_eq!(owner_from_members(&rows, None).unwrap(), 2339890945);
        assert_eq!(
            owner_from_members(&rows, Some("u_owner")).unwrap(),
            2339890945
        );
        assert!(owner_from_members(&rows, Some("u_other")).is_err());
        assert!(
            owner_from_members(&roster(&[(1, "u_a", "owner"), (2, "u_b", "owner")]), None).is_err()
        );
        assert!(owner_from_members(&roster(&[(1, "u_a", "member")]), None).is_err());
        assert!(owner_from_members(&Snapshot::Detail(json!({})), None).is_err());
    }
    #[tokio::test]
    async fn missing_uid_can_use_the_real_member_roster() {
        let result = enrich_owner(
            json!({"group_id":42}),
            |uid| async move {
                assert!(uid.is_none());
                owner_from_members(&roster(&[(2339890945, "u_owner", "owner")]), None)
            },
            Duration::from_millis(10),
        )
        .await;
        assert_eq!(result["owner_id"], 2339890945u64);
        assert_eq!(result["owner_id_available"], true);
    }
    #[tokio::test]
    async fn failed_or_timed_out_owner_lookup_preserves_complete_group_info_without_fake_id() {
        for timeout in [false, true] {
            let result = enrich_owner(
                json!({"group_id":42,"group_name":"known","member_count":627,
                "max_member_count":1000,"owner_id":0}),
                |_| async move {
                    if timeout {
                        std::future::pending::<()>().await;
                    }
                    Err(failed(100, "GROUP_OWNER_UNAVAILABLE"))
                },
                Duration::from_millis(5),
            )
            .await;
            assert!(result.get("owner_id").is_none());
            assert_eq!(result["owner_id_available"], false);
            assert_eq!(
                result["owner_error"],
                if timeout {
                    "GROUP_OWNER_TIMEOUT"
                } else {
                    "GROUP_OWNER_UNAVAILABLE"
                }
            );
            assert_eq!(result["member_count"], 627);
            assert_eq!(result["max_member_count"], 1000);
            assert_eq!(result["group_name"], "known");
        }
    }
}
