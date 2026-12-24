use super::view::{ACTIVE, BG, DIM, GOLD, IVORY, PANEL, PINK, WELL};
use super::*;
use image::ImageDecoder;
use std::collections::HashMap;
use std::sync::mpsc;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;

const SIDE: u32 = 160;

#[derive(Clone, Default)]
pub(super) struct Profile {
    pub(super) name: String,
    pub(super) photo: Vec<u8>,
    // Tecla de apertar para falar; 0 é o modo normal.
    pub(super) key: u32,
    // Voz sem cancelamento de eco e ruído.
    pub(super) raw: bool,
}

#[derive(Default)]
pub(super) struct Card {
    pub(super) open: bool,
    pub(super) binding: bool,
    choosing: Option<mpsc::Receiver<Result<Vec<u8>>>>,
    pub(super) mine: Option<Bitmap>,
    faces: HashMap<u8, (Arc<[u8]>, Option<Bitmap>)>,
}

impl Profile {
    pub(super) fn stored() -> Option<Self> {
        let name = String::from_utf8(store::read("Name")?).ok()?;
        let key = store::read("Talk").and_then(|b| Some(u32::from_le_bytes(b.try_into().ok()?)));
        Some(Self {
            name: name.chars().take(LIMITS[NAME]).collect(),
            photo: store::read("Photo").unwrap_or_default(),
            key: key.unwrap_or(0),
            raw: store::read("Raw").is_some_and(|b| b == [1]),
        })
    }

    fn keep(&self) {
        store::write("Name", self.name.as_bytes());
        store::write("Talk", &self.key.to_le_bytes());
        store::write("Raw", &[self.raw as u8]);
        if self.photo.is_empty() {
            store::forget("Photo")
        } else {
            store::write("Photo", &self.photo)
        }
    }
}

// Uma foto de qualquer tamanho vira um quadrado pequeno, já de pé.
pub(super) fn shrink(path: &std::path::Path) -> image::ImageResult<Vec<u8>> {
    let mut from = image::ImageReader::open(path)?
        .with_guessed_format()?
        .into_decoder()?;
    let turn = from.orientation()?;
    let mut img = image::DynamicImage::from_decoder(from)?;
    img.apply_orientation(turn);
    let img = img.resize_to_fill(SIDE, SIDE, image::imageops::FilterType::Triangle);
    let flat = image::RgbImage::from_fn(SIDE, SIDE, |x, y| {
        let [r, g, b, a] = image::GenericImageView::get_pixel(&img, x, y).0;
        let on = |v: u8, back: u32| ((v as u32 * a as u32 + back * (255 - a as u32)) / 255) as u8;
        image::Rgb([on(r, 0x24), on(g, 0x1a), on(b, 0x37)])
    });
    let mut out = vec![];
    for quality in [85, 70, 50, 30] {
        out.clear();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality)
            .encode_image(&flat)?;
        if out.len() <= net::PHOTO {
            break;
        }
    }
    Ok(out)
}

// Vem de outra pessoa: só JPEG, e nada que ocupe memória demais.
unsafe fn face(c: &Canvas, jpeg: &[u8]) -> Option<Bitmap> {
    let mut from =
        image::ImageReader::with_format(std::io::Cursor::new(jpeg), image::ImageFormat::Jpeg);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(512);
    limits.max_image_height = Some(512);
    limits.max_alloc = Some(4 << 20);
    from.limits(limits);
    let mut img = from.decode().ok()?.into_rgba8();
    img.pixels_mut().for_each(|p| p.0.swap(0, 2));
    c.opaque(img.dimensions(), &img)
}

unsafe fn ask(owner: isize) -> Result<std::path::PathBuf> {
    let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)?;
    d.SetFileTypes(&[COMDLG_FILTERSPEC {
        pszName: w!("Imagens"),
        pszSpec: w!("*.jpg;*.jpeg;*.png;*.webp;*.gif"),
    }])?;
    d.Show(Some(source::handle(owner)))?;
    let path = d.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
    let text = path.to_hstring();
    CoTaskMemFree(Some(path.0 as _));
    Ok(text.to_os_string().into())
}

pub(super) unsafe fn key_name(key: u32) -> String {
    match VIRTUAL_KEY(key as u16) {
        VK_MBUTTON => return "Botão do meio".into(),
        VK_XBUTTON1 => return "Mouse 4".into(),
        VK_XBUTTON2 => return "Mouse 5".into(),
        _ => {}
    }
    let scan = MapVirtualKeyW(key, MAPVK_VK_TO_VSC_EX);
    let far = (scan >> 8 & 0xff == 0xe0) as u32;
    let mut b = [0u16; 40];
    let n = GetKeyNameTextW(((scan & 0xff) << 16 | far << 24) as i32, &mut b) as usize;
    if n == 0 {
        return format!("Tecla {key}");
    }
    String::from_utf16_lossy(&b[..n])
}

impl App {
    pub(super) unsafe fn profile_changed(&mut self) {
        let Some(p) = &self.profile else { return };
        p.keep();
        self.card.mine = face(&self.stage.canvas, &p.photo);
        if let Some(s) = &mut self.session {
            s.introduce(&p.photo, p.key, p.raw)
        }
    }

    pub(super) unsafe fn profile_act(&mut self, a: Act) {
        match a {
            Profile => {
                self.card.binding = false;
                self.card.open = !self.card.open;
                if self.card.open && self.profile.is_none() {
                    let name = match &self.session {
                        Some(s) => s.own_name(),
                        None => self.fields[NAME].text.trim(),
                    };
                    self.profile = Some(profile::Profile {
                        name: name.into(),
                        ..Default::default()
                    });
                    self.profile_changed()
                }
            }
            Forget => {
                self.profile = None;
                self.card = Default::default();
                ["Name", "Talk", "Raw", "Photo"]
                    .into_iter()
                    .for_each(store::forget);
                if let Some(s) = &mut self.session {
                    s.talk(false);
                    s.introduce(&[], 0, false)
                }
            }
            Photo if self.card.choosing.is_none() => {
                let (tell, choice) = mpsc::channel();
                self.card.choosing = Some(choice);
                let hwnd = self.hwnd.0 as isize;
                // A janela de arquivos do Windows precisa da própria thread.
                std::thread::spawn(move || {
                    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                    let photo = ask(hwnd).map(|p| shrink(&p).unwrap_or_default());
                    let _ = tell.send(photo);
                    let _ = PostMessageW(Some(source::handle(hwnd)), WM_WAKE, WPARAM(0), LPARAM(0));
                    CoUninitialize();
                });
            }
            NoPhoto => {
                if let Some(p) = &mut self.profile {
                    p.photo.clear()
                }
                self.profile_changed()
            }
            Talk(hold) => {
                self.card.binding = hold && self.profile.as_ref().is_some_and(|p| p.key == 0);
                if let Some(p) = self.profile.as_mut().filter(|_| !hold) {
                    p.key = 0;
                    self.profile_changed()
                }
            }
            Key => self.card.binding = !self.card.binding,
            Raw => {
                if let Some(p) = &mut self.profile {
                    p.raw = !p.raw
                }
                self.profile_changed()
            }
            _ => {}
        }
    }

    pub(super) unsafe fn bind(&mut self, key: VIRTUAL_KEY) {
        self.card.binding = false;
        if let Some(p) = self.profile.as_mut().filter(|_| key != VK_ESCAPE) {
            p.key = key.0 as u32;
            self.profile_changed()
        }
    }

    // Escolha da foto e fotos dos outros. Devolve true se algo mudou.
    pub(super) unsafe fn profile_sync(&mut self) -> bool {
        let mut dirty = false;
        if let Some(r) = self.card.choosing.as_ref().and_then(|c| c.try_recv().ok()) {
            self.card.choosing = None;
            dirty = true;
            match (r, &mut self.profile) {
                (Ok(photo), _) if photo.is_empty() => self.notify("Não consegui abrir essa foto"),
                (Ok(photo), Some(p)) => {
                    p.photo = photo;
                    self.profile_changed()
                }
                _ => {}
            }
        }
        let Some(s) = &self.session else {
            self.card.faces.clear();
            return dirty;
        };
        let peers = &s.view.peers;
        self.card.faces.retain(|id, f| {
            peers
                .iter()
                .any(|p| p.id == *id && p.photo.as_ref() == Some(&f.0))
        });
        for p in peers {
            if let Some(photo) = &p.photo {
                self.card.faces.entry(p.id).or_insert_with(|| {
                    dirty = true;
                    (photo.clone(), face(&self.stage.canvas, photo))
                });
            }
        }
        dirty
    }

    pub(super) unsafe fn avatar(&self, x: f32, y: f32, r: f32, id: u8, name: &str) {
        let c = &self.stage.canvas;
        if let Some(b) = self.card.faces.get(&id).and_then(|f| f.1.as_ref()) {
            return c.disc(b, x, y, r);
        }
        let tone = [PINK, 0x54dcd8, 0xbc9afa, GOLD][id as usize % 4];
        c.oval(x, y, r, r, tone);
        let first: String = name.chars().take(1).collect();
        c.center(&first, Heavy, r * 0.9, rc(x - r, y - r, r * 2., r * 2.), BG)
    }

    unsafe fn own_avatar(&self, x: f32, y: f32, r: f32) {
        let c = &self.stage.canvas;
        match &self.card.mine {
            Some(b) => c.disc(b, x, y, r),
            None => {
                c.oval(x, y, r, r, ACTIVE);
                let b = rc(x - r, y - r, r * 2., r * 2.);
                c.center("\u{e77b}", Icon, r * 0.9, b, DIM)
            }
        }
    }

    // Na tela inicial, à direita de "Apelido".
    pub(super) unsafe fn profile_link(&self, right: f32, y: f32) {
        let known = self.profile.is_some();
        let w = if known { 72. } else { 134. };
        let r = rc(right - w, y - 7., w, 28.);
        self.button(
            r,
            if known { "Perfil" } else { "Lembrar de mim" },
            Profile,
            false,
        );
        if known {
            self.own_avatar(r.x - 14., y + 7., 13.)
        }
    }

    pub(super) unsafe fn profile_view(&self, w: f32, h: f32) {
        let Some(p) = &self.profile else { return };
        self.hits.borrow_mut().clear();
        let c = &self.stage.canvas;
        self.zone(rc(0., 0., w, h), Profile);
        c.shade(rc(0., 0., w, h), BG, 0.83);
        let b = rc(w / 2. - 290., h / 2. - 195., 580., 390.);
        self.zone(b, Nothing);
        c.fill(b, 20., PANEL);
        c.text("Seu perfil", Heavy, 23., b.x + 26., b.y + 20., IVORY);
        let close = rc(b.x + b.w - 58., b.y + 16., 40., 40.);
        self.button(close, "\u{e711}", Profile, false);

        self.own_avatar(b.x + 114., b.y + 136., 58.);
        let photo = rc(b.x + 34., b.y + 208., 160., 38.);
        self.button(photo, "Escolher foto", Photo, true);
        if !p.photo.is_empty() {
            let r = rc(b.x + 34., b.y + 250., 160., 34.);
            self.button(r, "Tirar foto", NoPhoto, false)
        }

        let x = b.x + 236.;
        c.text("Voz", Heavy, 17., x, b.y + 78., IVORY);
        let hold = p.key != 0 || self.card.binding;
        self.button(rc(x, b.y + 108., 98., 38.), "Normal", Talk(false), !hold);
        let r = rc(x + 106., b.y + 108., 190., 38.);
        self.button(r, "Apertar para falar", Talk(true), hold);
        if hold {
            let r = rc(x, b.y + 158., 296., 44.);
            let hot = self.zone(r, Key);
            c.fill(r, 8., if hot { ACTIVE } else { WELL });
            let (t, tone) = if self.card.binding {
                ("Aperte uma tecla".into(), GOLD)
            } else {
                (format!("Tecla: {}", key_name(p.key)), IVORY)
            };
            c.center(&t, Body, 15., r, tone)
        } else {
            let t = "O microfone abre sozinho quando você fala.";
            c.para(t, 14., rc(x, b.y + 160., 296., 40.), DIM)
        }
        let t = if p.raw {
            "Sem cancelar eco e ruído"
        } else {
            "Cancelando eco e ruído"
        };
        self.button(rc(x, b.y + 214., 296., 38.), t, Raw, !p.raw);
        let t = "Apelido, foto e voz ficam só neste PC. Quem está na sala vê a foto.";
        c.para(t, 14., rc(x, b.y + 270., 300., 44.), DIM);
        let r = rc(b.x + b.w - 176., b.y + b.h - 56., 150., 36.);
        self.button(r, "Esquecer de mim", Forget, false)
    }

    // Microfone, com um risco quando está mudo.
    pub(super) unsafe fn mic_button(&self, r: Rect, s: &Session) {
        let c = &self.stage.canvas;
        self.button(r, "\u{e720}", Mic, s.speaking());
        if s.voice() == net::MUTED {
            let (x, y) = (r.x + r.w / 2., r.y + r.h / 2.);
            c.line(&[(x - 9., y - 9.), (x + 9., y + 9.)], PINK, 2.5)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photo_always_fits_in_one_message() {
        let path = std::env::temp_dir().join("skavurska-foto-teste.png");
        let mut seed = 9u32;
        // Ruído puro: o pior caso para a compressão.
        let img = image::RgbImage::from_fn(900, 500, |_, _| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            image::Rgb([(seed >> 24) as u8, (seed >> 16) as u8, (seed >> 8) as u8])
        });
        img.save(&path).unwrap();
        let jpeg = shrink(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(jpeg.len() <= net::PHOTO, "{} bytes", jpeg.len());
        let back = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((back.width(), back.height()), (SIDE, SIDE));
    }
}
