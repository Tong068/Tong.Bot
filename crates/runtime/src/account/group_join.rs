//! 入群成员只带 UID 时，在当前连接内补查 QQ 号，不在收包分支等待业务请求。
use super::{Account, Store};
use crate::{
    core::{Error, Result, contacts, message::Notification},
    messages,
};
use futures_util::{
    FutureExt, StreamExt,
    future::{AbortHandle, Abortable, BoxFuture, abortable},
    stream::FuturesUnordered,
};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::{sync::Semaphore, time::timeout};

const MAX_PENDING: usize = 64;
const MAX_QUERIES: usize = 4;
const QUEUE_TIMEOUT: Duration = Duration::from_secs(12);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);

struct Batch {
    notices: Vec<Notification>,
    cancel: AbortHandle,
}

type Lookup<'a> = Abortable<BoxFuture<'a, (String, Result<()>)>>;

pub(super) struct Pending<'a> {
    account: &'a Account,
    store: &'a Store,
    owner: &'a str,
    own_uid: &'a str,
    waiting: HashMap<String, Batch>,
    lookups: FuturesUnordered<Lookup<'a>>,
    slots: Arc<Semaphore>,
}

impl<'a> Pending<'a> {
    pub(super) fn new(
        account: &'a Account,
        store: &'a Store,
        owner: &'a str,
        own_uid: &'a str,
    ) -> Self {
        Self {
            account,
            store,
            owner,
            own_uid,
            waiting: HashMap::new(),
            lookups: FuturesUnordered::new(),
            slots: Arc::new(Semaphore::new(MAX_QUERIES)),
        }
    }

    pub(super) fn len(&self) -> usize {
        // 每个查询占一格（包括刚取消、尚未回收的查询），跨群通知另计。
        let extra = self.waiting.values().map(|batch| batch.notices.len() - 1);
        self.lookups.len() + extra.sum::<usize>()
    }

    pub(super) fn handle(&mut self, n: Notification) -> Result<Option<Value>> {
        if n.kind == "group_decrease"
            && let Some(batch) = self.waiting.get_mut(&n.member)
        {
            batch.notices.retain(|join| join.group != n.group);
            if batch.notices.is_empty() {
                batch.cancel.abort();
                self.waiting.remove(&n.member);
            }
        }
        if n.kind != "group_increase" || n.member == self.own_uid {
            return messages::notify(&self.store.root, self.owner, self.own_uid, n);
        }
        if let Some(batch) = self.waiting.get(&n.member) {
            if batch.notices.iter().any(|join| join.identity == n.identity) {
                return Ok(None);
            }
        } else if messages::uin_for(&self.store.root, &n.member)?.is_some() {
            return messages::notify(&self.store.root, self.owner, self.own_uid, n);
        }

        // 补查单独限流，突发入群不能堵住后续收包、退群通知和 ACK。
        if self.len() >= MAX_PENDING {
            return Err(Error {
                code: "GROUP_JOIN_QUEUE_FULL",
            });
        }
        if let Some(batch) = self.waiting.get_mut(&n.member) {
            batch.notices.push(n);
            return Ok(None);
        }
        let uid = n.member.clone();
        let (account, store, slots) = (self.account, self.store, self.slots.clone());
        let (lookup, cancel) = abortable(
            async move {
                let result = resolve(account, store, &slots, &uid).await;
                (uid, result)
            }
            .boxed(),
        );
        self.waiting.insert(
            n.member.clone(),
            Batch {
                notices: vec![n],
                cancel,
            },
        );
        self.lookups.push(lookup);
        Ok(None)
    }

    pub(super) async fn finish_next(&mut self) -> Option<()> {
        let Ok((uid, resolved)) = self.lookups.next().await? else {
            // 取消后可能已有同一 UID 的新入群，不能移除新批次。
            return Some(());
        };
        let batch = self.waiting.remove(&uid)?;
        for n in batch.notices {
            // 仅身份确认后，才通过原通知路径做持久化去重并发布。
            let event = resolved
                .clone()
                .and_then(|()| messages::notify(&self.store.root, self.owner, self.own_uid, n));
            match event {
                Ok(Some(event)) => self.account.events.publish_onebot(self.owner, event),
                Ok(None) => {}
                Err(error) => self.account.events.publish(
                    "message-status",
                    json!({"state":"message-unsupported","messageType":33,"code":error.code}),
                ),
            }
        }
        Some(())
    }
}

async fn query(account: &Account, uid: &str) -> Result<u32> {
    let body = contacts::profile_request_uid(uid)?;
    let request = account.request(contacts::PROFILE.into(), body);
    let reply = timeout(REQUEST_TIMEOUT, request)
        .await
        .map_err(|_| Error {
            code: "REQUEST_TIMEOUT",
        })?
        .map_err(|e| Error { code: e.code })?;
    // 协议层同时校验回显的 UID 和非零 QQ 号，不能用操作人代替成员。
    let profile = contacts::profile_response_uid(&reply.body, uid)?;
    profile["user_id"]
        .as_u64()
        .and_then(|id| u32::try_from(id).ok())
        .ok_or(Error {
            code: "PROFILE_UIN_MISSING",
        })
}

fn retryable(code: &str) -> bool {
    matches!(
        code,
        "REQUEST_TIMEOUT"
            | "SSO_QUEUE_FULL"
            | "PROFILE_UIN_MISSING"
            | "CONTACT_BODY_MISSING"
            | "OIDB_BODY_MISSING"
    )
}

async fn resolve(account: &Account, store: &Store, slots: &Semaphore, uid: &str) -> Result<()> {
    let mut backoff = [250, 1000].into_iter();
    loop {
        // 本地排队不消耗请求次数，退避和写缓存也不占并发名额。
        let permit = match slots.try_acquire() {
            Ok(permit) => permit,
            Err(_) => {
                let queued = timeout(QUEUE_TIMEOUT, slots.acquire()).await;
                if messages::uin_for(&store.root, uid)?.is_some() {
                    return Ok(());
                }
                queued
                    .map_err(|_| Error {
                        code: "GROUP_JOIN_QUEUE_TIMEOUT",
                    })?
                    .expect("补查队列不会主动关闭")
            }
        };
        let result = query(account, uid).await;
        drop(permit);
        let error = match result {
            Ok(uin) => {
                let uid = uid.to_owned();
                let held_store = store.clone();
                return messages::run(store.root.clone(), move |root| {
                    let _store = held_store;
                    messages::remember_identity(root, &uid, uin)
                })
                .await;
            }
            Err(e) if retryable(e.code) => e,
            Err(e) => return Err(e),
        };
        let delay = backoff.next();
        if let Some(ms) = delay {
            tokio::time::sleep(Duration::from_millis(ms)).await;
        }
        // 等待期间可能已从成员发言学到映射，最后一次失败也要复查。
        if messages::uin_for(&store.root, uid)?.is_some() {
            return Ok(());
        }
        if delay.is_none() {
            return Err(error);
        }
    }
}
