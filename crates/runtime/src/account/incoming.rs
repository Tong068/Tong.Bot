use super::*;
use crate::{
    core::message::Message,
    roster::{Kind, Snapshot},
};
#[cfg(test)]
use std::path::Path;

impl Account {
    /// Private pushes may omit the nickname and group pushes only carry the
    /// displayed card. Resolve both before storing or publishing so logs, the
    /// console and OneBot all see the same sender.
    pub(super) async fn resolve_message_sender(
        &self,
        mut message: Message,
        owner: &str,
    ) -> Message {
        if message.kind == "group" {
            self.resolve_group_sender(&mut message).await;
        } else {
            self.resolve_private_sender(&mut message, owner).await;
        }
        message
    }

    /// Resolve a real membership role, including the first message after login,
    /// expiry or invalidation. The roster worker coalesces concurrent readers;
    /// its 18-second network budget fits inside this overall 20-second wait.
    pub async fn member_roster(&self, group: u32, user: u32) -> Result<Arc<Snapshot>> {
        timeout(Duration::from_secs(20), async {
            let mut recheck = false;
            loop {
                let result = self
                    .query_roster(
                        Kind::Members(group),
                        !self.roster_cache(),
                        recheck.then_some(user),
                        recheck,
                    )
                    .await;
                let snapshot = match result {
                    Err(error) if matches!(error.code, "ROSTER_BUSY" | "ROSTER_CHANGED") => {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                    result => result?,
                };
                let Snapshot::Members { members, .. } = snapshot.as_ref() else {
                    return Err(Error {
                        code: "ROSTER_MEMBER_INVALID",
                    });
                };
                if members.iter().any(|m| m.user_id == user) {
                    return Ok(snapshot);
                }
                // 发言可能先于入群通知或名单同步到达。只在缺人时补查一次，
                // 不对明确的普通成员重试，也不沿用历史管理员权限。
                check(!recheck, "MEMBER_NOT_IN_ROSTER")?;
                drop(snapshot);
                recheck = true;
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        })
        .await
        .map_err(|_| Error {
            code: "REQUEST_TIMEOUT",
        })?
    }

    /// QQ group pushes carry the displayed card, not the membership role.
    /// Cache misses perform a bounded real lookup before storage/publication.
    /// This future is polled alongside ACKs, heartbeats and control pushes.
    /// A failed lookup never invents a role or reuses an invalidated snapshot.
    async fn resolve_group_sender(&self, message: &mut Message) {
        let parse = |value: Option<&str>| value.and_then(|value| value.parse::<u32>().ok());
        let group = parse(message.group_uin.as_deref());
        let sender = parse(message.sender_uin.as_deref());
        let (Some(group), Some(sender)) = (group, sender) else {
            return;
        };
        let snapshot = match self.member_roster(group, sender).await {
            Ok(snapshot) => snapshot,
            Err(error) => {
                tracing::warn!(
                    operation = "group-sender",
                    group_id = group,
                    user_id = sender,
                    code = error.code,
                    "群消息发送者权限补全失败，保留消息但不猜测角色"
                );
                return;
            }
        };
        let Snapshot::Members { members, .. } = snapshot.as_ref() else {
            return;
        };
        let Some(member) = members.iter().find(|member| member.user_id == sender) else {
            return;
        };
        message.sender_role = Some(member.role);
        if !member.nickname.is_empty() {
            message.sender_nickname = Some(member.nickname.clone());
        }
        if message.sender_name.as_deref().is_none_or(str::is_empty) && !member.card.is_empty() {
            message.sender_name = Some(member.card.clone());
        }
    }

    async fn resolve_private_sender(&self, message: &mut Message, owner: &str) {
        if message
            .sender_name
            .as_deref()
            .is_some_and(|name| !name.is_empty())
        {
            return;
        }
        let Some(sender) = message.sender_uin.as_deref() else {
            return;
        };
        if sender == owner
            && let Some(name) = self.status.lock().unwrap().login_nickname.clone()
            && !name.is_empty()
        {
            message.sender_name = Some(name);
            return;
        }
        let Ok(uin) = sender.parse::<u32>() else {
            return;
        };
        // Reuse the connection's profile cache and coalesced requests. A slow
        // or unavailable profile must not prevent delivery of the message.
        if let Ok(Ok(snapshot)) = timeout(
            Duration::from_secs(2),
            self.roster(Kind::Profile(uin), false, Some(uin)),
        )
        .await
            && let Snapshot::Detail(profile) = snapshot.as_ref()
            && profile["user_id"].as_u64() == Some(u64::from(uin))
            && let Some(name) = profile["nickname"].as_str().filter(|name| !name.is_empty())
        {
            message.sender_name = Some(name.to_owned());
        }
    }

    /// History indexing retains ownership until the blocking commit finishes,
    /// including when the HTTP caller cancels its request.
    pub async fn index_history(&self, message: Message) -> Result<serde_json::Value> {
        let store = self.storage_owner.lock().unwrap().clone().ok_or(Error {
            code: "ONLINE_STATE",
        })?;
        let owner = self.expected_uin.read().unwrap().clone().ok_or(Error {
            code: "SESSION_OWNER_MISMATCH",
        })?;
        // A remotely read message becomes the same OneBot event as a live push,
        // including the group sender identity resolved from the member roster.
        let message = self.resolve_message_sender(message, &owner).await;
        crate::messages::run(self.root.clone(), move |root| {
            let _store = store;
            crate::messages::history_message(root, &owner, &message)
        })
        .await
    }

    #[cfg(test)]
    pub(super) async fn receive_message(
        &self,
        root: &Path,
        owner: &str,
        generation: u64,
        message: Message,
        seen: &mut RecentIds,
    ) {
        let copy = message.clone();
        let owner_copy = owner.to_owned();
        let stored = crate::messages::run(root.to_owned(), move |root| {
            crate::messages::receive(root, &owner_copy, &copy)
        })
        .await;
        self.publish_received(owner, generation, &message, stored, seen)
            .await;
    }
    pub(super) async fn publish_received(
        &self,
        owner: &str,
        generation: u64,
        message: &Message,
        stored: Result<Option<serde_json::Value>>,
        seen: &mut RecentIds,
    ) {
        let now = Instant::now();
        seen.expire(now);
        if seen.contains(&message.event_id, now) {
            return;
        }
        match stored {
            Ok(Some(event)) => {
                seen.insert(&message.event_id, now);
                self.status.lock().unwrap().received_this_generation = true;
                self.owner_pushes
                    .send_lazy(|| (generation, OwnerPush::Message(event.clone())));
                self.events.publish_onebot(owner, event);
            }
            Ok(None) => {
                seen.insert(&message.event_id, now);
                return;
            }
            Err(error) => self.events.publish(
                "message-status",
                json!({"state":"onebot-message-unavailable","code":error.code}),
            ),
        }
        self.status.lock().unwrap().received_messages += 1;
        let mut event = json!(message);
        event["uin"] = json!(owner);
        event["logSummary"] = if self.log_messages {
            json!(message.log_summary())
        } else {
            serde_json::Value::Null
        };
        event["logContent"] = if self.log_messages {
            json!(message.log_content())
        } else {
            serde_json::Value::Null
        };
        if !self.log_messages {
            event["text"] = serde_json::Value::Null;
            event.as_object_mut().unwrap().remove("segments");
        }
        event["logLine"] = if self.log_messages {
            json!(message.log_line())
        } else {
            serde_json::Value::Null
        };
        self.events.publish("message", event);
    }
}
