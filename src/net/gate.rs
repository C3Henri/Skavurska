// Endereço na internet. Um só enquanto o app estiver aberto: salas novas usam
// o mesmo, porque a Cloudflare bloqueia quem pede endereços demais.

use super::tunnel;
use super::wire::{self, Inbox};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

pub(super) type Tell = Arc<dyn Fn(Option<String>, &'static str) + Send + Sync>;

#[derive(Default)]
struct State {
    room: Option<(Inbox, Tell)>,
    url: Option<String>,
    note: &'static str,
}

pub(super) struct Gate {
    state: Mutex<State>,
    pub(super) stop: Arc<AtomicBool>,
}

static GATE: Mutex<Option<(Arc<Gate>, thread::JoinHandle<()>)>> = Mutex::new(None);

impl Gate {
    pub(super) fn shared() -> std::io::Result<Arc<Self>> {
        let mut slot = GATE.lock().unwrap();
        if slot.is_none() {
            *slot = Some(Self::open()?);
        }
        Ok(slot.as_ref().unwrap().0.clone())
    }

    pub(super) fn open() -> std::io::Result<(Arc<Self>, thread::JoinHandle<()>)> {
        let gate = Arc::new(Self {
            state: Default::default(),
            stop: Default::default(),
        });
        let g = gate.clone();
        let port = wire::serve(
            gate.stop.clone(),
            Arc::new(move |w, p| {
                let inbox = g.state.lock().unwrap().room.as_ref().map(|r| r.0.clone());
                if let Some(f) = inbox {
                    f(w, p);
                }
            }),
        )?;
        let g = gate.clone();
        let run = thread::spawn(move || {
            tunnel::run(
                port,
                &g.stop,
                || g.busy(),
                |url, note| g.announce(url, note),
            )
        });
        Ok((gate, run))
    }

    fn busy(&self) -> bool {
        self.state.lock().unwrap().room.is_some()
    }

    fn announce(&self, url: Option<String>, note: &'static str) {
        let mut s = self.state.lock().unwrap();
        (s.url, s.note) = (url, note);
        if let Some((_, tell)) = &s.room {
            tell(s.url.clone(), s.note);
        }
    }

    pub(super) fn enter(&self, inbox: Inbox, tell: Tell) {
        let mut s = self.state.lock().unwrap();
        tell(s.url.clone(), s.note);
        s.room = Some((inbox, tell));
    }

    pub(super) fn leave(&self) {
        self.state.lock().unwrap().room = None;
    }
}

pub fn shutdown() {
    thread::sleep(Duration::from_millis(300));
    if let Some((g, run)) = GATE.lock().unwrap().take() {
        g.stop.store(true, Relaxed);
        let _ = run.join();
    }
}
