use std::io::{Error, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};
use tungstenite::{stream::MaybeTlsStream, Message, WebSocket};

const FULL: usize = 1_500_000;

pub struct Wire {
    tx: mpsc::Sender<Vec<u8>>,
    queued: AtomicUsize,
    pub known: AtomicBool,
    pub closed: AtomicBool,
}

pub type Inbox = Arc<dyn Fn(&Arc<Wire>, &[u8]) + Send + Sync>;

impl Wire {
    fn new() -> (Arc<Self>, mpsc::Receiver<Vec<u8>>) {
        let (tx, rx) = mpsc::channel();
        (
            Arc::new(Self {
                tx,
                queued: 0.into(),
                known: false.into(),
                closed: false.into(),
            }),
            rx,
        )
    }

    pub fn waiting(&self) -> usize {
        self.queued.load(Relaxed)
    }

    pub fn send(&self, p: Vec<u8>) {
        if p.len() < 800 || self.queued.load(Relaxed) < FULL {
            self.queued.fetch_add(p.len(), Relaxed);
            let _ = self.tx.send(p);
        }
    }
}

// Fila curta no Windows: o engasgo aparece na hora, em vez de virar atraso.
fn snug(s: &TcpStream) {
    let _ = socket2::SockRef::from(s).set_send_buffer_size(256 << 10);
}

fn pump<S: Read + Write>(
    mut ws: WebSocket<S>,
    wire: &Arc<Wire>,
    rx: mpsc::Receiver<Vec<u8>>,
    stop: &AtomicBool,
    inbox: &Inbox,
) {
    let blocked = |e: &tungstenite::Error| matches!(e, tungstenite::Error::Io(e) if e.kind() == ErrorKind::WouldBlock);
    let born = Instant::now();
    let (mut last, mut beat) = (Instant::now(), Instant::now());
    loop {
        // Ao sair, ainda dá tempo de a despedida ir embora.
        let bye = stop.load(Relaxed) || wire.closed.load(Relaxed);
        let mut busy = false;
        let ready = match ws.flush() {
            Ok(()) => true,
            Err(e) if blocked(&e) => false,
            Err(_) => break,
        };
        if ready {
            // Com o vídeo indo direto, o túnel ficaria mudo e a Cloudflare o fecharia.
            if beat.elapsed() > Duration::from_secs(25) {
                beat = Instant::now();
                let _ = ws.write(Message::Ping(vec![].into()));
            }
            for p in rx.try_iter().take(64) {
                wire.queued.fetch_sub(p.len(), Relaxed);
                busy = true;
                match ws.write(Message::Binary(p.into())) {
                    Ok(()) => {}
                    Err(e) if blocked(&e) => {}
                    Err(_) => return wire.closed.store(true, Relaxed),
                }
            }
            if bye && !busy {
                break;
            }
        }
        for _ in 0..128 {
            match ws.read() {
                Ok(Message::Binary(b)) => {
                    busy = true;
                    inbox(wire, &b);
                }
                Ok(Message::Close(_)) => return wire.closed.store(true, Relaxed),
                Ok(_) => {}
                Err(e) if blocked(&e) => break,
                Err(_) => return wire.closed.store(true, Relaxed),
            }
        }
        // Visita sem convite válido não fica pendurada.
        if !wire.known.load(Relaxed) && born.elapsed() > Duration::from_secs(15) {
            break;
        }
        if busy {
            last = Instant::now();
        } else if bye && last.elapsed() > Duration::from_secs(1) {
            break;
        } else {
            thread::sleep(Duration::from_millis(1));
        }
    }
    wire.closed.store(true, Relaxed);
}

pub fn serve(stop: Arc<AtomicBool>, inbox: Inbox) -> std::io::Result<u16> {
    let l = TcpListener::bind("127.0.0.1:0")?;
    let port = l.local_addr()?.port();
    l.set_nonblocking(true)?;
    let count = Arc::new(AtomicUsize::new(0));
    thread::spawn(move || {
        while !stop.load(Relaxed) {
            let Ok((s, _)) = l.accept() else {
                thread::sleep(Duration::from_millis(20));
                continue;
            };
            if count.load(Relaxed) >= 24 {
                continue;
            }
            count.fetch_add(1, Relaxed);
            let (stop, inbox, count) = (stop.clone(), inbox.clone(), count.clone());
            thread::spawn(move || {
                let _ = (|| {
                    s.set_nonblocking(false).ok()?;
                    s.set_nodelay(true).ok()?;
                    snug(&s);
                    s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
                    if !super::page::serve(&s)? {
                        return None;
                    }
                    let ws = tungstenite::accept(s).ok()?;
                    ws.get_ref().set_nonblocking(true).ok()?;
                    let (wire, rx) = Wire::new();
                    pump(ws, &wire, rx, &stop, &inbox);
                    Some(())
                })();
                count.fetch_sub(1, Relaxed);
            });
        }
    });
    Ok(port)
}

// `edge`: vai direto à rede da Cloudflare. Consultar um nome recém-criado
// falha, e o Windows ainda guarda essa falha por um tempo.
fn dial(url: &str, edge: bool) -> Result<WebSocket<MaybeTlsStream<TcpStream>>, Error> {
    let fail = |e: String| Error::other(e);
    let (tls, rest) = url
        .strip_prefix("wss://")
        .map(|r| (true, r))
        .or(url.strip_prefix("ws://").map(|r| (false, r)))
        .ok_or(fail("url".into()))?;
    let host = if rest.contains(':') {
        rest.to_string()
    } else {
        format!("{rest}:{}", if tls { 443 } else { 80 })
    };
    let addrs: Vec<_> = if edge && host.ends_with(".trycloudflare.com:443") {
        "trycloudflare.com:443".to_socket_addrs()?.collect()
    } else {
        host.to_socket_addrs()?.collect()
    };
    let s = addrs
        .iter()
        .find_map(|a| TcpStream::connect_timeout(a, Duration::from_secs(4)).ok())
        .ok_or(fail("tcp".into()))?;
    s.set_nodelay(true)?;
    snug(&s);
    s.set_read_timeout(Some(Duration::from_secs(8)))?;
    let (ws, _) = tungstenite::client_tls(url, s).map_err(|e| fail(e.to_string()))?;
    match ws.get_ref() {
        MaybeTlsStream::Plain(s) => s.set_nonblocking(true)?,
        MaybeTlsStream::NativeTls(s) => s.get_ref().set_nonblocking(true)?,
        _ => {}
    }
    Ok(ws)
}

pub fn reachable(url: &str) -> bool {
    dial(url, true).is_ok()
}

pub fn connect(url: String, hello: Vec<u8>, wait: Duration, stop: Arc<AtomicBool>, inbox: Inbox) {
    thread::spawn(move || {
        thread::sleep(wait);
        let start = Instant::now();
        let mut tries = 0;
        while !stop.load(Relaxed) && start.elapsed() < Duration::from_secs(20) {
            tries += 1;
            match dial(&url, tries % 4 != 0) {
                Ok(ws) => {
                    let (wire, rx) = Wire::new();
                    wire.known.store(true, Relaxed);
                    wire.send(hello);
                    return pump(ws, &wire, rx, &stop, &inbox);
                }
                Err(e) => {
                    if std::env::var_os("SKAVURSKA_LOG").is_some() {
                        eprintln!("tunel: {e}");
                    }
                    thread::sleep(Duration::from_millis(1500));
                }
            }
        }
    });
}
