use super::chat::Chat;
use super::stage::Stage;
use super::video::{decoder, Job, Screen, Video};
use crate::media::capture::{self, Control};
use crate::media::mic::Mic;
use crate::media::programs::Silent;
use crate::media::sound::{self, Player, Target, SPEECH};
use crate::media::source::{self, Source};
use crate::net::ticket::{self, Ticket};
use crate::net::{self, Event, Handler, Net, Status, View, NOBODY};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1 as Bitmap;

const RETURN: Duration = Duration::from_secs(60);

pub(super) type Said = (u8, u8, Vec<u8>);

pub(super) struct Session {
    pub(super) net: Net,
    pub(super) view: View,
    pub(super) screen: Arc<Screen>,
    pub(super) said: mpsc::Receiver<Said>,
    pub(super) videos: HashMap<u8, Video>,
    mine: Option<(Bitmap, (u32, u32))>,
    pub(super) primary: u8,
    pub(super) mode: u8,
    auto: bool,
    sound: u8,
    player: Arc<Player>,
    silent: Silent,
    mic: Option<Arc<Mic>>,
    photo: Vec<u8>,
    key: u32,
    raw: bool,
    pub(super) chat: Chat,
    pub(super) live: Option<(Source, bool)>,
    pub(super) back: Option<(Instant, Option<(Source, bool)>)>,
    pub(super) invited: Option<String>,
    pub(super) fps: u32,
    frames: (u32, Instant),
    suspended: bool,
    jobs: mpsc::SyncSender<Job>,
    on: Handler,
    ticket: Option<Ticket>,
    name: String,
    pass: String,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.talk(false);
        self.share(None);
        self.net.close()
    }
}

impl Session {
    pub(super) fn open(
        hwnd: HWND,
        stage: &Stage,
        player: &Arc<Player>,
        silent: &Silent,
        name: &str,
        pass: &str,
        link: Option<&str>,
    ) -> std::result::Result<Self, &'static str> {
        let ticket = match link {
            Some(url) => Some(ticket::parse(url).ok_or("Convite inválido")?),
            None => None,
        };
        let screen = Screen::new(hwnd);
        let jobs = decoder(&stage.dev, screen.clone());
        let (tell, said) = mpsc::channel();
        let on = handler(screen.clone(), jobs.clone(), player.clone(), tell);
        let net = match &ticket {
            Some(t) => Net::join(Duration::ZERO, name, pass, t, on.clone()),
            None => Net::host(name, pass, on.clone()),
        }
        .map_err(|_| "Falha de rede")?;
        Ok(Self {
            view: net.view(),
            net,
            chat: Chat::new(screen.clone()),
            player: player.clone(),
            silent: silent.clone(),
            mic: None,
            photo: vec![],
            key: 0,
            raw: false,
            screen,
            said,
            videos: HashMap::new(),
            mine: None,
            primary: NOBODY,
            mode: 0,
            auto: true,
            sound: NOBODY,
            live: None,
            back: None,
            invited: None,
            fps: 0,
            frames: (0, Instant::now()),
            suspended: false,
            jobs,
            on,
            ticket,
            name: name.into(),
            pass: pass.into(),
        })
    }

    pub(super) fn come_back(&mut self, why: &str) -> bool {
        let Some(ticket) = &self.ticket else {
            return false;
        };
        if why == net::LOST && self.back.is_none() {
            self.back = Some((Instant::now() + RETURN, self.live));
        }
        let worth = self.back.is_some_and(|b| Instant::now() < b.0)
            && !matches!(why, "Senha errada" | "A sala fechou");
        if !worth {
            return false;
        }
        let wait = Duration::from_millis(1500);
        let Ok(net) = Net::join(wait, &self.name, &self.pass, ticket, self.on.clone()) else {
            return false;
        };
        self.share(None);
        self.net.close();
        self.net = net;
        self.view = self.net.view();
        self.select(NOBODY, self.mode);
        // O microfone falava pela conexão antiga.
        if let Some(m) = self.mic.take() {
            m.close();
            self.mic = Some(Mic::open(
                self.key,
                self.raw,
                m.muted.load(Relaxed),
                self.net.speech(),
            ))
        }
        self.show();
        true
    }

    pub(super) fn own_name(&self) -> &str {
        &self.name
    }

    fn show(&self) {
        self.net.card(self.voice(), &self.photo)
    }

    pub(super) fn introduce(&mut self, photo: &[u8], key: u32, raw: bool) {
        (self.photo, self.key, self.raw) = (photo.into(), key, raw);
        if let Some(m) = &self.mic {
            m.key.store(key, Relaxed);
            m.raw.store(raw, Relaxed)
        }
        self.show()
    }

    pub(super) fn voice(&self) -> u8 {
        match &self.mic {
            None => net::OUT,
            Some(m) if m.muted.load(Relaxed) => net::MUTED,
            Some(_) => net::TALKING,
        }
    }

    pub(super) fn speaking(&self) -> bool {
        self.mic.as_ref().is_some_and(|m| m.live.load(Relaxed))
    }

    pub(super) fn deaf_mic(&self) -> bool {
        self.mic
            .as_ref()
            .is_some_and(|m| m.broken.swap(false, Relaxed))
    }

    // Entrar na conversa é escolha da pessoa: fora dela, nada é captado nem ouvido.
    pub(super) fn talk(&mut self, on: bool) {
        if let Some(m) = self.mic.take() {
            m.close()
        }
        if on {
            self.mic = Some(Mic::open(self.key, self.raw, false, self.net.speech()))
        } else {
            self.player.hang_up()
        }
        self.show()
    }

    pub(super) fn mute(&self) {
        if let Some(m) = &self.mic {
            m.muted.fetch_xor(true, Relaxed);
            self.show()
        }
    }

    // Quem está falando agora, um bit por pessoa.
    pub(super) fn voices(&self) -> u8 {
        let on = |id: u8| {
            if id == self.view.me {
                self.speaking()
            } else {
                self.player.talking(id)
            }
        };
        (self.view.peers.iter())
            .filter(|p| p.voice != net::OUT && on(p.id))
            .fold(0, |v, p| v | 1 << p.id)
    }

    pub(super) fn returned(&mut self) {
        if let Some((_, Some(live))) = self.back.take() {
            self.share(Some(live));
        }
    }

    pub(super) fn control(&self) -> Option<Arc<Control>> {
        self.screen.control.lock().unwrap().clone()
    }

    pub(super) fn share(&mut self, what: Option<(Source, bool)>) {
        if let Some(c) = self.screen.control.lock().unwrap().take() {
            c.stop.store(true, Relaxed)
        }
        self.live = what;
        self.mine = None;
        self.net.share(what.is_some());
        self.arrange();
        let Some((src, audio)) = what else { return };
        let ctl = Control::new(src);
        let screen = self.screen.clone();
        *ctl.look.lock().unwrap() = Some(Arc::new(move |g| screen.reflect(g)));
        *self.screen.control.lock().unwrap() = Some(ctl.clone());
        let (out, key) = (self.net.sender(), ctl.clone());
        capture::start(
            ctl.clone(),
            Arc::new(move |p| {
                // Sem este quadro os próximos não abrem: pede um completo.
                if out.try_send(p).is_err() {
                    key.key.store(true, Relaxed)
                }
            }),
        );
        let quiet = Arc::new(AtomicBool::new(false));
        if audio {
            let target = match src {
                Source::Screen(_) => Target::AllBut(std::process::id()),
                Source::Window(w) => Target::Only(unsafe { source::owner(source::handle(w)) }),
            };
            let deaf = ctl.clone();
            sound::capture(
                target,
                self.silent.clone(),
                quiet.clone(),
                move || deaf.deaf.store(true, Relaxed),
                self.net.voice(),
            );
        }
        let probe = self.net.probe();
        thread::spawn(move || {
            while !ctl.stop.load(Relaxed) {
                let (seen, rate) = probe();
                ctl.active.store(seen, Relaxed);
                ctl.bitrate.store(rate, Relaxed);
                thread::sleep(Duration::from_millis(40))
            }
            quiet.store(true, Relaxed)
        });
    }

    pub(super) fn streams(&self) -> Vec<u8> {
        let mut ids: Vec<_> = self
            .view
            .peers
            .iter()
            .filter(|p| p.sharing && p.id != self.view.me)
            .map(|p| p.id)
            .collect();
        ids.sort_by_key(|&i| i != self.primary);
        ids
    }

    pub(super) fn tiles(&self) -> Vec<u8> {
        let mut ids = self.streams();
        if self.live.is_some() {
            ids.push(self.view.me)
        }
        ids.sort_by_key(|&i| i != self.primary);
        ids
    }

    pub(super) fn picture(&self, id: u8) -> Option<(&Bitmap, (u32, u32))> {
        if id == self.view.me {
            return self.mine.as_ref().map(|m| (&m.0, m.1));
        }
        self.videos.get(&id).map(|v| (&v.bmp, v.size))
    }

    pub(super) fn arrange(&mut self) {
        let n = self.tiles().len();
        self.auto |= n < 2;
        if self.auto {
            self.primary = self.streams().first().copied().unwrap_or(NOBODY);
            self.mode = (n > 1) as u8
        }
        let id = self.tiles().first().copied().unwrap_or(NOBODY);
        self.select(id, self.mode)
    }

    pub(super) fn choose(&mut self, id: u8, mode: u8) {
        self.auto = false;
        self.select(id, mode)
    }

    pub(super) fn shows(&self, hwnd: HWND) -> bool {
        matches!(self.live, Some((Source::Window(w), _)) if source::handle(w) == hwnd)
    }

    pub(super) fn mirror(&self, front: bool) {
        if let Some(c) = &*self.screen.control.lock().unwrap() {
            let seen = !self.suspended && (self.mode != 0 || self.primary == self.view.me);
            let fps = if !seen {
                0
            } else if front {
                30
            } else {
                12
            };
            c.mirror.store(fps, Relaxed)
        }
    }

    pub(super) fn name(&self, id: u8) -> String {
        self.view
            .peers
            .iter()
            .find(|p| p.id == id)
            .map_or("?".into(), |p| p.name.clone())
    }

    pub(super) fn open_now(&self) -> bool {
        self.view.status == Status::Open
    }

    pub(super) fn suspend(&mut self, hidden: bool) {
        if hidden != self.suspended {
            self.suspended = hidden;
            self.select(self.primary, self.mode);
        }
    }

    pub(super) fn select(&mut self, id: u8, mode: u8) {
        (self.primary, self.mode) = (id, mode);
        let sound = if id != self.view.me && id != NOBODY {
            id
        } else if mode == 0 {
            NOBODY
        } else {
            self.streams().first().copied().unwrap_or(NOBODY)
        };
        let w = match (self.suspended || sound == NOBODY, mode) {
            (true, _) => NOBODY,
            (_, 0) => sound,
            _ => sound | net::MULTI,
        };
        self.net.watch(w);
        self.player.listen(w);
        let _ = self.jobs.send(Job::Watch(w));
        let ids = self.streams();
        self.videos
            .retain(|k, _| ids.contains(k) && net::protocol::sees(w, *k));
        self.sound = sound;
    }

    pub(super) unsafe fn refresh(&mut self, stage: &Stage) {
        let ids = self.streams();
        if let Some(g) = self.screen.reflection().filter(|_| self.live.is_some()) {
            match &self.mine {
                Some((b, size)) if *size == g.size => {
                    let _ = b.CopyFromMemory(None, g.px.as_ptr() as _, g.size.0 * 4);
                }
                _ => self.mine = stage.canvas.opaque(g.size, &g.px).map(|b| (b, g.size)),
            }
        }
        for (id, p) in self.screen.take() {
            if !ids.contains(&id) || (self.mode == 0 && id != self.primary) {
                continue;
            }
            if self.videos.get(&id).is_none_or(|v| v.size != p.0.size) {
                match Video::new(stage, p.0.size) {
                    Ok(v) => self.videos.insert(id, v),
                    Err(_) => continue,
                };
            }
            let _ = self.videos[&id].update(&p.0);
            self.frames.0 += (id == self.sound) as u32;
        }
        let t = self.frames.1.elapsed().as_secs_f32();
        if t >= 1. {
            self.fps = (self.frames.0 as f32 / t).round() as u32;
            self.frames = (0, Instant::now());
        }
    }
}

// O que a rede entrega, cada coisa pelo seu caminho: só vídeo pode ser
// descartado. Mensagens, avisos e som nunca disputam lugar com ele.
fn handler(
    screen: Arc<Screen>,
    jobs: mpsc::SyncSender<Job>,
    player: Arc<Player>,
    tell: mpsc::Sender<Said>,
) -> Handler {
    Arc::new(move |e| match e {
        Event::Frame { stream, data, ts } => {
            if jobs.try_send(Job::Frame(stream, data, ts)).is_err() {
                screen.lost.store(true, Relaxed);
            }
        }
        Event::Sound(from, m) => player.feed(from, &m),
        Event::Voice(from, m) => player.feed(from | SPEECH, &m),
        Event::Key => {
            if let Some(c) = &*screen.control.lock().unwrap() {
                c.key.store(true, Relaxed)
            }
        }
        Event::Chat(from, kind, body) => {
            let _ = tell.send((from, kind, body));
            screen.wake()
        }
        Event::Changed => screen.wake(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Vídeo acumulado não pode apagar conversa nem pedido de quadro-chave.
    #[test]
    fn full_video_queue_keeps_everything_else() {
        let screen = Screen::new(HWND::default());
        let ctl = Control::new(Source::Screen(0));
        ctl.key.store(false, Relaxed);
        *screen.control.lock().unwrap() = Some(ctl.clone());
        let ((jobs, _stuck), (tell, said)) = (mpsc::sync_channel(2), mpsc::channel());
        let on = handler(screen.clone(), jobs, Arc::new(Player::new()), tell);
        for n in 0..50 {
            on(Event::Frame {
                stream: 1,
                data: vec![0; 9],
                ts: n,
            });
            on(Event::Chat(1, net::TEXT, vec![n as u8]));
        }
        on(Event::Key);
        assert!(screen.lost.load(Relaxed) && ctl.key.load(Relaxed));
        assert_eq!(said.try_iter().count(), 50);
    }
}
