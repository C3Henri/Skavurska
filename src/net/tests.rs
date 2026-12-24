use super::*;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

fn quiet() -> Handler {
    Arc::new(|_| {})
}

fn until(what: &str, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(12), "demorou: {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn room() -> (Arc<Gate>, Net, Ticket) {
    room_with(quiet())
}

fn room_with(on: Handler) -> (Arc<Gate>, Net, Ticket) {
    let gate = Gate::open().unwrap().0;
    let host = Net::host_at(gate.clone(), "Ana", "segredo", on).unwrap();
    until("sala no ar", || host.link().is_some());
    let ticket = ticket::parse(&host.link().unwrap()).unwrap();
    (gate, host, ticket)
}

fn join(name: &str, t: &Ticket, on: Handler) -> Net {
    let net = Net::join(Duration::ZERO, name, "segredo", t, on).unwrap();
    until(name, || net.view().status == Status::Open);
    net
}

fn port(t: &Ticket) -> u16 {
    t.url.rsplit(':').next().unwrap().parse().unwrap()
}

fn lossy(to: u16, drop: u32) -> u16 {
    let front = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = front.local_addr().unwrap().port();
    let back = UdpSocket::bind("127.0.0.1:0").unwrap();
    back.connect(("127.0.0.1", to)).unwrap();
    let client = Arc::new(Mutex::new(None));
    let mut seed = 7u32 + port as u32;
    let mut lose = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed % 1000 < drop
    };
    let mut lose2 = lose;
    let (f, b, c) = (
        front.try_clone().unwrap(),
        back.try_clone().unwrap(),
        client.clone(),
    );
    thread::spawn(move || {
        let mut buf = [0; 2048];
        loop {
            let Ok((n, a)) = f.recv_from(&mut buf) else {
                continue;
            };
            *c.lock().unwrap() = Some(a);
            if !lose() {
                let _ = b.send(&buf[..n]);
            }
        }
    });
    thread::spawn(move || {
        let mut buf = [0; 2048];
        loop {
            let Ok(n) = back.recv(&mut buf) else { continue };
            if let (Some(a), false) = (*client.lock().unwrap(), lose2()) {
                let _ = front.send_to(&buf[..n], a);
            }
        }
    });
    port
}

fn relay(drop: Option<u32>) {
    let (gate, host, t) = room();
    let ask = Arc::new(AtomicBool::new(true));
    let k = ask.clone();
    let a = join(
        "Bia",
        &t,
        Arc::new(move |e| {
            if let Event::Key = e {
                k.store(true, Relaxed);
            }
        }),
    );
    let got = Arc::new(Mutex::new(vec![]));
    let sounds = Arc::new(Mutex::new(0u32));
    let (g, n) = (got.clone(), sounds.clone());
    let b = join(
        "Caio",
        &t,
        Arc::new(move |e| match e {
            Event::Frame { data, .. } => g.lock().unwrap().push(data),
            Event::Sound(..) => *n.lock().unwrap() += 1,
            _ => {}
        }),
    );
    until("todos se veem", || {
        b.view().peers.len() == 3 && a.view().peers.len() == 3
    });
    let to = host.sock.local_addr().unwrap().port();
    for n in [&a, &b] {
        if let Some(d) = drop {
            n.core.lock().unwrap().links[0].candidates =
                vec![mapped(([127, 0, 0, 1], lossy(to, d)).into())];
            until("caminho direto", || n.view().direct);
        }
    }
    thread::sleep(Duration::from_millis(300));
    assert_eq!(host.view().direct, drop.is_some());
    a.share(true);
    b.watch(a.view().me);
    let probe = a.probe();
    until("assistindo", || probe().0);
    let (q, voice, total) = (a.sender(), a.voice(), 600u32);
    let mut keys = 0;
    for n in 0..total {
        if n % 2 == 0 {
            voice(vec![1; 200]);
        }
        let key = ask.swap(false, Relaxed);
        keys += key as u32;
        let size = if key { 120_000 } else { 18_000 };
        let mut data = vec![(n % 251) as u8; size];
        data[..4].copy_from_slice(&n.to_be_bytes());
        q.send(Packet { data, key, ts: 0 }).unwrap();
        thread::sleep(Duration::from_micros(8333));
    }
    thread::sleep(Duration::from_millis(500));
    let got = got.lock().unwrap();
    let heard = *sounds.lock().unwrap();
    println!(
        "{drop:?}: {}/{total} quadros, {keys} chave(s), som {heard}/300, rtt {} ms",
        got.len(),
        b.view().rtt
    );
    for f in got.iter() {
        let n = u32::from_be_bytes(f[..4].try_into().unwrap());
        assert!(
            f[4..].iter().all(|x| *x == (n % 251) as u8),
            "quadro corrompido"
        );
    }
    assert!(heard > 270 && heard <= 300, "som: {heard}/300");
    assert!(got.len() as u32 > total * 95 / 100);
    a.close();
    until("saiu", || b.view().peers.len() == 2);
    host.close();
    until("fechou", || {
        b.view().status == Status::Failed("A sala fechou")
    });
    // Sala nova no mesmo endereço, sem pedir outro túnel.
    let again = Net::host_at(gate.clone(), "Ana", "outra1", quiet()).unwrap();
    assert_eq!(again.view().invite.unwrap(), t.url);
    gate.stop.store(true, Relaxed);
}

#[test]
fn direct_without_loss() {
    relay(Some(0));
}
#[test]
fn direct_losing_three_percent() {
    relay(Some(30));
}
#[test]
fn through_the_tunnel() {
    relay(None);
}

#[test]
fn only_the_right_password_and_invite_enter() {
    let (_gate, host, t) = room();
    let bad = Net::join(Duration::ZERO, "Zed", "errada", &t, quiet()).unwrap();
    until("senha errada", || {
        bad.view().status == Status::Failed("Senha errada")
    });
    let fake = Ticket {
        secret: [7; 32],
        ..t.clone()
    };
    let fake = Net::join(Duration::ZERO, "Zed", "segredo", &fake, quiet()).unwrap();
    until("chave falsa", || {
        fake.view().status == Status::Failed("Senha errada")
    });
    let stranger = Ticket {
        id: [9; 8],
        ..t.clone()
    };
    let stranger = Net::join(Duration::ZERO, "Zed", "segredo", &stranger, quiet()).unwrap();
    let guests: Vec<_> = ["Bia", "Caio", "Davi"]
        .iter()
        .map(|n| join(n, &t, quiet()))
        .collect();
    until("quatro", || host.view().peers.len() == 4);
    let extra = Net::join(Duration::ZERO, "Eva", "segredo", &t, quiet()).unwrap();
    until("sala cheia", || {
        extra.view().status == Status::Failed("Sala cheia")
    });
    assert_eq!(stranger.view().status, Status::Connecting);
    let ids: Vec<_> = guests.iter().map(|g| g.view().me).collect();
    assert_eq!(ids, [1, 2, 3]);
}

#[test]
fn stalled_guest_keeps_the_seat() {
    let (_gate, host, t) = room();
    let slow = join("Bia", &t, quiet());
    until("entrou", || host.view().peers.len() == 2);
    host.core.lock().unwrap().links[0].last_rx = Instant::now() - Duration::from_secs(5);
    let guard = slow.core.lock().unwrap();
    let caio = join("Caio", &t, quiet());
    drop(guard);
    assert_eq!(caio.view().me, 2);
    until("três", || host.view().peers.len() == 3);
    assert_eq!(slow.view().status, Status::Open);
}

#[test]
fn two_streams_at_once() {
    let got = Arc::new(Mutex::new([0u32; 4]));
    let heard = Arc::new(Mutex::new([0u32; 4]));
    let (g, v) = (got.clone(), heard.clone());
    let on: Handler = Arc::new(move |e| match e {
        Event::Frame { stream, data, .. } => {
            assert!(data.iter().all(|x| *x == stream));
            g.lock().unwrap()[stream as usize] += 1;
        }
        Event::Sound(stream, _) => v.lock().unwrap()[stream as usize] += 1,
        _ => {}
    });
    let (_gate, host, t) = room_with(on);
    let (a, b) = (join("Bia", &t, quiet()), join("Caio", &t, quiet()));
    a.share(true);
    b.share(true);
    host.watch(1 | MULTI);
    for n in [&a, &b] {
        until("assistindo", || n.probe()().0);
    }
    let voices = [a.voice(), b.voice()];
    for n in 0..120 {
        voices.iter().for_each(|v| v(vec![1; 200]));
        for s in [&a, &b] {
            let data = vec![s.view().me; 9000];
            let key = n % 30 == 0;
            s.sender().send(Packet { data, key, ts: n }).unwrap();
        }
        thread::sleep(Duration::from_millis(8));
    }
    thread::sleep(Duration::from_millis(300));
    let got = got.lock().unwrap();
    let heard = heard.lock().unwrap();
    println!("duas transmissões: {got:?}, som {heard:?}");
    assert!(got[1] > 110 && got[2] > 110);
    assert!(heard[1] > 110 && heard[2] > 110, "ouve as duas pessoas");
}

type Heard = Arc<Mutex<Vec<(u8, u8, Vec<u8>)>>>;

fn notebook() -> (Heard, Handler) {
    let v: Heard = Default::default();
    let w = v.clone();
    let on: Handler = Arc::new(move |e| {
        if let Event::Chat(from, kind, body) = e {
            w.lock().unwrap().push((from, kind, body));
        }
    });
    (v, on)
}

#[test]
fn chat_reaches_everyone_once() {
    let ((a, on_a), (b, on_b), (c, on_c)) = (notebook(), notebook(), notebook());
    let (_gate, _host, t) = room_with(on_a);
    let (bia, caio) = (join("Bia", &t, on_b), join("Caio", &t, on_c));
    until("todos", || bia.view().peers.len() == 3);
    let me = bia.view().me;
    bia.say(TEXT, "oi 😂".as_bytes());
    bia.say(GIF, b"https://evil.com/x.gif");
    bia.say(GIF, b"https://static.klipy.com/x.gif");
    bia.say(TEXT, &[0xff, 0xfe]);
    // Chamada de atenção de uma versão antiga: ignorada.
    bia.say(2, &[]);
    until("conversa", || c.lock().unwrap().len() == 2);
    thread::sleep(Duration::from_millis(200));
    let want = vec![
        (me, TEXT, "oi 😂".as_bytes().to_vec()),
        (me, GIF, b"https://static.klipy.com/x.gif".to_vec()),
    ];
    assert_eq!(*b.lock().unwrap(), want);
    for v in [&a, &c] {
        assert_eq!(*v.lock().unwrap(), want);
    }
    for i in 0..60 {
        caio.say(TEXT, format!("{i}").as_bytes());
    }
    thread::sleep(Duration::from_millis(300));
    let n = a.lock().unwrap().len() - 2;
    assert!((10..=20).contains(&n), "freio: {n}");
}

fn narrow(to: u16, mbps: usize) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    thread::spawn(move || {
        for a in l.incoming().flatten() {
            let b = TcpStream::connect(("127.0.0.1", to)).unwrap();
            for s in [&a, &b] {
                let _ = socket2::SockRef::from(s).set_recv_buffer_size(32 << 10);
                let _ = s.set_nodelay(true);
            }
            for (mut r, mut w) in [(a.try_clone().unwrap(), b.try_clone().unwrap()), (b, a)] {
                thread::spawn(move || {
                    let (mut buf, start, mut sent) = ([0u8; 4096], Instant::now(), 0f64);
                    while let Ok(n @ 1..) = r.read(&mut buf) {
                        let now = start.elapsed().as_secs_f64();
                        sent = sent.max(now) + n as f64 * 8.0 / (mbps as f64 * 1e6);
                        thread::sleep(Duration::from_secs_f64((sent - now - 0.002).max(0.0)));
                        if w.write_all(&buf[..n]).is_err() {
                            break;
                        }
                    }
                });
            }
        }
    });
    port
}

#[test]
fn slow_network_then_drop() {
    let (gate, host, t) = room();
    let slow = Ticket {
        url: format!("ws://127.0.0.1:{}", narrow(port(&t), 30)),
        ..t
    };
    let got = Arc::new(Mutex::new((0u32, 0u32)));
    let (g, zero) = (got.clone(), Instant::now());
    let b = join(
        "Bia",
        &slow,
        Arc::new(move |e| {
            if let Event::Frame { ts, .. } = e {
                let mut g = g.lock().unwrap();
                let late = (zero.elapsed().as_millis() as u32).saturating_sub(ts);
                *g = (g.0 + 1, g.1.max(late));
            }
        }),
    );
    host.share(true);
    b.watch(0);
    let probe = host.probe();
    until("assistindo", || probe().0);
    let q = host.sender();
    let (mut rates, mut late) = (vec![], vec![]);
    for n in 0..120 * 14u32 {
        let rate = probe().1;
        let ts = zero.elapsed().as_millis() as u32;
        let data = vec![1u8; rate as usize / 8 / 120];
        let key = n % 120 == 0;
        q.send(Packet { data, key, ts }).unwrap();
        thread::sleep(Duration::from_micros(8333));
        if n % 120 == 119 {
            rates.push(rate as f32 / 1e6);
            late.push(std::mem::take(&mut *got.lock().unwrap()));
        }
    }
    println!("rede de 30 Mbps, taxa {rates:.0?}, (quadros, pior atraso ms) {late:?}");
    let end = &late[7..];
    assert!(end.iter().map(|x| x.0).sum::<u32>() > 90 * end.len() as u32);
    assert!(end.iter().all(|x| x.1 < 700));
    assert!(rates[7..].iter().sum::<f32>() / rates[7..].len() as f32 > 15.0);
    gate.stop.store(true, Relaxed);
    let t = Instant::now();
    until("queda", || b.view().status == Status::Failed(LOST));
    println!("queda percebida em {:.1}s", t.elapsed().as_secs_f32());
}

fn ask(port: u16, request: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.write_all(request.as_bytes()).unwrap();
    let mut out = vec![];
    let _ = s.read_to_end(&mut out);
    String::from_utf8_lossy(&out).into()
}

#[test]
fn serves_the_browser_page_and_nothing_else() {
    let (_gate, _host, t) = room();
    let get = |p: &str| ask(port(&t), &format!("GET {p} HTTP/1.1\r\nHost: x\r\n\r\n"));
    let page = get("/");
    assert!(page.starts_with("HTTP/1.1 200") && page.contains("Content-Security-Policy"));
    for f in ["/style.css", "/app.js", "/som.js", "/skavurska.wasm"] {
        assert!(get(f).starts_with("HTTP/1.1 200"), "{f}");
    }
    for f in ["/../Cargo.toml", "/x", "//"] {
        assert!(get(f).starts_with("HTTP/1.1 404"), "{f}");
    }
    assert_eq!(ask(port(&t), "POST / HTTP/1.1\r\n\r\n"), "");
}

#[test]
fn cards_and_speech_reach_only_who_joined() {
    let heard: [Arc<Mutex<u32>>; 3] = Default::default();
    let on = |i: usize| -> Handler {
        let n = heard[i].clone();
        Arc::new(move |e| {
            if let Event::Voice(from, _) = e {
                assert_eq!(from, 1);
                *n.lock().unwrap() += 1;
            }
        })
    };
    let (_gate, host, t) = room_with(on(0));
    host.card(MUTED, b"foto da Ana");
    let a = join("Bia", &t, quiet());
    a.card(TALKING, b"foto da Bia");
    let (b, c) = (join("Caio", &t, on(1)), join("Davi", &t, on(2)));
    b.card(MUTED, &[]);
    let shows = |n: &Net| {
        let p = n.view().peers;
        p.len() == 4
            && p[0].photo.as_deref() == Some(b"foto da Ana")
            && p[1].photo.as_deref() == Some(b"foto da Bia")
            && p[3].photo.is_none()
            && p.iter().map(|p| p.voice).eq([MUTED, TALKING, MUTED, OUT])
    };
    until("todos com foto e voz", || {
        [&host, &a, &b, &c].iter().all(|n| shows(n))
    });
    let (speak, mute) = (a.speech(), b.speech());
    for _ in 0..50 {
        speak(vec![1; 60]);
        // Quem está mudo não consegue mandar.
        mute(vec![1; 60]);
        thread::sleep(Duration::from_millis(2));
    }
    thread::sleep(Duration::from_millis(200));
    let got: Vec<u32> = heard.iter().map(|n| *n.lock().unwrap()).collect();
    assert_eq!(got, [50, 50, 0]);

    // Quem ocupa a vaga depois não herda a foto.
    a.close();
    until("Bia saiu", || c.view().peers.len() == 3);
    let d = join("Edu", &t, quiet());
    assert!(d.view().me == 1 || d.view().me == NOBODY);
    until("vaga limpa", || {
        let p = c.view().peers;
        p.len() == 4 && p[1].name == "Edu" && p[1].photo.is_none() && p[1].voice == OUT
    });
}
