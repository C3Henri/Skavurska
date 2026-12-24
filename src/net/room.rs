use super::assembler::Assembler;
use super::door::{self, Door};
use super::link::{Handshake, Link};
use super::protocol::*;
use super::rate::Rate;
use super::wire::Wire;
use super::{mapped, Event, Peer, Status};
use crate::gifs;
use crate::media::gpu::now_us;
use std::collections::{BTreeMap, HashMap};
use std::net::{Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::{atomic::Ordering::Relaxed, Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(8);
const HISTORY: usize = 90;

pub(super) struct Joining {
    pub(super) spake: Option<Handshake>,
    pub(super) started: Instant,
}

#[derive(Default)]
pub(super) struct Cached {
    pub(super) parts: Vec<Option<Arc<[u8]>>>,
}

pub(super) struct Core {
    pub(super) host: bool,
    pub(super) name: String,
    pub(super) password: String,
    pub(super) door: Door,
    pub(super) status: Status,
    pub(super) me: u8,
    pub(super) links: Vec<Link>,
    pub(super) room: Vec<Peer>,
    pub(super) joining: Option<Joining>,
    pub(super) sharing: bool,
    pub(super) watching: u8,
    pub(super) cache: HashMap<u8, BTreeMap<u32, Cached>>,
    pub(super) asm: HashMap<u8, Assembler>,
    pub(super) card: Vec<u8>,
    pub(super) cards: HashMap<u8, Vec<u8>>,
    pub(super) frame: u32,
    pub(super) rate: Rate,
    pub(super) invite: Option<String>,
    pub(super) note: &'static str,
    pub(super) here: Vec<SocketAddr>,
    pub(super) seen_at: Option<SocketAddr>,
    pub(super) said: u32,
    pub(super) received: u64,
    pub(super) asked: u64,
    pub(super) this: Weak<Mutex<Core>>,
}

impl Core {
    pub(super) fn store(&mut self, stream: u8, frame: u32, c: Cached) {
        let s = self.cache.entry(stream).or_default();
        s.insert(frame, c);
        while s.len() > HISTORY {
            s.pop_first();
        }
    }

    pub(super) fn receive(
        &mut self,
        sock: &UdpSocket,
        from: &Arc<Wire>,
        pkt: &[u8],
        ev: &mut Vec<Event>,
    ) {
        if self.status == Status::Closed {
            return;
        }
        self.received += pkt.len() as u64;
        match pkt.first() {
            Some(&packet::HELLO) if self.host && pkt.len() == 64 => {
                self.door.hello(&self.password, from, pkt)
            }
            Some(&packet::REPLY) if !self.host => self.reply(sock, from, pkt),
            Some(&packet::DATA) if pkt.len() > 29 => self.data(sock, Some(from), None, pkt, ev),
            Some(&packet::REFUSED)
                if !self.host && pkt.len() == 6 && self.status == Status::Connecting =>
            {
                let known = self
                    .links
                    .first()
                    .is_some_and(|l| l.session.to_be_bytes() == pkt[1..5]);
                if known {
                    self.status = Status::Failed(match pkt[5] {
                        2 => "Senha errada",
                        _ => "Sala cheia",
                    });
                    ev.push(Event::Changed);
                }
            }
            _ => {}
        }
    }

    fn reply(&mut self, sock: &UdpSocket, from: &Arc<Wire>, pkt: &[u8]) {
        let Some(j) = &mut self.joining else { return };
        if pkt.len() != 34 {
            return;
        }
        let Some(Ok(secret)) = j.spake.take().map(|s| s.finish(&pkt[1..])) else {
            return;
        };
        let session = u32::from_be_bytes([pkt[2], pkt[3], pkt[4], pkt[5]]);
        self.links = vec![Link::new(from.clone(), session, &secret, false)];
        self.pulse(sock);
    }

    pub(super) fn data(
        &mut self,
        sock: &UdpSocket,
        wire: Option<&Arc<Wire>>,
        udp: Option<SocketAddr>,
        pkt: &[u8],
        ev: &mut Vec<Event>,
    ) {
        let session = u32::from_be_bytes(pkt[1..5].try_into().unwrap());
        if let (true, Some(from)) = (self.host, wire) {
            if let Some(p) = self.door.take(session) {
                return self.admit(sock, from, p.link, pkt, ev);
            }
        }
        let Some(i) = self.links.iter().position(|l| l.session == session) else {
            return;
        };
        let Some(msg) = self.links[i].open(pkt) else {
            return;
        };
        if let Some(a) = udp {
            self.links[i].udp = Some((a, Instant::now()));
        }
        if self.status == Status::Connecting {
            self.status = Status::Open;
            self.joining = None;
            ev.push(Event::Changed);
            self.introduce(sock);
        }
        self.message(sock, i, msg, ev);
    }

    fn admit(
        &mut self,
        sock: &UdpSocket,
        from: &Arc<Wire>,
        mut link: Link,
        pkt: &[u8],
        ev: &mut Vec<Event>,
    ) {
        let refuse = |why: u8| {
            from.send([&[packet::REFUSED][..], &pkt[1..5], &[why]].concat());
        };
        let Some(msg) = link.open(pkt) else {
            self.door.wrong();
            return refuse(2);
        };
        let taken: Vec<_> = self
            .links
            .iter()
            .map(|l| (l.peer.id, l.last_rx.elapsed()))
            .collect();
        let Some(slot) = door::seat(&taken) else {
            return refuse(3);
        };
        self.door.welcomed();
        from.known.store(true, Relaxed);
        self.links.retain(|l| l.peer.id != slot);
        self.cache.remove(&slot);
        self.cards.remove(&slot);
        link.peer.id = slot;
        link.peer.name = "...".into();
        self.links.push(link);
        self.message(sock, self.links.len() - 1, msg, ev);
        self.pulse(sock);
        // A vaga pode ter sido de outra pessoa: apaga a foto dela para todos.
        self.show_card(sock, slot);
        self.introduce(sock);
        for (id, card) in self.cards.clone() {
            if let Some(l) = self.links.last_mut().filter(|_| id != slot) {
                l.sure(sock, &[&[message::CARD, id][..], &card].concat());
            }
        }
        ev.push(Event::Changed);
    }

    fn message(&mut self, sock: &UdpSocket, i: usize, m: Vec<u8>, ev: &mut Vec<Event>) {
        match m.first().copied() {
            Some(message::PING) => {
                if self.ping(i, &m).is_some() {
                    let old = self.room.clone();
                    self.refresh_room();
                    if old != self.room {
                        ev.push(Event::Changed);
                    }
                }
            }
            Some(message::VIDEO) if m.len() > HEAD => self.fragment(sock, i, m, ev),
            Some(message::RESEND) if m.len() >= 8 => self.resend(sock, i, &m),
            Some(message::KEY) if m.len() == 2 => {
                if m[1] == self.me {
                    ev.push(Event::Key);
                } else if self.host {
                    self.pass_on(sock, m[1], &m);
                }
            }
            // Som: repassado na hora e sem reenvio, porque atrasado não serve.
            Some(message::SOUND) if m.len() > 8 && m.len() < 1200 => {
                let stream = m[1];
                if self.host {
                    if stream != self.links[i].peer.id {
                        return;
                    }
                    for l in self
                        .links
                        .iter_mut()
                        .filter(|l| sees(l.peer.watching, stream) && l.peer.id != stream)
                    {
                        let p = l.seal(&m);
                        l.put(sock, p);
                    }
                }
                if stream <= GUESTS && sees(self.watching, stream) && stream != self.me {
                    ev.push(Event::Sound(stream, m[2..].to_vec()));
                }
            }
            // Voz: só entre quem entrou na conversa.
            Some(message::VOICE) if m.len() > 8 && m.len() < 1200 => {
                let from = m[1];
                if self.host {
                    let p = &self.links[i].peer;
                    if from != p.id || p.voice != TALKING {
                        return;
                    }
                    for l in &mut self.links {
                        if l.peer.id != from && l.peer.voice != OUT {
                            let p = l.seal(&m);
                            l.put(sock, p);
                        }
                    }
                }
                if self.card[0] != OUT && from <= GUESTS && from != self.me {
                    ev.push(Event::Voice(from, m[2..].to_vec()));
                }
            }
            Some(message::CARD) if (3..=3 + PHOTO).contains(&m.len()) && m[2] <= MUTED => {
                let id = if self.host {
                    self.links[i].peer.id
                } else {
                    m[1]
                };
                if id > GUESTS || self.host && !self.links[i].calm() {
                    return;
                }
                self.cards.insert(id, m[2..].to_vec());
                if self.host {
                    self.show_card(sock, id);
                }
                self.refresh_room();
                ev.push(Event::Changed);
            }
            Some(message::CHAT) if m.len() >= 7 && m.len() <= 760 => {
                let id = u32::from_be_bytes(m[2..6].try_into().unwrap());
                let l = &mut self.links[i];
                if l.ids.contains(&id) {
                    return;
                }
                l.ids.push_front(id);
                l.ids.truncate(32);
                if !self.host {
                    ev.push(Event::Chat(m[1], m[6], m[7..].to_vec()));
                } else if l.calm() {
                    let from = l.peer.id;
                    self.spread(sock, from, m[6], &m[7..], ev);
                }
            }
            Some(message::SEARCH) if self.host && m.len() < 600 && self.links[i].calm() => {
                self.search(i, m)
            }
            Some(message::ADDRESSES) => {
                let mut v = vec![];
                for c in m[1..].as_chunks::<18>().0.iter().take(6) {
                    let ip: [u8; 16] = c[..16].try_into().unwrap();
                    v.push(SocketAddr::new(
                        Ipv6Addr::from(ip).into(),
                        u16::from_be_bytes([c[16], c[17]]),
                    ));
                }
                self.links[i].candidates = v;
            }
            Some(message::KNOCK) if m.len() == 2 => self.links[i].both = m[1] == 1,
            Some(message::BYE) => {
                if self.host {
                    let l = self.links.remove(i);
                    self.cache.remove(&l.peer.id);
                    self.refresh_room();
                } else {
                    self.status = Status::Failed("A sala fechou");
                    self.links.clear();
                }
                ev.push(Event::Changed);
            }
            _ => {}
        }
    }

    fn show_card(&mut self, sock: &UdpSocket, id: u8) {
        let card = self.cards.get(&id).map_or(&[OUT][..], |c| c);
        let m = [&[message::CARD, id][..], card].concat();
        for l in self.links.iter_mut().filter(|l| l.peer.id != id) {
            l.sure(sock, &m);
        }
    }

    // Manda aos outros a própria foto e se está na conversa por voz.
    pub(super) fn introduce(&mut self, sock: &UdpSocket) {
        if self.host {
            self.cards.insert(0, self.card.clone());
            self.show_card(sock, 0);
        } else if let Some(l) = self
            .links
            .first_mut()
            .filter(|_| self.status == Status::Open)
        {
            l.sure(sock, &[&[message::CARD, 0][..], &self.card].concat());
        }
    }

    fn dress(&mut self) {
        let (me, none) = (self.me, vec![OUT]);
        for p in &mut self.room {
            let c = if p.id == me {
                &self.card
            } else {
                self.cards.get(&p.id).unwrap_or(&none)
            };
            p.voice = c[0];
            if p.photo.as_deref().unwrap_or(&[]) != &c[1..] {
                p.photo = (c.len() > 1).then(|| c[1..].into());
            }
        }
    }

    fn pass_on(&mut self, sock: &UdpSocket, id: u8, m: &[u8]) {
        if let Some(l) = self.links.iter_mut().find(|l| l.peer.id == id) {
            let p = l.seal(m);
            l.put(sock, p);
        }
    }

    fn search(&self, i: usize, m: Vec<u8>) {
        let (this, session) = (self.this.clone(), self.links[i].session);
        thread::spawn(move || {
            let q = String::from_utf8_lossy(&m[1..]).to_string();
            let mut out = [&[message::SEARCH][..], q.as_bytes()].concat();
            for u in gifs::find(&q).unwrap_or_default() {
                if out.len() + u.len() < 6000 {
                    out.push(b'\n');
                    out.extend_from_slice(u.as_bytes());
                }
            }
            let Some(core) = this.upgrade() else { return };
            let mut c = core.lock().unwrap();
            if let Some(l) = c.links.iter_mut().find(|l| l.session == session) {
                let p = l.seal(&out);
                l.wire.send(p);
            }
        });
    }

    pub(super) fn spread(
        &mut self,
        sock: &UdpSocket,
        from: u8,
        kind: u8,
        body: &[u8],
        ev: &mut Vec<Event>,
    ) {
        let text = std::str::from_utf8(body).unwrap_or("");
        match kind {
            TEXT if !text.trim().is_empty() && body.len() <= 720 => {}
            GIF if gifs::allowed(text) => {}
            _ => return,
        }
        self.said = self.said.wrapping_add(1);
        let m = [
            &[message::CHAT, from][..],
            &self.said.to_be_bytes(),
            &[kind],
            body,
        ]
        .concat();
        for l in &mut self.links {
            l.sure(sock, &m);
        }
        ev.push(Event::Chat(from, kind, body.to_vec()));
    }

    fn upstream(&mut self, sock: &UdpSocket, stream: u8, m: &[u8]) {
        if self.host {
            self.pass_on(sock, stream, m);
        } else if let Some(l) = self.links.first_mut() {
            let p = l.seal(m);
            l.put(sock, p);
        }
    }

    // Ping: [0][ts 4][eco 4][espera us 4][perda 2][congestionado 1] + estado
    pub(super) fn pulse(&mut self, sock: &UdpSocket) {
        let (host, sharing, watching) = (self.host, self.sharing, self.watching);
        let room = self.room.clone();
        let congested: Vec<bool> = self
            .links
            .iter()
            .map(|l| self.stream_congested(l.peer.id))
            .collect();
        for (l, cong) in self.links.iter_mut().zip(congested) {
            let mut m = vec![message::PING];
            m.extend_from_slice(&now_us().to_be_bytes());
            let (ts, wait) = l
                .echo
                .map_or((0, 0), |(t, at)| (t, at.elapsed().as_micros() as u32));
            m.extend_from_slice(&ts.to_be_bytes());
            m.extend_from_slice(&wait.to_be_bytes());
            m.extend_from_slice(&l.loss().to_be_bytes());
            m.push(cong as u8);
            let mut person = |p: &Peer| {
                m.extend_from_slice(&[p.id, p.sharing as u8, p.watching, p.name.len() as u8]);
                m.extend_from_slice(p.name.as_bytes());
            };
            if host {
                room.iter().for_each(&mut person);
                m.push(l.peer.id);
            } else {
                person(&Peer {
                    id: 0,
                    name: self.name.clone(),
                    sharing,
                    watching,
                    ..Default::default()
                });
            }
            let p = l.seal(&m);
            l.put(sock, p);
        }
    }

    fn choked(&self, l: &Link) -> bool {
        !l.direct() && l.wire.waiting() as f32 > (self.rate.get().max(8_000_000) / 8) as f32 * 0.12
    }

    fn stream_congested(&self, stream: u8) -> bool {
        self.links
            .iter()
            .any(|l| (l.congested || self.choked(l)) && sees(l.peer.watching, stream))
    }

    fn ping(&mut self, i: usize, m: &[u8]) -> Option<()> {
        let word = |a: usize| Some(u32::from_be_bytes(m.get(a..a + 4)?.try_into().ok()?));
        let (ts, echo, wait) = (word(1)?, word(5)?, word(9)?);
        let loss = u16::from_be_bytes([*m.get(13)?, *m.get(14)?]);
        let l = &mut self.links[i];
        l.echo = Some((ts, Instant::now()));
        if echo != 0 {
            let r = now_us().wrapping_sub(echo).wrapping_sub(wait) as f32 / 1000.0;
            if r < 5000.0 {
                l.rtt = if l.rtt == 0.0 {
                    r
                } else {
                    l.rtt * 0.7 + r * 0.3
                };
                // O mínimo envelhece: a rota pode mudar no meio da conversa.
                l.min_rtt = (l.min_rtt * 1.002).min(r);
            }
        }
        l.congested = loss > 30 || l.rtt > l.min_rtt + 50.0;
        l.remote_congested = *m.get(15)? != 0;
        let mut at = 16;
        let mut people = vec![];
        while m.len() >= at + 4 {
            let n = m[at + 3] as usize;
            let name = String::from_utf8_lossy(m.get(at + 4..at + 4 + n)?)
                .chars()
                .take(14)
                .collect();
            people.push(Peer {
                id: m[at],
                sharing: m[at + 1] != 0,
                watching: m[at + 2],
                name,
                ..Default::default()
            });
            at += 4 + n;
        }
        if self.host {
            let p = people.pop()?;
            let id = self.links[i].peer.id;
            let voice = self.cards.get(&id).map_or(OUT, |c| c[0]);
            self.links[i].peer = Peer { id, voice, ..p };
        } else {
            self.me = *m.last()?;
            self.room = people;
        }
        Some(())
    }

    pub(super) fn refresh_room(&mut self) {
        if self.host {
            let links = &mut self.links;
            self.cards
                .retain(|id, _| *id == 0 || links.iter().any(|l| l.peer.id == *id));
            for l in links {
                l.peer.voice = self.cards.get(&l.peer.id).map_or(OUT, |c| c[0]);
            }
            let mut r = vec![Peer {
                id: 0,
                name: self.name.clone(),
                sharing: self.sharing,
                watching: self.watching,
                ..Default::default()
            }];
            r.extend(self.links.iter().map(|l| l.peer.clone()));
            r.sort_by_key(|p| p.id);
            self.room = r;
        } else {
            let me = self.me;
            if let Some(p) = self.room.iter_mut().find(|p| p.id == me) {
                p.sharing = self.sharing;
                p.watching = self.watching;
            }
        }
        self.dress();
    }

    pub(super) fn heartbeat(&mut self, sock: &UdpSocket, ev: &mut Vec<Event>) {
        if let Some(j) = &self.joining {
            if self.status == Status::Connecting && j.started.elapsed() > Duration::from_secs(25) {
                self.status = Status::Failed("Sala não encontrada");
                ev.push(Event::Changed);
            }
        }
        let before = self.links.len();
        self.links.retain(|l| {
            let quiet = l.last_rx.elapsed();
            // Túnel fechado e sem caminho direto: caiu, não adianta esperar.
            quiet < TIMEOUT
                && !(l.wire.closed.load(Relaxed)
                    && !l.direct()
                    && quiet > Duration::from_millis(1500))
        });
        if self.links.len() != before {
            if !self.host && self.status == Status::Open {
                self.status = Status::Failed("Conexão perdida");
            }
            self.refresh_room();
            ev.push(Event::Changed);
        }
        if !matches!(self.status, Status::Failed(_) | Status::Closed) {
            self.pulse(sock);
            self.reach(sock);
        }
        self.adapt();
    }

    fn reach(&mut self, sock: &UdpSocket) {
        let mut m = vec![message::ADDRESSES];
        for a in self.seen_at.iter().chain(&self.here) {
            if let SocketAddr::V6(v) = mapped(*a) {
                m.extend_from_slice(&v.ip().octets());
                m.extend_from_slice(&v.port().to_be_bytes());
            }
        }
        for l in &mut self.links {
            if m.len() > 1 && !l.direct() {
                let p = l.seal(&m);
                l.wire.send(p);
            }
            // Só para teste: obriga o vídeo a passar pelo túnel.
            if std::env::var_os("SKAVURSKA_RELAY").is_none() {
                l.knock(sock);
            }
            let now = l.direct();
            if now != l.was_direct {
                // Outro caminho, outro tempo de ida e volta.
                l.was_direct = now;
                (l.rtt, l.min_rtt, l.congested) = (0.0, f32::MAX, false);
                if std::env::var_os("SKAVURSKA_LOG").is_some() {
                    eprintln!("caminho: {}", if now { "direto" } else { "tunel" });
                }
            }
        }
    }

    fn adapt(&mut self) {
        if !self.sharing {
            return self.rate.idle();
        }
        let congested = if self.host {
            self.stream_congested(0)
        } else {
            self.links
                .iter()
                .any(|l| l.congested || l.remote_congested || self.choked(l))
        };
        let far = self
            .links
            .iter()
            .filter(|l| (!self.host || sees(l.peer.watching, 0)) && !l.direct())
            .count();
        self.rate.adapt(congested, far as u32);
    }

    fn fragment(&mut self, sock: &UdpSocket, i: usize, m: Vec<u8>, ev: &mut Vec<Event>) {
        let stream = m[1];
        let frame = u32::from_be_bytes(m[2..6].try_into().unwrap());
        let idx = u16::from_be_bytes([m[6], m[7]]) as usize;
        let count = u16::from_be_bytes([m[8], m[9]]) as usize;
        if stream > GUESTS || idx >= count || count > MAX_CHUNKS {
            return;
        }
        if self.host {
            // Cada um só pode enviar a própria tela.
            if stream != self.links[i].peer.id {
                return;
            }
            let s = self.cache.entry(stream).or_default();
            let c = s.entry(frame).or_default();
            c.parts.resize(count.max(c.parts.len()), None);
            if c.parts[idx].is_some() {
                return;
            }
            c.parts[idx] = Some(m.as_slice().into());
            while s.len() > HISTORY {
                s.pop_first();
            }
            for l in self
                .links
                .iter_mut()
                .filter(|l| sees(l.peer.watching, stream) && l.peer.id != stream)
            {
                let p = l.seal(&m);
                l.put(sock, p);
            }
        }
        if stream <= GUESTS && sees(self.watching, stream) && stream != self.me {
            self.asm
                .entry(stream)
                .or_default()
                .push(stream, frame, idx, count, &m, ev);
        }
    }

    // Pedido de reenvio: [2][stream][quadro 4][índices 2...]; 0xFFFF = todos.
    fn resend(&mut self, sock: &UdpSocket, i: usize, m: &[u8]) {
        let stream = m[1];
        let frame = u32::from_be_bytes(m[2..6].try_into().unwrap());
        let mut miss = m[..6].to_vec();
        let have = self.cache.get(&stream).and_then(|s| s.get(&frame));
        let mut out: Vec<Arc<[u8]>> = vec![];
        for c in m[6..].as_chunks::<2>().0 {
            let idx = u16::from_be_bytes([c[0], c[1]]);
            match have {
                Some(f) if idx == u16::MAX => {
                    out.extend(f.parts.iter().flatten().take(200).cloned())
                }
                Some(f) => match f.parts.get(idx as usize) {
                    Some(Some(p)) => out.push(p.clone()),
                    _ => miss.extend_from_slice(c),
                },
                None => miss.extend_from_slice(c),
            }
        }
        for p in out {
            let l = &mut self.links[i];
            let pkt = l.seal(&p);
            l.put(sock, pkt);
        }
        if miss.len() > 6 && self.host && stream != 0 {
            self.pass_on(sock, stream, &miss);
        }
    }

    pub(super) fn recover(&mut self, sock: &UdpSocket) {
        if self.watching == NOBODY || self.links.is_empty() {
            return;
        }
        let retry = Duration::from_millis(
            (self.links.iter().map(|l| l.rtt).fold(0., f32::max) * 1.3).clamp(15., 150.) as u64,
        );
        for stream in 0..=GUESTS {
            if stream == self.me
                || !sees(self.watching, stream)
                || !self.room.iter().any(|p| p.id == stream && p.sharing)
            {
                self.asm.remove(&stream);
                continue;
            }
            let asm = self.asm.entry(stream).or_default();
            let mut requests = asm.missing(retry);
            self.asked += requests
                .iter()
                .map(|m| (m.len() as u64 - 6) / 2)
                .sum::<u64>();
            if asm.needs_key() {
                asm.asked_key = Some(Instant::now());
                requests.push(vec![message::KEY, stream]);
            }
            for mut msg in requests.drain(..) {
                msg[1] = stream;
                self.upstream(sock, stream, &msg)
            }
        }
    }
}
