// A mesma senha e a mesma cifra do app, para a versão do navegador.
// JS e Rust conversam por um único buffer. Espelha `Link` em ../../src/net/link.rs.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::ChaCha20Poly1305;
use hkdf::Hkdf;
use sha2::Sha256;
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::cell::RefCell;

const VERSION: u8 = 4;
const SIZE: usize = 8192;

#[link(wasm_import_module = "env")]
extern "C" {
    fn random(p: *mut u8, n: usize);
}
fn fill(b: &mut [u8]) -> Result<(), getrandom::Error> {
    unsafe { random(b.as_mut_ptr(), b.len()) };
    Ok(())
}
getrandom::register_custom_getrandom!(fill);

struct Link {
    session: [u8; 4],
    tx: ChaCha20Poly1305,
    rx: ChaCha20Poly1305,
    sent: u64,
    top: u64,
}

struct State {
    buf: Vec<u8>,
    spake: Option<Spake2<Ed25519Group>>,
    link: Option<Link>,
}

thread_local!(static S: RefCell<State> = RefCell::new(State { buf: vec![0; SIZE], spake: None, link: None }));

fn put(s: &mut State, b: &[u8]) -> usize {
    s.buf[..b.len()].copy_from_slice(b);
    b.len()
}

fn nonce(n: u64) -> chacha20poly1305::Nonce {
    let mut b = [0u8; 12];
    b[4..].copy_from_slice(&n.to_be_bytes());
    b.into()
}

#[no_mangle]
pub extern "C" fn buffer() -> *mut u8 {
    S.with_borrow_mut(|s| s.buf.as_mut_ptr())
}

// Entra [id 8][chave 32][senha]; sai o pedido de entrada.
#[no_mangle]
pub extern "C" fn hello(n: usize) -> usize {
    S.with_borrow_mut(|s| {
        let pass = String::from_utf8_lossy(&s.buf[40..n]).trim().to_string();
        let password = Password::new([&s.buf[8..40], pass.as_bytes()].concat());
        let (spake, msg) = Spake2::<Ed25519Group>::start_a(
            &password,
            &Identity::new(b"skavurska entra"),
            &Identity::new(b"skavurska sala"),
        );
        let mut out = vec![1, VERSION];
        out.extend_from_slice(&msg);
        out.extend_from_slice(&s.buf[..8]);
        out.resize(64, 0);
        (s.spake, s.link) = (Some(spake), None);
        s.buf[..n].fill(0);
        put(s, &out)
    })
}

// Entra a resposta da sala; devolve 1 se deu para combinar as chaves.
#[no_mangle]
pub extern "C" fn reply(n: usize) -> usize {
    S.with_borrow_mut(|s| {
        if n != 34 {
            return 0;
        }
        let Some(Ok(secret)) = s.spake.take().map(|k| k.finish(&s.buf[1..34])) else {
            return 0;
        };
        let hk = Hkdf::<Sha256>::new(None, &secret);
        let key = |label: &[u8]| {
            let mut k = [0u8; 32];
            hk.expand(label, &mut k).expect("tamanho fixo");
            ChaCha20Poly1305::new(&k.into())
        };
        let session = s.buf[2..6].try_into().unwrap();
        s.link = Some(Link {
            session,
            tx: key(b"skavurska up"),
            rx: key(b"skavurska down"),
            sent: 0,
            top: 0,
        });
        1
    })
}

#[no_mangle]
pub extern "C" fn seal(n: usize) -> usize {
    S.with_borrow_mut(|s| {
        let Some(l) = &mut s.link else { return 0 };
        l.sent += 1;
        let mut out = vec![3];
        out.extend_from_slice(&l.session);
        out.extend_from_slice(&l.sent.to_be_bytes());
        let Ok(body) = l.tx.encrypt(
            &nonce(l.sent),
            Payload {
                msg: &s.buf[..n],
                aad: &out,
            },
        ) else {
            return 0;
        };
        out.extend_from_slice(&body);
        put(s, &out)
    })
}

// O WebSocket entrega em ordem, então qualquer número repetido é recusado.
#[no_mangle]
pub extern "C" fn open(n: usize) -> usize {
    S.with_borrow_mut(|s| {
        let Some(l) = &mut s.link else { return 0 };
        if n < 30 || n > SIZE || s.buf[0] != 3 || s.buf[1..5] != l.session {
            return 0;
        }
        let c = u64::from_be_bytes(s.buf[5..13].try_into().unwrap());
        if c <= l.top {
            return 0;
        }
        let Ok(msg) = l.rx.decrypt(
            &nonce(c),
            Payload {
                msg: &s.buf[13..n],
                aad: &s.buf[..13],
            },
        ) else {
            return 0;
        };
        l.top = c;
        put(s, &msg)
    })
}
