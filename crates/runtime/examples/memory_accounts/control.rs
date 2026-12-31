//! Strict in-process signing peer for the optional traffic run.
use super::*;
use futures_util::{SinkExt, StreamExt};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, handshake::derive_accept_key, protocol::Role},
};

type States = Arc<Mutex<HashMap<String, fixture::State>>>;
pub(super) struct Peer {
    mode: String,
    epoch: AtomicU64,
    injected: AtomicBool,
    unavailable_until: Mutex<Option<std::time::Instant>>,
    pub changed: tokio::sync::Notify,
}

struct Binding {
    id: String,
    generation: u64,
    connection: u64,
    notified: bool,
    last: u64,
}

impl Binding {
    fn hint(&mut self, state: &fixture::State) -> u8 {
        let p = state.progress();
        assert_eq!(p["generation"], self.generation);
        assert_eq!(p["connection_generation"], self.connection);
        let ready = if p["security_ready"] == true {
            1
        } else if p["report_ready"] == true {
            2
        } else {
            0
        };
        let send = !self.notified;
        self.notified = ready != 0;
        if send { ready } else { 0 }
    }
}

impl Peer {
    pub fn new(mode: String) -> Self {
        Self {
            mode,
            epoch: AtomicU64::new(0),
            injected: AtomicBool::new(false),
            unavailable_until: Default::default(),
            changed: Default::default(),
        }
    }
    pub fn enabled(&self) -> bool {
        !self.mode.is_empty() && !self.mode.starts_with("legacy")
    }
    pub fn unavailable(&self, websocket: bool) -> bool {
        (websocket || self.mode == "outage")
            && self
                .unavailable_until
                .lock()
                .unwrap()
                .is_some_and(|until| std::time::Instant::now() < until)
    }
    pub fn epoch(&self) -> u64 {
        self.epoch.load(SeqCst)
    }
    pub fn boot(&self) -> String {
        format!("synthetic-{}", self.epoch())
    }
    pub async fn serve(&self, mut stream: TcpStream, header: &str, states: States) {
        let key = header
            .lines()
            .find_map(|line| {
                line.split_once(':')
                    .filter(|(h, _)| h.eq_ignore_ascii_case("sec-websocket-key"))
            })
            .unwrap()
            .1;
        let accept = derive_accept_key(key.trim().as_bytes());
        let response = format!(
            "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        if stream.write_all(response.as_bytes()).await.is_err() {
            return;
        }
        let mut socket = WebSocketStream::from_raw_socket(stream, Role::Server, None).await;
        if self.mode == "lost-hello" && !self.injected.swap(true, SeqCst) {
            tokio::time::sleep(Duration::from_secs(5)).await;
            return;
        }
        let hello = json!({"type":"hello","version":2,"boot_id":self.boot()});
        if socket
            .send(Message::Text(hello.to_string().into()))
            .await
            .is_err()
        {
            return;
        }
        let mut links = HashMap::<u16, Binding>::new();
        let mut dropped_hint = false;
        let inject = tokio::time::sleep(Duration::from_secs(15));
        tokio::pin!(inject);
        loop {
            let reply = tokio::select! {
                _=&mut inject, if !self.injected.load(SeqCst)=>{
                    self.injected.store(true,SeqCst);
                    match self.mode.as_str() {
                        "reconnect"=>return,
                        "outage" | "ws-outage" => {
                            *self.unavailable_until.lock().unwrap() = Some(std::time::Instant::now() + Duration::from_secs(20));
                            return;
                        }
                        "silent"=>{tokio::time::sleep(Duration::from_secs(60)).await;return;},
                        "restart"=>{self.epoch.fetch_add(1,SeqCst);return;},
                        _=>{},
                    }
                    continue;
                }
                _=self.changed.notified()=>{
                    tokio::time::sleep(Duration::from_millis(15)).await;
                    let mut data=vec![5];
                    let states=states.lock().unwrap();
                    for (&key,link) in &mut links {
                        let hint=link.hint(&states[&link.id]);
                        if hint!=0 {data.extend(key.to_be_bytes());data.push(hint);}
                    }
                    if data.len()==1 {continue;}
                    if self.mode=="lost-hint" && data[3]==2 && !dropped_hint {
                        dropped_hint=true;
                        continue;
                    }
                    data
                }
                frame=socket.next()=>{
                    let Some(Ok(Message::Binary(data)))=frame else {return};
                    assert!(data.len()<=4096);
                    let mut out=vec![data[0]+1];
                    let mut states=states.lock().unwrap();
                    match data[0] {
                        1=>for row in data[1..].chunks_exact(35) {
                            let key=u16::from_be_bytes([row[0],row[1]]);
                            let id=uuid::Uuid::from_slice(&row[2..18]).unwrap().to_string();
                            assert_eq!(row[18],2);
                            let mut link=Binding{id:id.clone(),generation:u64::from_be_bytes(row[19..27].try_into().unwrap()),connection:u64::from_be_bytes(row[27..].try_into().unwrap()),notified:false,last:0};
                            out.extend(key.to_be_bytes());
                            out.push(link.hint(&states[&id]));
                            assert!(links.insert(key,link).is_none());
                        },
                        3=>for row in data[1..].chunks_exact(11) {
                            let key=u16::from_be_bytes([row[0],row[1]]);
                            let link=links.get_mut(&key).unwrap();
                            let seq=u64::from_be_bytes(row[2..10].try_into().unwrap());
                            assert!(seq>=link.last && seq>0);
                            assert_eq!(row[10],2);
                            let report=json!({"context_id":link.id,"profile":fixture::PROFILE,"seq":seq,"generation":link.generation,"connection_generation":link.connection,"cmd":sso::D2_HEARTBEAT,"outcome":"success"});
                            states.get_mut(&link.id).unwrap().apply(fixture::presence::PATH,&report);
                            out.extend(&row[..10]);out.push(u8::from(link.last==seq));link.last=seq;
                        },
                        6=>{for row in data[1..].chunks_exact(2) {links.remove(&u16::from_be_bytes([row[0],row[1]]));} continue;},
                        7=>{out.extend(self.boot().as_bytes()); if data[1]==1 {for slot in links.values_mut() {slot.notified=false;} self.changed.notify_one();}},
                        _=>panic!("unexpected opcode"),
                    }
                    out
                }
            };
            if socket.send(Message::Binary(reply.into())).await.is_err() {
                return;
            }
        }
    }
}
