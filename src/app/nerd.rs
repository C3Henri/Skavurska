use super::view::{BG, DIM, GOLD, IVORY, PINK};
use super::*;
use crate::net::Meter;
use std::collections::VecDeque;

const PAST: usize = 40;
const ROW: f32 = 22.;

#[derive(Default)]
pub(super) struct Nerd {
    pub(super) open: bool,
    last: Option<(Instant, Meter)>,
    received: VecDeque<f32>,
    sent: VecDeque<f32>,
    delay: VecDeque<f32>,
}

fn keep(v: &mut VecDeque<f32>, x: f32) {
    v.push_back(x);
    if v.len() > PAST {
        v.pop_front();
    }
}

fn last(v: &VecDeque<f32>) -> f32 {
    v.back().copied().unwrap_or(0.)
}

type Row<'a> = (&'a str, String, Option<(&'a VecDeque<f32>, u32)>);

impl Nerd {
    fn take(&mut self, now: Meter, rtt: u32) -> bool {
        let Some((at, old)) = self.last else {
            self.last = Some((Instant::now(), now));
            return false;
        };
        let t = at.elapsed().as_secs_f32();
        if t < 1. {
            return false;
        }
        let mbps = |new: u64, old: u64| new.saturating_sub(old) as f32 * 8e-6 / t;
        keep(&mut self.received, mbps(now.received, old.received));
        keep(&mut self.sent, mbps(now.sent, old.sent));
        keep(&mut self.delay, rtt as f32);
        self.last = Some((Instant::now(), now));
        true
    }
}

impl App {
    pub(super) fn measure(&mut self) -> bool {
        let Some(s) = &self.session else { return false };
        self.nerd.take(s.view.meter, s.view.rtt) && self.nerd.open
    }

    pub(super) unsafe fn nerd_view(&self, s: &Session, r: Rect) {
        let (c, n) = (&self.stage.canvas, &self.nerd);
        let mut rows: Vec<Row> = vec![];
        for id in s.streams() {
            if let Some((_, (w, h))) = s.picture(id) {
                let fps = if id == s.primary {
                    format!(" @ {}", s.fps)
                } else {
                    String::new()
                };
                rows.push(("Assistindo", format!("{}, {w}×{h}{fps}", s.name(id)), None))
            }
        }
        if let Some(ctl) = s.control() {
            let ((w, h), fps) = (*ctl.size.lock().unwrap(), ctl.pace.load(Relaxed));
            let seen = if ctl.active.load(Relaxed) {
                format!("{w}×{h} @ {fps}")
            } else {
                "ninguém assistindo".into()
            };
            rows.push(("Transmitindo", seen, None));
            let limit = s.view.meter.limit as f32 / 1e6;
            rows.push(("Meta de envio", format!("{limit:.1} Mbps"), None))
        }
        let (w, h) = self.stage.size;
        rows.push(("Janela", format!("{w}×{h}"), None));
        rows.push(("Codecs", "H.264 (placa de vídeo) / Opus".into(), None));
        let path = if s.view.peers.len() < 2 {
            "sozinho na sala"
        } else if s.view.direct {
            "direta (UDP)"
        } else {
            "túnel (Cloudflare)"
        };
        rows.push(("Conexão", path.into(), None));
        let mbps = |v| format!("{:.1} Mbps", last(v));
        rows.push(("Recebendo", mbps(&n.received), Some((&n.received, GOLD))));
        rows.push(("Enviando", mbps(&n.sent), Some((&n.sent, PINK))));
        rows.push((
            "Ida e volta",
            format!("{} ms", s.view.rtt),
            Some((&n.delay, 0x54dcd8)),
        ));
        rows.push(("Pedidas de novo", s.view.meter.asked.to_string(), None));
        rows.push(("Som na fila", format!("{} ms", self.player.waiting()), None));

        let b = rc(
            r.x + 8.,
            r.y + 46.,
            392f32.min(r.w - 16.),
            rows.len() as f32 * ROW + 20.,
        );
        self.zone(b, Nothing);
        c.shade(b, BG, 0.88);
        c.clip(b);
        for (i, (name, value, graph)) in rows.iter().enumerate() {
            let y = b.y + 10. + i as f32 * ROW;
            let w = c.width(name, Body, 13.);
            c.text(name, Body, 13., b.x + 124. - w, y, DIM);
            let mut x = b.x + 138.;
            if let Some((v, color)) = graph {
                let top = v.iter().fold(1f32, |a, x| a.max(*x));
                c.shade(rc(x, y, PAST as f32 * 3., 16.), 0xffffff, 0.07);
                for (n, k) in v.iter().enumerate() {
                    let h = (k / top * 16.).clamp(0.5, 16.);
                    c.shade(rc(x + n as f32 * 3., y + 16. - h, 3., h), *color, 1.)
                }
                x += PAST as f32 * 3. + 12.
            }
            c.text(value, Body, 13., x, y, IVORY)
        }
        c.unclip();
        self.button(
            rc(b.x + b.w - 34., b.y + 4., 30., 30.),
            "\u{e711}",
            Nerd,
            false,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_speed_once_a_second() {
        let mut n = Nerd::default();
        let at = |received| Meter {
            received,
            ..Default::default()
        };
        assert!(!n.take(at(1000), 5) && !n.take(at(2000), 5));
        n.last = Some((Instant::now() - Duration::from_secs(2), at(1000)));
        assert!(n.take(at(2_501_000), 7));
        assert!((last(&n.received) - 10.).abs() < 0.2 && last(&n.delay) == 7.);
        // Quem saiu leva o contador junto: nunca fica negativo.
        n.last = Some((Instant::now() - Duration::from_secs(2), at(9000)));
        assert!(n.take(at(10), 7) && last(&n.received) == 0.);
    }
}
