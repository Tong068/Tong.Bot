use crate::{
    business::Channel,
    core::{self, Error, Result, check, contacts},
};
use futures_util::{StreamExt, stream::FuturesUnordered};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::{OnceCell, mpsc, oneshot},
    time::Instant,
};
mod cache;

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub enum Kind {
    Groups,
    Friends,
    FriendsProfiles,
    Profile(u32),
    GroupDetail(u32),
    Members(u32),
}
pub enum Snapshot {
    Groups(Vec<contacts::JoinedGroup>),
    Friends(contacts::FriendRoster),
    Detail(serde_json::Value),
    Members {
        members: Vec<contacts::Member>,
        robot_ranges: Arc<[(u32, u32)]>,
    },
}
impl Snapshot {
    fn contains(&self, id: u32) -> bool {
        match self {
            Self::Detail(v) => v["user_id"].as_u64().or(v["group_id"].as_u64()) == Some(id.into()),
            Self::Groups(groups) => groups.iter().any(|g| g.group_id == id),
            Self::Friends(friends) => friends.friends.iter().any(|f| f.user_id == id),
            Self::Members { members, .. } => members.iter().any(|m| m.user_id == id),
        }
    }
}
type Reply = oneshot::Sender<Result<Arc<Snapshot>>>;
pub(crate) struct Query {
    pub kind: Kind,
    pub refresh: bool,
    /// Resolve only from the connection's existing snapshot. A miss returns
    /// `ROSTER_CACHE_MISS` instead of issuing a QQ request.
    pub cache_only: bool,
    pub lookup: Option<u32>,
    /// 仅消息发送者缺失后的补查参与限频，普通成员 API 不受影响。
    pub recheck_sender: bool,
    pub reply: Reply,
}

/// Publish a roster only after the peer terminates pagination. The limits apply
/// across pages, including when a peer returns empty pages with fresh cursors.
async fn pages<T>(
    channel: &Channel<'_>,
    command: &'static str,
    request: impl Fn(&[u8]) -> Vec<u8>,
    mut decode: impl FnMut(&[u8]) -> Result<(Vec<T>, Vec<u8>)>,
    id: impl Fn(&T) -> u32,
) -> Result<Vec<T>> {
    let mut rows = Vec::new();
    let mut ids = HashSet::new();
    let mut cursors = HashSet::new();
    let mut cursor = Vec::new();
    let mut size = 0;
    for _ in 0..256 {
        let r = channel.read_roster(command, request(&cursor)).await?;
        size += r.body.len();
        check(size <= 16 * 1024 * 1024, "ROSTER_SIZE_LIMIT")?;
        let (page, next) = decode(&r.body)?;
        check(page.len() + rows.len() <= 65536, "ROSTER_SIZE_LIMIT")?;
        for row in page {
            check(ids.insert(id(&row)), "ROSTER_DUPLICATE_ID")?;
            rows.push(row);
        }
        if next.is_empty() {
            return Ok(rows);
        }
        check(
            next.len() <= 4096 && cursors.insert(next.clone()),
            "ROSTER_CURSOR_INVALID",
        )?;
        cursor = next;
    }
    Err(Error {
        code: "ROSTER_PAGE_LIMIT",
    })
}
async fn load(
    channel: &Channel<'_>,
    kind: Kind,
    robots: &OnceCell<Arc<[(u32, u32)]>>,
) -> Result<Snapshot> {
    match kind {
        Kind::Groups => {
            let r = channel
                .read_roster(contacts::JOINED_GROUPS, contacts::joined_groups_request())
                .await?;
            Ok(Snapshot::Groups(contacts::joined_groups_response(
                &r.command,
                &r.body,
                core::clock_micros()? / 1_000_000,
            )?))
        }
        Kind::Profile(uin) => Ok(Snapshot::Detail(profile(channel, uin).await?)),
        Kind::GroupDetail(group) => {
            let r = channel
                .read_roster(
                    contacts::GROUP_DETAIL,
                    contacts::group_detail_request(group),
                )
                .await?;
            Ok(Snapshot::Detail(contacts::group_detail_response(
                &r.body,
                group,
                core::clock_micros()? / 1_000_000,
            )?))
        }
        Kind::Friends | Kind::FriendsProfiles => {
            let owner = channel.session.uin.parse::<u32>().map_err(|_| Error {
                code: "SESSION_BINDING_MISMATCH",
            })?;
            let mut categories = HashMap::new();
            let mut friends = pages(
                channel,
                contacts::FRIENDS,
                contacts::friends_request,
                |body| {
                    let (page, cursor) = contacts::friends_page(body, owner)?;
                    for c in page.categories {
                        categories.insert(c.id, c);
                    }
                    Ok((page.friends, cursor))
                },
                |f| f.user_id,
            )
            .await?;
            if kind == Kind::FriendsProfiles {
                use futures_util::TryStreamExt;
                friends =
                    futures_util::stream::iter(friends.into_iter().map(|mut friend| async move {
                        let mut profile = profile(channel, friend.user_id).await?;
                        for k in ["user_id", "uid", "nickname", "remark"] {
                            profile.as_object_mut().unwrap().remove(k);
                        }
                        if let serde_json::Value::Object(profile) = profile {
                            friend.profile.extend(profile);
                        }
                        Ok::<_, Error>(friend)
                    }))
                    .buffered(8)
                    .try_collect()
                    .await?;
            }
            let mut categories: Vec<_> = categories.into_values().collect();
            categories.sort_by_key(|c| (c.sort, c.id));
            Ok(Snapshot::Friends(contacts::FriendRoster {
                friends,
                categories,
            }))
        }
        Kind::Members(group) => {
            let ranges = robots.get_or_try_init(|| async {
                let r = channel
                    .read_roster(contacts::ROBOT_RANGES, contacts::robot_ranges_request())
                    .await?;
                contacts::robot_ranges_response(&r.body).map(Arc::from)
            });
            let fetch = pages(
                channel,
                contacts::MEMBERS,
                |c| contacts::members_request(group, c),
                |b| contacts::members_page(b, group),
                |m| m.user_id,
            );
            let (members, ranges) = tokio::try_join!(fetch, ranges)?;
            Ok(Snapshot::Members {
                members,
                robot_ranges: ranges.clone(),
            })
        }
    }
}
async fn profile(channel: &Channel<'_>, uin: u32) -> Result<serde_json::Value> {
    let reply = channel
        .read_roster(contacts::PROFILE, contacts::profile_request(uin))
        .await?;
    let mut profile = contacts::profile_response(&reply.body, uin)?;
    if ["qidian_master_flag", "qidian_crew_flag"]
        .iter()
        .any(|k| profile[*k].as_u64().is_some_and(|v| v > 0))
    {
        let result = async {
            let reply = channel
                .read_roster(contacts::QIDIAN_CORP, core::codec::uint(1, uin.into()))
                .await?;
            contacts::qidian_corp_response(&reply.body)
        }
        .await;
        match result {
            Ok(Some(corp)) => {
                profile["qidian_enterprise_name"] = corp["name"].clone();
                profile["qidian_corp_info"] = corp;
            }
            Ok(None) => {
                profile["qidian_corp_status"] = "not-returned".into();
            }
            Err(error) => {
                profile["qidian_corp_status"] = "unavailable".into();
                profile["qidian_corp_error"] = error.code.into();
            }
        }
    }
    Ok(profile)
}

#[derive(Default)]
struct Waiting {
    readers: Vec<Reply>,
    invalidated: bool,
    recheck_sender: bool,
}

/// 读取缓存和交付网络结果前都要处理变更，避免把撤权前发起的查询写回缓存。
pub(crate) async fn serve(
    channel: Channel<'_>,
    mut queries: mpsc::Receiver<Query>,
    mut changed_groups: mpsc::Receiver<u32>,
) {
    let mut cache = cache::Cache::default();
    let mut waiters = HashMap::<Kind, Waiting>::new();
    let ranges = OnceCell::new();
    let mut pending = FuturesUnordered::new();
    let mut epoch = channel
        .cache_epoch
        .load(std::sync::atomic::Ordering::SeqCst);
    let mut apply_changes = |cache: &mut cache::Cache, waiters: &mut HashMap<Kind, Waiting>| {
        let current = channel
            .cache_epoch
            .load(std::sync::atomic::Ordering::SeqCst);
        if current != epoch {
            epoch = current;
            cache.clear();
            for pending in waiters.values_mut() {
                pending.invalidated = true;
            }
        }
        while let Ok(group) = changed_groups.try_recv() {
            for kind in [Kind::Members(group), Kind::GroupDetail(group), Kind::Groups] {
                cache.remove(&kind);
                if let Some(pending) = waiters.get_mut(&kind) {
                    pending.invalidated = true;
                }
            }
        }
    };
    let fetch = |kind, deadline| {
        let channel = &channel;
        let ranges = &ranges;
        let operation = async move {
            let result = load(channel, kind, ranges).await;
            // 分页时成员变化可能造成重复行。只对临时错误从第一页重读一次。
            if matches!(kind, Kind::Members(_))
                && result.as_ref().is_err_and(|e| {
                    matches!(
                        e.code,
                        "REQUEST_TIMEOUT" | "SSO_QUEUE_FULL" | "ROSTER_DUPLICATE_ID"
                    )
                })
            {
                tokio::time::sleep(Duration::from_millis(200)).await;
                return load(channel, kind, ranges).await;
            }
            result
        };
        async move {
            let result = tokio::time::timeout_at(deadline, operation)
                .await
                .unwrap_or(Err(Error {
                    code: "REQUEST_TIMEOUT",
                }));
            (kind, deadline, result)
        }
    };
    loop {
        let expiry = cache.deadline();
        tokio::select! {
            _ = async {
                match expiry {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending::<()>().await,
                }
            } => cache.expire(Instant::now()),
            next = queries.recv() => {
                let Some(query) = next else { return };
                apply_changes(&mut cache, &mut waiters);
                if query.reply.is_closed() { continue }
                let now = Instant::now();
                let rechecked = query.recheck_sender && cache.recently_rechecked(&query.kind, now);
                if query.cache_only {
                    let snapshot = cache.get(&query.kind, now)
                        .filter(|s| query.lookup.is_none_or(|id| s.contains(id)));
                    let _ = query.reply.send(match snapshot {
                        Some(snapshot) => Ok(snapshot.clone()),
                        None => Err(Error { code: "ROSTER_CACHE_MISS" }),
                    });
                } else if let Some(waiting) = waiters.get_mut(&query.kind) {
                    let readers = &mut waiting.readers;
                    readers.retain(|r| !r.is_closed());
                    if readers.len() < 64 {
                        waiting.recheck_sender |= query.recheck_sender;
                        readers.push(query.reply);
                    } else {
                        let _ = query.reply.send(Err(Error { code: "ROSTER_BUSY" }));
                    }
                } else if !query.refresh && let Some(snapshot) = cache.get(&query.kind, now)
                    && (rechecked || query.lookup.is_none_or(|id| snapshot.contains(id))) {
                    let _ = query.reply.send(Ok(snapshot.clone()));
                } else if waiters.len() < 4 {
                    waiters.insert(query.kind, Waiting {
                        readers: vec![query.reply],
                        recheck_sender: query.recheck_sender,
                        ..Waiting::default()
                    });
                    let seconds = if query.kind == Kind::FriendsProfiles { 240 } else { 18 };
                    pending.push(fetch(query.kind, Instant::now() + Duration::from_secs(seconds)));
                } else {
                    let _ = query.reply.send(Err(Error { code: "ROSTER_BUSY" }));
                }
            }
            Some((kind, deadline, result)) = pending.next(), if !pending.is_empty() => {
                apply_changes(&mut cache, &mut waiters);
                let mut waiting = waiters.remove(&kind).expect("查询必须有对应的等待队列");
                if waiting.invalidated && Instant::now() < deadline {
                    waiting.invalidated = false;
                    waiters.insert(kind, waiting);
                    pending.push(fetch(kind, deadline));
                    continue;
                }
                let result = result.and_then(|snapshot| {
                    check(!waiting.invalidated, "REQUEST_TIMEOUT")?;
                    let snapshot = Arc::new(snapshot);
                    cache.insert(kind, (Instant::now(), snapshot.clone()));
                    Ok(snapshot)
                });
                if waiting.recheck_sender {
                    cache.mark_rechecked(&kind, Instant::now());
                }
                for reader in waiting.readers {
                    let _ = reader.send(result.clone());
                }
            }
        }
    }
}
