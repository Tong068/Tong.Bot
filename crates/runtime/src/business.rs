use crate::{
    account::{Session, Status},
    core::{self, codec, security as crypto, sso},
    remote::Context,
    transport::{Connection, Delivery, RequestError},
};
use std::{sync::Arc, time::Duration};
use tokio::sync::{Mutex, oneshot};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
pub type Outcome = Result<core::message::SendResult, RequestError>;
pub struct Job {
    pub parent_request_id: String,
    pub target: core::message::Target,
    pub segments: Vec<core::message::OutgoingSegment>,
    pub request_id: String,
    pub reply: oneshot::Sender<Outcome>,
    pub cancel: CancellationToken,
}
/// Shared per-connection metadata. Completion of a slow security request cannot
/// overwrite the session/policy from a newer response received by a heartbeat.
pub struct Metadata {
    mac: bool,
    sid: Vec<u8>,
    mode: u8,
    sid_order: u64,
    policy_order: u64,
}
impl Metadata {
    pub fn new(mode: u8) -> Self {
        Self {
            mac: false,
            sid: vec![],
            mode,
            sid_order: 0,
            policy_order: 0,
        }
    }
    pub fn new_profile(mode: u8, profile: core::profile::Profile) -> Self {
        let mut metadata = Self::new(mode);
        metadata.mac = profile == core::profile::Profile::Mac;
        metadata
    }
    pub fn snapshot(&self) -> (Vec<u8>, u8) {
        (self.sid.clone(), self.mode)
    }
    pub fn observe(&mut self, response: &sso::Response, session: bool) -> core::Result<()> {
        // The caller must establish the D2/account binding before applying this.
        if !self.mac && response.received_order > self.policy_order {
            if let Err(e) = sso::observe_policy(&mut self.mode, &response.reserve) {
                self.mode = u8::MAX;
                self.policy_order = response.received_order;
                return Err(e);
            }
            // An absent policy does not erase an earlier explicit policy update.
            if core::codec::scalar(&core::codec::decode(&response.reserve, 1000)?, 25)?.is_some() {
                self.policy_order = response.received_order;
            }
        }
        if session && response.received_order > self.sid_order {
            self.sid = response.session_id.clone();
            self.sid_order = response.received_order;
        }
        Ok(())
    }
}
pub struct Channel<'a> {
    pub cache_epoch: Arc<std::sync::atomic::AtomicU64>,
    pub signer: Arc<Mutex<Option<Context>>>,
    pub conn: &'a Connection,
    pub session: &'a Session,
    pub key: &'a [u8; 16],
    pub d2: &'a [u8],
    pub tgt: &'a [u8],
    pub uid: &'a str,
    pub metadata: Arc<std::sync::Mutex<Metadata>>,
    pub started: u64,
    pub family: u8,

    pub status: Arc<std::sync::Mutex<Status>>,
    pub stop: &'a CancellationToken,
    pub endpoint: Option<&'a crate::remote::Endpoint>,
    pub device: &'a crate::device::Device,
}
fn failure(e: core::Error) -> RequestError {
    RequestError {
        code: e.code,
        delivery: Delivery::NotSent,
    }
}
impl Channel<'_> {
    /// Called only after the first authenticated D2 heartbeat. Readiness is
    /// established by real security completion and an ordinary signature.
    pub(crate) async fn verify_signing_ready(&self) -> Result<(), RequestError> {
        let started = Instant::now();
        let mut guard = self.signer.lock().await;
        let owner = guard.as_mut().ok_or(failure(core::Error {
            code: "CONTEXT_CLOSED",
        }))?;
        let mut tasks = 0u32;
        let mut reports = 0u32;
        let disconnected = self.conn.cancelled();
        // Respect SDK polling/throttle decisions. A successful response may
        // require a later security task rather than immediately yield a token.
        let ready = async {
            while !owner.token_ready() {
                if owner.task_ready() {
                    match self.pump_counted(owner, self.stop).await? {
                        Some(crate::remote::TaskKind::Security) => tasks += 1,
                        Some(crate::remote::TaskKind::Report) => reports += 1,
                        None => {}
                    }
                }
                if !owner.token_ready() {
                    tokio::select! {
                        _ = self.stop.cancelled() => return Err(failure(core::Error { code: "ABORTED" })),
                        _ = disconnected.cancelled() => return Err(failure(core::Error { code: "CONNECTION_CLOSED" })),
                        _ = tokio::time::sleep(Duration::from_millis(100)) => {},
                    }
                }
            }
            Ok(())
        };
        tokio::time::timeout(Duration::from_secs(75), ready)
            .await
            .map_err(|_| {
                failure(core::Error {
                    code: "SIGNING_READY_TIMEOUT",
                })
            })??;
        core::check(
            owner.token_ready(),
            "SECURITY_AUTHENTICATED_TOKEN_UNAVAILABLE",
        )
        .map_err(failure)?;
        // No message is transmitted. Exercise the same ordinary signing path
        // used by business requests before exposing online presence.
        let seq = self.conn.sequence()?;
        crate::remote::cancellable(
            self.stop,
            owner.sign(sso::SEND, &codec::uint(1, 1), seq, "recovery-readiness"),
        )
        .await
        .map_err(failure)?;
        self.status.lock().unwrap().token_ready = true;
        tracing::debug!(
            operation = "login-timing",
            profile = self.session.profile,
            phase = "saved_signing_ready",
            elapsed_ms = started.elapsed().as_millis() as u64,
            security_requests = tasks,
            report_requests = reports,
            signature_requests = 1,
            code = "OK"
        );
        Ok(())
    }
    async fn authenticated(&self) -> core::Result<()> {
        let s = self.status.lock().unwrap();
        core::check(
            s.registered
                && s.running
                && s.generation == self.conn.generation()
                && s.verified_at.is_some_and(|t| {
                    core::clock_micros().is_ok_and(|now| {
                        now / 1000 - t.min(now / 1000) <= (s.heartbeat_interval_seconds + 15) * 1000
                    })
                })
                && !self.conn.cancelled().is_cancelled(),
            "ONLINE_STATE",
        )
    }
    async fn request_at(
        &self,
        seq: u32,
        command: &str,
        body: &[u8],
        signature: Option<&core::signing::Signature>,
        cancel: &CancellationToken,
    ) -> Result<sso::Response, RequestError> {
        self.request_tracked(seq, command, body, signature, cancel, None)
            .await
    }
    #[allow(clippy::too_many_arguments)]
    async fn request_tracked(
        &self,
        seq: u32,
        command: &str,
        body: &[u8],
        signature: Option<&core::signing::Signature>,
        cancel: &CancellationToken,
        task: Option<(&mut Context, &crate::remote::Packet)>,
    ) -> Result<sso::Response, RequestError> {
        self.authenticated().await.map_err(failure)?;
        let is_task = task.is_some();
        let reserve = sso::reserve_for(
            core::profile::Profile::parse(&self.session.profile).map_err(failure)?,
            &self.session.device_id,
            self.started,
            Some(self.uid),
            true,
        )
        .map_err(failure)?;
        let (sid, mode) = self.metadata.lock().unwrap().snapshot();
        let wire = sso::encode_authenticated(
            &sso::Request {
                command,
                sequence: seq,
                body,
                app_id: self.session.sso_app_id,
                device: &self.session.device_id,
                reserve: &reserve,
                family: self.family,
            },
            &sso::Tickets {
                uin: &self.session.uin,
                key: self.key,
                d2: self.d2,
                tgt: self.tgt,
                session_id: &sid,
            },
            mode,
            signature,
        )
        .map_err(failure)?;
        let r = match task {
            Some((owner, packet)) => {
                owner
                    .exchange_signed(
                        self.conn,
                        Some(packet),
                        seq,
                        command,
                        wire,
                        Duration::from_secs(15),
                        cancel,
                    )
                    .await?
            }
            None => {
                self.conn
                    .exchange(seq, command, wire, Duration::from_secs(15), cancel)
                    .await?
            }
        };
        let unknown = |e: core::Error| RequestError {
            code: e.code,
            delivery: Delivery::Unknown,
        };
        core::check(
            r.uin == self.session.uin
                && r.sequence == seq
                && r.command == command
                && r.protocol == 12,
            "SSO_AUTHENTICATION_MISMATCH",
        )
        .map_err(unknown)?;
        if r.encryption == 1 {
            self.metadata
                .lock()
                .unwrap()
                .observe(&r, true)
                .map_err(unknown)?;
        } else {
            core::check(
                r.encryption == 2
                    && (command == crypto::ESTABLISH
                        || command == crypto::ACCESS
                        || (self.session.profile == core::profile::Profile::Mac.id()
                            && crypto::mac_channel_command(command))
                        || (command == crypto::REPORT
                            && (r.body.is_empty()
                                || r.return_code != 0
                                || (is_task
                                    && self.session.profile == core::profile::Profile::Mac.id())))),
                "SSO_AUTHENTICATION_MISMATCH",
            )
            .map_err(unknown)?;
        }
        if !is_task
            && (r.return_code != 0 || !r.error_message.is_empty() || !r.error_trailer.is_empty())
        {
            return Err(RequestError {
                code: "SSO_REJECTED",
                delivery: Delivery::ServerRejected,
            });
        }
        Ok(r)
    }
    async fn pump_once(
        &self,
        owner: &mut Context,
        cancel: &CancellationToken,
    ) -> Result<(), RequestError> {
        self.pump_counted(owner, cancel).await.map(|_| ())
    }
    async fn pump_counted(
        &self,
        owner: &mut Context,
        cancel: &CancellationToken,
    ) -> Result<Option<crate::remote::TaskKind>, RequestError> {
        if !owner.task_ready() {
            return Ok(None);
        }
        let seq = self.conn.sequence()?;
        let Some(p) = crate::remote::cancellable(cancel, owner.next(seq))
            .await
            .map_err(failure)?
        else {
            return Ok(None); // Idle is not authentication evidence.
        };
        let result = async {
            let response = self
                .request_tracked(
                    seq,
                    &p.command,
                    &p.body,
                    Some(&p.signature),
                    cancel,
                    Some((owner, &p)),
                )
                .await?;
            owner.submit(&p, &response).await.map_err(failure)
        }
        .await;
        if result.is_err() {
            // Includes encoding/authentication failures and cancellation before the first write.
            if let Err(e) = owner.unresolved().await {
                owner.fail();
                return Err(failure(e));
            }
            if p.kind == crate::remote::TaskKind::Security {
                owner.fail();
            }
        }
        result.map(|_| Some(p.kind))
    }
    async fn prepare(
        &self,
        owner: &mut Option<Context>,
        cancel: &CancellationToken,
        _id: &str,
    ) -> Result<(), RequestError> {
        let owner = owner.as_mut().ok_or(failure(core::Error {
            code: "TONG_SIGN_FRESH_QR_REQUIRED",
        }))?;
        self.pump_once(owner, cancel)
            .await
            .map_err(|e| RequestError {
                code: e.code,
                delivery: Delivery::NotSent,
            })
    }
    /// The only ordinary SSO dispatch path. Sequence allocation precedes signing,
    /// and a request is written at most once, with no retry across generations.
    pub async fn dispatch(
        &self,
        command: &str,
        body: &[u8],
        cancel: &CancellationToken,
        id: &str,
    ) -> Result<sso::Response, RequestError> {
        sso::ordinary_command(command).map_err(failure)?;
        self.dispatch_inner(command, body, cancel, id).await
    }
    async fn dispatch_inner(
        &self,
        command: &str,
        body: &[u8],
        cancel: &CancellationToken,
        id: &str,
    ) -> Result<sso::Response, RequestError> {
        use tracing::Instrument;
        crate::logging::REQUEST_ID.scope(id.to_owned(), self.dispatch_unscoped(command, body, cancel, id)
            .instrument(tracing::info_span!("protocol_request", request_id = id, uin = %self.session.uin, command))).await
    }
    async fn dispatch_unscoped(
        &self,
        command: &str,
        body: &[u8],
        cancel: &CancellationToken,
        id: &str,
    ) -> Result<sso::Response, RequestError> {
        let started = Instant::now();
        core::check(body.len() <= 1024 * 1024, "SSO_BODY_LIMIT").map_err(failure)?;
        core::check(!cancel.is_cancelled(), "ABORTED").map_err(failure)?;
        self.authenticated().await.map_err(failure)?;
        let mode = self.metadata.lock().unwrap().snapshot().1;
        let needs = {
            let owner = self.signer.lock().await;
            match owner.as_ref() {
                Some(o) => o.needs_signature(mode, command),
                None => core::profile::Profile::parse(&self.session.profile)
                    .and_then(|p| p.needs_signature(mode, command)),
            }
            .map_err(failure)?
        };
        let (seq, sig) = if needs {
            let mut owner = tokio::select! {biased; _=cancel.cancelled()=>return Err(failure(core::Error {code:"ABORTED"})), o=self.signer.lock()=>o};
            self.prepare(&mut owner, cancel, id).await?;
            if self.session.profile == core::profile::Profile::Mac.id() {
                for _ in 0..3 {
                    let o = owner.as_mut().unwrap();
                    if o.token_ready() || !o.task_ready() {
                        break;
                    }
                    self.pump_once(o, cancel).await?;
                }
            }
            let seq = self.conn.sequence()?;
            let sig = crate::remote::cancellable(
                cancel,
                owner.as_mut().unwrap().sign(command, body, seq, id),
            )
            .await
            .map_err(failure)?;
            (seq, Some(sig))
        } else {
            (self.conn.sequence()?, None)
        };
        let result = self
            .request_at(seq, command, body, sig.as_ref(), cancel)
            .await;
        tracing::debug!(
            operation = "protocol-request",
            request_id = id,
            command,
            sequence = seq,
            duration_ms = started.elapsed().as_millis() as u64,
            code = result.as_ref().err().map_or("OK", |e| e.code),
            "协议请求完成"
        );
        result
    }
    pub(crate) async fn read_roster(
        &self,
        command: &'static str,
        body: Vec<u8>,
    ) -> core::Result<sso::Response> {
        self.dispatch(command, &body, self.stop, &uuid::Uuid::new_v4().to_string())
            .await
            .map_err(|e| core::Error { code: e.code })
    }
    pub async fn execute(&self, job: Option<&Job>) -> Outcome {
        if let Some(job) = job {
            let nonzero = || -> core::Result<u32> {
                loop {
                    let v = u32::from_le_bytes(core::random()?);
                    if v != 0 {
                        return Ok(v);
                    }
                }
            };
            let client_sequence = nonzero().map_err(failure)?;
            let random = nonzero().map_err(failure)?;
            let body =
                core::message::encode_message(&job.target, &job.segments, client_sequence, random)
                    .map_err(failure)?;
            let r = self
                .dispatch(sso::SEND, &body, &job.cancel, &job.request_id)
                .await?;
            let mut result = core::message::send_result_for(
                &r,
                &self.session.uin,
                r.sequence,
                !matches!(job.target, core::message::Target::Group { .. }),
            )
            .map_err(|e| RequestError {
                code: e.code,
                delivery: Delivery::Unknown,
            })?;
            result.client_sequence = Some(client_sequence);
            result.random = Some(random);
            Ok(result)
        } else {
            let mut owner = self.signer.lock().await;
            let owner = owner.as_mut().ok_or(failure(core::Error {
                code: "REPORT_NOT_DUE",
            }))?;
            self.pump_once(owner, self.stop).await?;
            Ok(core::message::SendResult {
                delivery: "unknown",
                reason: "sign-task-pump",
                business_code: None,
                message_sequence: None,
                time_seconds: None,
                client_sequence: None,
                random: None,
            })
        }
    }
}
pub type Completion = (Option<oneshot::Sender<Outcome>>, Outcome);
pub async fn work(channel: Channel<'_>, job: Option<Job>) -> Completion {
    use tracing::Instrument;
    let request_id = job.as_ref().map(|j| j.request_id.as_str()).unwrap_or("");
    let parent = job
        .as_ref()
        .map(|j| j.parent_request_id.clone())
        .unwrap_or_default();
    let result = crate::logging::PARENT_REQUEST_ID
        .scope(
            parent,
            channel.execute(job.as_ref()).instrument(
                tracing::info_span!("message_send", request_id, uin = %channel.session.uin),
            ),
        )
        .await;
    (job.map(|j| j.reply), result)
}
pub struct RawJob {
    pub request_id: String,
    pub command: String,
    pub body: Vec<u8>,
    pub cancel: CancellationToken,
    pub reply: oneshot::Sender<Result<sso::Response, RequestError>>,
    pub(crate) owner_sync: bool,
}
/// These read-only requests cannot change a roster. In particular, the
/// supplemental member-card query must not invalidate the NT member list
/// that get_group_member_info has just populated. Unknown/write commands
/// remain conservative, including errors with an uncertain remote outcome.
fn invalidates_roster(command: &str) -> bool {
    !matches!(
        command,
        core::contacts::MEMBER_CARD
            | core::contacts::MEMBERS
            | core::contacts::GROUP_DETAIL
            | core::contacts::JOINED_GROUPS
            | core::contacts::PROFILE
            | core::contacts::FRIENDS
            | core::contacts::ROBOT_RANGES
            | core::contacts::QIDIAN_CORP
            | core::history::GROUP
            | core::history::PRIVATE
            | core::history::ROAM
    )
}

pub(crate) async fn serve(channel: Channel<'_>, mut jobs: tokio::sync::mpsc::Receiver<RawJob>) {
    use futures_util::{StreamExt, stream::FuturesUnordered};
    let mut pending = FuturesUnordered::new();
    loop {
        tokio::select! {
            Some(job)=jobs.recv(), if pending.len()<16 => {
                let c=&channel;
                pending.push(async move {
                    let id=job.request_id;
                    let result=if job.owner_sync && job.command==sso::sync::REQUEST {
                        c.dispatch_inner(&job.command,&job.body,&job.cancel,&id).await
                    } else {c.dispatch(&job.command, &job.body, &job.cancel, &id).await};
                    if invalidates_roster(&job.command) {
                        c.cache_epoch.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                    let _=job.reply.send(result);
                });
            }
            Some(())=pending.next(), if !pending.is_empty()=>{},
            _=channel.stop.cancelled()=>return,
            else=>return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_only_member_and_history_requests_do_not_invalidate_rosters() {
        for command in [
            core::contacts::MEMBER_CARD,
            core::contacts::MEMBERS,
            core::contacts::PROFILE,
            core::contacts::GROUP_DETAIL,
            core::history::GROUP,
            core::history::PRIVATE,
            core::history::ROAM,
        ] {
            assert!(!invalidates_roster(command), "{command}");
        }
        for command in [
            "OidbSvcTrpcTcp.0x1096_1",
            "OidbSvcTrpcTcp.0x89a_0",
            "unknown.write",
        ] {
            assert!(invalidates_roster(command), "{command}");
        }
    }

    fn response(order: u64, mode: Option<u64>) -> sso::Response {
        sso::Response {
            received_order: order,
            protocol: 12,
            encryption: 1,
            packet_type: 0,
            sequence: 1,
            command: sso::D2_HEARTBEAT.into(),
            return_code: 0,
            uin: "12345678".into(),
            error_message: vec![],
            session_id: vec![order as u8],
            reserve: mode.map_or_else(Vec::new, |m| core::codec::uint(25, m)),
            body: vec![],
            error_trailer: vec![],
        }
    }
    #[test]
    fn delayed_completion_cannot_erase_newer_metadata() {
        let mut m = Metadata::new(2);
        m.observe(&response(10, Some(1)), true).unwrap();
        m.observe(&response(5, Some(0)), true).unwrap();
        assert_eq!(m.snapshot(), (vec![10], 1));
        m.observe(&response(12, None), true).unwrap();
        m.observe(&response(11, Some(2)), true).unwrap();
        assert_eq!(m.snapshot(), (vec![12], 2));
        m.observe(&response(15, Some(0)), false).unwrap();
        assert_eq!(m.snapshot(), (vec![12], 0));
    }
    #[test]
    fn invalid_policy_blocks_new_commands_until_a_later_authenticated_update() {
        let mut m = Metadata::new(2);
        assert!(m.observe(&response(12, Some(3)), true).is_err());
        m.observe(&response(11, Some(2)), true).unwrap();
        m.observe(&response(13, None), true).unwrap();
        assert_ne!(m.snapshot().1, 2);
        m.observe(&response(14, Some(2)), true).unwrap();
        assert_eq!(m.snapshot().1, 2);
    }
}
