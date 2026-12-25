use std::io::{Read, Write};
use std::net::TcpStream;
use std::thread;
use std::time::{Duration, Instant};

const HTML: &str = "text/html; charset=utf-8";
const SCRIPT: &str = "text/javascript; charset=utf-8";

static FILES: [(&str, &str, &[u8]); 7] = [
    ("/", HTML, include_bytes!("../../web/index.html")),
    (
        "/style.css",
        "text/css; charset=utf-8",
        include_bytes!("../../web/style.css"),
    ),
    ("/app.js", SCRIPT, include_bytes!("../../web/app.js")),
    ("/som.js", SCRIPT, include_bytes!("../../web/som.js")),
    (
        "/skavurska.wasm",
        "application/wasm",
        include_bytes!("../../web/skavurska.wasm"),
    ),
    (
        "/titulo.ttf",
        "font/ttf",
        include_bytes!("../../assets/LondrinaSolid-Black.ttf"),
    ),
    (
        "/mascote.png",
        "image/png",
        include_bytes!("../../web/mascote.png"),
    ),
];

// Uma resposta local para toda a coleção, sem baixar imagens durante a conversa.
static MSN: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let faces: Vec<_> = crate::msn::FACES
        .iter()
        .map(|&(code, label, png)| (code, label, STANDARD.encode(png)))
        .collect();
    format!(
        "const msnFaces = {};",
        serde_json::to_string(&faces).unwrap()
    )
});

fn policy() -> String {
    let gifs = crate::gifs::HOSTS.map(|h| format!("https://{h}")).join(" ");
    format!(
        "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; font-src 'self'; \
         img-src 'self' data: {gifs}; connect-src 'self' wss://*.trycloudflare.com; worker-src blob:; \
         base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    )
}

pub fn serve(mut s: &TcpStream) -> Option<bool> {
    let mut buf = [0u8; 8192];
    let start = Instant::now();
    let (n, head) = loop {
        let n = s.peek(&mut buf).ok()?;
        let text = String::from_utf8_lossy(&buf[..n]).to_lowercase();
        if let Some(end) = text.find("\r\n\r\n") {
            break (n, text[..end].to_string());
        }
        if n == 0 || n == buf.len() || start.elapsed() > Duration::from_secs(5) {
            return None;
        }
        thread::sleep(Duration::from_millis(5));
    };
    if head.contains("upgrade: websocket") {
        return Some(true);
    }
    s.read_exact(&mut buf[..n]).ok()?;
    let path = head.strip_prefix("get ")?.split([' ', '?']).next()?;
    let found = if path == "/msn.js" {
        Some((SCRIPT, MSN.as_bytes()))
    } else {
        FILES.iter().find(|f| f.0 == path).map(|f| (f.1, f.2))
    };
    let (code, kind, body) = match found {
        Some((kind, body)) => ("200 OK", kind, body),
        None => ("404 Not Found", "text/plain", &b""[..]),
    };
    write!(
        s,
        "HTTP/1.1 {code}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\
         Cache-Control: no-store, no-transform\r\nReferrer-Policy: no-referrer\r\n\
         X-Content-Type-Options: nosniff\r\nX-Robots-Tag: noindex\r\n\
         Content-Security-Policy: {}\r\n\r\n",
        body.len(),
        policy()
    )
    .ok()?;
    s.write_all(body).ok()?;
    let _ = s.shutdown(std::net::Shutdown::Write);
    // Fechar com dados por ler derrubaria a resposta no meio.
    let _ = s.read(&mut buf);
    Some(false)
}
