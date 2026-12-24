use super::protocol::{message, packet, NOBODY};
use super::wire::Wire;
use super::Peer;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::ChaCha20Poly1305;
use hkdf::Hkdf;
use sha2::Sha256;
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::collections::VecDeque;
use std::net::{SocketAddr, UdpSocket};
use std::sync::{
    atomic::{AtomicU64, Ordering::Relaxed},
    Arc,
};
use std::time::{Duration, Instant};

// Pacotes fora de ordem aceitos: o chat vem pelo túnel, atrás do vídeo direto.
const WORDS: usize = 256;

pub(super) type Handshake = Spake2<Ed25519Group>;

// Senha digitada + chave do convite: uma sem a outra não entra.
fn secret_of(password: &str, key: &[u8; 32]) -> Password {
    Password::new([&key[..], password.trim().as_bytes()].concat())
}

fn sides() -> (Identity, Identity) {
    (
        Identity::new(b"skavurska entra"),
        Identity::new(b"skavurska sala"),
    )
}

pub(super) fn knock_as_guest(password: &str, key: &[u8; 32]) -> (Handshake, Vec<u8>) {
    let (a, b) = sides();
    Handshake::start_a(&secret_of(password, key), &a, &b)
}

pub(super) fn answer_as_host(password: &str, key: &[u8; 32]) -> (Handshake, Vec<u8>) {
    let (a, b) = sides();
    Handshake::start_b(&secret_of(password, key), &a, &b)
}

pub(super) struct Link {
    pub(super) wire: Arc<Wire>,
    pub(super) udp: Option<(SocketAddr, Instant)>,
    pub(super) both: bool,
    pub(super) was_direct: bool,
    pub(super) candidates: Vec<SocketAddr>,
    pub(super) session: u32,
    pub(super) tx: ChaCha20Poly1305,
    pub(super) rx: ChaCha20Poly1305,
    pub(super) sent: u64,
    pub(super) top: u64,
    pub(super) window: [u64; WORDS],
    pub(super) got: u64,
    pub(super) mark: (u64, u64),
    pub(super) last_rx: Instant,
    pub(super) echo: Option<(u32, Instant)>,
    pub(super) out: AtomicU64,
    pub(super) rtt: f32,
    pub(super) min_rtt: f32,
    pub(super) congested: bool,
    pub(super) remote_congested: bool,
    pub(super) peer: Peer,
    pub(super) ids: VecDeque<u32>,
    pub(super) talk: (Instant, u32),
}

impl Drop for Link {
    fn drop(&mut self) {
        // O que já está na fila ainda sai antes de a conexão fechar.
        self.wire.closed.store(true, Relaxed);
    }
}

impl Link {
    pub(super) fn new(wire: Arc<Wire>, session: u32, secret: &[u8], host: bool) -> Self {
        let hk = Hkdf::<Sha256>::new(None, secret);
        let key = |label: &[u8]| {
            let mut k = [0u8; 32];
            hk.expand(label, &mut k).expect("tamanho fixo");
            ChaCha20Poly1305::new(&k.into())
        };
        let (up, down) = (key(b"skavurska up"), key(b"skavurska down"));
        let (tx, rx) = if host { (down, up) } else { (up, down) };
        Self {
            wire,
            udp: None,
            both: false,
            was_direct: false,
            candidates: vec![],
            session,
            tx,
            rx,
            sent: 0,
            top: 0,
            window: [0; WORDS],
            got: 0,
            mark: (0, 0),
            last_rx: Instant::now(),
            echo: None,
            out: AtomicU64::new(0),
            rtt: 0.0,
            min_rtt: f32::MAX,
            congested: false,
            remote_congested: false,
            ids: VecDeque::new(),
            talk: (Instant::now(), 0),
            peer: Peer {
                watching: NOBODY,
                ..Default::default()
            },
        }
    }

    pub(super) fn heard(&self) -> bool {
        self.udp
            .is_some_and(|(_, t)| t.elapsed() < Duration::from_millis(1500))
    }

    pub(super) fn direct(&self) -> bool {
        self.both && self.heard()
    }

    pub(super) fn put(&self, sock: &UdpSocket, p: Vec<u8>) {
        self.out.fetch_add(p.len() as u64, Relaxed);
        match self.udp {
            Some((a, _)) if self.direct() => {
                let _ = sock.send_to(&p, a);
            }
            _ => self.wire.send(p),
        }
    }

    // Para o que não pode se perder: pelo túnel, que entrega tudo e em ordem.
    pub(super) fn sure(&mut self, sock: &UdpSocket, m: &[u8]) {
        if !self.wire.closed.load(Relaxed) {
            let p = self.seal(m);
            return self.wire.send(p);
        }
        for _ in 0..3 {
            let p = self.seal(m);
            self.put(sock, p);
        }
    }

    pub(super) fn calm(&mut self) -> bool {
        if self.talk.0.elapsed() > Duration::from_secs(10) {
            self.talk = (Instant::now(), 0);
        }
        self.talk.1 += 1;
        self.talk.1 <= 20
    }

    pub(super) fn knock(&mut self, sock: &UdpSocket) {
        let p = self.seal(&[message::KNOCK, self.heard() as u8]);
        let to = match self.udp {
            Some((a, _)) if self.heard() => vec![a],
            _ => self.candidates.clone(),
        };
        for a in to {
            let _ = sock.send_to(&p, a);
        }
    }

    pub(super) fn seal(&mut self, msg: &[u8]) -> Vec<u8> {
        self.sent += 1;
        let mut out = Vec::with_capacity(13 + msg.len() + 16);
        out.push(packet::DATA);
        out.extend_from_slice(&self.session.to_be_bytes());
        out.extend_from_slice(&self.sent.to_be_bytes());
        let body = self
            .tx
            .encrypt(&nonce(self.sent), Payload { msg, aad: &out })
            .expect("cifra");
        out.extend_from_slice(&body);
        out
    }

    pub(super) fn open(&mut self, pkt: &[u8]) -> Option<Vec<u8>> {
        let n = u64::from_be_bytes(pkt.get(5..13)?.try_into().ok()?);
        let size = self.window.len() as u64 * 64;
        let (word, bit) = ((n / 64) as usize % WORDS, 1u64 << (n % 64));
        if n == 0 || n + size - 64 <= self.top || (n <= self.top && self.window[word] & bit != 0) {
            return None;
        }
        let msg = self
            .rx
            .decrypt(
                &nonce(n),
                Payload {
                    msg: &pkt[13..],
                    aad: &pkt[..13],
                },
            )
            .ok()?;
        if n > self.top {
            let (from, to) = (self.top / 64 + 1, n / 64);
            for w in from..=to.min(from + WORDS as u64 - 1) {
                self.window[w as usize % WORDS] = 0;
            }
            self.top = n;
        }
        self.window[word] |= bit;
        self.got += 1;
        self.last_rx = Instant::now();
        Some(msg)
    }

    pub(super) fn loss(&mut self) -> u16 {
        let (top, got) = (self.top - self.mark.0, self.got - self.mark.1);
        self.mark = (self.top, self.got);
        if top < 20 {
            0
        } else {
            (top.saturating_sub(got) * 1000 / top) as u16
        }
    }
}

fn nonce(n: u64) -> chacha20poly1305::Nonce {
    let mut b = [0u8; 12];
    b[4..].copy_from_slice(&n.to_be_bytes());
    b.into()
}
