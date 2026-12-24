use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

const COOKIE: [u8; 4] = [0x21, 0x12, 0xA4, 0x42];

fn route(bind: &str, to: &str) -> Option<IpAddr> {
    let s = UdpSocket::bind(bind).ok()?;
    s.connect(to).ok()?;
    Some(s.local_addr().ok()?.ip())
}

pub fn local(port: u16) -> Vec<SocketAddr> {
    let v4 = route("0.0.0.0:0", "8.8.8.8:53");
    let v6 = route("[::]:0", "[2001:4860:4860::8888]:53")
        .filter(|ip| matches!(ip, IpAddr::V6(v) if v.segments()[0] & 0xe000 == 0x2000));
    v4.into_iter()
        .chain(v6)
        .map(|ip| SocketAddr::new(ip, port))
        .collect()
}

// Pergunta a servidores STUN como a rede mostra este socket. As respostas
// chegam pelo próprio socket e são lidas por `answer`.
// Repete enquanto a sala existir: a rede troca de porta quando fica parada, e
// quem entra depois precisa do endereço atual.
pub fn ask(sock: &UdpSocket, id: &[u8; 12], stop: &AtomicBool) {
    let servers = ["stun.cloudflare.com:3478", "stun.l.google.com:19302"];
    ask_at(&servers, Duration::from_secs(20), sock, id, stop);
}

fn ask_at(servers: &[&str], every: Duration, sock: &UdpSocket, id: &[u8; 12], stop: &AtomicBool) {
    let mut q = vec![0, 1, 0, 0];
    q.extend_from_slice(&COOKIE);
    q.extend_from_slice(id);
    let mut round = 0;
    while !stop.load(Relaxed) {
        for host in servers {
            if let Some(a) = host
                .to_socket_addrs()
                .ok()
                .and_then(|mut a| a.find(|a| a.is_ipv4()))
            {
                let _ = sock.send_to(&q, crate::net::mapped(a));
            }
        }
        round += 1;
        let wait = if round < 3 { every / 20 } else { every };
        let asked = Instant::now();
        while !stop.load(Relaxed) && asked.elapsed() < wait {
            std::thread::sleep(Duration::from_millis(100).min(wait));
        }
    }
}

pub fn answer(b: &[u8], id: &[u8; 12]) -> Option<SocketAddr> {
    if b.len() < 20 || b[..2] != [1, 1] || b[4..8] != COOKIE || b[8..20] != *id {
        return None;
    }
    let mut i = 20;
    while i + 12 <= b.len() {
        let n = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        if b[i..i + 2] == [0, 0x20] && b[i + 5] == 1 {
            let port = u16::from_be_bytes([b[i + 6] ^ COOKIE[0], b[i + 7] ^ COOKIE[1]]);
            let ip = Ipv4Addr::new(
                b[i + 8] ^ COOKIE[0],
                b[i + 9] ^ COOKIE[1],
                b[i + 10] ^ COOKIE[2],
                b[i + 11] ^ COOKIE[3],
            );
            return Some(SocketAddr::new(ip.into(), port));
        }
        i += 4 + n.div_ceil(4) * 4;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn keeps_asking_for_the_public_address() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let at = server.local_addr().unwrap().to_string();
        let sock = Arc::new(crate::net::bind(0).unwrap());
        let (id, stop) = ([9; 12], Arc::new(AtomicBool::new(false)));
        let (s, x) = (sock.clone(), stop.clone());
        let run = std::thread::spawn(move || {
            ask_at(&[&at], Duration::from_millis(40), &s, &id, &x);
        });
        let mut buf = [0; 100];
        for _ in 0..6 {
            let (n, from) = server.recv_from(&mut buf).expect("parou de perguntar");
            assert_eq!((n, &buf[8..20]), (20, &id[..]));
            let mut reply = vec![1, 1, 0, 12];
            reply.extend_from_slice(&buf[4..20]);
            reply.extend_from_slice(&[0, 0x20, 0, 8, 0, 1, 0x12 ^ 0x21, 0x34 ^ 0x12]);
            reply.extend((0..4).map(|i| [203, 0, 113, 5][i] ^ COOKIE[i]));
            server.send_to(&reply, from).unwrap();
            let n = sock.recv(&mut buf).unwrap();
            let seen = answer(&buf[..n], &id).unwrap();
            assert_eq!(seen, "203.0.113.5:4660".parse().unwrap());
            assert!(answer(&buf[..n], &[8; 12]).is_none());
        }
        stop.store(true, Relaxed);
        run.join().unwrap();
    }
}
