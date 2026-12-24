use super::protocol::{message, HEAD};
use super::Event;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Assembler {
    next: Option<u32>,
    frames: BTreeMap<u32, Partial>,
    pub(super) asked_key: Option<Instant>,
}

pub(super) struct Partial {
    parts: Vec<Option<Vec<u8>>>,
    left: usize,
    key: bool,
    ts: u32,
    since: Instant,
    nack: Option<Instant>,
}

impl Assembler {
    pub(super) fn push(
        &mut self,
        stream: u8,
        frame: u32,
        idx: usize,
        count: usize,
        m: &[u8],
        ev: &mut Vec<Event>,
    ) {
        if self.next.is_some_and(|n| frame < n) {
            return;
        }
        let blank = || Partial {
            parts: vec![],
            left: usize::MAX,
            key: false,
            ts: 0,
            since: Instant::now(),
            nack: None,
        };
        if let Some((&newest, _)) = self.frames.last_key_value() {
            if frame.abs_diff(newest) > 120 {
                self.frames.clear();
                self.next = None;
            }
        }
        // Quadros inteiros que sumiram também entram na lista de reparo.
        let first = self
            .frames
            .last_key_value()
            .map(|(f, _)| f + 1)
            .or(self.next)
            .unwrap_or(frame);
        if frame.saturating_sub(first) > 120 {
            self.frames.clear();
            self.next = None;
        } else {
            for f in first..frame {
                self.frames.entry(f).or_insert_with(blank);
            }
        }
        let p = self.frames.entry(frame).or_insert_with(blank);
        if p.parts.is_empty() {
            p.parts = vec![None; count];
            p.left = count;
        }
        if count != p.parts.len() || p.parts[idx].is_some() {
            return;
        }
        p.parts[idx] = Some(m[HEAD..].to_vec());
        p.left -= 1;
        p.key = m[10] & 1 != 0;
        p.ts = u32::from_be_bytes(m[11..15].try_into().unwrap());

        // Um quadro-chave completo permite pular tudo que estiver travado antes.
        let key = self
            .frames
            .iter()
            .rev()
            .find(|(_, p)| p.key && p.left == 0)
            .map(|(f, _)| *f);
        if let Some(k) = key {
            let stuck = self
                .next
                .is_none_or(|n| n < k && self.frames.range(n..k).any(|(_, p)| p.left != 0));
            if stuck {
                self.next = Some(k);
                self.frames = self.frames.split_off(&k);
            }
        }
        while let Some(n) = self.next {
            match self.frames.get(&n) {
                Some(p) if p.left == 0 => {
                    let p = self.frames.remove(&n).unwrap();
                    let data = p.parts.into_iter().flatten().flatten().collect();
                    ev.push(Event::Frame {
                        stream,
                        data,
                        ts: p.ts,
                    });
                    self.next = Some(n + 1);
                }
                _ => break,
            }
        }
    }

    pub(super) fn missing(&mut self, retry: Duration) -> Vec<Vec<u8>> {
        // Travou por tempo demais: melhor pedir um quadro-chave novo.
        if self.next.is_some()
            && self
                .frames
                .first_key_value()
                .is_some_and(|(_, p)| p.left != 0 && p.since.elapsed() > Duration::from_millis(400))
        {
            self.next = None;
            self.frames.retain(|_, p| p.key);
        }
        let newest = self.frames.last_key_value().map(|(f, _)| *f);
        let (waiting, mut out) = (self.next.is_none(), vec![]);
        for (&f, p) in self.frames.iter_mut() {
            let wait = Duration::from_millis(if Some(f) == newest { 14 } else { 4 });
            let due = p
                .nack
                .map_or(p.since.elapsed() > wait, |t| t.elapsed() > retry);
            if p.left == 0 || !due || (waiting && !p.key) || out.len() >= 12 {
                continue;
            }
            p.nack = Some(Instant::now());
            let mut m = vec![message::RESEND, 0];
            m.extend_from_slice(&f.to_be_bytes());
            if p.parts.is_empty() {
                m.extend_from_slice(&[255, 255]);
            }
            for (i, _) in p
                .parts
                .iter()
                .enumerate()
                .filter(|(_, x)| x.is_none())
                .take(200)
            {
                m.extend_from_slice(&(i as u16).to_be_bytes());
            }
            out.push(m);
        }
        out
    }

    pub(super) fn needs_key(&self) -> bool {
        let coming = self
            .frames
            .values()
            .any(|p| p.key && p.since.elapsed() < Duration::from_millis(500));
        self.next.is_none()
            && !coming
            && self
                .asked_key
                .is_none_or(|t| t.elapsed() > Duration::from_millis(250))
    }
}
