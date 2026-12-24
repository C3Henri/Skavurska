mod assembler;
mod direct;
mod door;
mod gate;
mod link;
mod page;
pub mod protocol;
mod rate;
mod room;
pub mod ticket;
mod tunnel;
mod wire;

use crate::media::capture::Packet;
use door::Door;
pub use gate::shutdown;
use gate::{Gate, Tell};
use protocol::{message, packet, sees, CHUNK, HEAD, MAX_CHUNKS, VERSION};
pub use protocol::{GIF, MULTI, MUTED, NOBODY, OUT, PHOTO, TALKING, TEXT};
use rate::Rate;
use room::{Cached, Core, Joining};
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::HashMap;
use std::net::{Ipv6Addr, SocketAddr, SocketAddrV6, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};
use ticket::Ticket;
use wire::Inbox;

pub const LOST: &str = "Conexão perdida";
const QUEUE: usize = 12;

#[derive(Clone, PartialEq, Debug)]
pub enum Status {
    Connecting,
    Open,
    Failed(&'static str),
    Closed,
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Peer {
    pub id: u8,
    pub name: String,
    pub sharing: bool,
    pub watching: u8,
    pub voice: u8,
    pub photo: Option<Arc<[u8]>>,
}

#[derive(Clone)]
pub struct View {
    pub status: Status,
    pub me: u8,
    pub peers: Vec<Peer>,
    pub invite: Option<String>,
    pub direct: bool,
    pub note: &'static str,
    pub rtt: u32,
    pub meter: Meter,
}

#[derive(Clone, Copy, Default)]
pub struct Meter {
    pub received: u64,
    pub sent: u64,
    pub asked: u64,
    pub limit: u32,
}

pub enum Event {
    Changed,
    Frame { stream: u8, data: Vec<u8>, ts: u32 },
    Key,
    Sound(u8, Vec<u8>),
    Voice(u8, Vec<u8>),
    Chat(u8, u8, Vec<u8>),
}

pub type Handler = Arc<dyn Fn(Event) + Send + Sync>;

pub struct Net {
    core: Arc<Mutex<Core>>,
    sock: Arc<UdpSocket>,
    stop: Arc<AtomicBool>,
    queue: mpsc::SyncSender<Packet>,
    inbox: Inbox,
    gate: Option<Arc<Gate>>,
    on: Handler,
}

fn bind(port: u16) -> std::io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_only_v6(false)?;
    let _ = s.set_recv_buffer_size(8 << 20);
    let _ = s.set_send_buffer_size(4 << 20);
    s.bind(&SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)).into())?;
    s.set_read_timeout(Some(Duration::from_millis(200)))?;
    Ok(s.into())
}

pub fn mapped(a: SocketAddr) -> SocketAddr {
    match a {
        SocketAddr::V4(v) => {
            SocketAddr::V6(SocketAddrV6::new(v.ip().to_ipv6_mapped(), v.port(), 0, 0))
        }
        v => v,
    }
}

impl Net {
    pub fn host(name: &str, password: &str, on: Handler) -> std::io::Result<Self> {
        Self::host_at(Gate::shared()?, name, password, on)
    }

    fn host_at(gate: Arc<Gate>, name: &str, password: &str, on: Handler) -> std::io::Result<Self> {
        let mut net = Self::start(name, password, true, None, on.clone())?;
        let core = net.core.clone();
        let tell: Tell = Arc::new(move |url, note| {
            let mut c = core.lock().unwrap();
            (c.invite, c.note) = (url, note);
            drop(c);
            on(Event::Changed);
        });
        gate.enter(net.inbox.clone(), tell);
        net.gate = Some(gate);
        Ok(net)
    }

    pub fn join(
        wait: Duration,
        name: &str,
        password: &str,
        ticket: &Ticket,
        on: Handler,
    ) -> std::io::Result<Self> {
        let (handshake, msg) = link::knock_as_guest(password, &ticket.secret);
        let mut hello = vec![packet::HELLO, VERSION];
        hello.extend_from_slice(&msg);
        hello.extend_from_slice(&ticket.id);
        hello.resize(64, 0);
        let joining = Joining {
            spake: Some(handshake),
            started: Instant::now(),
        };
        let net = Self::start(name, password, false, Some(joining), on)?;
        wire::connect(
            ticket.url.clone(),
            hello,
            wait,
            net.stop.clone(),
            net.inbox.clone(),
        );
        Ok(net)
    }

    fn start(
        name: &str,
        password: &str,
        host: bool,
        joining: Option<Joining>,
        on: Handler,
    ) -> std::io::Result<Self> {
        let sock = Arc::new(bind(0)?);
        let port = sock.local_addr()?.port();
        let name: String = name.trim().chars().take(14).collect();
        // Contador baseado no relógio: continua crescendo se alguém reabrir o app.
        let unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let core = Arc::new(Mutex::new(Core {
            host,
            password: password.to_string(),
            door: Door::default(),
            status: if host {
                Status::Open
            } else {
                Status::Connecting
            },
            me: if host { 0 } else { NOBODY },
            links: vec![],
            room: vec![Peer {
                id: 0,
                name: name.clone(),
                watching: NOBODY,
                ..Default::default()
            }],
            name,
            joining,
            sharing: false,
            watching: NOBODY,
            cache: HashMap::new(),
            asm: HashMap::new(),
            card: vec![OUT],
            cards: HashMap::new(),
            frame: (unix.as_millis() / 4) as u32 & 0x7fff_ffff,
            rate: Rate::new(),
            invite: None,
            note: "",
            here: vec![],
            seen_at: None,
            said: u32::from_be_bytes(ticket::random()),
            received: 0,
            asked: 0,
            this: Weak::new(),
        }));
        core.lock().unwrap().this = Arc::downgrade(&core);
        let stop = Arc::new(AtomicBool::new(false));
        let (queue, rx) = mpsc::sync_channel::<Packet>(QUEUE);
        let stun = ticket::random::<12>();
        if !crate::local() {
            let (c, s, x) = (core.clone(), sock.clone(), stop.clone());
            thread::spawn(move || {
                c.lock().unwrap().here = direct::local(port);
                direct::ask(&s, &stun, &x);
            });
        }
        let (c, s, f) = (core.clone(), sock.clone(), on.clone());
        let inbox: Inbox = Arc::new(move |w, p| {
            let mut ev = vec![];
            c.lock().unwrap().receive(&s, w, p, &mut ev);
            ev.into_iter().for_each(|e| f(e));
        });

        let (c, s, x, f) = (core.clone(), sock.clone(), stop.clone(), on.clone());
        thread::spawn(move || {
            let mut buf = [0u8; 2048];
            while !x.load(Relaxed) {
                if let Ok((n, from)) = s.recv_from(&mut buf) {
                    let mut ev = vec![];
                    let mut c = c.lock().unwrap();
                    if let Some(a) = direct::answer(&buf[..n], &stun) {
                        c.seen_at = Some(a);
                    } else if n > 29 && buf[0] == packet::DATA {
                        // Por aqui só passa quem já entrou pela sala.
                        c.data(&s, None, Some(from), &buf[..n], &mut ev);
                    }
                    drop(c);
                    ev.into_iter().for_each(|e| f(e));
                }
            }
        });
        let (c, s, x, f) = (core.clone(), sock.clone(), stop.clone(), on.clone());
        thread::spawn(move || {
            let mut beat = Instant::now() - Duration::from_secs(1);
            while !x.load(Relaxed) {
                thread::sleep(Duration::from_millis(3));
                let mut ev = vec![];
                let mut core = c.lock().unwrap();
                core.recover(&s);
                if beat.elapsed() >= Duration::from_millis(200) {
                    beat = Instant::now();
                    core.heartbeat(&s, &mut ev);
                }
                drop(core);
                ev.into_iter().for_each(|e| f(e));
            }
        });
        let (c, s) = (core.clone(), sock.clone());
        thread::spawn(move || {
            while let Ok(p) = rx.recv() {
                send_frame(&c, &s, p);
            }
        });
        Ok(Self {
            core,
            sock,
            stop,
            queue,
            inbox,
            gate: None,
            on,
        })
    }

    pub fn view(&self) -> View {
        let c = self.core.lock().unwrap();
        View {
            status: c.status.clone(),
            me: c.me,
            peers: c.room.clone(),
            invite: c.invite.clone(),
            note: c.note,
            direct: c
                .links
                .iter()
                .filter(|l| !c.host || c.watching == NOBODY || l.peer.id == c.watching & !MULTI)
                .all(|l| l.direct()),
            rtt: c.links.iter().map(|l| l.rtt as u32).max().unwrap_or(0),
            meter: Meter {
                received: c.received,
                sent: c.links.iter().map(|l| l.out.load(Relaxed)).sum(),
                asked: c.asked,
                limit: c.rate.get(),
            },
        }
    }

    // Link para entrar pelo app ou pelo navegador. A chave vai depois do #,
    // que o navegador não manda para servidor nenhum.
    pub fn link(&self) -> Option<String> {
        let mut c = self.core.lock().unwrap();
        let url = c.invite.as_ref()?.replacen("ws", "http", 1);
        Some(format!("{url}/#{}", c.door.token()))
    }

    pub fn share(&self, on: bool) {
        let mut c = self.core.lock().unwrap();
        c.sharing = on;
        c.refresh_room();
        c.pulse(&self.sock);
    }

    pub fn refresh_video(&self) {
        self.core.lock().unwrap().asm.clear();
    }
    pub fn watch(&self, id: u8) {
        let mut c = self.core.lock().unwrap();
        if c.watching != id {
            c.watching = id;
            c.asm.retain(|&i, _| sees(id, i));
            c.refresh_room();
            c.pulse(&self.sock);
        }
    }

    pub fn probe(&self) -> impl Fn() -> (bool, u32) + Send + 'static {
        let core = self.core.clone();
        move || {
            let c = core.lock().unwrap();
            (
                c.sharing
                    && c.room
                        .iter()
                        .any(|p| p.id != c.me && sees(p.watching, c.me)),
                c.rate.get(),
            )
        }
    }

    pub fn card(&self, voice: u8, photo: &[u8]) {
        let mut c = self.core.lock().unwrap();
        c.card = [&[voice], photo].concat();
        c.introduce(&self.sock);
        c.refresh_room();
    }

    pub fn voice(&self) -> impl Fn(Vec<u8>) + Send + 'static {
        self.pipe(message::SOUND)
    }

    pub fn speech(&self) -> impl Fn(Vec<u8>) + Send + 'static {
        self.pipe(message::VOICE)
    }

    fn pipe(&self, kind: u8) -> impl Fn(Vec<u8>) + Send + 'static {
        let (core, sock) = (self.core.clone(), self.sock.clone());
        let pack = Mutex::new(crate::media::sound::Packer::default());
        move |p| {
            let body = pack.lock().unwrap().pack(p);
            let mut c = core.lock().unwrap();
            let speech = kind == message::VOICE;
            if c.me == NOBODY || !(speech && c.card[0] == TALKING || !speech && c.sharing) {
                return;
            }
            let (host, me) = (c.host, c.me);
            let m = [&[kind, me][..], &body].concat();
            for l in c.links.iter_mut().filter(|l| {
                !host || speech && l.peer.voice != OUT || !speech && sees(l.peer.watching, me)
            }) {
                let p = l.seal(&m);
                l.put(&sock, p);
            }
        }
    }

    pub fn say(&self, kind: u8, body: &[u8]) {
        let mut ev = vec![];
        let mut c = self.core.lock().unwrap();
        if c.host {
            c.spread(&self.sock, 0, kind, body, &mut ev);
        } else {
            c.said = c.said.wrapping_add(1);
            let m = [
                &[message::CHAT, c.me][..],
                &c.said.to_be_bytes(),
                &[kind],
                body,
            ]
            .concat();
            if let Some(l) = c.links.first_mut() {
                l.sure(&self.sock, &m);
            }
        }
        drop(c);
        ev.into_iter().for_each(|e| (self.on)(e));
    }

    pub fn sender(&self) -> mpsc::SyncSender<Packet> {
        self.queue.clone()
    }

    pub fn close(&self) {
        if let Some(g) = &self.gate {
            g.leave();
        }
        {
            let mut c = self.core.lock().unwrap();
            for _ in 0..3 {
                for l in &mut c.links {
                    let p = l.seal(&[message::BYE]);
                    l.put(&self.sock, p);
                }
            }
            c.links.clear();
            c.status = Status::Closed;
        }
        self.stop.store(true, Relaxed);
    }
}

fn send_frame(core: &Mutex<Core>, sock: &UdpSocket, p: Packet) {
    let count = p.data.len().div_ceil(CHUNK);
    if count == 0 || count > MAX_CHUNKS {
        return;
    }
    let mut c = core.lock().unwrap();
    if c.me == NOBODY || !c.sharing {
        return;
    }
    let (me, frame) = (c.me, c.frame);
    c.frame += 1;
    let parts: Vec<Arc<[u8]>> = p
        .data
        .chunks(CHUNK)
        .enumerate()
        .map(|(i, d)| {
            let mut m = Vec::with_capacity(HEAD + d.len());
            m.extend_from_slice(&[message::VIDEO, me]);
            m.extend_from_slice(&frame.to_be_bytes());
            m.extend_from_slice(&(i as u16).to_be_bytes());
            m.extend_from_slice(&(count as u16).to_be_bytes());
            m.push(p.key as u8);
            m.extend_from_slice(&p.ts.to_be_bytes());
            m.extend_from_slice(d);
            m.into()
        })
        .collect();
    c.store(
        me,
        frame,
        Cached {
            parts: parts.iter().cloned().map(Some).collect(),
        },
    );
    c.rate.sent(p.data.len());
    drop(c);
    // Quadros-chave são grandes: enviar em rajadas curtas evita encher o roteador.
    for (i, group) in parts.chunks(24).enumerate() {
        if i > 0 {
            thread::sleep(Duration::from_millis(1));
        }
        let mut c = core.lock().unwrap();
        let host = c.host;
        for l in c
            .links
            .iter_mut()
            .filter(|l| !host || sees(l.peer.watching, me))
        {
            for m in group {
                let pkt = l.seal(m);
                l.put(sock, pkt);
            }
        }
    }
}

#[cfg(test)]
mod tests;
