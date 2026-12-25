use super::session::Said;
use super::video::Screen;
use super::view::{ACTIVE, DIM, GOLD, IVORY, PANEL, WELL};
use super::*;
use crate::gifs::{self, Gif as Clip};
use crate::msn::{Message, FACES};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::sync::{mpsc, Mutex};
use std::thread;

const HISTORY: usize = 120;
const CLIPS: usize = 30;
const TOAST: Duration = Duration::from_secs(7);

#[derive(Copy, Clone, PartialEq)]
pub(super) enum Pop {
    None,
    Emoji,
    Gif,
}

pub(super) enum What {
    Text(Message),
    Gif(String),
}

pub(super) struct Line {
    pub(super) from: String,
    mine: bool,
    pub(super) what: What,
    at: Instant,
}

enum Load {
    Wait,
    Fail,
    Done(Clip),
}

type Found = (u32, Option<Vec<String>>);

#[derive(Default)]
struct Inbox {
    found: Mutex<Option<Found>>,
    loads: Mutex<HashMap<String, Load>>,
}

struct Emoticon {
    clip: Clip,
    bitmap: Bitmap,
    frame: usize,
}

struct Shown {
    bmp: Bitmap,
    frame: usize,
    used: Instant,
}

pub(super) struct Chat {
    pub(super) lines: VecDeque<Line>,
    pub(super) unread: bool,
    typed: Option<Instant>,
    asked: u32,
    results: Option<Vec<String>>,
    row: usize,
    link: Option<String>,
    screen: Arc<Screen>,
    inbox: Arc<Inbox>,
    jobs: mpsc::Sender<String>,
    shown: RefCell<HashMap<String, Shown>>,
    moving: Cell<bool>,
    faces: RefCell<HashMap<usize, Emoticon>>,
}

impl Chat {
    pub(super) fn new(screen: Arc<Screen>) -> Self {
        let inbox = Arc::new(Inbox::default());
        let (jobs, rx) = mpsc::channel::<String>();
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..3 {
            let (rx, inbox, screen) = (rx.clone(), inbox.clone(), screen.clone());
            thread::spawn(move || loop {
                let Ok(url) = rx.lock().unwrap().recv() else {
                    return;
                };
                let done = gifs::load(&url).map_or(Load::Fail, Load::Done);
                inbox.loads.lock().unwrap().insert(url, done);
                screen.wake();
            });
        }
        Self {
            lines: VecDeque::new(),
            unread: false,
            typed: None,
            asked: 0,
            results: None,
            row: 0,
            link: None,
            screen,
            inbox,
            jobs,
            shown: Default::default(),
            moving: Default::default(),
            faces: Default::default(),
        }
    }

    fn seek(&mut self, q: String) {
        self.asked += 1;
        (self.results, self.row) = (None, 0);
        let (n, inbox, screen) = (self.asked, self.inbox.clone(), self.screen.clone());
        thread::spawn(move || {
            let r = gifs::find(&q);
            *inbox.found.lock().unwrap() = Some((n, r));
            screen.wake();
        });
    }

    fn hear(&mut self, (_, kind, body): Said, from: String, mine: bool) {
        let text: String = String::from_utf8_lossy(&body)
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        let what = match kind {
            net::TEXT => What::Text(Message::parse(&text)),
            net::GIF if gifs::allowed(&text) => What::Gif(text),
            _ => return,
        };
        self.lines.push_back(Line {
            from,
            mine,
            what,
            at: Instant::now(),
        });
        if self.lines.len() > HISTORY {
            self.lines.pop_front();
        }
    }

    fn tidy(&mut self) {
        let shown = self.shown.get_mut();
        if shown.len() > CLIPS {
            let mut old: Vec<_> = shown.iter().map(|(k, s)| (s.used, k.clone())).collect();
            old.sort();
            let mut loads = self.inbox.loads.lock().unwrap();
            for (_, k) in old.into_iter().take(10) {
                shown.remove(&k);
                loads.remove(&k);
            }
        }
    }

    pub(super) fn lively(&self) -> bool {
        self.moving.take()
    }

    pub(super) fn news(&self) -> bool {
        self.fresh() > 0
    }

    fn fresh(&self) -> usize {
        self.lines
            .iter()
            .rev()
            .take(3)
            .take_while(|l| l.at.elapsed() < TOAST)
            .count()
    }
}

impl App {
    pub(super) unsafe fn chat_sync(&mut self) -> bool {
        let Some(s) = &mut self.session else {
            return false;
        };
        let mut dirty = s.chat.fresh() > 0;
        while let Ok(m) = s.said.try_recv() {
            let (name, mine) = (s.name(m.0), s.view.me == m.0);
            s.chat.hear(m, name, mine);
            s.chat.unread |= !self.chat;
            self.scroll = 0;
            dirty = true
        }
        let found = s.chat.inbox.found.lock().unwrap().take();
        if let Some((_, r)) = found.filter(|f| f.0 == s.chat.asked) {
            match s.chat.link.take() {
                Some(text) => match r.and_then(|l| l.into_iter().next()) {
                    Some(gif) => s.net.say(net::GIF, gif.as_bytes()),
                    None => s.net.say(net::TEXT, text.as_bytes()),
                },
                None => s.chat.results = Some(r.unwrap_or_default()),
            }
            dirty = true
        }
        let pause = Duration::from_millis(400);
        if s.chat.typed.is_some_and(|t| t.elapsed() > pause) {
            s.chat.typed = None;
            s.chat.seek(self.fields[SEARCH].text.clone())
        }
        s.chat.tidy();
        dirty
    }

    pub(super) unsafe fn chat_act(&mut self, a: Act) {
        let Some(s) = &mut self.session else { return };
        match a {
            Chat => {
                self.chat = !self.chat;
                self.pop = Pop::None;
                self.focus = MESSAGE;
                s.chat.unread = false
            }
            Pop(p) => {
                self.pop = if self.pop == p { Pop::None } else { p };
                self.focus = MESSAGE;
                if self.pop == Pop::Gif {
                    self.focus = SEARCH;
                    self.fields[SEARCH] = Field::default();
                    s.chat.seek(String::new())
                }
            }
            Emoji(i) => {
                let code = FACES[i].0;
                let field = &self.fields[MESSAGE];
                if field.all || field.text.chars().count() + code.len() <= LIMITS[MESSAGE] {
                    self.insert(code);
                }
                self.pop = Pop::None
            }
            Gif(i) => {
                if let Some(u) = s.chat.results.as_ref().and_then(|r| r.get(i)) {
                    s.net.say(net::GIF, u.as_bytes())
                }
                (self.pop, self.focus) = (Pop::None, MESSAGE)
            }
            Send if self.focus == SEARCH => {
                s.chat.typed = Some(Instant::now() - Duration::from_secs(1))
            }
            Send => {
                let t = std::mem::take(&mut self.fields[MESSAGE]).text;
                self.pop = Pop::None;
                self.say(t.trim())
            }
            _ => {}
        }
    }

    fn say(&mut self, t: &str) {
        let Some(s) = &mut self.session else { return };
        if gifs::is_link(t) {
            s.chat.link = Some(t.into());
            s.chat.seek(t.into())
        } else if !t.is_empty() {
            s.net.say(net::TEXT, t.as_bytes())
        }
    }

    pub(super) fn pasted(&mut self, t: &str) {
        if self.session.is_some() && self.focus == MESSAGE && gifs::is_link(t) {
            self.say(t)
        } else {
            self.insert(t)
        }
    }

    pub(super) fn chat_edited(&mut self) {
        if let (SEARCH, Some(s)) = (self.focus, &mut self.session) {
            s.chat.typed = Some(Instant::now())
        }
    }

    pub(super) fn chat_wheel(&mut self, d: i32) {
        let Some(s) = &mut self.session else { return };
        if self.pop == Pop::Gif {
            let rows = s.chat.results.as_ref().map_or(0, |r| r.len().div_ceil(2));
            s.chat.row = (s.chat.row as i32 - d).clamp(0, rows.saturating_sub(3) as i32) as usize
        } else {
            let last = s.chat.lines.len().saturating_sub(1) as i32;
            self.scroll = (self.scroll as i32 + d).clamp(0, last) as usize
        }
    }

    unsafe fn gif(&self, s: &Session, url: &str, r: Rect) {
        let c = &self.stage.canvas;
        let mut loads = s.chat.inbox.loads.lock().unwrap();
        let clip = match loads.get(url) {
            Some(Load::Done(g)) => g,
            other => {
                if other.is_none() {
                    loads.insert(url.into(), Load::Wait);
                    let _ = s.chat.jobs.send(url.into());
                }
                return c.center("\u{eb9f}", Icon, 26., r, DIM);
            }
        };
        // Quem está jogando não gasta placa de vídeo com animação que não vê.
        let still = s.live.is_some() && GetForegroundWindow() != self.hwnd;
        let i = if still {
            0
        } else {
            clip.at(self.start.elapsed().as_millis() as u32)
        };
        if !still && clip.frames.len() > 1 {
            s.chat.moving.set(true)
        }
        let mut shown = s.chat.shown.borrow_mut();
        if !shown.contains_key(url) {
            let Some(bmp) = c.bitmap(clip.size, &clip.frames[i].0) else {
                return;
            };
            let new = Shown {
                bmp,
                frame: i,
                used: Instant::now(),
            };
            shown.insert(url.into(), new);
        }
        let g = shown.get_mut(url).unwrap();
        if g.frame != i {
            let px = clip.frames[i].0.as_ptr();
            let _ = g.bmp.CopyFromMemory(None, px as _, clip.size.0 * 4);
            g.frame = i
        }
        g.used = Instant::now();
        let k = (r.w / clip.size.0 as f32).min(r.h / clip.size.1 as f32);
        let (w, h) = (clip.size.0 as f32 * k, clip.size.1 as f32 * k);
        c.picture(&g.bmp, rc(r.x + (r.w - w) / 2., r.y + (r.h - h) / 2., w, h))
    }

    unsafe fn line(&self, s: &Session, l: &Line, x: f32, bottom: f32, w: f32) -> f32 {
        let c = &self.stage.canvas;
        let text = match &l.what {
            What::Text(t) => t,
            What::Gif(url) => {
                let top = bottom - 122.;
                c.text(&l.from, Heavy, 14., x, top, GOLD);
                self.gif(s, url, rc(x, top + 22., 180., 100.));
                return top;
            }
        };
        let layout = c.message(text, w);
        let h = layout.height;
        let top = bottom - h - 22.;
        let name = if l.mine { DIM } else { GOLD };
        c.text(&l.from, Heavy, 14., x, top, name);
        layout.draw(c, x, top + 22., IVORY, |i, r| self.emoticon(&s.chat, i, r));
        top
    }

    pub(super) unsafe fn toasts(&self, s: &Session, r: Rect) {
        let c = &self.stage.canvas;
        let mut y = r.y + r.h - 62.;
        for l in s.chat.lines.iter().rev().take(s.chat.fresh()) {
            let h = match &l.what {
                What::Text(t) => c.message(t, 280.).height + 22.,
                What::Gif(_) => 122.,
            } + 20.;
            y -= h + 8.;
            c.shade(rc(r.x + 16., y, 308., h), PANEL, 0.92);
            self.line(s, l, r.x + 30., y + h - 10., 280.);
        }
    }

    pub(super) unsafe fn chat_panel(&self, s: &Session, r: Rect) {
        let c = &self.stage.canvas;
        let (x, y, w) = (r.x, r.y + r.h - 60., r.w);
        c.fill(r, 16., PANEL);
        c.text("Chat", Heavy, 17., x + 20., r.y + 18., IVORY);
        self.button(
            rc(x + w - 48., r.y + 12., 36., 36.),
            "\u{e711}",
            Chat,
            false,
        );
        let end = if self.pop == Pop::Emoji {
            self.emojis(&s.chat, x, y, w, r.h)
        } else {
            y
        };
        c.clip(rc(x + 14., r.y + 54., w - 28., (end - r.y - 64.).max(0.)));
        let mut top = end - 14.;
        for l in s.chat.lines.iter().rev().skip(self.scroll) {
            if top < r.y + 45. {
                break;
            }
            top = self.line(s, l, x + 20., top, w - 40.) - 13.
        }
        c.unclip();
        self.field(rc(x + 12., y, w - 24., 46.), MESSAGE);
        let emoji = rc(x + 16., y + 5., 35., 36.);
        self.button(emoji, "\u{e76e}", Pop(Pop::Emoji), self.pop == Pop::Emoji);
        let gif = rc(x + 51., y + 5., 39., 36.);
        self.button(gif, "GIF", Pop(Pop::Gif), self.pop == Pop::Gif);
        self.button(rc(x + w - 53., y + 5., 36., 36.), "\u{e724}", Send, false);
        if self.pop == Pop::Gif {
            self.gallery(s, rc(x + 5., r.y + 54., w - 10., y - r.y - 60.))
        }
    }

    unsafe fn emoticon(&self, chat: &Chat, i: usize, r: Rect) {
        let c = &self.stage.canvas;
        let mut faces = chat.faces.borrow_mut();
        let icon = match faces.entry(i) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let Some(clip) = gifs::emoticon(FACES[i].2) else {
                    return;
                };
                let Some(bitmap) = c.bitmap(clip.size, &clip.frames[0].0) else {
                    return;
                };
                e.insert(Emoticon {
                    clip,
                    bitmap,
                    frame: 0,
                })
            }
        };
        if icon.clip.frames.len() > 1 && GetForegroundWindow() == self.hwnd {
            chat.moving.set(true);
            let frame = icon.clip.at(self.start.elapsed().as_millis() as u32);
            if frame != icon.frame {
                let px = icon.clip.frames[frame].0.as_ptr();
                if icon
                    .bitmap
                    .CopyFromMemory(None, px as _, icon.clip.size.0 * 4)
                    .is_ok()
                {
                    icon.frame = frame;
                }
            }
        }
        c.picture(&icon.bitmap, r)
    }

    unsafe fn emojis(&self, chat: &Chat, x: f32, y: f32, w: f32, h: f32) -> f32 {
        let c = &self.stage.canvas;
        // A janela do overlay pode ter só 340 px de altura.
        let cols = if h < 420. { 10 } else { 8 };
        let rows = FACES.len().div_ceil(cols);
        let bh = ((h - 134.) / rows as f32).min(34.);
        let bw = (w - 28.) / cols as f32;
        let height = rows as f32 * bh + 12.;
        let back = rc(x + 8., y - height - 8., w - 16., height);
        self.zone(back, Nothing);
        c.fill(back, 16., WELL);
        for i in 0..FACES.len() {
            let b = rc(
                x + 14. + (i % cols) as f32 * bw,
                back.y + 6. + (i / cols) as f32 * bh,
                bw,
                bh,
            );
            if self.zone(b, Emoji(i)) {
                c.fill(b, 9., ACTIVE)
            }
            self.emoticon(
                chat,
                i,
                rc(
                    (b.x + (bw - 20.) / 2.).round(),
                    (b.y + (bh - 20.) / 2.).round(),
                    20.,
                    20.,
                ),
            )
        }
        back.y
    }

    unsafe fn gallery(&self, s: &Session, r: Rect) {
        let c = &self.stage.canvas;
        self.zone(r, Nothing);
        c.fill(r, 14., WELL);
        self.field(rc(r.x + 8., r.y + 8., r.w - 16., 42.), SEARCH);
        let area = rc(r.x + 8., r.y + 58., r.w - 16., r.h - 66.);
        let list = match &s.chat.results {
            Some(l) if !l.is_empty() => l,
            Some(_) => return c.center("Nenhum GIF", Body, 15., area, DIM),
            None => return self.spin(area.x + area.w / 2., area.y + area.h / 2.),
        };
        let (bw, bh) = ((area.w - 8.) / 2., 92.);
        let rows = (area.h / (bh + 8.)).max(1.) as usize;
        let first = s.chat.row * 2;
        for (i, url) in list.iter().enumerate().skip(first).take(rows * 2) {
            let n = i - first;
            let b = rc(
                area.x + (n % 2) as f32 * (bw + 8.),
                area.y + (n / 2) as f32 * (bh + 8.),
                bw,
                bh,
            );
            c.fill(b, 8., PANEL);
            self.gif(s, url, rc(b.x + 3., b.y + 3., b.w - 6., b.h - 6.));
            if self.zone(b, Gif(i)) {
                c.stroke(b, 8., GOLD, 2.)
            }
        }
    }
}
