use image::{codecs, AnimationDecoder, ImageDecoder, RgbaImage};
use std::ffi::c_void;
use std::io::Cursor;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::*;

// Só estes endereços: uma mensagem não pode mandar ninguém abrir outra coisa.
// A página do navegador usa a mesma lista (src/net/page.rs).
pub const HOSTS: [&str; 9] = [
    "static.klipy.com",
    "static2.klipy.com",
    "media.tenor.com",
    "media1.tenor.com",
    "c.tenor.com",
    "media.giphy.com",
    "i.giphy.com",
    "cdn.discordapp.com",
    "media.discordapp.net",
];
const HEAVY: usize = 10 << 20;
const SIDE: u32 = 260;

fn split(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("https://")?;
    let i = rest.find('/')?;
    Some((&rest[..i], &rest[i..]))
}

pub fn allowed(url: &str) -> bool {
    url.len() <= 500
        && url
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"\"'<>\\`".contains(&b))
        && split(url).is_some_and(|(h, _)| HOSTS.contains(&h))
}

pub fn is_link(s: &str) -> bool {
    allowed(s)
        || (!s.contains(char::is_whitespace)
            && split(s).is_some_and(|(h, _)| matches!(h, "tenor.com" | "klipy.com")))
}

struct Handle(*mut c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

fn get(url: &str, max: usize) -> Option<Vec<u8>> {
    let (host, path) = split(url)?;
    let some = |h: *mut c_void| (!h.is_null()).then_some(Handle(h));
    unsafe {
        let s = some(WinHttpOpen(
            w!("Mozilla/5.0"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(s.0, 5000, 5000, 5000, 8000).ok()?;
        let c = some(WinHttpConnect(s.0, &HSTRING::from(host), 443, 0))?;
        let r = some(WinHttpOpenRequest(
            c.0,
            w!("GET"),
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        let set = |k: u32, v: u32| WinHttpSetOption(Some(r.0), k, Some(&v.to_ne_bytes())).is_ok();
        // Um desvio poderia sair da lista de endereços permitidos.
        if !set(
            WINHTTP_OPTION_REDIRECT_POLICY,
            WINHTTP_OPTION_REDIRECT_POLICY_NEVER,
        ) {
            return None;
        }
        set(WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_DISABLE_COOKIES);
        set(
            WINHTTP_OPTION_DECOMPRESSION,
            WINHTTP_DECOMPRESSION_FLAG_GZIP,
        );
        WinHttpSendRequest(r.0, None, None, 0, 0, 0).ok()?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut()).ok()?;
        let (mut code, mut n) = (0u32, 4u32);
        WinHttpQueryHeaders(
            r.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut code as *mut _ as _),
            &mut n,
            std::ptr::null_mut(),
        )
        .ok()?;
        if code != 200 {
            return None;
        }
        let (mut out, mut buf) = (vec![], vec![0u8; 64 << 10]);
        loop {
            let mut n = 0;
            WinHttpReadData(r.0, buf.as_mut_ptr() as _, buf.len() as u32, &mut n).ok()?;
            if n == 0 {
                return Some(out);
            }
            out.extend_from_slice(&buf[..n as usize]);
            if out.len() > max {
                return None;
            }
        }
    }
}

fn search(q: &str) -> Option<Vec<(String, String)>> {
    let q: String = q
        .trim()
        .bytes()
        .take(120)
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    let what = if q.is_empty() {
        "trending-gifs?".into()
    } else {
        format!("search?q={q}&")
    };
    let raw = get(
        &format!("https://discord.com/api/v9/gifs/{what}media_format=gif&locale=pt-BR"),
        1 << 20,
    )?;
    let v: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    let list = v.as_array().or_else(|| v.get("gifs")?.as_array())?;
    let text = |g: &serde_json::Value, k: &str| {
        g.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
    };
    Some(
        list.iter()
            .map(|g| (text(g, "url"), text(g, "src")))
            .filter(|g| allowed(&g.1))
            .take(24)
            .collect(),
    )
}

pub fn find(q: &str) -> Option<Vec<String>> {
    let q = q.trim();
    if allowed(q) {
        return Some(vec![q.into()]);
    }
    if !is_link(q) {
        return search(q).map(|l| l.into_iter().map(|g| g.1).collect());
    }
    let q = q.split(['?', '#']).next()?.trim_end_matches('/');
    if q.starts_with("https://tenor.com/") {
        let page = String::from_utf8(get(q, 2 << 20)?).ok()?;
        let at = page.find("property=\"og:image\" content=\"")?;
        let url = page[at..].split('"').nth(3)?;
        return Some(vec![url.to_string()]).filter(|v| allowed(&v[0]));
    }
    // O Klipy não abre a página para programas, mas a busca devolve o mesmo link.
    let words = q.rsplit('/').next()?.replace('-', " ");
    let hit = [&words[..], words.rsplit_once(' ')?.0]
        .into_iter()
        .find_map(|w| search(w)?.into_iter().find(|g| g.0 == q))?;
    Some(vec![hit.1])
}

pub struct Gif {
    pub size: (u32, u32),
    pub frames: Vec<(Vec<u8>, u32)>,
}

impl Gif {
    pub fn at(&self, ms: u32) -> usize {
        let t = ms % self.frames.last().map_or(1, |f| f.1.max(1));
        self.frames.iter().position(|f| t < f.1).unwrap_or(0)
    }
}

pub fn load(url: &str) -> Option<Gif> {
    decode(&get(url, HEAVY).filter(|_| allowed(url))?)
}

fn decode(raw: &[u8]) -> Option<Gif> {
    let data = Cursor::new(raw);
    let frames = match image::guess_format(raw).ok()? {
        image::ImageFormat::Gif => {
            let mut d = codecs::gif::GifDecoder::new(data).ok()?;
            d.set_limits(limits()).ok()?;
            d.into_frames()
        }
        image::ImageFormat::WebP => {
            let mut d = codecs::webp::WebPDecoder::new(data).ok()?;
            d.set_limits(limits()).ok()?;
            if d.has_animation() {
                d.into_frames()
            } else {
                still(raw)?
            }
        }
        image::ImageFormat::Png => still(raw)?,
        _ => return None,
    };
    let mut g = Gif {
        size: (0, 0),
        frames: vec![],
    };
    let mut end = 0;
    for f in frames.take(240) {
        let Ok(f) = f else { break };
        let (n, d) = f.delay().numer_denom_ms();
        let ms = n / d.max(1);
        end += if ms < 20 { 100 } else { ms };
        let img = f.into_buffer();
        let (w, h) = img.dimensions();
        let k = (SIDE as f32 / w.max(h) as f32).min(1.0);
        let size = (
            ((w as f32 * k) as u32).max(1),
            ((h as f32 * k) as u32).max(1),
        );
        let small = if size == (w, h) {
            img
        } else {
            image::imageops::thumbnail(&img, size.0, size.1)
        };
        g.size = size;
        g.frames.push((bgra(small), end));
    }
    (!g.frames.is_empty()).then_some(g)
}

fn limits() -> image::Limits {
    let mut l = image::Limits::default();
    (l.max_image_width, l.max_image_height, l.max_alloc) = (Some(2000), Some(2000), Some(96 << 20));
    l
}

fn still(raw: &[u8]) -> Option<image::Frames<'_>> {
    let mut r = image::ImageReader::new(Cursor::new(raw))
        .with_guessed_format()
        .ok()?;
    r.limits(limits());
    let img = r.decode().ok()?.into_rgba8();
    let f = image::Frame::from_parts(img, 0, 0, image::Delay::from_numer_denom_ms(1000, 1));
    Some(image::Frames::new(Box::new(std::iter::once(Ok(f)))))
}

fn bgra(img: RgbaImage) -> Vec<u8> {
    let mut v = img.into_raw();
    for p in v.as_chunks_mut::<4>().0 {
        let a = p[3] as u16;
        let k = |c: u8| (c as u16 * a / 255) as u8;
        (p[0], p[1], p[2]) = (k(p[2]), k(p[1]), k(p[0]));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enderecos() {
        assert!(allowed("https://static.klipy.com/ii/a/b.gif"));
        for bad in [
            "http://static.klipy.com/a",
            "https://static.klipy.com.br.evil.com/a",
            "https://x@static.klipy.com/a",
            "https://static.klipy.com:1/a",
            "https://127.0.0.1/a",
            "https://static.klipy.com/a\"b",
            "https://static.klipy.com",
        ] {
            assert!(!allowed(bad), "{bad}");
        }
        assert!(
            is_link("https://tenor.com/view/cat-gif-1")
                && !is_link("https://evil.com/tenor.com/")
                && !is_link("oi")
        );
    }

    #[test]
    fn quadros() {
        let mut raw = vec![];
        {
            let mut e = codecs::gif::GifEncoder::new(&mut raw);
            for c in [255u8, 0] {
                let img = RgbaImage::from_pixel(600, 300, image::Rgba([c, 0, 0, 255]));
                e.encode_frame(image::Frame::from_parts(
                    img,
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(100, 1),
                ))
                .unwrap();
            }
        }
        let g = decode(&raw).unwrap();
        assert_eq!(
            (g.size, g.frames.len(), g.at(50), g.at(150), g.at(250)),
            ((260, 130), 2, 0, 1, 0)
        );
        assert!(g.frames[0].0[2] > 200 && decode(b"GIF89a lixo").is_none());
    }

    #[test]
    #[ignore]
    fn discord() {
        let l = find("gato").expect("busca");
        let g = load(&l[0]).expect("gif");
        println!("{} gifs; {:?}, {} quadros", l.len(), g.size, g.frames.len());
        println!("klipy: {:?}", find("https://klipy.com/gifs/happy-cat-f7u"));
        println!(
            "tenor: {:?}",
            find("https://tenor.com/view/cat-gif-26024704")
        );
    }
}
