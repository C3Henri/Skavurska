use super::view::{ACTIVE, BG, DIM, GOLD, IVORY, PANEL, PINK, WELL};
use super::*;
use crate::media::source::{self, Item, Source};

const PER_PAGE: usize = 8;
const COLUMNS: usize = 4;
const TILE: (f32, f32) = (190., 107.);

pub(super) struct Picker {
    hwnd: HWND,
    pub(super) items: Vec<Item>,
    page: usize,
    thumbs: Vec<(usize, isize)>,
    pub(super) programs: Option<Vec<programs::Program>>,
}

impl Picker {
    pub(super) unsafe fn open(hwnd: HWND) -> Self {
        let mut p = Self {
            hwnd,
            items: source::list(),
            page: 0,
            thumbs: vec![],
            programs: None,
        };
        p.load();
        p
    }

    fn pages(&self) -> usize {
        self.items.len().div_ceil(PER_PAGE).max(1)
    }

    fn shown(&self) -> std::ops::Range<usize> {
        let a = self.page * PER_PAGE;
        a..(a + PER_PAGE).min(self.items.len())
    }

    unsafe fn load(&mut self) {
        self.clear();
        for i in self.shown() {
            if let Source::Window(w) = self.items[i].source {
                if let Ok(t) = DwmRegisterThumbnail(self.hwnd, source::handle(w)) {
                    self.thumbs.push((i, t));
                }
            }
        }
    }

    unsafe fn clear(&mut self) {
        for (_, t) in self.thumbs.drain(..) {
            let _ = DwmUnregisterThumbnail(t);
        }
    }

    // As prévias são do Windows e ficam por cima de tudo: na outra página, somem.
    unsafe fn hide(&self) {
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_VISIBLE,
            fVisible: false.into(),
            ..Default::default()
        };
        for (_, t) in &self.thumbs {
            let _ = DwmUpdateThumbnailProperties(*t, &props);
        }
    }

    unsafe fn place(&self, i: usize, r: Rect, k: f32) {
        let Some(&(_, t)) = self.thumbs.iter().find(|t| t.0 == i) else {
            return;
        };
        let size = DwmQueryThumbnailSourceSize(t).unwrap_or(SIZE { cx: 16, cy: 9 });
        let s = (r.w / size.cx.max(1) as f32).min(r.h / size.cy.max(1) as f32);
        let (w, h) = (size.cx as f32 * s, size.cy as f32 * s);
        let (x, y) = (r.x + (r.w - w) / 2., r.y + (r.h - h) / 2.);
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE,
            rcDestination: RECT {
                left: (x * k) as i32,
                top: (y * k) as i32,
                right: ((x + w) * k) as i32,
                bottom: ((y + h) * k) as i32,
            },
            fVisible: true.into(),
            ..Default::default()
        };
        let _ = DwmUpdateThumbnailProperties(t, &props);
    }
}

impl Drop for Picker {
    fn drop(&mut self) {
        unsafe { self.clear() };
    }
}

impl App {
    pub(super) unsafe fn turn(&mut self, by: i32) {
        if let Some(p) = &mut self.picker {
            let page = (p.page as i32 + by).clamp(0, p.pages() as i32 - 1) as usize;
            if page != p.page {
                p.page = page;
                p.load();
            }
        }
    }

    pub(super) unsafe fn picker_view(&self, p: &Picker, w: f32, h: f32, k: f32) {
        self.hits.borrow_mut().clear();
        let c = &self.stage.canvas;
        self.zone(rc(0., 0., w, h), Cancel);
        c.shade(rc(0., 0., w, h), BG, 0.83);
        let b = rc(w / 2. - 422., h / 2. - 246., 844., 492.);
        self.zone(b, Nothing);
        c.fill(b, 20., PANEL);
        if let Some(list) = &p.programs {
            p.hide();
            return self.programs_view(list, b);
        }
        c.text(
            "O que vai mostrar?",
            Heavy,
            23.,
            b.x + 26.,
            b.y + 20.,
            IVORY,
        );
        self.button(
            rc(b.x + b.w - 58., b.y + 16., 40., 40.),
            "\u{e711}",
            Cancel,
            false,
        );
        for (n, i) in p.shown().enumerate() {
            let item = &p.items[i];
            let r = rc(
                b.x + 26. + (n % COLUMNS) as f32 * (TILE.0 + 10.5),
                b.y + 74. + (n / COLUMNS) as f32 * (TILE.1 + 57.),
                TILE.0,
                TILE.1,
            );
            let all = rc(r.x - 4., r.y - 4., r.w + 8., r.h + 42.);
            let hot = self.zone(all, Pick(i));
            c.fill(all, 12., if hot { ACTIVE } else { WELL });
            if let Source::Screen(_) = item.source {
                c.center("\u{e7f4}", Icon, 44., r, if hot { GOLD } else { DIM });
            }
            let label = rc(r.x + 6., r.y + r.h + 8., r.w - 12., 26.);
            c.clip(label);
            let name = c.width(&item.name, Body, 14.);
            if name < label.w {
                c.center(&item.name, Body, 14., label, IVORY)
            } else {
                c.text(&item.name, Body, 14., label.x, label.y + 3., IVORY)
            }
            c.unclip();
            p.place(i, r, k)
        }
        let y = b.y + b.h - 58.;
        self.button(
            rc(b.x + 22., y, 142., 40.),
            if self.audio {
                "Com áudio"
            } else {
                "Sem áudio"
            },
            Sound,
            self.audio,
        );
        let n = self.silent.lock().unwrap().len();
        if self.audio {
            let t = match n {
                0 => "Silenciar programas".into(),
                1 => "1 programa sem som".into(),
                _ => format!("{n} programas sem som"),
            };
            self.button(rc(b.x + 174., y, 200., 40.), &t, Programs, n > 0)
        }
        if p.page > 0 {
            self.button(
                rc(b.x + b.w - 106., y, 38., 38.),
                "\u{e76b}",
                Page(-1),
                false,
            )
        }
        if p.page + 1 < p.pages() {
            self.button(rc(b.x + b.w - 60., y, 38., 38.), "\u{e76c}", Page(1), false)
        }
    }

    unsafe fn programs_view(&self, list: &[programs::Program], b: Rect) {
        let c = &self.stage.canvas;
        self.button(
            rc(b.x + 18., b.y + 16., 40., 40.),
            "\u{e72b}",
            Programs,
            false,
        );
        c.text(
            "Quem fica sem som?",
            Heavy,
            23.,
            b.x + 70.,
            b.y + 20.,
            IVORY,
        );
        c.text(
            "Vale ao mostrar a tela inteira. Um navegador silenciado cala todas as abas.",
            Body,
            14.,
            b.x + 26.,
            b.y + 66.,
            DIM,
        );
        let silent = self.silent.lock().unwrap();
        for (i, p) in list.iter().take(14).enumerate() {
            let r = rc(
                b.x + 22. + (i % 2) as f32 * 404.,
                b.y + 98. + (i / 2) as f32 * 54.,
                396.,
                46.,
            );
            let (hot, off) = (self.zone(r, Silence(i)), silent.contains(&p.exe));
            c.fill(r, 12., if hot { ACTIVE } else { WELL });
            c.center(
                if off { "\u{e74f}" } else { "\u{e767}" },
                Icon,
                17.,
                rc(r.x + 6., r.y, 38., r.h),
                if off { PINK } else { GOLD },
            );
            c.clip(rc(r.x + 50., r.y, r.w - 140., r.h));
            c.text(&p.name, Body, 15., r.x + 50., r.y + 13., IVORY);
            c.unclip();
            if off {
                c.center(
                    "Sem som",
                    Body,
                    13.,
                    rc(r.x + r.w - 84., r.y, 76., r.h),
                    PINK,
                )
            }
        }
    }
}
