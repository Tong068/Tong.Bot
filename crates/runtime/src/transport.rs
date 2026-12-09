use crate::core::{self, Error, sso::Response};
use serde::Serialize;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::{Mutex, Semaphore, mpsc, oneshot},
    task::JoinHandle,
    time::{Instant, timeout},
};
use tokio_util::sync::CancellationToken;
use tracing::Instrument;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Delivery {
    NotSent,
    Unknown,
    ServerAccepted,
    ServerRejected,
}
#[derive(Debug, Clone)]
pub struct RequestError {
    pub code: &'static str,
    pub delivery: Delivery,
}
impl std::fmt::Display for RequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code)
    }
}
impl std::error::Error for RequestError {}
type Reply = std::result::Result<Response, RequestError>;
type Observer = Box<dyn Fn(&Response) + Send + Sync>;
/// Retained by the signing owner even if the exchange future is dropped.
#[derive(Clone, Default)]
pub(crate) struct WriteState {
    started: Arc<AtomicBool>,
    bytes: Arc<AtomicU64>,
    notify: Arc<tokio::sync::Notify>,
}
impl WriteState {
    pub(crate) fn written(&self) -> bool {
        self.bytes.load(Ordering::SeqCst) > 0
    }
    fn record(&self, n: usize) {
        self.bytes.fetch_add(n as u64, Ordering::SeqCst);
        self.notify.notify_waiters();
    }
    pub(crate) async fn wait(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.written() {
                return;
            }
            notified.await;
        }
    }
}
#[derive(Default)]
pub struct Traffic {
    generation: u64,
    stop: CancellationToken,
    last_response: std::sync::Mutex<Option<Instant>>,
    sent: AtomicU64,
    received: AtomicU64,
    sent_bytes: AtomicU64,
    received_bytes: AtomicU64,
}
impl Traffic {
    /// A complete decoded response, not a partial TCP prefix, proves that the
    /// reader is progressing. The owner sends Alive after 10 seconds of idle
    /// time, on a 5 second tick, with a 3 second reply deadline.
    pub fn receive_healthy(&self, generation: u64) -> bool {
        self.generation == generation
            && !self.stop.is_cancelled()
            && self
                .last_response
                .lock()
                .unwrap()
                .is_some_and(|at| at.elapsed() < Duration::from_secs(20))
    }
    pub fn snapshot(&self) -> serde_json::Value {
        serde_json::json!({"available":true,"generation":self.generation,"sent_packets":self.sent.load(Ordering::Relaxed),"received_packets":self.received.load(Ordering::Relaxed),"sent_bytes":self.sent_bytes.load(Ordering::Relaxed),"received_bytes":self.received_bytes.load(Ordering::Relaxed)})
    }
}
struct Pending {
    command: String,
    reply: oneshot::Sender<Reply>,
    written: Arc<AtomicBool>,
    delivery: WriteState,
    settled: CancellationToken,
}
struct Inner {
    identity: uuid::Uuid,
    peer: String,
    packet_debug: Option<Arc<crate::packet_debug::Recorder>>,
    traffic: Arc<Traffic>,
    observer: std::sync::Mutex<Option<Observer>>,
    pending: std::sync::Mutex<HashMap<u32, Pending>>,
    stop: CancellationToken,
    last_rx: Mutex<Instant>,
    next: AtomicU32,
    slots: Arc<Semaphore>,
    generation: u64,
    write_bytes: Arc<Semaphore>,
    final_sequence: AtomicU32,
    paused_sequence: AtomicU32,
    resume_reader: tokio::sync::Notify,
    decode_key: std::sync::OnceLock<[u8; 16]>,
    reply_paused: AtomicBool,
}
pub struct Connection {
    identity: uuid::Uuid,
    inner: Arc<Inner>,
    writer: Mutex<tokio::net::tcp::OwnedWriteHalf>,
    reader: Option<JoinHandle<()>>,
    pushes: Mutex<mpsc::Receiver<Response>>,
}
impl Connection {
    pub async fn connect(
        address: &str,
        generation: u64,
        key: Option<[u8; 16]>,
        cancel: &CancellationToken,
    ) -> Result<Self, RequestError> {
        #[cfg(feature = "synthetic-peer")]
        if !address
            .parse::<std::net::SocketAddr>()
            .is_ok_and(|peer| peer.ip().is_loopback())
        {
            return Err(RequestError {
                code: "SYNTHETIC_LOOPBACK_REQUIRED",
                delivery: Delivery::NotSent,
            });
        }
        let stream = tokio::select! {_ = cancel.cancelled()=>return Err(RequestError{code:"ABORTED",delivery:Delivery::NotSent}),r=timeout(Duration::from_secs(10),TcpStream::connect(address))=>r.map_err(|_|RequestError{code:"CONNECT_TIMEOUT",delivery:Delivery::NotSent})?.map_err(|_|RequestError{code:"CONNECT_FAILED",delivery:Delivery::NotSent})?};
        stream.set_nodelay(true).map_err(|_| RequestError {
            code: "CONNECT_FAILED",
            delivery: Delivery::NotSent,
        })?;
        let (mut read, write) = stream.into_split();
        let (tx, pushes) = mpsc::channel(32);
        let stop = cancel.child_token();
        let identity = uuid::Uuid::new_v4();
        let inner = Arc::new(Inner {
            identity,
            peer: address.into(),
            packet_debug: crate::packet_debug::current(),
            traffic: Arc::new(Traffic {
                generation,
                stop: stop.clone(),
                ..Default::default()
            }),
            observer: std::sync::Mutex::new(None),
            pending: std::sync::Mutex::new(HashMap::new()),
            stop,
            last_rx: Mutex::new(Instant::now()),
            next: AtomicU32::new(1),
            slots: Arc::new(Semaphore::new(64)),
            write_bytes: Arc::new(Semaphore::new(8 * 1024 * 1024)),
            generation,
            final_sequence: AtomicU32::new(0),
            paused_sequence: AtomicU32::new(0),
            resume_reader: tokio::sync::Notify::new(),
            decode_key: key.map(std::sync::OnceLock::from).unwrap_or_default(),
            reply_paused: AtomicBool::new(false),
        });
        let task_inner = inner.clone();
        let reader = tokio::spawn(async move {
            let mut received_order = 0u64;
            let result:core::Result<()> = async {loop {
            let Some(mut capture)=read_frame(&mut read,&task_inner).await? else {break};
            task_inner.traffic.received.fetch_add(1,Ordering::Relaxed);task_inner.traffic.received_bytes.fetch_add(capture.frame.len() as u64,Ordering::Relaxed);
            *task_inner.last_rx.lock().await=Instant::now();
            let mut response=core::sso::decode(&capture.frame,task_inner.decode_key.get()).map_err(|error|{capture.error(error.code);error})?;
            received_order+=1;response.received_order=received_order;capture.decoded(&response);
            drop(capture);
            *task_inner.traffic.last_response.lock().unwrap()=Some(Instant::now());
            if let Some(observer)=task_inner.observer.lock().unwrap().as_ref() { observer(&response); }
            let is_push=matches!(response.command.as_str(),core::sso::PUSH|core::sso::sync::PUSH|core::sso::sync::PARAMS|"ConfigPushSvc.PushReq"|"StatusService.KickNT"|"trpc.qq_new_tech.status_svc.StatusService.KickNT"|"StatSvc.ReqMSFOffline"|"MessageSvc.PushForceOffline");
            if is_push {tx.try_send(response).map_err(|_|Error{code:"PUSH_BACKPRESSURE"})?;continue}
            // A loopback response can arrive after the kernel accepts the write
            // but before the writer resumes to record it. Retain that response
            // until dispatch is proven or the pending exchange is abandoned.
            let receipt = {
                let pending = task_inner.pending.lock().unwrap();
                pending.get(&response.sequence)
                    .filter(|p| p.command == response.command && !p.written.load(Ordering::SeqCst))
                    .map(|p| (p.delivery.clone(), p.settled.clone()))
            };
            if let Some((delivery, settled)) = receipt {
                tokio::select! {
                    biased;
                    _ = task_inner.stop.cancelled() => break,
                    _ = settled.cancelled() => continue,
                    _ = delivery.wait() => {},
                }
            }
            let pause = {
            let mut pending=task_inner.pending.lock().unwrap();
            if pending.get(&response.sequence).is_some_and(|p|p.command==response.command && p.written.load(Ordering::SeqCst)) {
                let final_reply=task_inner.final_sequence.load(Ordering::SeqCst)==response.sequence;
                let pause=task_inner.paused_sequence.load(Ordering::SeqCst)==response.sequence;
                if pause {task_inner.reply_paused.store(true,Ordering::SeqCst);}
                if let Some(p)=pending.remove(&response.sequence){let _=p.reply.send(Ok(response));}
                if final_reply{break}
                pause
            } else {tracing::debug!(operation="response-unmatched",code="RESPONSE_UNMATCHED",generation=task_inner.generation);false}
            };
            if pause {tokio::select!{_=task_inner.stop.cancelled()=>break,_=task_inner.resume_reader.notified()=>{}}}
        }Ok(())}.await;
            let code = result.err().map_or("ABORTED", |e| e.code);
            task_inner.stop.cancel();
            for (_, p) in task_inner.pending.lock().unwrap().drain() {
                let delivery = if p.written.load(Ordering::SeqCst) {
                    Delivery::Unknown
                } else {
                    Delivery::NotSent
                };
                let _ = p.reply.send(Err(RequestError { code, delivery }));
            }
            tracing::debug!(
                operation = "connection-close",
                code,
                generation = task_inner.generation
            );
        }.in_current_span());
        Ok(Self {
            identity,
            inner,
            writer: Mutex::new(write),
            reader: Some(reader),
            pushes: Mutex::new(pushes),
        })
    }
    pub fn sequence(&self) -> Result<u32, RequestError> {
        let v = self.inner.next.fetch_add(1, Ordering::SeqCst);
        if v == 0 || v > 0x7fff_fffe {
            self.inner.stop.cancel();
            return Err(RequestError {
                code: "SEQUENCE_EXHAUSTED",
                delivery: Delivery::NotSent,
            });
        }
        Ok(v)
    }
    pub fn traffic(&self) -> Arc<Traffic> {
        self.inner.traffic.clone()
    }
    pub fn observe(&self, callback: impl Fn(&Response) + Send + Sync + 'static) {
        *self.inner.observer.lock().unwrap() = Some(Box::new(callback));
    }
    pub fn generation(&self) -> u64 {
        self.inner.generation
    }
    pub(crate) fn identity(&self) -> uuid::Uuid {
        self.identity
    }
    /// A1 ends this cold connection. Stop parsing before a coalesced D2-encrypted push.
    pub fn finish_after(&self, sequence: u32) {
        self.inner.final_sequence.store(sequence, Ordering::SeqCst);
    }
    /// Hold the cold reader at an NT reply until authenticated decoding decides
    /// whether to continue a device challenge or install the new D2 key.
    pub(crate) fn pause_after(&self, sequence: u32) {
        self.inner.paused_sequence.store(sequence, Ordering::SeqCst);
    }
    pub(crate) fn resume_after_reply(&self) {
        self.inner.reply_paused.store(false, Ordering::SeqCst);
        self.inner.paused_sequence.store(0, Ordering::SeqCst);
        self.inner.resume_reader.notify_one();
    }
    /// Only an authenticated login decoder may promote a cold socket. Keep the
    /// reader paused until the account has installed its observer and queues.
    pub(crate) fn install_login_key(&self, key: [u8; 16]) -> core::Result<()> {
        let pending = self.inner.pending.lock().unwrap();
        core::check(
            !self.inner.stop.is_cancelled()
                && self.inner.reply_paused.load(Ordering::SeqCst)
                && pending.is_empty(),
            "LOGIN_CONNECTION_NOT_PAUSED",
        )?;
        self.inner.decode_key.set(key).map_err(|_| Error {
            code: "LOGIN_CONNECTION_ALREADY_AUTHENTICATED",
        })
    }
    pub fn cancelled(&self) -> CancellationToken {
        self.inner.stop.clone()
    }
    pub async fn idle(&self) -> Duration {
        self.inner.last_rx.lock().await.elapsed()
    }
    pub async fn next_push(&self) -> Option<Response> {
        self.pushes.lock().await.recv().await
    }
    pub async fn exchange(
        &self,
        seq: u32,
        command: &str,
        frame: Vec<u8>,
        deadline: Duration,
        cancel: &CancellationToken,
    ) -> Reply {
        self.exchange_tracked(
            seq,
            command,
            frame,
            deadline,
            cancel,
            &WriteState::default(),
        )
        .await
    }
    pub(crate) async fn exchange_tracked(
        &self,
        seq: u32,
        command: &str,
        frame: Vec<u8>,
        deadline: Duration,
        cancel: &CancellationToken,
        delivery: &WriteState,
    ) -> Reply {
        self.exchange_mode(seq, command, frame, deadline, cancel, delivery, true)
            .await
            .map(|response| response.expect("request/response exchange"))
    }
    /// Complete a one-way protocol write. This proves local dispatch only; no
    /// response is expected for SsoPushAck and no server acceptance is invented.
    pub(crate) async fn write_oneway(
        &self,
        seq: u32,
        command: &str,
        frame: Vec<u8>,
        deadline: Duration,
        cancel: &CancellationToken,
    ) -> Result<(), RequestError> {
        self.exchange_mode(
            seq,
            command,
            frame,
            deadline,
            cancel,
            &WriteState::default(),
            false,
        )
        .await
        .map(|_| ())
    }
    #[allow(clippy::too_many_arguments)]
    async fn exchange_mode(
        &self,
        seq: u32,
        command: &str,
        frame: Vec<u8>,
        deadline: Duration,
        cancel: &CancellationToken,
        delivery: &WriteState,
        expect_response: bool,
    ) -> Result<Option<Response>, RequestError> {
        let _slot = self
            .inner
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| RequestError {
                code: "REQUEST_QUEUE_FULL",
                delivery: Delivery::NotSent,
            })?;
        if self.inner.stop.is_cancelled() || cancel.is_cancelled() {
            return Err(RequestError {
                code: "ABORTED",
                delivery: Delivery::NotSent,
            });
        }
        if frame.len() > 8 * 1024 * 1024 {
            return Err(RequestError {
                code: "WRITE_QUEUE_FULL",
                delivery: Delivery::NotSent,
            });
        }
        let bytes_permit = self
            .inner
            .write_bytes
            .clone()
            .try_acquire_many_owned(frame.len() as u32)
            .map_err(|_| RequestError {
                code: "WRITE_QUEUE_FULL",
                delivery: Delivery::NotSent,
            })?;
        let (tx, rx) = oneshot::channel();
        if delivery.started.swap(true, Ordering::SeqCst) {
            return Err(RequestError {
                code: "SEQUENCE_REUSED",
                delivery: Delivery::NotSent,
            });
        }
        let written = Arc::new(AtomicBool::new(false));
        let settled = CancellationToken::new();
        {
            let mut map = self.inner.pending.lock().unwrap();
            if map.contains_key(&seq) {
                return Err(RequestError {
                    code: "SEQUENCE_REUSED",
                    delivery: Delivery::NotSent,
                });
            }
            map.insert(
                seq,
                Pending {
                    command: command.into(),
                    reply: tx,
                    written: written.clone(),
                    delivery: delivery.clone(),
                    settled: settled.clone(),
                },
            );
        }
        let complete = Arc::new(AtomicBool::new(false));
        let _pending_guard = PendingGuard {
            inner: self.inner.clone(),
            seq,
            written: written.clone(),
            complete: complete.clone(),
            settled,
        };
        let operation = async {
            let mut writer = self.writer.lock().await;
            if cancel.is_cancelled() || self.inner.stop.is_cancelled() {
                return Err(RequestError {
                    code: "ABORTED",
                    delivery: Delivery::NotSent,
                });
            }
            let mut capture = crate::packet_debug::WriteCapture::new(
                self.inner.packet_debug.clone(),
                self.inner.identity,
                self.inner.generation,
                &self.inner.peer,
                command,
                seq,
                &frame,
            );
            let mut offset = 0;
            while offset < frame.len() {
                let n = writer
                    .write(&frame[offset..])
                    .await
                    .map_err(|_| RequestError {
                        code: "WRITE_FAILED",
                        delivery: if written.load(Ordering::SeqCst) {
                            Delivery::Unknown
                        } else {
                            Delivery::NotSent
                        },
                    })?;
                if n == 0 {
                    return Err(RequestError {
                        code: "WRITE_FAILED",
                        delivery: if written.load(Ordering::SeqCst) {
                            Delivery::Unknown
                        } else {
                            Delivery::NotSent
                        },
                    });
                }
                // Tokio write is cancellation safe. These bytes definitely left the write API.
                written.store(true, Ordering::SeqCst);
                delivery.record(n);
                offset += n;
                capture.written(n);
            }
            drop(capture);
            self.inner.traffic.sent.fetch_add(1, Ordering::Relaxed);
            self.inner
                .traffic
                .sent_bytes
                .fetch_add(frame.len() as u64, Ordering::Relaxed);
            if command == core::sso::SEND {
                // A complete TCP write is evidence of dispatch, never delivery.
                // Do not log the frame, recipient or message content.
                tracing::info!(
                    operation = "message-write",
                    command,
                    sequence = seq,
                    generation = self.generation(),
                    length = frame.len(),
                    code = "MESSAGE_FRAME_WRITTEN"
                );
            }
            complete.store(true, Ordering::SeqCst);
            drop(bytes_permit);
            drop(writer);
            if !expect_response {
                return Ok(None);
            }
            rx.await
                .map_err(|_| RequestError {
                    code: "CONNECTION_CLOSED",
                    delivery: Delivery::Unknown,
                })?
                .map(Some)
        };
        let result = tokio::select! {_=cancel.cancelled()=>Err(RequestError{code:"ABORTED",delivery:if written.load(Ordering::SeqCst){Delivery::Unknown}else{Delivery::NotSent}}),
        r=timeout(deadline,operation)=>r.unwrap_or_else(|_|Err(RequestError{code:"REQUEST_TIMEOUT",delivery:if written.load(Ordering::SeqCst){Delivery::Unknown}else{Delivery::NotSent}}))};
        self.inner.pending.lock().unwrap().remove(&seq);
        // Cancellation/timeout after a partial write cannot leave a possibly corrupt stream alive.
        // Complete writes awaiting an ACK use the special unconfirmed rule below.
        if result
            .as_ref()
            .is_err_and(|e| matches!(e.code, "WRITE_FAILED"))
        {
            self.inner.stop.cancel();
        }
        result
    }
    pub async fn close(mut self) {
        self.inner.stop.cancel();
        let _ = self.writer.lock().await.shutdown().await;
        if let Some(task) = self.reader.take() {
            let _ = task.await;
        }
    }
}
async fn read_frame(
    read: &mut tokio::net::tcp::OwnedReadHalf,
    inner: &Arc<Inner>,
) -> core::Result<Option<crate::packet_debug::ReadCapture>> {
    let mut capture = crate::packet_debug::ReadCapture::new(
        inner.packet_debug.clone(),
        inner.identity,
        inner.generation,
        &inner.peer,
    );
    let prefix = tokio::select! {
        _ = inner.stop.cancelled() => return Ok(None),
        result = read_frame_bytes(read, &mut capture, 4) => result,
    };
    if let Err(error) = prefix {
        capture.error(error.code);
        return Err(error);
    }
    *inner.last_rx.lock().await = Instant::now();
    let size = u32::from_be_bytes(capture.frame[..4].try_into().unwrap()) as usize;
    capture.expected(size);
    if !(14..=16 * 1024 * 1024).contains(&size) {
        capture.error("FRAME_SIZE_LIMIT");
        return Err(Error {
            code: "FRAME_SIZE_LIMIT",
        });
    }
    capture.frame.resize(size, 0);
    // read() reports exact progress and is cancellation safe. Unlike a cancelled
    // read_exact(), this preserves an unfinished prefix/body in the debug file.
    let body = tokio::select! {
        _ = inner.stop.cancelled() => return Ok(None),
        result = timeout(Duration::from_secs(15), read_frame_bytes(read, &mut capture, size)) => {
            result.unwrap_or(Err(Error { code: "FRAME_TIMEOUT" }))
        }
    };
    if let Err(error) = body {
        capture.error(error.code);
        return Err(error);
    }
    capture.complete();
    Ok(Some(capture))
}
async fn read_frame_bytes(
    read: &mut tokio::net::tcp::OwnedReadHalf,
    capture: &mut crate::packet_debug::ReadCapture,
    until: usize,
) -> core::Result<()> {
    while capture.received < until {
        let count = read
            .read(&mut capture.frame[capture.received..until])
            .await
            .map_err(|_| Error {
                code: "CONNECTION_CLOSED",
            })?;
        core::check(count > 0, "CONNECTION_CLOSED")?;
        capture.received(count);
    }
    Ok(())
}
struct PendingGuard {
    inner: Arc<Inner>,
    seq: u32,
    written: Arc<AtomicBool>,
    complete: Arc<AtomicBool>,
    settled: CancellationToken,
}
impl Drop for PendingGuard {
    fn drop(&mut self) {
        self.inner.pending.lock().unwrap().remove(&self.seq);
        self.settled.cancel();
        if self.written.load(Ordering::SeqCst) && !self.complete.load(Ordering::SeqCst) {
            self.inner.stop.cancel();
        }
    }
}
impl Drop for Connection {
    fn drop(&mut self) {
        self.inner.stop.cancel();
        if let Some(t) = self.reader.take() {
            t.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{codec::sized32, sso};
    fn reply(seq: u32, command: &str) -> Vec<u8> {
        let head = [
            seq.to_be_bytes().to_vec(),
            vec![0; 4],
            sized32([]),
            sized32(command),
            sized32([]),
            vec![0; 4],
            sized32([]),
        ]
        .concat();
        sized32(
            [
                13u32.to_be_bytes().to_vec(),
                vec![0, 0],
                sized32([]),
                sized32(head),
                sized32(4u32.to_be_bytes()),
            ]
            .concat(),
        )
    }
    async fn pair() -> (Connection, TcpStream, CancellationToken) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cancel = CancellationToken::new();
        let addr = l.local_addr().unwrap().to_string();
        let (c, s) = tokio::join!(Connection::connect(&addr, 1, None, &cancel), l.accept());
        (c.unwrap(), s.unwrap().0, cancel)
    }
    fn packet_debug_records(root: &std::path::Path) -> Vec<serde_json::Value> {
        let mut files = std::fs::read_dir(root.join("packet-debug"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        files.sort();
        files
            .into_iter()
            .flat_map(|path| {
                std::fs::read_to_string(path)
                    .unwrap()
                    .lines()
                    .map(|line| serde_json::from_str(line).unwrap())
                    .collect::<Vec<_>>()
            })
            .collect()
    }
    #[tokio::test]
    async fn packet_debug_is_account_scoped_and_can_toggle_on_existing_connections() {
        let temp = tempfile::tempdir().unwrap();
        let debug_root = temp.path().join(".private/accounts/debug");
        let normal_root = temp.path().join(".private/accounts/normal");
        let debug = crate::packet_debug::Recorder::new(debug_root.clone());
        let normal = crate::packet_debug::Recorder::new(normal_root.clone());
        let (connection, mut peer, cancel) =
            crate::packet_debug::scope(debug.clone(), pair()).await;
        let (normal_connection, mut normal_peer, _) =
            crate::packet_debug::scope(normal.clone(), pair()).await;
        assert!(!debug_root.exists());
        assert!(!normal_root.exists());
        debug.set_enabled(true).unwrap();
        let sent = vec![0xab; 16384];
        let request =
            connection.write_oneway(1, sso::ACK, sent.clone(), Duration::from_secs(2), &cancel);
        let mut received = vec![0; sent.len()];
        let (_, result) = tokio::join!(peer.read_exact(&mut received), request);
        result.unwrap();
        assert_eq!(received, sent);
        let pushed = reply(42, sso::PUSH);
        peer.write_all(&pushed).await.unwrap();
        normal_peer.write_all(&reply(43, sso::PUSH)).await.unwrap();
        assert_eq!(connection.next_push().await.unwrap().sequence, 42);
        assert_eq!(normal_connection.next_push().await.unwrap().sequence, 43);
        debug.flush().unwrap();
        let rows = packet_debug_records(&debug_root);
        assert_eq!(rows.len(), 2);
        let outgoing = rows.iter().find(|row| row["direction"] == "send").unwrap();
        let incoming = rows
            .iter()
            .find(|row| row["direction"] == "receive")
            .unwrap();
        assert_eq!(outgoing["frameHex"], hex::encode(&sent));
        assert_eq!(outgoing["size"], 16384);
        assert_eq!(outgoing["complete"], true);
        assert_eq!(incoming["frameHex"], hex::encode(&pushed));
        assert_eq!(
            incoming["decoded"]["bodyHex"],
            hex::encode(4u32.to_be_bytes())
        );
        assert_eq!(incoming["decoded"]["command"], sso::PUSH);
        assert_eq!(incoming["decoded"]["receivedOrder"], 1);
        assert_eq!(outgoing["connectionId"], incoming["connectionId"]);
        assert_eq!(outgoing["accountId"], "debug");
        assert!(!normal_root.exists());

        debug.set_enabled(false).unwrap();
        peer.write_all(&reply(44, sso::PUSH)).await.unwrap();
        connection.next_push().await.unwrap();
        assert_eq!(packet_debug_records(&debug_root).len(), 2);
        debug.set_enabled(true).unwrap();
        peer.write_all(&reply(45, sso::PUSH)).await.unwrap();
        connection.next_push().await.unwrap();
        connection.close().await;
        normal_connection.close().await;
        debug.close();
        let rows = packet_debug_records(&debug_root);
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().any(|row| row["sequence"] == 45));
        assert!(!rows.iter().any(|row| row["sequence"] == 44));
        assert_eq!(debug.status()["enabled"], true);
        assert_eq!(debug.status()["recording"], false);
        assert_eq!(debug.status()["pendingPackets"], 0);
    }

    #[tokio::test]
    async fn packet_debug_preserves_bad_frames_and_incomplete_reads() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(".private/accounts/failed");
        let debug = crate::packet_debug::Recorder::new(root.clone());
        debug.set_enabled(true).unwrap();
        let bad_frame = sized32(vec![0; 20]);
        let partial_body = [200u32.to_be_bytes().to_vec(), vec![9, 8, 7]].concat();
        for bytes in [
            &bad_frame[..],
            &[0, 0][..],
            &partial_body[..],
            &u32::MAX.to_be_bytes()[..],
        ] {
            let (connection, mut peer, _) = crate::packet_debug::scope(debug.clone(), pair()).await;
            peer.write_all(bytes).await.unwrap();
            drop(peer);
            timeout(Duration::from_secs(1), connection.cancelled().cancelled())
                .await
                .unwrap();
            connection.close().await;
        }
        debug.close();
        let rows = packet_debug_records(&root);
        assert_eq!(rows.len(), 4);
        let bad = rows
            .iter()
            .find(|row| row["frameHex"] == hex::encode(&bad_frame))
            .unwrap();
        assert_eq!(bad["complete"], true);
        assert_eq!(bad["error"], "SSO_VERSION");
        assert_eq!(bad["decoded"], serde_json::Value::Null);
        let partial = rows
            .iter()
            .find(|row| row["frameHex"] == hex::encode(&partial_body))
            .unwrap();
        assert_eq!(partial["complete"], false);
        assert_eq!(partial["expectedSize"], 200);
        assert_eq!(partial["size"], 7);
        let prefix = rows.iter().find(|row| row["frameHex"] == "0000").unwrap();
        assert_eq!(prefix["complete"], false);
        assert_eq!(prefix["expectedSize"], serde_json::Value::Null);
        let oversized = rows
            .iter()
            .find(|row| row["frameHex"] == "ffffffff")
            .unwrap();
        assert_eq!(oversized["error"], "FRAME_SIZE_LIMIT");
        assert_eq!(oversized["size"], 4);
    }

    #[tokio::test]
    async fn packet_debug_receive_timestamp_is_when_bytes_arrive_after_idle() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(".private/accounts/idle");
        let debug = crate::packet_debug::Recorder::new(root.clone());
        debug.set_enabled(true).unwrap();
        let (connection, mut peer, _) = crate::packet_debug::scope(debug.clone(), pair()).await;
        // Let the reader enter its idle wait before the first byte exists.
        tokio::task::yield_now().await;
        tokio::time::sleep(Duration::from_millis(40)).await;
        let before_send = core::clock_micros().unwrap();
        peer.write_all(&reply(1, sso::PUSH)).await.unwrap();
        connection.next_push().await.unwrap();
        let after_receive = core::clock_micros().unwrap();
        connection.close().await;
        debug.close();
        let rows = packet_debug_records(&root);
        assert_eq!(rows.len(), 1);
        let recorded = rows[0]["timeMicros"].as_u64().unwrap();
        assert!(
            recorded >= before_send,
            "idle time must not become packet arrival time"
        );
        assert!(recorded <= after_receive);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn packet_debug_partial_write_records_only_bytes_accepted_by_tcp() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(".private/accounts/partial-write");
        let debug = crate::packet_debug::Recorder::new(root.clone());
        debug.set_enabled(true).unwrap();
        let (connection, mut peer, cancel) =
            crate::packet_debug::scope(debug.clone(), pair()).await;
        let bytes = vec![0x7d; 8 * 1024 * 1024];
        let result = connection
            .write_oneway(
                1,
                sso::ACK,
                bytes.clone(),
                Duration::from_millis(80),
                &cancel,
            )
            .await;
        let sent = match result {
            Err(error) => {
                assert_eq!(error.delivery, Delivery::Unknown);
                false
            }
            Ok(()) => true,
        };
        connection.close().await;
        let mut received = Vec::new();
        peer.read_to_end(&mut received).await.unwrap();
        debug.close();
        let rows = packet_debug_records(&root);
        assert_eq!(rows.len(), 1);
        assert!(!received.is_empty());
        assert_eq!(rows[0]["frameHex"], hex::encode(&received));
        assert_eq!(rows[0]["size"], received.len());
        assert_eq!(rows[0]["expectedSize"], bytes.len());
        assert_eq!(rows[0]["complete"], sent);
        assert_eq!(rows[0]["error"].is_null(), sent);
        if !sent {
            assert!(received.len() < bytes.len());
        }
    }
    #[tokio::test]
    async fn early_response_waits_for_write_receipt() {
        let (c, mut peer, _cancel) = pair().await;
        let observed = Arc::new(tokio::sync::Notify::new());
        let received = observed.clone();
        c.observe(move |_| received.notify_one());
        let (reply_tx, mut reply_rx) = oneshot::channel();
        let written = Arc::new(AtomicBool::new(false));
        let delivery = WriteState::default();
        c.inner.pending.lock().unwrap().insert(
            1,
            Pending {
                command: sso::ALIVE.into(),
                reply: reply_tx,
                written: written.clone(),
                delivery: delivery.clone(),
                settled: CancellationToken::new(),
            },
        );
        // Model the reader winning the scheduling race after the kernel accepts
        // a write, before the writing task can record its dispatch evidence.
        peer.write_all(&reply(1, sso::ALIVE)).await.unwrap();
        timeout(Duration::from_secs(1), observed.notified())
            .await
            .unwrap();
        assert!(matches!(
            reply_rx.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        written.store(true, Ordering::SeqCst);
        delivery.record(8);
        let response = timeout(Duration::from_secs(1), reply_rx)
            .await
            .expect("an early response must be retained until its write is recorded")
            .unwrap()
            .unwrap();
        sso::check_alive(&response).unwrap();
        c.close().await;
    }
    #[tokio::test]
    async fn abandoned_early_response_does_not_block_the_reader() {
        let (c, mut peer, _cancel) = pair().await;
        let observed = Arc::new(tokio::sync::Notify::new());
        let received = observed.clone();
        c.observe(move |_| received.notify_one());
        let (reply_tx, reply_rx) = oneshot::channel();
        let written = Arc::new(AtomicBool::new(false));
        let settled = CancellationToken::new();
        c.inner.pending.lock().unwrap().insert(
            1,
            Pending {
                command: sso::ALIVE.into(),
                reply: reply_tx,
                written: written.clone(),
                delivery: WriteState::default(),
                settled: settled.clone(),
            },
        );
        let guard = PendingGuard {
            inner: c.inner.clone(),
            seq: 1,
            written,
            complete: Arc::new(AtomicBool::new(false)),
            settled,
        };
        peer.write_all(&reply(1, sso::ALIVE)).await.unwrap();
        timeout(Duration::from_secs(1), observed.notified())
            .await
            .unwrap();
        drop(guard);
        assert!(reply_rx.await.is_err());
        // A dropped, not-yet-recorded exchange must release the reader without
        // falsely claiming a dispatch or blocking the next complete response.
        peer.write_all(&reply(2, sso::ALIVE)).await.unwrap();
        timeout(Duration::from_secs(1), observed.notified())
            .await
            .unwrap();
        assert!(!c.cancelled().is_cancelled());
        assert!(c.inner.pending.lock().unwrap().is_empty());
        c.close().await;
    }
    #[tokio::test]
    async fn receive_health_requires_complete_current_generation_frames() {
        let (c, mut peer, cancel) = pair().await;
        let traffic = c.traffic();
        assert!(!traffic.receive_healthy(1));
        let response = reply(1, sso::ALIVE);
        peer.write_all(&response[..4]).await.unwrap();
        tokio::task::yield_now().await;
        assert!(!traffic.receive_healthy(1));
        let send = async {
            let mut request = [0; 8];
            peer.read_exact(&mut request).await.unwrap();
            peer.write_all(&response[4..]).await.unwrap();
        };
        let receive = c.exchange(1, sso::ALIVE, vec![0; 8], Duration::from_secs(2), &cancel);
        let (_, result) = tokio::join!(send, receive);
        sso::check_alive(&result.unwrap()).unwrap();
        assert!(traffic.receive_healthy(1));
        assert!(!traffic.receive_healthy(2));
        *traffic.last_response.lock().unwrap() = Some(Instant::now() - Duration::from_secs(21));
        assert!(!traffic.receive_healthy(1));
        // A fresh response can restore a silent reader; an old generation and
        // a closed connection can never inherit this evidence.
        *traffic.last_response.lock().unwrap() = Some(Instant::now());
        assert!(traffic.receive_healthy(1));
        cancel.cancel();
        assert!(!traffic.receive_healthy(1));
        c.close().await;
    }
    #[tokio::test]
    async fn sequence_exhaustion_stops_before_signed_int_wrap() {
        let (c, _peer, _cancel) = pair().await;
        c.inner.next.store(0x7fff_fffe, Ordering::SeqCst);
        assert_eq!(c.sequence().unwrap(), 0x7fff_fffe);
        assert_eq!(c.sequence().unwrap_err().code, "SEQUENCE_EXHAUSTED");
        assert!(c.cancelled().is_cancelled());
        c.close().await;
    }
    #[tokio::test]
    async fn oneway_ack_completes_without_reply_and_late_reply_is_not_replayed() {
        let (c, mut peer, cancel) = pair().await;
        let task = tokio::spawn(async move {
            let mut b = [0; 8];
            peer.read_exact(&mut b).await.unwrap();
            peer.read_exact(&mut b).await.unwrap();
            peer.write_all(&reply(1, sso::ACK)).await.unwrap();
            peer.write_all(&reply(2, "Wrong.Command")).await.unwrap();
            for byte in reply(2, sso::ALIVE) {
                peer.write_all(&[byte]).await.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        });
        c.write_oneway(1, sso::ACK, vec![0; 8], Duration::from_millis(20), &cancel)
            .await
            .unwrap();
        assert!(!c.cancelled().is_cancelled());
        assert!(c.inner.pending.lock().unwrap().is_empty());
        let r = c
            .exchange(2, sso::ALIVE, vec![0; 8], Duration::from_secs(2), &cancel)
            .await
            .unwrap();
        sso::check_alive(&r).unwrap();
        assert!(!c.cancelled().is_cancelled());
        c.close().await;
        task.await.unwrap();
    }
    #[tokio::test]
    async fn push_params_is_routed_without_an_outstanding_request() {
        let (c, mut peer, _) = pair().await;
        peer.write_all(&reply(99, sso::sync::PARAMS)).await.unwrap();
        let push = timeout(Duration::from_secs(1), c.next_push())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(push.command, sso::sync::PARAMS);
        assert!(c.inner.pending.lock().unwrap().is_empty());
        c.close().await;
    }
    #[tokio::test]
    async fn dropped_future_releases_slot_without_replay() {
        let (c, mut peer, cancel) = pair().await;
        let mut future =
            Box::pin(c.exchange(1, sso::ACK, vec![0; 8], Duration::from_secs(30), &cancel));
        let mut b = [0; 8];
        tokio::select! {_=peer.read_exact(&mut b)=>{},r=&mut future=>panic!("unexpected response {}",r.is_ok())};
        drop(future);
        assert!(c.inner.pending.lock().unwrap().is_empty());
        assert_eq!(c.inner.slots.available_permits(), 64);
        assert_eq!(c.inner.write_bytes.available_permits(), 8 * 1024 * 1024);
        assert!(!c.cancelled().is_cancelled());
        c.close().await;
    }
    #[tokio::test]
    async fn cancelled_before_write_is_not_sent() {
        let (c, mut peer, cancel) = pair().await;
        let request = CancellationToken::new();
        request.cancel();
        let e = c
            .exchange(1, sso::ACK, vec![0; 8], Duration::from_secs(1), &request)
            .await
            .err()
            .unwrap();
        assert_eq!(e.delivery, Delivery::NotSent);
        let mut b = [0; 8];
        assert!(
            timeout(Duration::from_millis(20), peer.read_exact(&mut b))
                .await
                .is_err()
        );
        cancel.cancel();
        c.close().await;
    }
    #[tokio::test]
    async fn cancellation_after_write_is_unknown_and_never_replays() {
        let (c, mut peer, _) = pair().await;
        let request = CancellationToken::new();
        let mut future =
            Box::pin(c.exchange(1, sso::SEND, vec![0; 8], Duration::from_secs(2), &request));
        let mut bytes = [0; 8];
        tokio::select! {
            _ = peer.read_exact(&mut bytes) => {},
            result = &mut future => panic!("unexpected early response: {}", result.is_ok()),
        }
        request.cancel();
        let error = future.await.err().unwrap();
        assert_eq!(error.delivery, Delivery::Unknown);
        assert!(c.inner.pending.lock().unwrap().is_empty());
        peer.write_all(&reply(1, sso::SEND)).await.unwrap();
        assert!(
            timeout(Duration::from_millis(30), peer.read_exact(&mut bytes))
                .await
                .is_err()
        );
        assert!(!c.cancelled().is_cancelled());
        assert_eq!(c.inner.slots.available_permits(), 64);
        c.close().await;
    }
    #[tokio::test]
    async fn a1_final_reply_ends_reader_before_coalesced_unknown_key_frame() {
        let (c, mut peer, cancel) = pair().await;
        c.finish_after(1);
        let task = tokio::spawn(async move {
            let mut b = [0; 8];
            peer.read_exact(&mut b).await.unwrap();
            let frames = [reply(1, "wtlogin.login"), sized32(vec![0; 20])].concat();
            peer.write_all(&frames).await.unwrap();
        });
        assert!(
            c.exchange(
                1,
                "wtlogin.login",
                vec![0; 8],
                Duration::from_secs(2),
                &cancel
            )
            .await
            .is_ok()
        );
        c.close().await;
        task.await.unwrap();
    }
    #[tokio::test]
    async fn nt_reply_barrier_waits_for_authenticated_decision_and_is_cancellable() {
        for resume in [false, true] {
            let (c, mut peer, cancel) = pair().await;
            c.pause_after(1);
            let task = tokio::spawn(async move {
                let mut b = [0; 8];
                peer.read_exact(&mut b).await.unwrap();
                peer.write_all(&[reply(1, sso::ALIVE), sized32(vec![0; 20])].concat())
                    .await
                    .unwrap();
            });
            c.exchange(1, sso::ALIVE, vec![0; 8], Duration::from_secs(2), &cancel)
                .await
                .unwrap();
            task.await.unwrap();
            assert!(
                timeout(Duration::from_millis(30), c.cancelled().cancelled())
                    .await
                    .is_err()
            );
            if resume {
                c.resume_after_reply();
                timeout(Duration::from_secs(1), c.cancelled().cancelled())
                    .await
                    .unwrap();
                assert_eq!(c.inner.traffic.received.load(Ordering::Relaxed), 2);
            } else {
                assert_eq!(c.inner.traffic.received.load(Ordering::Relaxed), 1);
            }
            timeout(Duration::from_secs(1), c.close()).await.unwrap();
        }
    }

    #[tokio::test]
    async fn authenticated_key_handoff_decodes_coalesced_push_without_a_second_socket() {
        let (c, mut peer, cancel) = pair().await;
        assert_eq!(
            c.install_login_key([5; 16]).unwrap_err().code,
            "LOGIN_CONNECTION_NOT_PAUSED"
        );
        c.pause_after(1);
        // Merely announcing the next reply must never allow a premature rekey.
        assert!(c.install_login_key([5; 16]).is_err());
        let task = tokio::spawn(async move {
            peer.read_exact(&mut [0; 8]).await.unwrap();
            let header = [
                2u32.to_be_bytes().to_vec(),
                vec![0; 4],
                sized32([]),
                sized32(sso::PUSH),
                sized32([]),
                vec![0; 4],
                sized32([]),
            ]
            .concat();
            let encrypted = core::crypto::tea_encrypt(
                &[sized32(header), sized32(b"after-login")].concat(),
                &[5; 16],
            )
            .unwrap();
            let push = sized32(
                [
                    12u32.to_be_bytes().to_vec(),
                    vec![1, 0],
                    sized32("12345678"),
                    encrypted,
                ]
                .concat(),
            );
            peer.write_all(&[reply(1, sso::ALIVE), push].concat())
                .await
                .unwrap();
            assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
        });
        c.exchange(1, sso::ALIVE, vec![0; 8], Duration::from_secs(2), &cancel)
            .await
            .unwrap();
        c.install_login_key([5; 16]).unwrap();
        assert_eq!(
            c.install_login_key([6; 16]).unwrap_err().code,
            "LOGIN_CONNECTION_ALREADY_AUTHENTICATED"
        );
        // Installing the key does not release buffered pushes before account setup.
        assert!(
            timeout(Duration::from_millis(25), c.next_push())
                .await
                .is_err()
        );
        c.resume_after_reply();
        let push = timeout(Duration::from_secs(1), c.next_push())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(push.body, b"after-login");
        assert_eq!(push.encryption, 1);
        assert_eq!(push.uin, "12345678");
        assert_eq!(push.received_order, 2);
        assert_eq!(c.sequence().unwrap(), 1); // Exchange used an explicit sequence in this fixture.
        c.close().await;
        task.await.unwrap();
    }
}
