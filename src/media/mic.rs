use super::sound::{Encoder, Tap, PART};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use windows::core::Result;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

// Partes de 10 ms: quanto continua aberto depois da fala e quanto recupera de antes.
const HOLD: u32 = 40;
const BEFORE: usize = 3;

// Decide quando há fala, comparando com o ruído de fundo do lugar.
struct Gate {
    floor: f32,
    left: u32,
    past: VecDeque<Vec<f32>>,
}

impl Gate {
    fn new() -> Self {
        Self {
            floor: 0.002,
            left: 0,
            past: VecDeque::new(),
        }
    }

    fn speech(&mut self, part: &[f32]) -> bool {
        let level = (part.iter().map(|x| x * x).sum::<f32>() / part.len() as f32).sqrt();
        // Desce rápido e sobe devagar: a fala não pode virar "ruído".
        let pace = if level < self.floor { 0.1 } else { 0.0005 };
        self.floor = (self.floor + (level - self.floor) * pace).clamp(0.0003, 0.02);
        level > (self.floor * 3.0).max(0.002)
    }

    fn pass(&mut self, part: Vec<f32>, open: bool, hold: u32) -> Vec<Vec<f32>> {
        self.left = if open {
            hold
        } else {
            self.left.saturating_sub(1)
        };
        self.past.push_back(part);
        if self.left > 0 {
            return self.past.drain(..).collect();
        }
        while self.past.len() > BEFORE {
            self.past.pop_front();
        }
        vec![]
    }
}

pub struct Mic {
    pub muted: AtomicBool,
    // Tecla de apertar para falar; 0 é o modo normal.
    pub key: AtomicU32,
    pub live: AtomicBool,
    pub broken: AtomicBool,
    stop: AtomicBool,
}

impl Mic {
    pub fn open(key: u32, muted: bool, send: impl Fn(Vec<u8>) + Send + 'static) -> Arc<Self> {
        let mic = Arc::new(Self {
            muted: AtomicBool::new(muted),
            key: AtomicU32::new(key),
            live: AtomicBool::new(false),
            broken: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        });
        let m = mic.clone();
        thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            while !m.stop.load(Relaxed) {
                // Mudo é mudo: o microfone nem fica aberto no Windows.
                if m.muted.load(Relaxed) {
                    thread::sleep(Duration::from_millis(50));
                } else if let Err(e) = m.listen(&send) {
                    if std::env::var_os("SKAVURSKA_LOG").is_some() {
                        eprintln!("microfone: {e:?}");
                    }
                    m.broken.store(true, Relaxed);
                    thread::sleep(Duration::from_secs(1));
                }
                m.live.store(false, Relaxed);
            }
        });
        mic
    }

    pub fn close(&self) {
        self.stop.store(true, Relaxed);
    }

    unsafe fn listen(&self, send: &impl Fn(Vec<u8>)) -> Result<()> {
        // Nenhum teste escuta o microfone da pessoa.
        if cfg!(test) {
            thread::sleep(Duration::from_millis(50));
            return Ok(());
        }
        let (mut tap, mut enc, mut gate) = (Tap::microphone()?, Encoder::speech(), Gate::new());
        while !self.stop.load(Relaxed) && !self.muted.load(Relaxed) {
            tap.wait();
            tap.fill()?;
            while tap.pcm.len() >= PART * 2 {
                let both: Vec<f32> = tap.pcm.drain(..PART * 2).collect();
                let part: Vec<f32> = both.chunks(2).map(|c| (c[0] + c[1]) / 2.0).collect();
                let (speech, key) = (gate.speech(&part), self.key.load(Relaxed));
                let (open, hold) = if key == 0 {
                    (speech, HOLD)
                } else {
                    (GetAsyncKeyState(key as i32) < 0, HOLD / 4)
                };
                for p in gate.pass(part, open, hold) {
                    send(enc.pack(&p));
                }
                self.live.store(gate.left > 0, Relaxed);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(force: f32, seed: &mut u32) -> Vec<f32> {
        (0..PART)
            .map(|_| {
                *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (*seed as f32 / u32::MAX as f32 - 0.5) * 2.0 * force
            })
            .collect()
    }

    #[test]
    fn only_speech_opens_the_microphone() {
        for room in [0.0005, 0.006, 0.02] {
            let (mut g, mut seed) = (Gate::new(), 7);
            let mut step = |g: &mut Gate, force| {
                let p = noise(force, &mut seed);
                let open = g.speech(&p);
                g.pass(p, open, HOLD).len()
            };
            // O ruído do lugar é aprendido nos primeiros segundos.
            for _ in 0..1500 {
                step(&mut g, room);
            }
            assert_eq!((0..300).map(|_| step(&mut g, room)).sum::<usize>(), 0);
            // Começou a falar: o início vem junto.
            assert_eq!(step(&mut g, 0.2), BEFORE + 1);
            assert_eq!((0..300).map(|_| step(&mut g, 0.2)).sum::<usize>(), 300);
            // Uma pausa curta não corta; uma longa fecha.
            assert_eq!((0..30).map(|_| step(&mut g, room)).sum::<usize>(), 30);
            for _ in 0..60 {
                step(&mut g, room);
            }
            assert_eq!(step(&mut g, room), 0);
        }
    }
}
