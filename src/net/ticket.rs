use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

#[derive(Clone)]
pub struct Ticket {
    pub id: [u8; 8],
    pub secret: [u8; 32],
    pub url: String,
}

pub fn random<const N: usize>() -> [u8; N] {
    use chacha20poly1305::{
        aead::{Generate, Key},
        ChaCha20Poly1305,
    };
    let k = Key::<ChaCha20Poly1305>::generate();
    let mut out = [0; N];
    out.copy_from_slice(&k[..N]);
    out
}

pub fn text(b: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(b)
}
pub fn parse(raw: &str) -> Option<Ticket> {
    let (host, token) = raw.trim().split_once("/#")?;
    let url = if let Some(h) = host.strip_prefix("https://") {
        let slug = h.strip_suffix(".trycloudflare.com")?;
        if slug.is_empty() || !slug.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return None;
        }
        format!("wss://{h}")
    } else if crate::local() {
        let port = host
            .strip_prefix("http://127.0.0.1:")?
            .parse::<u16>()
            .ok()?;
        format!("ws://127.0.0.1:{port}")
    } else {
        return None;
    };
    let data = URL_SAFE_NO_PAD.decode(token).ok()?;
    Some(Ticket {
        id: data.get(..8)?.try_into().ok()?,
        secret: data.get(8..)?.try_into().ok()?,
        url,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_room_links() {
        let key = text(&[7; 40]);
        let t = parse(&format!(" https://a-b.trycloudflare.com/#{key} ")).unwrap();
        assert_eq!(t.url, "wss://a-b.trycloudflare.com");
        assert_eq!((t.id, t.secret), ([7; 8], [7; 32]));
        for bad in [
            "https://example.com/#abc".into(),
            format!("https://a.trycloudflare.com.evil.com/#{key}"),
            format!("https://evil.com/x.trycloudflare.com/#{key}"),
            format!("http://a.trycloudflare.com/#{key}"),
            format!("https://a.trycloudflare.com/#{key}AA"),
        ] {
            assert!(parse(&bad).is_none(), "{bad}");
        }
    }
}
