mod chat;
mod clipboard;
mod crop;
mod field;
mod nerd;
mod overlay;
mod picker;
mod profile;
mod session;
mod stage;
mod store;
mod ui;
mod video;
mod view;
#[cfg(test)]
mod visual_test;
mod volume;
mod window;

use crate::media::programs::{self, Silent};
use crate::media::sound::{Player, SPEECH};
use crate::media::source::{self, Source};
use crate::net::{self, Status, NOBODY};
use crate::update::{self, Found, Update};
use chat::Pop;
use clipboard::{copy, paste};
use field::Field;
use picker::Picker;
use session::Session;
use stage::Stage;
use std::sync::{atomic::Ordering::Relaxed, Arc};
use std::time::{Duration, Instant};
use ui::{Face::*, *};
pub use window::run;
use window::FAST;
use windows::core::{w, Result, HSTRING};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1 as Bitmap;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::DXGI_PRESENT_DO_NOT_WAIT;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_WAKE: u32 = WM_APP + 1;
const WM_FRAME: u32 = WM_APP + 2;

const NAME: usize = 0;
const PASS: usize = 1;
const LINK: usize = 2;
const MESSAGE: usize = 3;
const SEARCH: usize = 4;
const LIMITS: [usize; 5] = [14, 48, 350, 180, 60];

#[derive(Copy, Clone, PartialEq)]
enum Act {
    Tab(bool),
    Input(usize),
    Enter,
    Leave,
    Invite,
    People,
    Chat,
    Share,
    Change,
    Pick(usize),
    Sound,
    Cancel,
    Page(i32),
    Mode(u8),
    Focus(u8),
    Pip(u8),
    Swap,
    Full,
    Mute,
    Volume(u8),
    Hush(u8),
    Programs,
    Silence(usize),
    Profile,
    Forget,
    Photo,
    NoPhoto,
    Adjust,
    Cropped(bool),
    Cut,
    Talk(bool),
    Key,
    Raw,
    Voice,
    Mic,
    Pop(Pop),
    Emoji(usize),
    Gif(usize),
    Send,
    Overlay,
    Nerd,
    Restart,
    Nothing,
}
use Act::*;

struct App {
    hwnd: HWND,
    stage: Stage,
    windowed: Option<WINDOWPLACEMENT>,
    fields: [Field; 5],
    focus: usize,
    join: bool,
    session: Option<Session>,
    player: Arc<Player>,
    chat: bool,
    people: bool,
    pop: Pop,
    scroll: usize,
    picker: Option<Picker>,
    audio: bool,
    silent: Silent,
    volumes: volume::Volumes,
    profile: Option<profile::Profile>,
    card: profile::Card,
    voices: u8,
    sliding: Option<(u8, Rect)>,
    mouse: (f32, f32),
    pressed: Option<Act>,
    hits: std::cell::RefCell<Vec<(Rect, Act)>>,
    notice: String,
    noticed: Instant,
    last: Instant,
    drawn: Instant,
    shown: bool,
    drag: bool,
    pip: Option<(f32, f32)>,
    high: Option<u16>,
    art: Option<Bitmap>,
    start: Instant,
    over: overlay::Overlay,
    nerd: nerd::Nerd,
    update: Arc<Update>,
}

impl App {
    unsafe fn new(hwnd: HWND, stage: Stage) -> Self {
        let art = view::art(&stage.canvas);
        let mut app = Self {
            hwnd,
            stage,
            windowed: None,
            fields: Default::default(),
            focus: NAME,
            join: false,
            session: None,
            player: Arc::new(Player::new()),
            chat: true,
            people: false,
            pop: Pop::None,
            scroll: 0,
            picker: None,
            audio: true,
            silent: volume::stored(),
            volumes: Default::default(),
            profile: None,
            card: Default::default(),
            voices: 0,
            sliding: None,
            mouse: (0., 0.),
            pressed: None,
            hits: Default::default(),
            notice: String::new(),
            noticed: Instant::now(),
            last: Instant::now(),
            drawn: Instant::now(),
            shown: true,
            drag: false,
            pip: None,
            high: None,
            art,
            start: Instant::now(),
            nerd: Default::default(),
            update: Default::default(),
            over: overlay::Overlay::new(hwnd).expect("janela do overlay"),
        };
        if let Some(p) = profile::Profile::stored() {
            app.fields[NAME].insert(&p.name, LIMITS[NAME]);
            app.focus = PASS;
            app.profile = Some(p);
            app.profile_changed()
        }
        app
    }

    fn idle(&self) -> bool {
        self.last.elapsed().as_millis() > 2100
    }

    fn hit(&self) -> Option<Act> {
        self.hits
            .borrow()
            .iter()
            .rev()
            .find(|(r, _)| r.has(self.mouse))
            .map(|x| x.1)
    }

    fn notify(&mut self, t: &str) {
        self.notice = t.into();
        self.noticed = Instant::now()
    }

    unsafe fn restart(&mut self) {
        let found = self.update.found.lock().unwrap().clone();
        let opened = match found {
            Some(Found::Ready(_)) => std::env::current_exe()
                .and_then(|exe| std::process::Command::new(exe).spawn())
                .is_ok(),
            _ => {
                let page = HSTRING::from(update::PAGE);
                ShellExecuteW(None, w!("open"), &page, None, None, SW_SHOWNORMAL);
                return;
            }
        };
        if opened {
            let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }

    unsafe fn frame_shown(&mut self) {
        if let Some(s) = &mut self.session {
            s.refresh(&self.stage)
        }
    }

    unsafe fn poll(&mut self) {
        self.update.busy.store(self.session.is_some(), Relaxed);
        let mut dirty = false;
        if !self.notice.is_empty() && self.noticed.elapsed().as_secs() >= 4 {
            self.notice.clear();
            dirty = true
        }
        if self.session.is_some() {
            match self.follow_room() {
                Ok(changed) => dirty |= changed,
                Err(why) => {
                    self.act(Leave);
                    self.notify(why);
                    dirty = true
                }
            }
            if let Some(t) = self.check_sharing() {
                self.notify(t);
                dirty = true
            }
            if self.session.as_ref().is_some_and(|s| s.deaf_mic()) {
                self.notify("Sem acesso ao microfone");
                dirty = true
            }
            let now = self.session.as_ref().map_or(0, |s| s.voices());
            dirty |= std::mem::replace(&mut self.voices, now) != now;
            dirty |= self.chat_sync();
            dirty |= self.measure()
        }
        dirty |= self.profile_sync();
        if let Some(s) = &self.session {
            dirty |= self.shown == self.idle()
                || !s.open_now()
                || s.view.me == 0 && s.view.invite.is_none()
                || s.primary != NOBODY && s.picture(s.primary).is_none();
            s.mirror(GetForegroundWindow() == self.hwnd)
        }
        SetThreadExecutionState(match &self.session {
            Some(s) if !s.videos.is_empty() => ES_CONTINUOUS | ES_DISPLAY_REQUIRED,
            _ => ES_CONTINUOUS,
        });
        if dirty {
            self.draw()
        }
        self.overlay()
    }

    fn follow_room(&mut self) -> std::result::Result<bool, &'static str> {
        let Some(s) = &mut self.session else {
            return Ok(false);
        };
        if s.screen.lost.swap(false, Relaxed) {
            s.net.refresh_video();
        }
        let v = s.net.view();
        let changed = s.view.status != v.status
            || s.view.peers != v.peers
            || s.view.invite != v.invite
            || s.view.note != v.note;
        let moved = v.invite.is_some() && s.invited.is_some() && v.invite != s.invited;
        if v.invite.is_some() {
            s.invited = v.invite.clone();
        }
        s.view = v;
        match s.view.status {
            Status::Failed(why) => {
                return if s.come_back(why) {
                    self.player.reset();
                    Ok(true)
                } else {
                    Err(why)
                }
            }
            Status::Closed => return Err("Sala encerrada"),
            Status::Open if s.back.is_some() => s.returned(),
            _ => {}
        }
        if changed {
            s.arrange();
            self.apply_volumes()
        }
        if moved {
            self.notify("O convite mudou, copie de novo")
        }
        Ok(changed)
    }

    fn check_sharing(&mut self) -> Option<&'static str> {
        let s = self.session.as_mut()?;
        let c = s.control()?;
        if c.gone.load(Relaxed) || c.no_encoder.load(Relaxed) {
            s.share(None);
            return Some(if c.no_encoder.load(Relaxed) {
                "Placa de vídeo sem suporte"
            } else {
                "A janela fechou"
            });
        }
        c.deaf
            .swap(false, Relaxed)
            .then_some("Este Windows não deixa pegar o som")
    }

    unsafe fn enter(&mut self) {
        let name = self.fields[NAME].text.trim();
        let pass = self.fields[PASS].text.trim();
        let missing = [
            (NAME, name.is_empty(), "Falta o apelido"),
            (PASS, pass.chars().count() < 4, "Senha: 4 letras ou mais"),
        ];
        if let Some((i, _, why)) = missing.into_iter().find(|m| m.1) {
            self.focus = i;
            return self.notify(why);
        }
        let link = self.join.then_some(self.fields[LINK].text.as_str());
        let (player, silent) = (&self.player, &self.silent);
        match Session::open(self.hwnd, &self.stage, player, silent, name, pass, link) {
            Ok(s) => {
                self.session = Some(s);
                let typed = self.fields[NAME].text.trim().to_string();
                if let Some(p) = &mut self.profile {
                    p.name = typed
                }
                self.profile_changed();
                self.fields[PASS..]
                    .iter_mut()
                    .for_each(|f| *f = Field::default());
                self.notice.clear();
                self.focus = MESSAGE
            }
            Err(t) => self.notify(t),
        }
    }

    unsafe fn leave(&mut self) {
        self.session = None;
        self.player.reset();
        self.fullscreen(false);
        self.picker = None;
        self.card.open = false;
        self.people = false;
        self.chat = true;
        self.focus = NAME;
        self.pop = Pop::None;
        self.scroll = 0;
        self.fields[MESSAGE] = Field::default();
        self.notice.clear();
        self.overlay()
    }

    unsafe fn act(&mut self, a: Act) {
        match a {
            Tab(j) => {
                self.join = j;
                self.focus = NAME
            }
            Input(n) => {
                self.focus = n;
                let f = &mut self.fields[n];
                (f.at, f.all) = (f.text.chars().count(), false)
            }
            Enter => self.enter(),
            Leave => self.leave(),
            Full => self.fullscreen(self.windowed.is_none()),
            People => self.people = !self.people,
            Invite => {
                if let Some(url) = self.session.as_ref().and_then(|s| s.net.link()) {
                    self.notify(if copy(self.hwnd, &url).is_ok() {
                        "Convite copiado"
                    } else {
                        "Falha ao copiar"
                    })
                }
            }
            Share | Change => {
                if let Some(s) = &mut self.session {
                    if a == Share && s.live.is_some() {
                        s.share(None)
                    } else {
                        self.picker = Some(Picker::open(self.hwnd));
                        self.pop = Pop::None
                    }
                }
            }
            Cancel => self.picker = None,
            Sound => self.audio = !self.audio,
            Page(d) => self.turn(d),
            Pick(i) => {
                if let (Some(p), Some(s)) = (self.picker.take(), &mut self.session) {
                    if let Some(t) = p.items.get(i) {
                        s.share(Some((t.source, self.audio)));
                        if matches!(t.source, Source::Window(w) if source::refuses(source::handle(w)))
                        {
                            self.notify("Esta janela não permite captura")
                        }
                    }
                }
            }
            Mute => {
                self.player.mute.fetch_xor(true, Relaxed);
            }
            Mode(_) | Focus(_) | Swap => {
                if let Some(s) = &mut self.session {
                    let (id, mode) = match a {
                        Mode(m) => (s.primary, m),
                        Focus(i) => (i, s.mode),
                        _ => (s.tiles().get(1).copied().unwrap_or(s.primary), s.mode),
                    };
                    s.choose(id, mode)
                }
            }
            Hush(id) => self.hush(id),
            Programs => self.programs(),
            Silence(i) => self.silence(i),
            Profile | Forget | Photo | NoPhoto | Talk(_) | Key | Raw => self.profile_act(a),
            Voice => {
                if let Some(s) = &mut self.session {
                    let on = s.voice() == net::OUT;
                    s.talk(on);
                    self.people |= on
                }
            }
            Mic => match &self.session {
                Some(_) if self.profile.is_none() => self.act(Profile),
                Some(s) if s.voice() == net::OUT => self.act(Voice),
                Some(s) => s.mute(),
                None => {}
            },
            Adjust | Cropped(_) => self.crop_act(a),
            Pip(_) | Volume(_) | Cut | Nothing => {}
            Restart => self.restart(),
            Overlay => self.overlay_toggle(),
            Nerd => self.nerd.open = !self.nerd.open,
            Chat | Pop(_) | Emoji(_) | Gif(_) | Send => self.chat_act(a),
        }
    }

    fn typing(&self) -> bool {
        self.picker.is_none()
            && !self.card.open
            && (self.session.is_none() || self.chat || self.over.edit)
    }

    fn typed(&mut self, ch: u16) {
        if (0xd800..=0xdbff).contains(&ch) {
            self.high = Some(ch)
        } else if ch >= 32 {
            let u: Vec<u16> = self.high.take().into_iter().chain([ch]).collect();
            self.insert(&String::from_utf16_lossy(&u))
        }
    }

    fn insert(&mut self, t: &str) {
        if self.typing() {
            self.fields[self.focus].insert(t, LIMITS[self.focus]);
            self.chat_edited()
        }
    }

    unsafe fn escape(&mut self) {
        if self.card.draft.is_some() {
            self.act(Cropped(false))
        } else if self.card.open {
            self.act(Profile)
        } else if let Some(p) = &mut self.picker {
            if p.programs.take().is_none() {
                self.picker = None
            }
        } else if self.pop != Pop::None {
            self.act(Pop(self.pop))
        } else if self.windowed.is_some() {
            self.fullscreen(false)
        } else if self.session.as_ref().is_some_and(|s| !s.open_now()) {
            self.leave()
        }
    }

    unsafe fn key(&mut self, k: VIRTUAL_KEY) {
        if self.card.binding {
            return self.bind(k);
        }
        match k {
            VK_ESCAPE => return self.escape(),
            VK_RETURN if self.card.draft.is_some() => return self.act(Cropped(true)),
            VK_F11 if self.session.is_some() => {
                return self.fullscreen(self.windowed.is_none());
            }
            _ if !self.typing() => return,
            _ => {}
        }
        let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
        let f = &mut self.fields[self.focus];
        match k {
            VK_RETURN if self.session.is_none() => self.enter(),
            VK_RETURN => self.act(Send),
            VK_TAB if self.session.is_none() => {
                self.act(Input((self.focus + 1) % if self.join { 3 } else { 2 }))
            }
            VK_A if ctrl => f.all = true,
            VK_V if ctrl => {
                if let Ok(t) = paste(self.hwnd) {
                    self.pasted(t.trim())
                }
            }
            VK_BACK | VK_DELETE => {
                f.erase(k == VK_BACK);
                self.chat_edited()
            }
            VK_LEFT | VK_RIGHT | VK_HOME | VK_END => {
                let n = f.text.chars().count();
                f.at = match k {
                    VK_HOME => 0,
                    VK_END => n,
                    VK_LEFT => f.at.saturating_sub(1),
                    _ => (f.at + 1).min(n),
                };
                f.all = false
            }
            _ => {}
        }
    }
}
