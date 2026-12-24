use super::sound::{Encoder, Tap, PART};
use sonora::config::{
    AdaptiveDigital, EchoCanceller, GainController2, HighPassFilter, NoiseSuppression,
    NoiseSuppressionLevel,
};
use sonora::{AudioProcessing, Config, StreamConfig};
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

// Tira eco e ruído e, em separado, acerta o volume da voz: o ajuste também aumenta
// o chiado que sobra, e quem decide se há fala precisa ouvir antes dele.
struct Cleaner {
    clean: AudioProcessing,
    gain: AudioProcessing,
}

impl Cleaner {
    fn new() -> Self {
        let build = |config| {
            AudioProcessing::builder()
                .config(config)
                .capture_config(StreamConfig::new(48_000, 1))
                .render_config(StreamConfig::new(48_000, 1))
                .build()
        };
        Self {
            clean: build(Config {
                high_pass_filter: Some(HighPassFilter::default()),
                echo_canceller: Some(EchoCanceller::default()),
                noise_suppression: Some(NoiseSuppression {
                    level: NoiseSuppressionLevel::High,
                    ..Default::default()
                }),
                ..Default::default()
            }),
            gain: build(Config {
                gain_controller2: Some(GainController2 {
                    adaptive_digital: Some(AdaptiveDigital::default()),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        }
    }

    // O que está saindo nas caixas; vem sempre antes da parte do microfone.
    fn playing(&mut self, part: &[f32]) {
        let _ = self
            .clean
            .process_render_f32(&[part], &mut [&mut [0.0; PART][..]]);
    }

    fn clean(&mut self, part: &[f32]) -> Vec<f32> {
        run(&mut self.clean, part)
    }

    fn louder(&mut self, part: &[f32]) -> Vec<f32> {
        run(&mut self.gain, part)
    }
}

fn run(by: &mut AudioProcessing, part: &[f32]) -> Vec<f32> {
    let mut out = vec![0.0; PART];
    match by.process_capture_f32(&[part], &mut [&mut out[..]]) {
        Ok(()) => out,
        Err(_) => part.to_vec(),
    }
}

fn mono(both: &[f32]) -> Vec<f32> {
    both.chunks(2).map(|c| (c[0] + c[1]) / 2.0).collect()
}

// Decide quando há fala, comparando com o ruído de fundo do lugar.
struct Gate {
    low: [f32; 2],
    floor: f32,
    left: u32,
    past: VecDeque<Vec<f32>>,
}

impl Gate {
    fn new() -> Self {
        Self {
            low: [0.0; 2],
            floor: 0.002,
            left: 0,
            past: VecDeque::new(),
        }
    }

    fn speech(&mut self, part: &[f32]) -> bool {
        // Sem os graves, abaixo de uns 300 Hz: ali o ronco do lugar é mais forte que a voz.
        let mut sum = 0.0;
        for x in part {
            self.low[0] += 0.04 * (x - self.low[0]);
            let once = x - self.low[0];
            self.low[1] += 0.04 * (once - self.low[1]);
            sum += (once - self.low[1]).powi(2);
        }
        let level = (sum / part.len() as f32).sqrt();
        // Desce rápido e sobe devagar: a fala não pode virar "ruído".
        let pace = if level < self.floor { 0.1 } else { 0.0005 };
        self.floor = (self.floor + (level - self.floor) * pace).clamp(0.0003, 0.02);
        level > (self.floor * 3.0).max(0.001)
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
    // Sem tratar eco nem ruído.
    pub raw: AtomicBool,
    pub live: AtomicBool,
    pub broken: AtomicBool,
    stop: AtomicBool,
}

impl Mic {
    pub fn open(
        key: u32,
        raw: bool,
        muted: bool,
        send: impl Fn(Vec<u8>) + Send + 'static,
    ) -> Arc<Self> {
        let mic = Arc::new(Self {
            muted: AtomicBool::new(muted),
            key: AtomicU32::new(key),
            raw: AtomicBool::new(raw),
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
        let devices = Tap::devices();
        let (mut tap, mut enc, mut gate) = (Tap::microphone()?, Encoder::speech(), Gate::new());
        let raw = self.raw.load(Relaxed);
        let mut cleaner = (!raw).then(Cleaner::new);
        let mut speakers = cleaner.as_ref().and_then(|_| Tap::speakers().ok());
        let mut parts = 0u32;
        while !self.stop.load(Relaxed) && !self.muted.load(Relaxed) {
            tap.wait();
            tap.fill()?;
            if speakers.as_mut().is_some_and(|s| s.fill().is_err()) {
                speakers = None;
            }
            // Os 20 ms que ficam na fila dão tempo de o som das caixas chegar antes.
            while tap.pcm.len() >= PART * 6 {
                let both: Vec<f32> = tap.pcm.drain(..PART * 2).collect();
                let mut part = mono(&both);
                if let Some(c) = &mut cleaner {
                    let out = speakers.as_mut().map_or(vec![0.0; PART * 2], |s| s.part());
                    c.playing(&mono(&out));
                    part = c.clean(&part);
                }
                parts += 1;
                // Mudou a escolha, o fone ou o microfone: recomeça.
                if self.raw.load(Relaxed) != raw {
                    return Ok(());
                }
                if parts.is_multiple_of(100) && Tap::devices() != devices {
                    return Ok(());
                }
                let (speech, key) = (gate.speech(&part), self.key.load(Relaxed));
                let (open, hold) = if key == 0 {
                    (speech, HOLD)
                } else {
                    (GetAsyncKeyState(key as i32) < 0, HOLD / 4)
                };
                if let Some(c) = &mut cleaner {
                    part = c.louder(&part);
                }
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

    // Parecido com fala: vogais com sílabas e pausas.
    struct Speaker {
        pitch: f32,
        phase: f32,
        n: usize,
        old: [[f32; 2]; 3],
    }

    impl Speaker {
        fn new(pitch: f32) -> Self {
            Self {
                pitch,
                phase: 0.0,
                n: 0,
                old: Default::default(),
            }
        }

        fn part(&mut self) -> Vec<f32> {
            (0..PART)
                .map(|_| {
                    let t = self.n as f32 / 48_000.0;
                    self.n += 1;
                    let word = (t * 0.7 * std::f32::consts::TAU).sin() > -0.5;
                    let loud = (t * 3.7 * std::f32::consts::PI).sin().powi(2) * word as u8 as f32;
                    let glide = self.pitch * (1.0 + 0.1 * (t * 1.9).sin());
                    self.phase += glide / 48_000.0;
                    let pulse = if self.phase >= 1.0 { 1.0 } else { 0.0 };
                    self.phase = self.phase.fract();
                    let vowel = 1.0 + 0.4 * (t * 2.3).sin();
                    let mut out = 0.0;
                    for (o, hz) in self.old.iter_mut().zip([520.0 * vowel, 1500.0, 2600.0]) {
                        let (r, w) = (0.985f32, hz / 48_000.0 * std::f32::consts::TAU);
                        let y = pulse + 2.0 * r * w.cos() * o[0] - r * r * o[1];
                        *o = [y, o[0]];
                        out += y;
                    }
                    out * loud * 0.04
                })
                .collect()
        }
    }

    fn force(x: &[f32]) -> f32 {
        (x.iter().map(|x| x * x).sum::<f32>() / x.len() as f32).sqrt()
    }

    #[test]
    fn echo_goes_away_and_the_voice_stays() {
        let (mut c, mut g) = (Cleaner::new(), Gate::new());
        let (mut friend, mut me, mut seed) = (Speaker::new(190.0), Speaker::new(115.0), 5);
        // Um cômodo: o som das caixas volta 45 ms depois, com reflexos.
        let room: Vec<(usize, f32)> = (0..60)
            .map(|i| {
                let sign = if i % 3 == 0 { -1.0 } else { 1.0 };
                (2160 + i * 83, sign * 0.35 * 0.93f32.powi(i as i32))
            })
            .collect();
        let mut played = vec![0.0f32; 9600];
        let (mut echo, mut left, mut opened) = (vec![], vec![], 0);
        let (mut said, mut kept) = (vec![], vec![]);
        let mut spent = Duration::ZERO;
        for i in 0..2400 {
            // Primeiro só o amigo fala; depois, só eu; no fim, os dois.
            let far = if (1200..1800).contains(&i) {
                vec![0.0; PART]
            } else {
                friend.part()
            };
            played.extend(&far);
            let start = played.len() - PART;
            let near = if i >= 1200 {
                me.part()
            } else {
                vec![0.0; PART]
            };
            let back: Vec<f32> = (start..start + PART)
                .map(|n| room.iter().map(|(d, a)| played[n - d] * a).sum())
                .collect();
            let hiss = noise(0.002, &mut seed);
            let mic: Vec<f32> = (0..PART).map(|n| near[n] + back[n] + hiss[n]).collect();
            let t = std::time::Instant::now();
            c.playing(&far);
            let out = c.clean(&mic);
            spent += t.elapsed();
            let open = g.speech(&out);
            let out = c.louder(&out);
            match i {
                600..1200 => {
                    echo.extend(back);
                    left.extend(out);
                    opened += open as u32;
                }
                1400.. => {
                    said.extend(near);
                    kept.extend(out);
                }
                _ => {}
            }
        }
        let db = |a: &[f32], b: &[f32]| 20.0 * (force(a) / force(b).max(1e-9)).log10();
        let (cut, half) = (db(&echo, &left), said.len() * 2 / 5);
        let alone = db(&kept[..half], &said[..half]);
        let both = db(&kept[half..], &said[half..]);
        println!(
            "voz {:.3}; eco: -{cut:.0} dB, abriu {opened} de 600; voz sozinha {alone:+.1} dB, junto {both:+.1} dB; {:.3} ms por parte",
            force(&said),
            spent.as_secs_f32() * 1000.0 / 2400.0
        );
        assert!(
            said.iter().all(|x| x.abs() < 0.9),
            "voz acima do que um microfone capta"
        );
        assert!(cut > 25.0 && opened < 12);
        assert!(alone > -4.0 && both > -9.0);
    }

    // Como num microfone de verdade: ronco grave irregular e chiado fraco.
    #[test]
    fn a_quiet_room_stays_closed() {
        let (mut c, mut g, mut late) = (Cleaner::new(), Gate::new(), Gate::new());
        let (mut me, mut seed, mut rumble) = (Speaker::new(115.0), 3, [0.0f32; 2]);
        let (mut silent, mut after_gain) = (0, 0);
        let (mut said, mut heard) = (0.0, 0.0);
        for i in 0..2400 {
            let voice = if i >= 1200 {
                me.part()
            } else {
                vec![0.0; PART]
            };
            let gust = 1.0 + 0.6 * (i as f32 * 0.31).sin() * (i as f32 * 0.047).sin();
            let (hiss, deep) = (noise(0.001, &mut seed), noise(1.0, &mut seed));
            let mic: Vec<f32> = (0..PART)
                .map(|k| {
                    rumble[0] += 0.005 * (deep[k] - rumble[0]);
                    rumble[1] += 0.005 * (rumble[0] - rumble[1]);
                    (rumble[1] * 1.0 + hiss[k]) * gust + voice[k] * 0.1
                })
                .collect();
            c.playing(&[0.0; PART]);
            let out = c.clean(&mic);
            let open = g.speech(&out);
            let loud = c.louder(&out);
            let wrong = late.speech(&loud);
            g.pass(loud, open, HOLD);
            if (200..1200).contains(&i) {
                silent += open as u32;
                after_gain += wrong as u32;
            } else if i >= 1300 {
                said += force(&voice).powi(2);
                heard += force(&voice).powi(2) * (g.left > 0) as u8 as f32;
            }
            if i == 600 {
                println!("sala {:.4}, limpa {:.5}", force(&mic), force(&out));
            }
        }
        println!(
            "silêncio: abriu {silent} de 1000, depois do ganho {after_gain}; passou {:.0}% da fala baixa",
            heard / said * 100.0
        );
        assert!(silent < 10 && after_gain > 40 && heard > said * 0.95);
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
