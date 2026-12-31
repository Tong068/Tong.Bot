//! Short IDs only live for this socket. HTTP mutations still own every task.
use super::super::{Link, Mode, TaskKind};
use super::*;
use crate::core::profile::Profile;
use std::collections::BTreeMap;
use tokio::sync::Notify;

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "PRESENCE_CONTROL_INVALID";
const LOST: &str = "PRESENCE_DISCONNECTED";
const BATCH: usize = (MAX_BYTES - 1) / 11;
const KEEPALIVE: Duration = Duration::from_secs(25);

#[derive(Deserialize)]
struct Hello {
    version: u8,
    boot_id: String,
    #[serde(rename = "type")]
    kind: String,
}

struct Channel<'a> {
    client: &'a Weak<Client>,
    socket: Socket,
    boot: String,
    highest: u16,
    slots: BTreeMap<u16, (Uuid, Arc<Link>)>,
    ids: BTreeMap<Uuid, u16>,
    busy: BTreeMap<u16, Instant>,
    active: Instant,
    retry_bind: Option<Instant>,
}

impl Channel<'_> {
    fn client(&self) -> Result<Arc<Client>> {
        self.client.upgrade().ok_or(LOST)
    }

    async fn send(&mut self, data: Vec<u8>) -> Result<()> {
        let client = self.client()?;
        if data[0] == 3 {
            client.traffic.batches.fetch_add(1, Ordering::Relaxed);
            client.traffic.presence.send(data.len());
        } else {
            client.traffic.control.send(data.len());
        }
        timeout(TIMEOUT, self.socket.send(Message::Binary(data.into())))
            .await
            .map_err(|_| "PRESENCE_WRITE_TIMEOUT")?
            .map_err(|_| LOST)
    }

    fn outcome(&self, id: Uuid, link: &Link, code: u8) -> Result<()> {
        let Some(endpoint) = link.endpoint.upgrade() else {
            return Ok(());
        };
        match code {
            0 => link.tasks.update(Mode::Waiting),
            1 => link.tasks.update(Mode::Due(TaskKind::Security)),
            2 => link.tasks.update(Mode::Due(TaskKind::Report)),
            3 => link.tasks.update(Mode::Expired),
            4 => {
                if let Some(target) = endpoint.presence.targets.lock().unwrap().get(&id) {
                    target.revoked.cancel();
                }
            }
            5 | 6 => link.tasks.update(Mode::Poll),
            _ => return Err(INVALID),
        }
        Ok(())
    }

    fn hints(&mut self, data: &[u8]) -> Result<()> {
        if data.is_empty() || !data.len().is_multiple_of(3) {
            return Err(INVALID);
        }
        for row in data.chunks_exact(3) {
            let key = u16::from_be_bytes([row[0], row[1]]);
            if let Some((id, link)) = self.slots.get(&key) {
                self.outcome(*id, link, row[2])?;
                if row[2] >= 3 {
                    self.ids.remove(id);
                    self.slots.remove(&key);
                    // A personal credential can bind after login verification.
                    // Permanent rejections wait for a later reconciliation.
                    if row[2] == 6 {
                        self.retry_bind = Some(Instant::now() + Duration::from_secs(3));
                    }
                }
            }
        }
        Ok(())
    }

    // At most one request is outstanding. Hints and revocations can be interleaved
    // with any reply and never advance the queue or extend its deadline.
    fn incoming(&mut self, frame: Message, expected: u8) -> Result<Option<Vec<u8>>> {
        let client = self.client()?;
        match frame {
            Message::Text(text) if handle_control(self.client, &text)? => {
                if let Some(endpoint) = self
                    .slots
                    .values()
                    .find_map(|(_, link)| link.endpoint.upgrade())
                {
                    endpoint.invalidate_capabilities();
                }
                client.traffic.control.receive(text.len());
            }
            Message::Binary(bytes) if !bytes.is_empty() => {
                if bytes[0] == 4 {
                    client.traffic.presence.receive(bytes.len());
                } else {
                    client.traffic.control.receive(bytes.len());
                }
                if bytes[0] == 5 {
                    self.hints(&bytes[1..])?;
                } else if bytes[0] == expected && expected != 0 {
                    self.active = Instant::now();
                    return Ok(Some(bytes[1..].to_vec()));
                } else {
                    return Err(INVALID);
                }
            }
            Message::Ping(_) | Message::Pong(_) => {}
            _ => return Err(LOST),
        }
        Ok(None)
    }

    async fn request(&mut self, data: Vec<u8>) -> Result<Vec<u8>> {
        let expected = data[0] + 1;
        self.send(data).await?;
        let until = Instant::now() + TIMEOUT;
        loop {
            let frame = timeout_at(until, self.socket.next())
                .await
                .map_err(|_| "PRESENCE_RECEIPT_TIMEOUT")?
                .and_then(|r| r.ok())
                .ok_or(LOST)?;
            if let Some(reply) = self.incoming(frame, expected)? {
                return Ok(reply);
            }
        }
    }

    async fn sync(&mut self) -> Result<bool> {
        self.retry_bind = None;
        let links = self.client()?.links.lock().unwrap().clone();
        let mut drop_ids = vec![6];
        self.slots.retain(|key, (id, old)| {
            if links.get(id).is_some_and(|link| Arc::ptr_eq(old, link)) {
                return true;
            }
            self.ids.remove(id);
            drop_ids.extend(key.to_be_bytes());
            false
        });
        for part in drop_ids[1..].chunks(MAX_BYTES - 2) {
            self.send([&[6], part].concat()).await?;
        }
        if links.is_empty() {
            return Ok(false);
        }
        let mut bind = vec![1];
        for (id, link) in links {
            if self.ids.contains_key(&id) {
                continue;
            }
            if matches!(*link.tasks.mode.lock().unwrap(), Mode::Expired) {
                continue;
            }
            if link.boot != self.boot {
                link.tasks.update(Mode::Expired);
                continue;
            }
            if bind.len() + 35 > MAX_BYTES {
                self.bind(std::mem::replace(&mut bind, vec![1])).await?;
            }
            self.highest = self.highest.checked_add(1).ok_or("PRESENCE_RENUMBER")?;
            bind.extend(self.highest.to_be_bytes());
            bind.extend(id.as_bytes());
            bind.push(match link.profile {
                Profile::Linux => 1,
                Profile::Mac => 2,
            });
            bind.extend(link.generation.to_be_bytes());
            bind.extend(link.connection.to_be_bytes());
            self.ids.insert(id, self.highest);
            self.slots.insert(self.highest, (id, link));
        }
        if bind.len() > 1 {
            self.bind(bind).await?;
        }
        Ok(true)
    }

    async fn bind(&mut self, data: Vec<u8>) -> Result<()> {
        let rows = (data.len() - 1) / 35;
        let reply = self.request(data).await?;
        if reply.len() != rows * 3
            || !reply.chunks_exact(3).enumerate().all(|(i, row)| {
                u16::from_be_bytes([row[0], row[1]]) as usize
                    == self.highest as usize + 1 - rows + i
            })
        {
            return Err(INVALID);
        }
        self.hints(&reply)
    }

    fn report_key(&self, event: &Report) -> Option<u16> {
        let key = self.ids.get(&event.context_id)?;
        (!self.busy.contains_key(key) && event.binding.ptr_eq(&self.slots[key].1.endpoint))
            .then_some(*key)
    }

    async fn report(&mut self, pending: &mut VecDeque<Report>) -> Result<()> {
        let mut data = vec![3];
        let mut keys = Vec::new();
        // New accounts may have queued an event while their bind is in flight.
        // They must not block established accounts in this batch.
        for event in pending.iter() {
            if let Some(key) = self.report_key(event) {
                data.extend(key.to_be_bytes());
                data.extend(event.seq.to_be_bytes());
                data.push(event.code);
                keys.push((key, event.seq));
                if keys.len() == BATCH {
                    break;
                }
            }
        }
        if keys.is_empty() {
            return Ok(());
        }
        let ack = self.request(data).await?;
        if ack.len() != keys.len() * 11 {
            return Err(INVALID);
        }
        let mut confirmed = BTreeMap::new();
        for (row, (key, seq)) in ack.chunks_exact(11).zip(keys) {
            if row[..2] != key.to_be_bytes() || row[2..10] != seq.to_be_bytes() {
                return Err(INVALID);
            }
            let Some((id, link)) = self.slots.get(&key) else {
                continue;
            };
            match row[10] {
                0 | 1 => {}
                3 | 4 => self.outcome(*id, link, row[10])?,
                5 | 6 => tracing::warn!(operation = "presence", code = "PRESENCE_REJECTED"),
                7 => {
                    self.busy
                        .insert(key, Instant::now() + Duration::from_millis(250));
                    continue;
                }
                _ => return Err(INVALID),
            }
            confirmed.insert((*id, seq), ());
        }
        let count = pending.len();
        for _ in 0..count {
            let event = pending.pop_front().unwrap();
            if confirmed.contains_key(&(event.context_id, event.seq)) {
                let _ = event.done.send(());
            } else {
                pending.push_back(event);
            }
        }
        Ok(())
    }
}

pub(super) async fn exchange(
    socket: Socket,
    client: &Weak<Client>,
    receiver: &mut mpsc::Receiver<Report>,
    pending: &mut VecDeque<Report>,
    delay: &mut Duration,
    changed: &Notify,
) -> Result<()> {
    let mut channel = Channel {
        client,
        socket,
        boot: String::new(),
        highest: 0,
        slots: BTreeMap::new(),
        ids: BTreeMap::new(),
        busy: BTreeMap::new(),
        active: Instant::now(),
        retry_bind: None,
    };
    let text = match timeout(TIMEOUT, channel.socket.next()).await {
        Ok(Some(Ok(Message::Text(text)))) => text,
        Ok(None | Some(Err(_) | Ok(Message::Close(_)))) => return Err(LOST),
        _ => return Err("PRESENCE_HELLO_INVALID"),
    };
    let hello: Hello = serde_json::from_str(&text).map_err(|_| "PRESENCE_HELLO_INVALID")?;
    if hello.kind != "hello" || hello.version != 2 || !(1..=128).contains(&hello.boot_id.len()) {
        return Err("PRESENCE_HELLO_INVALID");
    }
    channel.boot = hello.boot_id;
    {
        let client = channel.client()?;
        client.traffic.control.receive(text.len());
        *client.boot.lock().unwrap() = Some(channel.boot.clone());
        client.boot_changed.notify_one();
    }
    let mut sync_at = Some(Instant::now());
    let mut batch_at = None;
    let mut reconcile = Instant::now() + Duration::from_secs(60);
    loop {
        let now = Instant::now();
        if sync_at.is_some_and(|at| at <= now) || channel.retry_bind.is_some_and(|at| at <= now) {
            if !channel.sync().await? {
                let _ = timeout(TIMEOUT, channel.socket.close(None)).await;
                pending.clear();
                return Ok(());
            }
            sync_at = None;
        }
        pending.retain(|r| r.binding.strong_count() > 0);
        channel.busy.retain(|_, until| *until > now);
        let probe = (channel.active + KEEPALIVE).min(reconcile);
        if now >= probe {
            let full = now >= reconcile;
            let boot = channel.request(vec![7, u8::from(full)]).await?;
            if boot != channel.boot.as_bytes() {
                return Err(INVALID);
            }
            if full {
                reconcile = now + Duration::from_secs(60);
                sync_at = Some(now);
            }
            *delay = RETRY;
            continue;
        }
        let sendable = pending.iter().any(|r| channel.report_key(r).is_some());
        if sendable {
            let due = *batch_at.get_or_insert(now + Duration::from_secs(1));
            if now >= due
                || pending.len() >= BATCH
                || pending.iter().any(|r| {
                    channel.report_key(r).is_some_and(|key| {
                        r.code != 2 || channel.slots[&key].1.tasks.flushing.load(Ordering::Acquire)
                    })
                })
            {
                channel.report(pending).await?;
                *delay = RETRY;
                batch_at = None;
                continue;
            }
        } else {
            batch_at = None;
        }
        let wake = [sync_at, channel.retry_bind, batch_at]
            .into_iter()
            .flatten()
            .chain(channel.busy.values().copied())
            .fold(probe, Instant::min);
        tokio::select! {
            _=sleep_until(wake)=>{},
            _=changed.notified()=>{sync_at.get_or_insert(Instant::now()+Duration::from_millis(25));},
            next=receiver.recv(),if pending.len()<MAX_QUEUED => {
                let Some(event)=next else {return Ok(())};
                pending.push_back(event);
                drain(receiver,pending);
            }
            frame=channel.socket.next()=>{
                channel.incoming(frame.and_then(|r|r.ok()).ok_or(LOST)?,0)?;
            }
        }
    }
}
