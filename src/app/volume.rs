use super::view::{ACTIVE, BG, DIM, GOLD, IVORY};
use super::*;
use std::collections::{BTreeSet, HashMap};

const EDGE: f32 = 8.;

// Uma voz pode passar do normal, para quem tem microfone fraco.
fn top(channel: u8) -> f32 {
    if channel & SPEECH != 0 {
        2.
    } else {
        1.
    }
}

// Pelo apelido, para continuar valendo se a pessoa sair e voltar. O segundo
// campo separa a voz do som da tela.
pub(super) type Volumes = HashMap<(String, bool), Volume>;

#[derive(Clone, Copy)]
pub(super) struct Volume {
    pub(super) level: f32,
    pub(super) off: bool,
}

impl Default for Volume {
    fn default() -> Self {
        Self {
            level: 1.,
            off: false,
        }
    }
}

impl Volume {
    // O ouvido não é linear: ao quadrado, metade da barra soa como metade.
    fn gain(self) -> f32 {
        if self.off {
            0.
        } else {
            self.level * self.level
        }
    }
}

pub(super) fn stored() -> Silent {
    let text = String::from_utf8(store::read("Silent").unwrap_or_default()).unwrap_or_default();
    let names = text.split('|').filter(|x| !x.is_empty());
    Arc::new(std::sync::Mutex::new(names.map(String::from).collect()))
}

fn keep(set: &BTreeSet<String>) {
    let names: Vec<&str> = set.iter().map(String::as_str).collect();
    store::write("Silent", names.join("|").as_bytes())
}

impl App {
    fn volume_of(&self, name: String, channel: u8) -> Volume {
        let key = (name, channel & SPEECH != 0);
        self.volumes.get(&key).copied().unwrap_or_default()
    }

    pub(super) fn apply_volumes(&self) {
        let Some(s) = &self.session else { return };
        for p in &s.view.peers {
            for channel in [p.id, p.id | SPEECH] {
                let v = self.volume_of(p.name.clone(), channel);
                self.player.volume(channel, v.gain())
            }
        }
    }

    fn adjust(&mut self, channel: u8, f: impl Fn(&mut Volume)) {
        if let Some(s) = &self.session {
            let key = (s.name(channel & !SPEECH), channel & SPEECH != 0);
            f(self.volumes.entry(key).or_default());
            self.apply_volumes()
        }
    }

    pub(super) fn hush(&mut self, id: u8) {
        self.adjust(id, |v| {
            v.off = !v.off && v.level > 0.;
            if v.level == 0. {
                v.level = 1.
            }
        })
    }

    pub(super) fn slide(&mut self) {
        if let Some((id, r)) = self.sliding {
            let x = (self.mouse.0 - r.x - EDGE) / (r.w - EDGE * 2.);
            let mut level = x.clamp(0., 1.) * top(id);
            // Fica fácil voltar ao normal.
            if (level - 1.).abs() < 0.06 {
                level = 1.
            }
            self.adjust(id, |v| *v = Volume { level, off: false })
        }
    }

    pub(super) fn grab(&mut self) -> bool {
        let hits = self.hits.borrow();
        let found = hits.iter().rev().find(|(r, _)| r.has(self.mouse));
        self.sliding = match found {
            Some((r, Volume(id))) => Some((*id, *r)),
            _ => None,
        };
        drop(hits);
        self.slide();
        self.sliding.is_some()
    }

    // No canto de cima da imagem; desce se ali já estiverem os números.
    pub(super) unsafe fn volume_view(&self, s: &Session, id: u8, b: Rect, main: bool) {
        let c = &self.stage.canvas;
        let v = self.volume_of(s.name(id), id);
        let w = 184f32.min(b.w - 16.);
        let low = main && b.w < w + 260.;
        let r = rc(b.x + b.w - w - 8., b.y + if low { 44. } else { 8. }, w, 34.);
        c.fill(r, 17., BG);
        let off = v.off || v.level == 0.;
        self.button(
            rc(r.x + 2., r.y + 1., 34., 32.),
            if off { "\u{e74f}" } else { "\u{e767}" },
            Hush(id),
            false,
        );
        self.slider(rc(r.x + 34., r.y, w - 78., r.h), id, v);
        let t = format!("{}%", if off { 0. } else { v.level * 100. }.round());
        c.center(&t, Body, 13., rc(r.x + w - 46., r.y, 42., r.h), IVORY)
    }

    unsafe fn slider(&self, r: Rect, channel: u8, v: Volume) {
        let c = &self.stage.canvas;
        let off = v.off || v.level == 0.;
        let hot = self.zone(r, Volume(channel)) || self.sliding.is_some_and(|x| x.0 == channel);
        let (x, y, len) = (r.x + EDGE, r.y + r.h / 2. - 2., r.w - EDGE * 2.);
        let at = if off {
            0.
        } else {
            v.level / top(channel) * len
        };
        c.fill(rc(x, y, len, 4.), 2., ACTIVE);
        c.fill(rc(x, y, at, 4.), 2., GOLD);
        let size = if hot { 8. } else { 6. };
        c.oval(x + at, y + 2., size, size, if off { DIM } else { IVORY })
    }

    pub(super) unsafe fn voice_volume(&self, r: Rect, id: u8, name: &str) {
        let channel = id | SPEECH;
        let v = self.volume_of(name.into(), channel);
        self.slider(r, channel, v);
        let t = format!("{}%", if v.off { 0. } else { v.level * 100. }.round());
        let b = rc(r.x + r.w - 6., r.y, 40., r.h);
        self.stage.canvas.center(&t, Body, 12., b, IVORY)
    }

    pub(super) unsafe fn programs(&mut self) {
        let silent = self.silent.lock().unwrap().clone();
        if let Some(p) = &mut self.picker {
            p.programs = match p.programs {
                Some(_) => None,
                None => Some(programs::list(&silent)),
            }
        }
    }

    pub(super) fn silence(&mut self, i: usize) {
        let list = self.picker.as_ref().and_then(|p| p.programs.as_ref());
        if let Some(p) = list.and_then(|l| l.get(i)) {
            let mut set = self.silent.lock().unwrap();
            if !set.remove(&p.exe) {
                set.insert(p.exe.clone());
            }
            keep(&set)
        }
    }
}
