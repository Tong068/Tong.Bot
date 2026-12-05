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
