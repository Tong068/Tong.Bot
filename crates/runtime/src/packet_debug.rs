//! Explicit, account-owned recording of the complete QQ SSO wire stream.
//! Payloads never enter the ordinary tracing/event/log pipeline.
use crate::core::{self, Error, Result, sso::Response};
use serde_json::{Value, json};
use std::{
    fs::{File, OpenOptions},
    future::Future,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, SyncSender},
    },
    thread::JoinHandle,
};

const QUEUED_PACKETS: usize = 128;
const QUEUED_BYTES: u64 = 64 * 1024 * 1024;
const VOLUME_BYTES: u64 = 64 * 1024 * 1024;

tokio::task_local! { static CURRENT: Arc<Recorder>; }

pub async fn scope<T>(recorder: Arc<Recorder>, future: impl Future<Output = T>) -> T {
    CURRENT.scope(recorder, future).await
}

pub(crate) fn current() -> Option<Arc<Recorder>> {
    CURRENT.try_with(Arc::clone).ok()
}

#[derive(Default)]
struct Health {
    recording: AtomicBool,
    error: Mutex<Option<&'static str>>,
    packets: AtomicU64,
    bytes: AtomicU64,
    pending_packets: AtomicU64,
    pending_bytes: AtomicU64,
    failed_packets: AtomicU64,
}
impl Health {
    fn fail(&self, code: &'static str) {
        self.recording.store(false, Ordering::Release);
        let mut error = self.error.lock().unwrap();
        if error.is_none() {
            *error = Some(code);
            // Deliberately omit packet data, file names and protocol secrets.
            tracing::error!(operation = "packet-debug", code);
        }
    }
    fn release(&self, bytes: u64) {
        self.pending_bytes.fetch_sub(bytes, Ordering::AcqRel);
        self.pending_packets.fetch_sub(1, Ordering::AcqRel);
    }
}

struct Session {
    id: uuid::Uuid,
    sender: SyncSender<Job>,
    worker: JoinHandle<()>,
}
#[derive(Default)]
struct Control {
    enabled: bool,
    session: Option<Session>,
}
pub struct Recorder {
    directory: PathBuf,
    account_id: String,
    // Only administrative lifecycle operations take this lock. Packet capture
    // and status never wait on it or on filesystem flush/join work.
    lifecycle: Mutex<()>,
    control: Mutex<Control>,
    health: Arc<Health>,
}
impl Recorder {
    pub fn new(account_root: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            account_id: account_root
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            directory: account_root.join("packet-debug"),
            lifecycle: Mutex::new(()),
            control: Mutex::new(Control::default()),
            health: Arc::new(Health::default()),
        })
    }

    /// Explicit enable also retries a failed recorder. No directories are made
    /// for disabled accounts. A change never restarts a QQ connection.
    pub fn set_enabled(&self, enabled: bool) -> Result<()> {
        let _lifecycle = self.lifecycle.lock().unwrap();
        let previous = {
            let mut control = self.control.lock().unwrap();
            if enabled && control.session.is_some() && self.is_recording() {
                control.enabled = true;
                return Ok(());
            }
            control.enabled = enabled;
            self.health.recording.store(false, Ordering::Release);
            control.session.take()
        };
        self.drain_session(previous);
        if !enabled {
            return Ok(());
        }
        *self.health.error.lock().unwrap() = None;
        self.open_session()
    }

    /// Reopen the file after an account was stopped, without clearing a failed
    /// recording. Only an explicit enable retries a disk/queue failure.
    pub fn resume(&self) -> Result<()> {
        let _lifecycle = self.lifecycle.lock().unwrap();
        {
            let control = self.control.lock().unwrap();
            if !control.enabled || control.session.is_some() {
                return Ok(());
            }
        }
        if let Some(code) = *self.health.error.lock().unwrap() {
            return Err(Error { code });
        }
        self.open_session()
    }

    fn open_session(&self) -> Result<()> {
        let opened: Result<Session> = (|| {
            let directory = crate::store::private_directory(&self.directory)?;
            let mut writer = Writer::new(directory)?;
            let id = writer.session;
            let (sender, receiver) = mpsc::sync_channel(QUEUED_PACKETS);
            let health = self.health.clone();
            let account_id = self.account_id.clone();
            let worker = std::thread::Builder::new()
                .name("tong-packet-debug".into())
                .spawn(move || {
                    let mut disk_failed = false;
                    for job in receiver {
                        match job {
                            Job::Packet(packet, cost) => {
                                if disk_failed || writer.packet(&account_id, &packet).is_err() {
                                    disk_failed = true;
                                    health.failed_packets.fetch_add(1, Ordering::Relaxed);
                                    health.fail("PACKET_DEBUG_IO");
                                } else {
                                    health.packets.fetch_add(1, Ordering::Relaxed);
                                    health
                                        .bytes
                                        .fetch_add(packet.raw.len() as u64, Ordering::Relaxed);
                                }
                                health.release(cost);
                            }
                            Job::Flush(reply) => {
                                let result = writer.flush();
                                if result.is_err() {
                                    disk_failed = true;
                                    health.fail("PACKET_DEBUG_IO");
                                }
                                let _ = reply.send(result);
                            }
                            #[cfg(test)]
                            Job::Pause(entered, release) => {
                                let _ = entered.send(());
                                let _ = release.recv();
                            }
                        }
                    }
                    if writer.flush().is_err() {
                        health.fail("PACKET_DEBUG_IO");
                    }
                    health.recording.store(false, Ordering::Release);
                })
                .map_err(|_| Error {
                    code: "PACKET_DEBUG_WRITER",
                })?;
            Ok(Session { id, sender, worker })
        })();
        match opened {
            Ok(session) => {
                let mut control = self.control.lock().unwrap();
                control.session = Some(session);
                self.health.recording.store(true, Ordering::Release);
                Ok(())
            }
            Err(error) => {
                self.health.fail(error.code);
                Err(error)
            }
        }
    }

    fn drain_session(&self, session: Option<Session>) {
        if let Some(Session { sender, worker, .. }) = session {
            drop(sender);
            if worker.join().is_err() {
                self.health.fail("PACKET_DEBUG_WRITER");
            }
        }
    }

    /// Drain all accepted packets and release Windows file handles. The saved
    /// preference is retained; resume() starts a fresh volume on the next login.
    pub fn close(&self) {
        let _lifecycle = self.lifecycle.lock().unwrap();
        let session = {
            let mut control = self.control.lock().unwrap();
            self.health.recording.store(false, Ordering::Release);
            control.session.take()
        };
        self.drain_session(session);
    }

    pub fn flush(&self) -> Result<()> {
        let _lifecycle = self.lifecycle.lock().unwrap();
        let session = self
            .control
            .lock()
            .unwrap()
            .session
            .as_ref()
            .map(|session| session.sender.clone());
        if let Some(session) = session {
            let (sender, receiver) = mpsc::sync_channel(1);
            session.send(Job::Flush(sender)).map_err(|_| Error {
                code: "PACKET_DEBUG_WRITER",
            })?;
            receiver.recv().map_err(|_| Error {
                code: "PACKET_DEBUG_WRITER",
            })??;
        }
        if let Some(code) = *self.health.error.lock().unwrap() {
            return Err(Error { code });
        }
        Ok(())
    }

    pub fn status(&self) -> Value {
        let enabled = self.control.lock().unwrap().enabled;
        json!({
            "enabled": enabled,
            "recording": self.is_recording(),
            "error": *self.health.error.lock().unwrap(),
            "directory": self.directory,
            "packets": self.health.packets.load(Ordering::Relaxed),
            "bytes": self.health.bytes.load(Ordering::Relaxed),
            "pendingPackets": self.health.pending_packets.load(Ordering::Relaxed),
            "failedPackets": self.health.failed_packets.load(Ordering::Relaxed),
        })
    }

    pub(crate) fn is_recording(&self) -> bool {
        self.health.recording.load(Ordering::Acquire)
    }

    fn capture_session(&self) -> Option<uuid::Uuid> {
        let control = self.control.lock().unwrap();
        control
            .enabled
            .then(|| control.session.as_ref().map(|session| session.id))
            .flatten()
    }

    #[cfg(test)]
    fn record(&self, packet: Packet) {
        self.record_for(self.capture_session(), packet);
    }

    fn record_for(&self, session: Option<uuid::Uuid>, packet: Packet) {
        if packet.raw.is_empty() {
            return;
        }
        let control = self.control.lock().unwrap();
        if !control.enabled
            || session.is_none()
            || control.session.as_ref().map(|session| session.id) != session
        {
            return;
        }
        if !self.is_recording() {
            self.health.failed_packets.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let cost = packet.cost();
        if self
            .health
            .pending_bytes
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |pending| {
                pending
                    .checked_add(cost)
                    .filter(|next| *next <= QUEUED_BYTES)
            })
            .is_err()
        {
            self.health.failed_packets.fetch_add(1, Ordering::Relaxed);
            self.health.fail("PACKET_DEBUG_QUEUE_FULL");
            return;
        }
        self.health.pending_packets.fetch_add(1, Ordering::AcqRel);
        if let Err(error) = control
            .session
            .as_ref()
            .unwrap()
            .sender
            .try_send(Job::Packet(packet, cost))
        {
            self.health.release(cost);
            self.health.failed_packets.fetch_add(1, Ordering::Relaxed);
            self.health.fail(match error {
                mpsc::TrySendError::Full(_) => "PACKET_DEBUG_QUEUE_FULL",
                mpsc::TrySendError::Disconnected(_) => "PACKET_DEBUG_WRITER",
            });
        }
    }
}
impl Drop for Recorder {
    fn drop(&mut self) {
        self.close();
    }
}

enum Job {
    Packet(Packet, u64),
    Flush(SyncSender<Result<()>>),
    #[cfg(test)]
    Pause(SyncSender<()>, mpsc::Receiver<()>),
}
struct Packet {
    time_micros: u64,
    connection_id: uuid::Uuid,
    generation: u64,
    peer: String,
    direction: &'static str,
    expected_size: Option<usize>,
    complete: bool,
    error: Option<&'static str>,
    command: Option<String>,
    sequence: Option<u32>,
    raw: Vec<u8>,
    decoded: Option<Response>,
}
impl Packet {
    fn cost(&self) -> u64 {
        (self.raw.capacity()
            + self.decoded.as_ref().map_or(0, |r| {
                r.body.capacity()
                    + r.reserve.capacity()
                    + r.error_message.capacity()
                    + r.error_trailer.capacity()
                    + r.session_id.capacity()
                    + r.command.capacity()
                    + r.uin.capacity()
            })
            + 1024) as u64
    }
}

struct Writer {
    directory: PathBuf,
    session: uuid::Uuid,
    volume: u64,
    written: u64,
    file: BufWriter<File>,
}
impl Writer {
    fn new(directory: PathBuf) -> Result<Self> {
        let session = uuid::Uuid::new_v4();
        let file = Self::file(&directory, session, 0)?;
        Ok(Self {
            directory,
            session,
            volume: 0,
            written: 0,
            file,
        })
    }
    fn file(directory: &Path, session: uuid::Uuid, volume: u64) -> Result<BufWriter<File>> {
        let target =
            crate::store::target(directory, &format!("packets-{session}-{volume:06}.jsonl"))?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(target).map(BufWriter::new).map_err(|_| Error {
            code: "PACKET_DEBUG_IO",
        })
    }
    fn packet(&mut self, account_id: &str, packet: &Packet) -> Result<()> {
        let decoded = packet.decoded.as_ref().map(|response| json!({
            "protocol":response.protocol,"encryption":response.encryption,"packetType":response.packet_type,
            "sequence":response.sequence,"command":response.command,"uin":response.uin,
            "returnCode":response.return_code,"receivedOrder":response.received_order,
            "bodyHex":hex::encode(&response.body),"reserveHex":hex::encode(&response.reserve),
            "sessionIdHex":hex::encode(&response.session_id),"errorMessageHex":hex::encode(&response.error_message),
            "errorTrailerHex":hex::encode(&response.error_trailer),
        }));
        let line = serde_json::to_vec(&json!({
            "schemaVersion":1,"timeMicros":packet.time_micros,"accountId":account_id,
            "connectionId":packet.connection_id,"generation":packet.generation,"peer":packet.peer,
            "direction":packet.direction,"size":packet.raw.len(),"expectedSize":packet.expected_size,
            "complete":packet.complete,"error":packet.error,"command":packet.command,"sequence":packet.sequence,
            "frameHex":hex::encode(&packet.raw),"decoded":decoded,
        })).map_err(|_| Error { code: "PACKET_DEBUG_IO" })?;
        if self.written > 0 && self.written.saturating_add(line.len() as u64 + 1) > VOLUME_BYTES {
            self.flush()?;
            self.volume += 1;
            self.file = Self::file(&self.directory, self.session, self.volume)?;
            self.written = 0;
        }
        self.file
            .write_all(&line)
            .and_then(|_| self.file.write_all(b"\n"))
            .and_then(|_| self.file.flush())
            .map_err(|_| Error {
                code: "PACKET_DEBUG_IO",
            })?;
        self.written += line.len() as u64 + 1;
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        self.file
            .flush()
            .and_then(|_| self.file.get_ref().sync_data())
            .map_err(|_| Error {
                code: "PACKET_DEBUG_IO",
            })
    }
}

/// The reader owns its buffer through cancellation/abort so even an unfinished
/// TCP prefix or body is distinguishable from a complete protocol frame.
pub(crate) struct ReadCapture {
    recorder: Option<Arc<Recorder>>,
    session: Option<uuid::Uuid>,
    packet: Packet,
    pub frame: Vec<u8>,
    pub received: usize,
}
impl ReadCapture {
    pub fn new(
        recorder: Option<Arc<Recorder>>,
        connection_id: uuid::Uuid,
        generation: u64,
        peer: &str,
    ) -> Self {
        Self {
            recorder,
            session: None,
            packet: Packet {
                time_micros: 0,
                connection_id,
                generation,
                peer: peer.into(),
                direction: "receive",
                expected_size: None,
                complete: false,
                error: Some("READ_INTERRUPTED"),
                command: None,
                sequence: None,
                raw: Vec::new(),
                decoded: None,
            },
            frame: vec![0; 4],
            received: 0,
        }
    }
    pub fn received(&mut self, count: usize) {
        if self.received == 0 && count > 0 {
            self.packet.time_micros = core::clock_micros().unwrap_or(0);
            self.session = self
                .recorder
                .as_ref()
                .and_then(|recorder| recorder.capture_session());
        }
        self.received += count;
    }
    pub fn expected(&mut self, size: usize) {
        self.packet.expected_size = Some(size);
    }
    pub fn error(&mut self, code: &'static str) {
        self.packet.error = Some(code);
    }
    pub fn complete(&mut self) {
        self.packet.complete = true;
        self.packet.error = None;
    }
    pub fn decoded(&mut self, response: &Response) {
        if self.session.is_some()
            && self
                .recorder
                .as_ref()
                .is_some_and(|r| r.is_recording() && r.capture_session() == self.session)
        {
            self.packet.command = Some(response.command.clone());
            self.packet.sequence = Some(response.sequence);
            self.packet.decoded = Some(response.clone());
        }
    }
}
impl Drop for ReadCapture {
    fn drop(&mut self) {
        if let Some(recorder) = self.recorder.take() {
            self.frame.truncate(self.received);
            self.packet.raw = std::mem::take(&mut self.frame);
            let packet = std::mem::replace(
                &mut self.packet,
                Packet {
                    time_micros: 0,
                    connection_id: uuid::Uuid::nil(),
                    generation: 0,
                    peer: String::new(),
                    direction: "receive",
                    expected_size: None,
                    complete: false,
                    error: None,
                    command: None,
                    sequence: None,
                    raw: Vec::new(),
                    decoded: None,
                },
            );
            recorder.record_for(self.session, packet);
        }
    }
}

pub(crate) struct WriteCapture<'a> {
    recorder: Option<Arc<Recorder>>,
    session: Option<uuid::Uuid>,
    connection_id: uuid::Uuid,
    generation: u64,
    peer: &'a str,
    command: &'a str,
    sequence: u32,
    frame: &'a [u8],
    pub written: usize,
    time_micros: u64,
}
impl<'a> WriteCapture<'a> {
    pub fn new(
        recorder: Option<Arc<Recorder>>,
        connection_id: uuid::Uuid,
        generation: u64,
        peer: &'a str,
        command: &'a str,
        sequence: u32,
        frame: &'a [u8],
    ) -> Self {
        Self {
            recorder,
            session: None,
            connection_id,
            generation,
            peer,
            command,
            sequence,
            frame,
            written: 0,
            time_micros: 0,
        }
    }
    pub fn written(&mut self, count: usize) {
        if self.written == 0 && count > 0 {
            self.time_micros = core::clock_micros().unwrap_or(0);
            self.session = self
                .recorder
                .as_ref()
                .and_then(|recorder| recorder.capture_session());
        }
        self.written += count;
    }
}
impl Drop for WriteCapture<'_> {
    fn drop(&mut self) {
        if self.written > 0
            && let Some(recorder) = self.recorder.take()
        {
            // Do not allocate payload copies for the ordinary, disabled path.
            if self.session.is_none() || recorder.capture_session() != self.session {
                return;
            }
            recorder.record_for(
                self.session,
                Packet {
                    time_micros: self.time_micros,
                    connection_id: self.connection_id,
                    generation: self.generation,
                    peer: self.peer.into(),
                    direction: "send",
                    expected_size: Some(self.frame.len()),
                    complete: self.written == self.frame.len(),
                    error: (self.written != self.frame.len()).then_some("WRITE_INTERRUPTED"),
                    command: Some(self.command.into()),
                    sequence: Some(self.sequence),
                    raw: self.frame[..self.written].to_vec(),
                    decoded: None,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet() -> Packet {
        Packet {
            time_micros: 123,
            connection_id: uuid::Uuid::new_v4(),
            generation: 1,
            peer: "127.0.0.1:8080".into(),
            direction: "send",
            expected_size: Some(4),
            complete: true,
            error: None,
            command: Some("Test.Packet".into()),
            sequence: Some(1),
            raw: vec![1, 2, 3, 4],
            decoded: None,
        }
    }

    #[test]
    fn disabled_accounts_create_nothing_and_failed_enable_is_visible_and_retryable() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(".private/accounts/fixture");
        let recorder = Recorder::new(root.clone());
        recorder.record(packet());
        recorder.set_enabled(false).unwrap();
        assert!(!root.exists());
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("packet-debug"), "occupied").unwrap();
        assert!(recorder.set_enabled(true).is_err());
        assert_eq!(recorder.status()["enabled"], true);
        assert_eq!(recorder.status()["recording"], false);
        assert!(recorder.status()["error"].is_string());
        std::fs::remove_file(root.join("packet-debug")).unwrap();
        recorder.set_enabled(true).unwrap();
        recorder.record(packet());
        recorder.flush().unwrap();
        assert_eq!(recorder.status()["packets"], 1);
        assert_eq!(recorder.status()["error"], Value::Null);
        recorder.close();
        assert_eq!(recorder.status()["enabled"], true);
        assert_eq!(recorder.status()["recording"], false);
        recorder.resume().unwrap();
        recorder.record(packet());
        recorder.close();
        assert_eq!(recorder.status()["packets"], 2);
        assert_eq!(recorder.status()["pendingPackets"], 0);
    }

    #[test]
    fn queue_budget_failure_is_explicit_and_does_not_delete_recorded_packets() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(".private/accounts/fixture");
        let recorder = Recorder::new(root.clone());
        recorder.set_enabled(true).unwrap();
        recorder.record(packet());
        recorder.flush().unwrap();
        // Model already accepted records holding the entire byte budget.
        recorder
            .health
            .pending_bytes
            .store(QUEUED_BYTES, Ordering::Release);
        recorder.record(packet());
        recorder.health.pending_bytes.store(0, Ordering::Release);
        assert_eq!(recorder.status()["error"], "PACKET_DEBUG_QUEUE_FULL");
        assert_eq!(recorder.status()["recording"], false);
        assert_eq!(recorder.status()["enabled"], true);
        assert_eq!(recorder.status()["failedPackets"], 1);
        recorder.record(packet());
        assert_eq!(recorder.status()["failedPackets"], 2);
        assert_eq!(
            recorder.flush().unwrap_err().code,
            "PACKET_DEBUG_QUEUE_FULL"
        );
        recorder.close();
        recorder.set_enabled(true).unwrap();
        recorder.record(packet());
        recorder.close();
        assert_eq!(recorder.status()["packets"], 2);
        let lines: usize = std::fs::read_dir(root.join("packet-debug"))
            .unwrap()
            .map(|entry| {
                std::fs::read_to_string(entry.unwrap().path())
                    .unwrap()
                    .lines()
                    .count()
            })
            .sum();
        assert_eq!(lines, 2);
    }

    #[test]
    fn volume_rotation_retains_previous_complete_packets() {
        let temp = tempfile::tempdir().unwrap();
        let directory =
            crate::store::private_directory(&temp.path().join(".private/packet-debug")).unwrap();
        let mut writer = Writer::new(directory.clone()).unwrap();
        writer.packet("fixture", &packet()).unwrap();
        writer.written = VOLUME_BYTES;
        let mut second = packet();
        second.raw = vec![0x7f; 10000];
        second.expected_size = Some(second.raw.len());
        writer.packet("fixture", &second).unwrap();
        writer.flush().unwrap();
        let mut paths = std::fs::read_dir(&directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        paths.sort();
        assert_eq!(paths.len(), 2);
        let first: Value =
            serde_json::from_str(&std::fs::read_to_string(&paths[0]).unwrap()).unwrap();
        let last: Value =
            serde_json::from_str(&std::fs::read_to_string(&paths[1]).unwrap()).unwrap();
        assert_eq!(first["frameHex"], "01020304");
        assert_eq!(last["frameHex"], hex::encode(&second.raw));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for path in paths {
                assert_eq!(
                    std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
                    0o600
                );
            }
        }
    }

    #[test]
    fn slow_writer_lifecycle_does_not_block_packet_capture_or_status() {
        use std::time::{Duration, Instant};
        for close in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join(".private/accounts/fixture");
            let recorder = Recorder::new(root);
            recorder.set_enabled(true).unwrap();
            let (entered_tx, entered_rx) = mpsc::sync_channel(1);
            let (release_tx, release_rx) = mpsc::sync_channel(1);
            recorder
                .control
                .lock()
                .unwrap()
                .session
                .as_ref()
                .unwrap()
                .sender
                .try_send(Job::Pause(entered_tx, release_rx))
                .unwrap();
            entered_rx.recv_timeout(Duration::from_secs(1)).unwrap();
            let worker_recorder = recorder.clone();
            let lifecycle = std::thread::spawn(move || {
                if close {
                    worker_recorder.close();
                } else {
                    worker_recorder.flush().unwrap();
                }
            });
            let deadline = Instant::now() + Duration::from_secs(1);
            loop {
                if recorder.lifecycle.try_lock().is_err() {
                    break;
                }
                assert!(Instant::now() < deadline, "lifecycle worker did not start");
                std::thread::yield_now();
            }
            let (done_tx, done_rx) = mpsc::sync_channel(1);
            let probe_recorder = recorder.clone();
            let probe = std::thread::spawn(move || {
                let status = probe_recorder.status();
                probe_recorder.record(packet());
                let _ = done_tx.send(status);
            });
            let ready = done_rx.recv_timeout(Duration::from_secs(1));
            // Always release the fake slow disk before asserting, so a failure
            // cannot strand worker threads or temp-directory handles.
            release_tx.send(()).unwrap();
            lifecycle.join().unwrap();
            probe.join().unwrap();
            assert!(
                ready.is_ok(),
                "status/capture waited for the disk lifecycle"
            );
            recorder.close();
        }
    }

    #[test]
    fn capture_from_previous_session_is_never_written_to_new_session() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(".private/accounts/fixture");
        let recorder = Recorder::new(root.clone());
        recorder.set_enabled(true).unwrap();
        let old_session = recorder.capture_session();
        recorder.record_for(old_session, packet());
        recorder.set_enabled(false).unwrap();
        recorder.set_enabled(true).unwrap();
        let mut late = packet();
        late.sequence = Some(99);
        recorder.record_for(old_session, late);
        let mut next = packet();
        next.sequence = Some(2);
        recorder.record(next);
        recorder.close();
        let rows = std::fs::read_dir(root.join("packet-debug"))
            .unwrap()
            .flat_map(|entry| {
                std::fs::read_to_string(entry.unwrap().path())
                    .unwrap()
                    .lines()
                    .map(|line| serde_json::from_str::<Value>(line).unwrap())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 2);
        assert!(!rows.iter().any(|row| row["sequence"] == 99));
        assert!(rows.iter().any(|row| row["sequence"] == 2));
    }
}
