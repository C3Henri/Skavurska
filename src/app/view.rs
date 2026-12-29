use super::*;
pub(super) const BG: u32 = 0x100c1d;
pub(super) const PANEL: u32 = 0x191327;
pub(super) const WELL: u32 = 0x241a37;
pub(super) const ACTIVE: u32 = 0x48305d;
pub(super) const IVORY: u32 = 0xfff5da;
pub(super) const DIM: u32 = 0xc4b5dc;
pub(super) const PINK: u32 = 0xff418c;
pub(super) const GOLD: u32 = 0xffdc65;

unsafe fn bitmap(c: &Canvas, mut img: image::RgbaImage) -> Option<Bitmap> {
    for p in img.pixels_mut() {
        p.0.swap(0, 2);
        for i in 0..3 {
            p[i] = (p[i] as u16 * p[3] as u16 / 255) as u8
        }
    }
    c.bitmap(img.dimensions(), &img)
}
pub(super) unsafe fn art(c: &Canvas) -> Option<Bitmap> {
    bitmap(
        c,
        image::load_from_memory(include_bytes!("../../assets/mascote.png"))
            .ok()?
            .into_rgba8(),
    )
}
fn cell(i: usize, n: usize, r: Rect) -> Rect {
    const GAP: f32 = 10.;
    let size = |cols: usize| {
        let rows = n.div_ceil(cols);
        let w = (r.w - GAP * (cols - 1) as f32) / cols as f32;
        let h = (r.h - GAP * (rows - 1) as f32) / rows as f32;
        (w, h)
    };
    let wide = |cols: usize| size(cols).0.min(size(cols).1 * 16. / 9.);
    let cols = (1..=n)
        .max_by(|a, b| wide(*a).total_cmp(&wide(*b)))
        .unwrap_or(1);
    let (w, h) = size(cols);
    // A última linha fica no meio se sobrar espaço.
    let last = i / cols == (n - 1) / cols;
    let short = if last {
        (cols - 1 - (n - 1) % cols) as f32
    } else {
        0.
    };
    rc(
        r.x + (i % cols) as f32 * (w + GAP) + short * (w + GAP) / 2.,
        r.y + (i / cols) as f32 * (h + GAP),
        w,
        h,
    )
}

impl App {
    pub(super) unsafe fn draw(&mut self) {
        let mut r = RECT::default();
        if IsIconic(self.hwnd).as_bool()
            || GetClientRect(self.hwnd, &mut r).is_err()
            || r.right < 1
            || r.bottom < 1
        {
            return;
        }
        let (w, h) = (r.right as u32, r.bottom as u32);
        if self.stage.resize(w, h).is_err() {
            return;
        }
        let k = (GetDpiForWindow(self.hwnd) as f32 / 96.)
            .min(w as f32 / 890.)
            .min(h as f32 / 575.);
        let (w, h) = (w as f32 / k, h as f32 / k);
        self.hits.borrow_mut().clear();
        self.shown = !self.idle();
        self.drawn = Instant::now();
        self.stage.canvas.begin(k);
        let c = &self.stage.canvas;
        c.clear(BG);
        if let Some(s) = &self.session {
            self.room(s, w, h, k)
        } else {
            self.home(w, h)
        }
        if self.card.open {
            self.profile_view(w, h)
        }
        if !self.notice.is_empty() {
            let n = c.width(&self.notice, Body, 15.) + 38.;
            let b = rc((w - n) / 2., h - 56., n, 38.);
            c.fill(b, 18., ACTIVE);
            c.center(&self.notice, Body, 15., b, IVORY)
        }
        if c.end().is_ok() {
            let _ = self.stage.chain.Present(0, DXGI_PRESENT_DO_NOT_WAIT);
        }
        if self.session.as_ref().is_some_and(|s| s.chat.lively()) {
            SetTimer(Some(self.hwnd), FAST, 40, None);
        } else {
            let _ = KillTimer(Some(self.hwnd), FAST);
        }
    }
    pub(super) fn zone(&self, r: Rect, a: Act) -> bool {
        self.hits.borrow_mut().push((r, a));
        r.has(self.mouse)
    }
    unsafe fn pill(&self, r: Rect, t: &str, a: Act) {
        let c = &self.stage.canvas;
        let hot = self.zone(r, a);
        let d = if hot && self.pressed == Some(a) {
            3.
        } else if hot {
            -2.
        } else {
            0.
        };
        let b = rc(r.x, r.y + d, r.w, r.h);
        let rad = r.h / 2.;
        c.fill(rc(r.x + 3., r.y + 4., r.w, r.h), rad, PINK);
        c.fill(b, rad, BG);
        c.fill(rc(b.x + 2., b.y + 2., b.w - 4., b.h - 4.), rad - 2., IVORY);
        c.fill(
            rc(b.x + 7., b.y + 7., b.w - 10., b.h - 10.),
            rad - 5.,
            if hot { 0xffe98b } else { GOLD },
        );
        if a == Enter {
            c.text(t, Title, 25., b.x + 22., b.y + 10., BG);
            c.center(
                "\u{e72a}",
                Icon,
                20.,
                rc(b.x + b.w - 62., b.y, 52., b.h),
                BG,
            )
        } else {
            c.center(t, Title, 18., b, BG)
        }
    }
    pub(super) unsafe fn button(&self, r: Rect, t: &str, a: Act, on: bool) {
        let c = &self.stage.canvas;
        let hot = self.zone(r, a);
        if hot || on {
            c.fill(r, 18., if hot { ACTIVE } else { 0x39294f })
        }
        let icon = t.starts_with(|c: char| ('\u{e000}'..='\u{f8ff}').contains(&c));
        c.center(
            t,
            if icon { Icon } else { Body },
            if icon { 17. } else { 15. },
            r,
            if hot || on { GOLD } else { DIM },
        )
    }
    unsafe fn logo(&self, x: f32) {
        let c = &self.stage.canvas;
        for (i, col) in [GOLD, PINK, 0x9873bc].into_iter().enumerate() {
            let a = x + i as f32 * 14.;
            let b = 54. - i as f32 * 4.;
            c.poly(
                &[
                    (a, b),
                    (a + 7., b - 21.),
                    (a + 17., b - 24.),
                    (a + 10., b - 3.),
                ],
                col,
            )
        }
    }
    pub(super) unsafe fn field(&self, r: Rect, i: usize) {
        let c = &self.stage.canvas;
        let f = &self.fields[i];
        let active = i == self.focus;
        let hot = self.zone(r, Input(i));
        let round = if i >= MESSAGE { 18. } else { 6. };
        c.fill(r, round, WELL);
        c.stroke(
            r,
            round,
            if hot || active { 0x9873bc } else { 0x554267 },
            1.,
        );
        let t = if i == PASS {
            "•".repeat(f.text.chars().count())
        } else {
            f.text.clone()
        };
        let b = rc(
            r.x + if i == MESSAGE { 82. } else { 14. },
            r.y,
            r.w - if i == MESSAGE { 124. } else { 28. },
            r.h,
        );
        c.clip(b);
        let dx = c.width(
            &t[..t.char_indices().nth(f.at).map_or(t.len(), |e| e.0)],
            Body,
            16.,
        );
        let x = b.x - (dx - b.w + 4.).max(0.);
        if f.all && active {
            c.fill(b, 2., ACTIVE)
        }
        if f.text.is_empty() && i >= MESSAGE {
            let hint = if i == SEARCH {
                "Buscar GIF"
            } else {
                "Mensagem"
            };
            c.text(hint, Body, 16., x, b.y + 12., 0x7d6e94)
        }
        c.text(&t, Body, 16., x, b.y + 12., IVORY);
        if active && !f.all {
            c.fill(rc(x + dx, b.y + 12., 1., 20.), 0., GOLD)
        }
        c.unclip()
    }
    unsafe fn home(&self, w: f32, h: f32) {
        let c = &self.stage.canvas;
        let x = w * 0.1;
        let fw = (w * 0.34).min(490.);
        self.logo(w * 0.055);
        c.text("SKAVURSKA", Heavy, 20., w * 0.055 + 55., 25., IVORY);
        let cy = 0.55 * h;
        let cx = 0.73 * w;
        let rad = (w * 0.184).min(h * 0.32);
        for i in 0..84 {
            if i > 30 && i % 6 == 0 {
                continue;
            }
            let t = i as f32 / 84.;
            let y = cy - rad + t * 2. * rad;
            let v = if i < 60 {
                0xff0000 + ((208. - 201. * t) as u32) * 256 + (97. + 76. * t) as u32
            } else {
                0xff3090 - (((t - 0.71) * 280.) as u32) * 65536 + ((t - 0.71) * 340.) as u32
            };
            c.clip(rc(cx - rad - 1., y, rad * 2. + 2., rad / 42. + 0.6));
            c.oval(cx, cy, rad, rad, v);
            c.unclip()
        }
        for i in -5..=5 {
            let z = i as f32 * rad * 0.28;
            c.line(
                &[(cx + z * 0.45, cy + rad * 0.94), (cx + z, h)],
                0x2c1c43,
                1.,
            )
        }
        if let Some(b) = &self.art {
            c.picture(
                b,
                rc(cx - rad * 1.01, cy - rad * 1.18, rad * 1.88, rad * 2.35),
            )
        }
        let mark = format!("Versão {}", update::VERSION);
        c.text(&mark, Body, 12., w * 0.055, h - 30., DIM);
        if let Some(found) = &*self.update.found.lock().unwrap() {
            let (t, bw) = match found {
                Found::Ready(v) => (format!("Reiniciar na versão {v}"), 226.),
                Found::Manual(v) => (format!("Baixar a versão {v}"), 206.),
            };
            self.button(rc(w * 0.945 - bw, 19., bw, 38.), &t, Restart, true)
        }
        let dy = if self.join { 76. } else { 88. };
        let y = ((h - (if self.join { 452. } else { 396. })) / 2. + 44.)
            .min(h - if self.join { 430. } else { 396. });
        let size = (fw / 5.6).min(78.).min(h * 0.103);
        for (d, col) in [(8., 0x84289f), (4., PINK), (0., IVORY)] {
            c.text("SKAVURSKA", Title, size, x, y - 40. + d, col)
        }
        let top = y + if self.join { 66. } else { 86. };
        self.button(rc(x, top, 112., 39.), "Nova sala", Tab(false), !self.join);
        self.button(
            rc(x + 124., top, 116., 39.),
            "Via convite",
            Tab(true),
            self.join,
        );
        let n = if self.join { 3 } else { 2 };
        for i in 0..n {
            let yy = top + 56. + dy * i as f32;
            c.text(
                ["Apelido", "Senha da sala", "Convite"][i],
                Body,
                15.,
                x,
                yy,
                IVORY,
            );
            if i == NAME {
                self.profile_link(x + fw, yy)
            }
            self.field(rc(x, yy + 24., fw, 45.), i)
        }
        self.pill(
            rc(x, top + 63. + dy * n as f32, fw, 54.),
            if self.join { "ENTRAR" } else { "CRIAR SALA" },
            Enter,
        )
    }
    pub(super) unsafe fn spin(&self, x: f32, y: f32) {
        for i in 0..9 {
            let a = (i as f32 + self.start.elapsed().as_secs_f32() * 10.) * 0.698;
            let r = 1. + i as f32 * 0.21;
            self.stage
                .canvas
                .oval(x + a.cos() * 12., y + a.sin() * 12., r, r, GOLD)
        }
    }
    unsafe fn room(&self, s: &Session, w: f32, h: f32, k: f32) {
        let c = &self.stage.canvas;
        if s.view.status == Status::Connecting {
            self.spin(w / 2., h / 2.);
            if s.back.is_some() {
                let r = rc(0., h / 2. - 66., w, 30.);
                c.center("Voltando para a sala", Body, 17., r, DIM)
            }
            self.button(
                rc(w / 2. - 54., h / 2. + 42., 108., 40.),
                "Cancelar",
                Leave,
                false,
            );
            return;
        }
        let full = self.windowed.is_some();
        let mut b = rc(18., 76., w - 36., h - 94.);
        if !full {
            self.logo(24.);
            // Lugar do microfone, à esquerda de Pessoas.
            let shift = 44.;
            let busy = match (s.view.me == 0 && !self.people, s.live.is_some()) {
                (true, true) => 666.,
                (true, false) => 572.,
                (false, true) => 504.,
                _ => 407.,
            };
            if w - busy - shift > 230. {
                c.text("SKAVURSKA", Heavy, 20., 79., 25., IVORY)
            }
            self.mic_button(rc(w - 451., 20., 40., 36.), s);
            self.button(rc(w - 407., 20., 40., 36.), "\u{e716}", People, self.people);
            c.text(
                &s.view.peers.len().to_string(),
                Body,
                13.,
                w - 366.,
                29.,
                GOLD,
            );
            self.button(rc(w - 298., 20., 40., 36.), "\u{e8bd}", Chat, self.chat);
            self.button(
                rc(w - 342., 20., 40., 36.),
                "\u{e7fc}",
                Overlay,
                self.over.on,
            );
            if s.chat.unread {
                c.oval(w - 262., 24., 4., 4., PINK)
            }
            self.pill(
                rc(w - 240., 17., 166., 41.),
                if s.live.is_some() {
                    "PARAR ENVIO"
                } else {
                    "COMPARTILHAR"
                },
                Share,
            );
            self.button(rc(w - 57., 20., 38., 36.), "\u{e8bb}", Leave, false);
            if s.live.is_some() {
                let x = if s.view.me == 0 && !self.people {
                    w - 666.
                } else {
                    w - 504.
                };
                self.button(rc(x - shift, 19., 86., 38.), "Trocar", Change, true)
            }
            if self.people {
                c.fill(rc(18., 76., 210., b.h), 16., PANEL);
                c.text("Pessoas", Heavy, 16., 35., 95., IVORY);
                self.button(rc(186., 89., 32., 32.), "\u{e711}", People, false);
                for (i, p) in s.view.peers.iter().enumerate() {
                    let y = 137. + i as f32 * 56.;
                    let rr = rc(24., y, 198., 52.);
                    if p.sharing
                        && p.id != s.view.me
                        && (self.zone(rr, Focus(p.id)) || p.id == s.primary)
                    {
                        c.fill(rr, 12., WELL)
                    }
                    let own = p.id == s.view.me;
                    if own && self.zone(rr, Profile) {
                        c.fill(rr, 12., WELL)
                    }
                    if self.voices & 1 << p.id != 0 {
                        c.oval(53., y + 26., 20., 20., GOLD)
                    }
                    self.avatar(53., y + 26., 17., p.id, &p.name);
                    // Na conversa, cada um tem a sua barra de volume.
                    let bar = p.voice != net::OUT && !own && s.voice() != net::OUT;
                    c.clip(rc(78., y, 96., 50.));
                    let up = if bar { 7. } else { 17. };
                    c.text(&p.name, Body, 14., 78., y + up, IVORY);
                    c.unclip();
                    if bar {
                        self.voice_volume(rc(70., y + 26., 122., 22.), p.id, &p.name)
                    }
                    if p.voice != net::OUT {
                        let tone = if p.voice == net::MUTED {
                            0x7d6e94
                        } else {
                            GOLD
                        };
                        let cy = y + up + 9.;
                        c.center("\u{e720}", Icon, 13., rc(176., cy - 10., 20., 20.), tone);
                        if p.voice == net::MUTED {
                            c.line(&[(180., cy - 6.), (192., cy + 6.)], PINK, 2.)
                        }
                    }
                    if p.sharing {
                        c.oval(204., y + up + 9., 5., 5., PINK)
                    }
                }
                if s.view.me != 0 {
                    c.center(
                        &format!(
                            "{}  ·  {} ms",
                            if s.view.direct { "Direto" } else { "Túnel" },
                            s.view.rtt
                        ),
                        Body,
                        13.,
                        rc(28., h - 70., 190., 39.),
                        DIM,
                    )
                }
                b.x += 224.;
                b.w -= 224.;
            }
            if self.chat {
                let cw = (w * 0.264).clamp(296., 346.);
                self.chat_panel(s, rc(w - 18. - cw, 76., cw, b.h));
                b.w -= cw + 14.
            }
            if s.view.me == 0 {
                let r = if self.people {
                    rc(28., h - 70., 190., 39.)
                } else {
                    rc(w - 572. - shift, 19., 148., 38.)
                };
                if s.view.invite.is_some() {
                    self.button(r, "Copiar convite", Invite, true)
                } else if s.view.note.is_empty() {
                    self.spin(r.x + r.w / 2., r.y + 20.)
                } else {
                    c.center(s.view.note, Body, 13., r, PINK)
                }
            }
        } else {
            b = rc(0., 0., w, h)
        }
        self.stage_view(s, b);
        if self.nerd.open {
            self.nerd_view(s, b)
        }
        if !self.chat || full {
            self.toasts(s, b)
        }
        if let Some(p) = &self.picker {
            self.picker_view(p, w, h, k)
        }
    }

    unsafe fn stage_view(&self, s: &Session, r: Rect) {
        let c = &self.stage.canvas;
        let ids = s.tiles();
        if ids.is_empty() {
            if s.view.me == 0 && s.view.invite.is_none() && s.view.note.is_empty() {
                let y = r.y + r.h / 2.;
                self.spin(r.x + r.w / 2., y - 44.);
                c.center(
                    "Gerando o link da sala",
                    Body,
                    17.,
                    rc(r.x, y - 15., r.w, 30.),
                    IVORY,
                );
                c.center(
                    "Pode levar alguns minutos. Deixe o Skavurska aberto.",
                    Body,
                    13.,
                    rc(r.x, y + 13., r.w, 24.),
                    DIM,
                )
            } else {
                c.center("Aguardando transmissão", Body, 17., r, DIM)
            }
            if self.windowed.is_some() {
                self.button(rc(r.w - 60., 20., 40., 40.), "\u{e73f}", Full, true)
            }
            return;
        }
        let mut main = r;
        for (i, &id) in ids.iter().enumerate() {
            if s.mode == 0 && i != 0 {
                break;
            }
            let mut b = r;
            if s.mode == 1 {
                b = cell(i, ids.len(), r)
            }
            if s.mode == 2 && i > 0 {
                b.w = main.w * 0.28;
                b.h = (b.w * 0.5625).min(main.h / 2.);
                let (x, y) = self.pip.unwrap_or((
                    main.x + main.w - b.w / 2. - 14.,
                    main.y + main.h - b.h / 2. - 60.,
                ));
                b.x = (x - b.w / 2.).clamp(main.x, main.x + main.w - b.w);
                b.y = (y - b.h / 2. - (i - 1) as f32 * (b.h + 8.))
                    .clamp(main.y, main.y + main.h - b.h)
            }
            if let Some((bmp, size)) = s.picture(id) {
                let k = (b.w / size.0 as f32).min(b.h / size.1 as f32);
                let (w, h) = (size.0 as f32 * k, size.1 as f32 * k);
                b = rc(b.x + (b.w - w) / 2., b.y + (b.h - h) / 2., w, h);
                c.picture(bmp, b)
            } else {
                c.fill(b, 10., PANEL);
                self.spin(b.x + b.w / 2., b.y + b.h / 2.)
            }
            if i == 0 {
                main = b
            }
            self.zone(
                b,
                if s.mode == 2 && i > 0 {
                    Pip(id)
                } else {
                    Focus(id)
                },
            );
            if self.shown {
                let t = if id == s.view.me {
                    "Você".into()
                } else {
                    s.name(id)
                };
                let rr = rc(
                    b.x + 8.,
                    b.y + b.h - 39.,
                    (c.width(&t, Body, 13.) + 30.).min(b.w),
                    30.,
                );
                c.fill(rr, 15., BG);
                c.clip(rr);
                c.center(
                    &t,
                    Body,
                    13.,
                    rr,
                    if id == s.primary { GOLD } else { IVORY },
                );
                c.unclip();
                if id != s.view.me {
                    self.volume_view(s, id, b, i == 0)
                }
            }
        }
        if self.shown {
            let watching = !s.videos.is_empty();
            if s.fps > 0 && watching {
                let path = if s.view.direct { "direto" } else { "túnel" };
                let t = format!("{} fps   {} ms   {path}", s.fps, s.view.rtt);
                let r = rc(main.x + 8., main.y + 8., c.width(&t, Body, 13.) + 28., 30.);
                c.fill(r, 15., BG);
                c.center(&t, Body, 13., r, IVORY)
            }
            let mut buttons = vec![];
            if self.windowed.is_some() && s.voice() != net::OUT {
                buttons.push(("\u{e720}", Mic))
            }
            if watching {
                let quiet = self.player.mute.load(Relaxed);
                buttons.push((if quiet { "\u{e74f}" } else { "\u{e767}" }, Mute))
            }
            if ids.len() > 1 {
                buttons.extend([
                    ("\u{e7f4}", Mode(0)),
                    ("\u{e89f}", Mode(1)),
                    ("\u{e8a7}", Mode(2)),
                    ("\u{e8ab}", Swap),
                ])
            }
            buttons.push(("\u{e9d9}", Nerd));
            buttons.push(("\u{e740}", Full));
            let len = buttons.len() as f32 * 38. + 8.;
            let x = main.x + main.w - len - 8.;
            let y = main.y + main.h - 47.;
            c.fill(rc(x, y, len, 42.), 21., BG);
            for (i, (t, a)) in buttons.into_iter().enumerate() {
                let r = rc(x + 4. + 38. * i as f32, y + 3., 36., 36.);
                if a == Mic {
                    self.mic_button(r, s);
                    continue;
                }
                self.button(r, t, a, a == Mode(s.mode) || a == Nerd && self.nerd.open)
            }
        }
    }
}
