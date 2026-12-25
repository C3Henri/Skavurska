use super::view::{DIM, IVORY, WELL};
use super::*;
use image::{imageops, ImageDecoder, Rgb, RgbImage};

const SIDE: u32 = 160;
const LARGEST: u32 = 1280;
const BACK: Rgb<u8> = Rgb([0x24, 0x1a, 0x37]);
const NEAREST: f32 = 6.;
// Raio do círculo na tela de ajuste.
const R: f32 = 112.;

// Que parte da foto aparece: o meio, em pontos dela, e a aproximação.
#[derive(Clone)]
pub(super) struct Crop {
    img: Arc<RgbImage>,
    shown: Option<Bitmap>,
    at: (f32, f32),
    zoom: f32,
}

impl Crop {
    // De qualquer tamanho, já de pé e sem transparência.
    pub(super) fn open(path: &std::path::Path) -> image::ImageResult<Self> {
        let mut from = image::ImageReader::open(path)?
            .with_guessed_format()?
            .into_decoder()?;
        let turn = from.orientation()?;
        let mut img = image::DynamicImage::from_decoder(from)?;
        img.apply_orientation(turn);
        if img.width().max(img.height()) > LARGEST {
            img = img.resize(LARGEST, LARGEST, imageops::FilterType::Triangle)
        }
        let img = img.into_rgba8();
        let flat = RgbImage::from_fn(img.width(), img.height(), |x, y| {
            let [r, g, b, a] = img.get_pixel(x, y).0.map(u32::from);
            let on = |v: u32, back: u8| ((v * a + back as u32 * (255 - a)) / 255) as u8;
            Rgb([on(r, BACK[0]), on(g, BACK[1]), on(b, BACK[2])])
        });
        Ok(Self {
            at: (flat.width() as f32 / 2., flat.height() as f32 / 2.),
            img: Arc::new(flat),
            shown: None,
            zoom: 1.,
        })
    }

    fn size(&self) -> (f32, f32) {
        (self.img.width() as f32, self.img.height() as f32)
    }

    // Pontos da foto de um lado ao outro do círculo. Em 1, ela o preenche.
    fn span(&self) -> f32 {
        let (w, h) = self.size();
        w.min(h) / self.zoom
    }

    // Afastando tudo, a foto inteira cabe.
    fn farthest(&self) -> f32 {
        let (w, h) = self.size();
        w.min(h) / w.max(h)
    }

    fn settle(&mut self) {
        self.zoom = self.zoom.clamp(self.farthest(), NEAREST);
        let half = self.span() / 2.;
        let keep = |at: f32, len: f32| {
            if half * 2. >= len {
                len / 2.
            } else {
                at.clamp(half, len - half)
            }
        };
        let (w, h) = self.size();
        self.at = (keep(self.at.0, w), keep(self.at.1, h))
    }

    fn drag(&mut self, by: (f32, f32)) {
        let k = self.span() / (R * 2.);
        self.at = (self.at.0 - by.0 * k, self.at.1 - by.1 * k);
        self.settle()
    }

    fn closer(&mut self, times: f32) {
        self.zoom *= times;
        self.settle()
    }

    pub(super) fn jpeg(&self) -> Vec<u8> {
        let span = self.span();
        let n = (span.round() as u32).max(1);
        let mut part = RgbImage::from_pixel(n, n, BACK);
        let corner = |at: f32| -(at - span / 2.).round() as i64;
        imageops::replace(&mut part, &*self.img, corner(self.at.0), corner(self.at.1));
        let small = imageops::resize(&part, SIDE, SIDE, imageops::FilterType::Triangle);
        let mut out = vec![];
        for quality in [85, 70, 50, 30, 15, 5] {
            out.clear();
            let to = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
            if small.write_with_encoder(to).is_ok() && out.len() <= net::PHOTO {
                break;
            }
        }
        out
    }

    // Com uma borda transparente, para nada escorrer para fora da foto.
    unsafe fn prepare(&mut self, c: &Canvas) {
        let (w, h) = self.img.dimensions();
        let mut px = vec![0u8; ((w + 2) * (h + 2) * 4) as usize];
        for (x, y, p) in self.img.enumerate_pixels() {
            let i = (((y + 1) * (w + 2) + x + 1) * 4) as usize;
            px[i..i + 4].copy_from_slice(&[p[2], p[1], p[0], 255]);
        }
        self.shown = c.bitmap((w + 2, h + 2), &px)
    }
}

impl App {
    pub(super) unsafe fn adjust_photo(&mut self, mut crop: Crop) {
        if crop.shown.is_none() {
            crop.prepare(&self.stage.canvas)
        }
        self.card.draft = Some(crop)
    }

    pub(super) unsafe fn crop_act(&mut self, a: Act) {
        match a {
            Adjust => {
                if let Some(c) = self.card.crop.clone() {
                    self.adjust_photo(c)
                }
            }
            Cropped(yes) => {
                let draft = self.card.draft.take().filter(|_| yes);
                if let (Some(crop), Some(p)) = (draft, &mut self.profile) {
                    p.photo = crop.jpeg();
                    self.card.crop = Some(crop);
                    self.profile_changed()
                }
            }
            _ => {}
        }
    }

    pub(super) fn crop_grab(&mut self) -> bool {
        let hits = self.hits.borrow();
        let found = hits.iter().rev().find(|(r, _)| r.has(self.mouse));
        self.card.hold = found.filter(|h| h.1 == Cut).map(|_| self.mouse);
        drop(hits);
        self.crop_move()
    }

    pub(super) fn crop_move(&mut self) -> bool {
        let (m, Some(crop)) = (self.mouse, &mut self.card.draft) else {
            return false;
        };
        let Some(last) = &mut self.card.hold else {
            return false;
        };
        crop.drag((m.0 - last.0, m.1 - last.1));
        *last = m;
        true
    }

    pub(super) fn crop_wheel(&mut self, d: i32) -> bool {
        let Some(crop) = &mut self.card.draft else {
            return false;
        };
        crop.closer(1.12f32.powi(d));
        true
    }

    pub(super) unsafe fn crop_view(&self, crop: &Crop, b: Rect) {
        let c = &self.stage.canvas;
        c.text("Ajustar foto", Heavy, 23., b.x + 26., b.y + 20., IVORY);
        let (x, y) = (b.x + b.w / 2., b.y + 172.);
        c.oval(x, y, R, R, WELL);
        if let Some(img) = &crop.shown {
            let k = R * 2. / crop.span();
            let (w, h) = crop.size();
            let r = rc(
                x - (crop.at.0 + 1.) * k,
                y - (crop.at.1 + 1.) * k,
                (w + 2.) * k,
                (h + 2.) * k,
            );
            c.round(img, r, x, y, R)
        }
        self.zone(rc(x - R, y - R, R * 2., R * 2.), Cut);
        let t = "Arraste para enquadrar e use o scroll para aproximar";
        c.center(t, Body, 14., rc(b.x, y + R + 8., b.w, 24.), DIM);

        let y = b.y + b.h - 56.;
        self.button(
            rc(b.x + 26., y, 110., 36.),
            "Cancelar",
            Cropped(false),
            false,
        );
        let r = rc(b.x + b.w - 156., y, 130., 36.);
        self.button(r, "Usar foto", Cropped(true), true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Quatro cores: dá para saber que parte ficou.
    fn quarters(w: u32, h: u32) -> Crop {
        let img = RgbImage::from_fn(w, h, |x, y| match (x < w / 2, y < h / 2) {
            (true, true) => Rgb([250, 0, 0]),
            (false, true) => Rgb([0, 250, 0]),
            (true, false) => Rgb([0, 0, 250]),
            _ => Rgb([250, 250, 0]),
        });
        Crop {
            at: (w as f32 / 2., h as f32 / 2.),
            img: Arc::new(img),
            shown: None,
            zoom: 1.,
        }
    }

    fn close(jpeg: &[u8], x: u32, y: u32, want: [u8; 3]) {
        let img = image::load_from_memory(jpeg).unwrap().into_rgb8();
        assert_eq!(img.dimensions(), (SIDE, SIDE));
        let got = img.get_pixel(x, y).0;
        let far = got.iter().zip(want).any(|(a, b)| a.abs_diff(b) > 40);
        assert!(!far, "{got:?} em {x},{y}, esperava {want:?}");
    }

    #[test]
    fn the_chosen_part_is_the_one_kept() {
        let (red, yellow) = ([250, 0, 0], [250, 250, 0]);
        let mut c = quarters(800, 400);
        close(&c.jpeg(), 20, 20, red);
        // Arrastar para a direita e para baixo mostra o canto de cima, à esquerda.
        c.closer(2.);
        c.drag((9000., 9000.));
        for (x, y) in [(5, 5), (150, 150)] {
            close(&c.jpeg(), x, y, red);
        }
        c.drag((-9000., -9000.));
        close(&c.jpeg(), 80, 80, yellow);
        assert_eq!(c.at, (700., 300.));
        // Um passo do mouse move a foto exatamente o mesmo tanto na tela.
        let k = R * 2. / c.span();
        c.drag((10., 0.));
        assert!(((700. - c.at.0) * k - 10.).abs() < 0.01);
    }

    #[test]
    fn far_away_the_whole_photo_fits() {
        let mut c = quarters(400, 800);
        c.closer(0.0001);
        assert!((c.span() - 800.).abs() < 0.1 && c.at == (200., 400.));
        close(&c.jpeg(), 5, 80, BACK.0);
        close(&c.jpeg(), 60, 10, [250, 0, 0]);
        c.closer(1000.);
        assert!((c.zoom - NEAREST).abs() < 0.001);
        c.closer(0.0001);
        assert!(c.zoom == c.farthest() && c.at == (200., 400.));
    }

    #[test]
    fn photo_always_fits_in_one_message() {
        let path = std::env::temp_dir().join("skavurska-foto-teste.png");
        let mut seed = 9u32;
        // Ruído puro: o pior caso para a compressão.
        let img = RgbImage::from_fn(900, 500, |_, _| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            Rgb([(seed >> 24) as u8, (seed >> 16) as u8, (seed >> 8) as u8])
        });
        img.save(&path).unwrap();
        let mut c = Crop::open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        c.closer(0.0001);
        for _ in 0..7 {
            c.closer(1.5);
            let jpeg = c.jpeg();
            assert!(jpeg.len() <= net::PHOTO, "{} bytes", jpeg.len());
        }
    }
}
