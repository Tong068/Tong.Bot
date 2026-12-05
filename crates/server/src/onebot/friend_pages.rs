//! Bounded public-profile enrichment with an explicit continuation contract.
use super::*;
use sha2::{Digest, Sha256};

pub(super) async fn execute(
    app: &App,
    r: &Record,
    grouped: bool,
    p: &Value,
) -> Result<Value, Value> {
    let name = if grouped {
        "get_friends_with_category"
    } else {
        "get_friend_list"
    };
    let enriched = boolean(p, "with_profile", false)?;
    let scope = json!({"with_profile":enriched});
    let resumed = pagination::read(r, name, &scope, p)?;
    let count = number(p, "count", Some(20))?;
    if !(1..=40).contains(&count) {
        return Err(bad());
    }
    let manager = app.manager.as_ref().unwrap();
    let account = manager.account(Some(r.id)).await.map_err(from_error)?;
    let generation = account.status().await.generation;
    let snapshot = manager
        .roster(r, Kind::Friends, boolean(p, "no_cache", false)?, None)
        .await
        .map_err(from_error)?;
    let Snapshot::Friends(roster) = &*snapshot else {
        unreachable!()
    };
    let mut all: Vec<Value> = if grouped {
        roster.friends.iter().map(|f| json!(f)).collect()
    } else {
        friend_rows(roster, false)?.as_array().unwrap().clone()
    };
    let hash = hex::encode(Sha256::digest(serde_json::to_vec(&all).unwrap()));
    let start = if let Some(position) = resumed {
        if position["hash"] != hash {
            return Err(failed(100, "FRIEND_CURSOR_ROSTER_CHANGED"));
        }
        position["offset"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n <= all.len())
            .ok_or_else(bad)?
    } else {
        0
    };
    let end = (start + count as usize).min(all.len());
    let rows = all.drain(start..end).collect::<Vec<_>>();
    let mut rows = futures_util::stream::iter(rows.into_iter().map(|mut row| async move {
        let user = row["user_id"].as_u64().unwrap() as u32;
        if enriched && roster.friends.iter().any(|f| f.user_id == user) {
            let result = manager
                .roster(r, Kind::Profile(user), false, Some(user))
                .await
                .map_err(from_error)?;
            let Snapshot::Detail(profile) = &*result else {
                unreachable!()
            };
            for (key, value) in profile.as_object().unwrap() {
                if !matches!(
                    key.as_str(),
                    "user_id" | "uid" | "nickname" | "remark" | "category_id"
                ) {
                    row[key] = value.clone();
                }
            }
        }
        Ok::<_, Value>(row)
    }))
    .buffered(4);
    let mut page = Vec::new();
    while let Some(row) = rows.next().await {
        page.push(row?);
    }
    if account.status().await.generation != generation {
        return Err(failed(100, "FRIEND_CONNECTION_CHANGED"));
    }
    let total = all.len() + page.len();
    let next = if end < total {
        pagination::next(r, name, scope, json!({"offset":end,"hash":hash}))
    } else {
        Value::Null
    };
    if grouped {
        if page
            .iter()
            .any(|v| !roster.categories.iter().any(|c| v["category_id"] == c.id))
        {
            return Err(failed(100, "FRIEND_CATEGORY_MISSING"));
        }
        let mut categories = Vec::new();
        for category in &roster.categories {
            let members: Vec<_> = page
                .iter()
                .filter(|v| v["category_id"] == category.id)
                .cloned()
                .collect();
            categories.push(json!({"categoryId":category.id,"categoryName":category.name,"categoryMbCount":category.count,"buddyList":members}));
        }
        Ok(json!({"categories":categories,"total":total,"next_cursor":next,"has_more":end<total}))
    } else {
        Ok(json!({"friends":page,"total":total,"next_cursor":next,"has_more":end<total}))
    }
}
