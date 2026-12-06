use super::*;
use crate::{
    core::message::Message,
    roster::{Kind, Snapshot},
};
use std::path::Path;

impl Account {
    /// Private pushes may omit the nickname. Resolve it before storing or
    /// publishing so logs, the console and OneBot all see the same sender.
    pub(super) async fn resolve_message_sender(
        &self,
        mut message: Message,
        owner: &str,
    ) -> Message {
        if message.kind != "private"
            || message
                .sender_name
                .as_deref()
                .is_some_and(|name| !name.is_empty())
        {
            return message;
        }
        let Some(sender) = message.sender_uin.as_deref() else {
            return message;
        };
        if sender == owner
            && let Some(name) = self.status.lock().await.login_nickname.clone()
            && !name.is_empty()
        {
            message.sender_name = Some(name);
            return message;
        }
        let Ok(uin) = sender.parse::<u32>() else {
            return message;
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
        message
    }

    pub(super) async fn receive_message(
        &self,
        root: &Path,
        owner: &str,
        generation: u64,
        message: Message,
        seen: &mut VecDeque<(String, Instant)>,
    ) {
        let now = Instant::now();
        while seen
            .front()
            .is_some_and(|(_, at)| now.duration_since(*at) > Duration::from_secs(600))
            || seen.len() >= 4096
        {
            seen.pop_front();
        }
        if seen.iter().any(|(id, _)| id == &message.event_id) {
            return;
        }
        match crate::messages::receive(root, owner, &message) {
            Ok(Some(event)) => {
                seen.push_back((message.event_id.clone(), now));
                self.status.lock().await.received_this_generation = true;
                let _ = self
                    .owner_pushes
                    .send((generation, OwnerPush::Message(event.clone())));
                self.events.publish_onebot(owner, event);
            }
            Ok(None) => {
                seen.push_back((message.event_id.clone(), now));
                return;
            }
            Err(error) => self.events.publish(
                "message-status",
                json!({"state":"onebot-message-unavailable","code":error.code}),
            ),
        }
        if self.log_messages {
            tracing::info!(operation="message",complete_text=message.complete_text,message=%message.log_line(),code="MESSAGE_RECEIVED");
        } else {
            tracing::info!(
                operation = "message",
                complete_text = message.complete_text,
                code = "MESSAGE_RECEIVED"
            );
        }
        self.status.lock().await.received_messages += 1;
        let mut event = json!(message);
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
