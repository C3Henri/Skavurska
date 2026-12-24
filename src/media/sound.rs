use super::gpu::Shared;
use super::programs::{self, Silent};
use crate::net::protocol::sees;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use unsafe_libopus::*;
use windows::core::{implement, Interface, Ref, Result, HRESULT};
use windows::Win32::Foundation::{CloseHandle, E_FAIL, HANDLE};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::Win32::System::Variant::VT_BLOB;

const RATE: u32 = 48_000;
pub(super) const PART: usize = 480;
const FLOW: u32 = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    Only(u32),
    // O PC inteiro, menos este programa: sem isso quem assiste ouviria eco.
    AllBut(u32),
}

fn format() -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: 3,
        nChannels: 2,
        nSamplesPerSec: RATE,
        nAvgBytesPerSec: RATE * 8,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    }
}

struct Signal(HANDLE);
impl Signal {
    unsafe fn new() -> Result<Self> {
        Ok(Self(CreateEventW(None, false, false, None)?))
    }
    unsafe fn wait(&self, ms: u32) {
        WaitForSingleObject(self.0, ms);
    }
}
impl Drop for Signal {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Done(Mutex<mpsc::Sender<()>>);
impl IActivateAudioInterfaceCompletionHandler_Impl for Done_Impl {
    fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        let _ = self.0.lock().unwrap().send(());
        Ok(())
    }
}

unsafe fn tap(target: Target) -> Result<IAudioClient> {
    let (pid, mode) = match target {
        Target::Only(p) => (p, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE),
        Target::AllBut(p) => (p, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE),
    };
    let mut ask = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: mode,
            },
        },
    };
    // O conteúdo é meu, não do COM: não pode ser liberado por ele.
    let mut var = std::mem::ManuallyDrop::new(PROPVARIANT::default());
    let v = &mut *var.Anonymous.Anonymous;
    v.vt = VT_BLOB;
    v.Anonymous.blob = BLOB {
        cbSize: size_of_val(&ask) as u32,
        pBlobData: &mut ask as *mut _ as _,
    };
    let (tx, rx) = mpsc::channel();
    let done: IActivateAudioInterfaceCompletionHandler = Done(Mutex::new(tx)).into();
    let op = ActivateAudioInterfaceAsync(
        VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
        &IAudioClient::IID,
        Some(&*var),
        &done,
    )?;
    let _ = rx.recv_timeout(Duration::from_secs(5));
    let (mut code, mut got) = (HRESULT(0), None);
    op.GetActivateResult(&mut code, &mut got)?;
    code.ok()?;
    got.ok_or(E_FAIL)?.cast()
}

pub(super) struct Encoder(*mut OpusEncoder);
impl Encoder {
    unsafe fn new() -> Self {
        Self::with(2, OPUS_APPLICATION_RESTRICTED_LOWDELAY, 160_000)
    }
    pub(super) unsafe fn speech() -> Self {
        Self::with(1, OPUS_APPLICATION_VOIP, 40_000)
    }
    unsafe fn with(channels: i32, kind: i32, rate: i32) -> Self {
        let mut e = 0;
        let st = opus_encoder_create(RATE as i32, channels, kind, &mut e);
        opus_encoder_ctl!(st, OPUS_SET_BITRATE_REQUEST, rate);
        Self(st)
    }
    pub(super) unsafe fn pack(&mut self, pcm: &[f32]) -> Vec<u8> {
        let mut out = vec![0; 1000];
        let n = opus_encode_float(
            self.0,
            pcm.as_ptr(),
            PART as i32,
            out.as_mut_ptr(),
            out.len() as i32,
        );
        out.truncate(n.max(0) as usize);
        out
    }
}
impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe { opus_encoder_destroy(self.0) };
    }
}

pub(super) struct Tap {
    client: IAudioClient,
    from: IAudioCaptureClient,
    bell: Signal,
    pub(super) pcm: VecDeque<f32>,
    on: bool,
}
impl Drop for Tap {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

impl Tap {
    unsafe fn open(target: Target, buffer: i64) -> Result<Self> {
        Self::start(tap(target)?, AUDCLNT_STREAMFLAGS_LOOPBACK, buffer)
    }

    pub(super) unsafe fn microphone() -> Result<Self> {
        let list: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let mic = list.GetDefaultAudioEndpoint(eCapture, eConsole)?;
        Self::start(mic.Activate(CLSCTX_ALL, None)?, 0, 1_000_000)
    }

    // Tudo o que sai nas caixas: é o que o microfone pode ouvir de volta.
    pub(super) unsafe fn speakers() -> Result<Self> {
        let list: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let out = list.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let client = out.Activate(CLSCTX_ALL, None)?;
        Self::start(client, AUDCLNT_STREAMFLAGS_LOOPBACK, 1_000_000)
    }

    pub(super) unsafe fn devices() -> [Option<String>; 2] {
        [eCapture, eRender].map(|flow| {
            let list: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let id = list
                .GetDefaultAudioEndpoint(flow, eConsole)
                .ok()?
                .GetId()
                .ok()?;
            let text = id.to_string().ok();
            CoTaskMemFree(Some(id.0 as _));
            text
        })
    }

    pub(super) unsafe fn wait(&self) {
        self.bell.wait(100)
    }

    unsafe fn start(client: IAudioClient, flags: u32, buffer: i64) -> Result<Self> {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags | FLOW,
            buffer,
            0,
            &format(),
            None,
        )?;
        let bell = Signal::new()?;
        client.SetEventHandle(bell.0)?;
        let from = client.GetService()?;
        client.Start()?;
        Ok(Self {
            client,
            from,
            bell,
            pcm: VecDeque::with_capacity(PART * 20),
            on: false,
        })
    }

    pub(super) unsafe fn fill(&mut self) -> Result<()> {
        while self.from.GetNextPacketSize()? > 0 {
            let (mut p, mut n, mut flags) = (std::ptr::null_mut(), 0, 0);
            self.from
                .GetBuffer(&mut p, &mut n, &mut flags, None, None)?;
            let len = n as usize * 2;
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || p.is_null() {
                self.pcm.resize(self.pcm.len() + len, 0.0);
            } else {
                self.pcm
                    .extend(std::slice::from_raw_parts(p as *const f32, len));
            }
            self.from.ReleaseBuffer(n)?;
        }
        Ok(())
    }

    // Sem a folga de `mix`: a referência do eco não pode chegar depois dele.
    pub(super) fn part(&mut self) -> Vec<f32> {
        const LATE: usize = PART * 2 * 8;
        if self.pcm.len() > LATE {
            self.pcm.drain(..self.pcm.len() - PART * 2);
        }
        let n = self.pcm.len().min(PART * 2);
        let mut out: Vec<f32> = self.pcm.drain(..n).collect();
        out.resize(PART * 2, 0.0);
        out
    }

    // Soma em `out`, com 20 ms de folga para os programas não picotarem.
    fn mix(&mut self, out: &mut [f32]) {
        const READY: usize = PART * 4;
        if !self.on && self.pcm.len() < READY {
            return;
        }
        self.on = self.pcm.len() >= out.len();
        let n = out.len().min(self.pcm.len());
        for (o, x) in out.iter_mut().zip(self.pcm.drain(..n)) {
            *o += x;
        }
        if self.pcm.len() > READY * 4 {
            self.pcm.drain(..self.pcm.len() - READY);
        }
    }
}

struct Output<F> {
    enc: Encoder,
    idle: u32,
    send: F,
}
impl<F: Fn(Vec<u8>)> Output<F> {
    unsafe fn push(&mut self, part: &[f32]) {
        // Silêncio total não gasta internet.
        self.idle = if part.iter().all(|x| *x == 0.0) {
            self.idle.saturating_add(1)
        } else {
            0
        };
        if self.idle < 50 {
            (self.send)(self.enc.pack(part));
        }
    }
}

pub fn capture(
    target: Target,
    silent: Silent,
    stop: Arc<AtomicBool>,
    fail: impl Fn() + Send + 'static,
    send: impl Fn(Vec<u8>) + Send + 'static,
) {
    thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        let mut out = Output {
            enc: Encoder::new(),
            idle: 0,
            send,
        };
        let mut tries = 0;
        while !stop.load(Relaxed) {
            let since = Instant::now();
            let done = match target {
                Target::AllBut(me) if !silent.lock().unwrap().is_empty() => {
                    blend(me, &silent, &stop, &mut out)
                }
                _ => record(target, &silent, &stop, &mut out),
            };
            let Err(e) = done else { continue };
            if std::env::var_os("SKAVURSKA_LOG").is_some() {
                eprintln!("som: {e:?}");
            }
            tries = if since.elapsed().as_secs() > 10 {
                1
            } else {
                tries + 1
            };
            if tries == 3 {
                return fail();
            }
            thread::sleep(Duration::from_millis(300));
        }
    });
}

unsafe fn record<F: Fn(Vec<u8>)>(
    target: Target,
    silent: &Silent,
    stop: &AtomicBool,
    out: &mut Output<F>,
) -> Result<()> {
    let mut tap = Tap::open(target, 200_000)?;
    let whole = matches!(target, Target::AllBut(_));
    while !stop.load(Relaxed) && !(whole && !silent.lock().unwrap().is_empty()) {
        tap.bell.wait(100);
        tap.fill()?;
        while tap.pcm.len() >= PART * 2 {
            let part: Vec<f32> = tap.pcm.drain(..PART * 2).collect();
            out.push(&part);
        }
    }
    Ok(())
}

enum Change {
    Open(u32, Shared<Tap>),
    Close(u32),
}

// Acompanha os programas que abrem, fecham ou mudam de lado. Fica fora da
// thread do som porque abrir uma captura demora mais que um pacote.
fn follow(me: u32, silent: Silent, done: Arc<AtomicBool>, tell: mpsc::Sender<Change>) {
    thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let (mut open, mut seen) = (Vec::<u32>::new(), Default::default());
        let mut last: Option<Instant> = None;
        while !done.load(Relaxed) {
            let now = silent.lock().unwrap().clone();
            if now != seen || last.is_none_or(|t| t.elapsed().as_millis() > 500) {
                // Sem saber quem está tocando, ninguém entra.
                let want = programs::audible(&now, me).unwrap_or_default();
                (seen, last) = (now, Some(Instant::now()));
                open.retain(|p| {
                    let keep = want.contains(p);
                    if !keep {
                        let _ = tell.send(Change::Close(*p));
                    }
                    keep
                });
                for p in want {
                    if open.contains(&p) {
                        continue;
                    }
                    if let Ok(t) = Tap::open(Target::Only(p), 1_000_000) {
                        open.push(p);
                        let _ = tell.send(Change::Open(p, Shared(t)));
                    }
                }
            }
            thread::sleep(Duration::from_millis(50));
        }
    });
}

unsafe fn blend<F: Fn(Vec<u8>)>(
    me: u32,
    silent: &Silent,
    stop: &AtomicBool,
    out: &mut Output<F>,
) -> Result<()> {
    // Confere se este Windows sabe captar um programa só.
    drop(Tap::open(Target::Only(std::process::id()), 200_000)?);
    let done = Arc::new(AtomicBool::new(false));
    let (tell, changes) = mpsc::channel();
    follow(me, silent.clone(), done.clone(), tell);
    let mut taps: Vec<(u32, Tap)> = vec![];
    let (mut start, mut made) = (Instant::now(), 0);
    while !stop.load(Relaxed) && !silent.lock().unwrap().is_empty() {
        for c in changes.try_iter() {
            match c {
                Change::Open(p, t) => taps.push((p, t.0)),
                Change::Close(p) => taps.retain(|t| t.0 != p),
            }
        }
        match taps.first() {
            Some(t) => t.1.bell.wait(10),
            None => thread::sleep(Duration::from_millis(10)),
        }
        for (_, t) in &mut taps {
            // Um programa que fechou só deixa de somar.
            let _ = t.fill();
        }
        let due = start.elapsed().as_millis() / 10;
        if due > made + 20 {
            (start, made) = (Instant::now(), 0);
            continue;
        }
        while made < due {
            let mut part = [0f32; PART * 2];
            for (_, t) in &mut taps {
                t.mix(&mut part);
            }
            out.push(&part);
            made += 1;
        }
    }
    done.store(true, Relaxed);
    Ok(())
}

#[derive(Default)]
pub struct Packer {
    seq: u32,
    last: Vec<u8>,
}
impl Packer {
    pub fn pack(&mut self, now: Vec<u8>) -> Vec<u8> {
        if self.seq == 0 {
            // Começa pelo relógio: continua crescendo se a pessoa parar e voltar.
            self.seq = (crate::media::gpu::now_ms() / 10) as u32 & 0x7fff_ffff;
        }
        self.seq += 1;
        let out = [
            &self.seq.to_be_bytes()[..],
            &(now.len() as u16).to_be_bytes(),
            &now,
            &self.last,
        ]
        .concat();
        self.last = now;
        out
    }
}

struct Decoder(*mut OpusDecoder);
unsafe impl Send for Decoder {}
impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { opus_decoder_destroy(self.0) };
    }
}

struct Queue {
    dec: Decoder,
    seq: u32,
    buf: VecDeque<[f32; 2]>,
    at: f64,
    playing: bool,
    fed: Instant,
    level: f32,
}

const SPARE: usize = PART * 4;

impl Queue {
    fn new() -> Self {
        let mut e = 0;
        let dec = Decoder(unsafe { opus_decoder_create(RATE as i32, 2, &mut e) });
        Self {
            dec,
            seq: 0,
            buf: VecDeque::new(),
            at: 0.0,
            playing: false,
            fed: Instant::now(),
            level: 0.0,
        }
    }

    fn decode(&mut self, p: &[u8]) {
        let mut out = [0f32; PART * 2];
        let ptr = if p.is_empty() {
            std::ptr::null()
        } else {
            p.as_ptr()
        };
        let n = unsafe {
            opus_decode_float(
                self.dec.0,
                ptr,
                p.len() as i32,
                out.as_mut_ptr(),
                PART as i32,
                0,
            )
        };
        for i in 0..n.max(0) as usize {
            self.buf.push_back([out[i * 2], out[i * 2 + 1]]);
        }
    }

    fn feed(&mut self, m: &[u8]) -> Option<()> {
        let seq = u32::from_be_bytes(m.get(..4)?.try_into().ok()?);
        let n = u16::from_be_bytes([*m.get(4)?, *m.get(5)?]) as usize;
        let (now, before) = (m.get(6..6 + n)?, m.get(6 + n..)?);
        if n == 0 {
            return None;
        }
        self.fed = Instant::now();
        let gap = seq.wrapping_sub(self.seq);
        if self.seq != 0 && (gap == 0 || gap > u32::MAX / 2) {
            return None;
        }
        if self.seq != 0 && gap > 1 {
            // Buraco curto: remenda; o pacote anterior veio de carona neste.
            for _ in 2..gap.min(5) {
                self.decode(&[]);
            }
            if !before.is_empty() {
                self.decode(before);
            }
        }
        self.seq = seq;
        self.decode(now);
        if self.buf.len() > SPARE * 5 {
            self.buf.drain(..self.buf.len() - SPARE);
        }
        Some(())
    }

    fn pull(&mut self, out: &mut [f32], gain: f32) {
        if !self.playing && self.buf.len() < SPARE {
            return;
        }
        self.playing = true;
        for o in out.as_chunks_mut::<2>().0 {
            if self.buf.len() < 2 {
                self.playing = false;
                return;
            }
            let (a, b, t) = (self.buf[0], self.buf[1], self.at as f32);
            // Muda aos poucos: um salto no volume estala.
            self.level += (gain - self.level) * 0.005;
            for (c, o) in o.iter_mut().enumerate() {
                let x = (a[c] + (b[c] - a[c]) * t) * self.level;
                *o += if self.level > 1.0 { soft(x) } else { x };
            }
            let late = (self.buf.len() as f64 - SPARE as f64) / SPARE as f64;
            self.at += 1.0 + (late * 0.005).clamp(-0.01, 0.01);
            while self.at >= 1.0 {
                self.at -= 1.0;
                self.buf.pop_front();
            }
        }
    }
}

// Canal da voz de uma pessoa, ao lado do som da tela dela.
pub const SPEECH: u8 = 64;

#[derive(Default)]
struct Mixer {
    voices: HashMap<u8, Queue>,
    gains: HashMap<u8, f32>,
}

// Voz aumentada não estoura: perto do máximo, sobe cada vez menos.
fn soft(x: f32) -> f32 {
    const KNEE: f32 = 0.7;
    if x.abs() <= KNEE {
        x
    } else {
        x.signum() * (KNEE + (1.0 - KNEE) * ((x.abs() - KNEE) / (1.0 - KNEE)).tanh())
    }
}

impl Mixer {
    fn ready(&self) -> bool {
        self.voices.values().any(|q| q.buf.len() >= SPARE)
    }

    fn pull(&mut self, out: &mut [f32], mute: bool) {
        out.fill(0.0);
        self.voices
            .retain(|_, q| q.fed.elapsed() < Duration::from_secs(3));
        for (id, q) in &mut self.voices {
            let gain = self.gains.get(id).copied().unwrap_or(1.0);
            q.pull(out, if mute { 0.0 } else { gain });
        }
    }
}

pub struct Player {
    q: Arc<Mutex<Mixer>>,
    pub mute: Arc<AtomicBool>,
}

impl Player {
    pub fn new() -> Self {
        let (q, mute) = (
            Arc::new(Mutex::new(Mixer::default())),
            Arc::new(AtomicBool::new(false)),
        );
        let (a, b) = (q.clone(), mute.clone());
        thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            loop {
                // Só abre a placa de som quando há o que tocar.
                if !a.lock().unwrap().ready() {
                    thread::sleep(Duration::from_millis(5));
                } else if play(&a, &b).is_err() {
                    a.lock().unwrap().voices.clear();
                    thread::sleep(Duration::from_millis(500));
                }
            }
        });
        Self { q, mute }
    }

    pub fn waiting(&self) -> usize {
        let g = self.q.lock().unwrap();
        g.voices.values().map(|q| q.buf.len()).max().unwrap_or(0) / 48
    }

    pub fn feed(&self, id: u8, m: &[u8]) {
        let mut g = self.q.lock().unwrap();
        g.voices.entry(id).or_insert_with(Queue::new).feed(m);
    }

    pub fn volume(&self, id: u8, gain: f32) {
        self.q.lock().unwrap().gains.insert(id, gain);
    }

    pub fn listen(&self, watching: u8) {
        let mut g = self.q.lock().unwrap();
        g.voices
            .retain(|id, _| *id & SPEECH != 0 || sees(watching, *id));
    }

    pub fn hang_up(&self) {
        let mut g = self.q.lock().unwrap();
        g.voices.retain(|id, _| id & SPEECH == 0);
    }

    pub fn talking(&self, id: u8) -> bool {
        let g = self.q.lock().unwrap();
        let v = g.voices.get(&(id | SPEECH));
        v.is_some_and(|q| q.fed.elapsed() < Duration::from_millis(250))
    }

    pub fn reset(&self) {
        self.q.lock().unwrap().voices.clear();
    }
}

unsafe fn play(q: &Mutex<Mixer>, mute: &AtomicBool) -> Result<()> {
    let list: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let client: IAudioClient = list
        .GetDefaultAudioEndpoint(eRender, eConsole)?
        .Activate(CLSCTX_ALL, None)?;
    client.Initialize(AUDCLNT_SHAREMODE_SHARED, FLOW, 200_000, 0, &format(), None)?;
    let bell = Signal::new()?;
    client.SetEventHandle(bell.0)?;
    let to: IAudioRenderClient = client.GetService()?;
    let size = client.GetBufferSize()?;
    client.Start()?;
    let (log, mut sum, mut count) = (std::env::var_os("SKAVURSKA_LOG").is_some(), 0f64, 0usize);
    while !q.lock().unwrap().voices.is_empty() {
        bell.wait(100);
        let n = size - client.GetCurrentPadding()?;
        if n > 0 {
            let p = to.GetBuffer(n)? as *mut f32;
            let out = std::slice::from_raw_parts_mut(p, n as usize * 2);
            let mut g = q.lock().unwrap();
            g.pull(out, mute.load(Relaxed));
            if log {
                sum += out.iter().map(|x| (x * x) as f64).sum::<f64>();
                count += out.len();
                if count > 192_000 {
                    eprintln!(
                        "som tocando: volume {:.6}, {} pessoas",
                        (sum / count as f64).sqrt(),
                        g.voices.len()
                    );
                    (sum, count) = (0.0, 0);
                }
            }
            drop(g);
            to.ReleaseBuffer(n, 0)?;
        }
    }
    let _ = client.Stop();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(pcm: &[f32], hz: f32) -> f32 {
        let (mut re, mut im) = (0.0f32, 0.0f32);
        for (i, x) in pcm.iter().enumerate() {
            let a = i as f32 * hz / RATE as f32 * std::f32::consts::TAU;
            re += x * a.cos();
            im += x * a.sin();
        }
        (re * re + im * im).sqrt() * 2.0 / pcm.len() as f32
    }

    #[test]
    fn perda_e_relogio() {
        let mut enc = unsafe { Encoder::new() };
        let (mut pack, mut q, mut heard) = (Packer::default(), Queue::new(), vec![]);
        let mut n = 0f32;
        for i in 0..400 {
            let pcm: Vec<f32> = (0..PART)
                .flat_map(|_| {
                    n += 1.0;
                    let v = (n * 1000.0 / RATE as f32 * std::f32::consts::TAU).sin() * 0.5;
                    [v, v]
                })
                .collect();
            let m = pack.pack(unsafe { enc.pack(&pcm) });
            assert!(m.len() < 700, "cabe num pacote");
            // Perde 1 em cada 7; o que faltou vem de carona no seguinte.
            if i % 7 != 3 {
                q.feed(&m);
            }
            let mut out = vec![0.0; PART * 2];
            q.pull(&mut out, 1.0);
            if i > 100 {
                heard.extend(out.chunks(2).map(|c| c[0]));
            }
        }
        let holes = heard
            .chunks(48)
            .filter(|c| c.iter().all(|x| *x == 0.0))
            .count();
        println!(
            "som: tom {:.2}, buracos {holes}, fila {} ms",
            tone(&heard[..4800], 1000.0),
            q.buf.len() / 48
        );
        assert!(tone(&heard[..4800], 1000.0) > 0.4 && holes == 0);
        assert!(q.buf.len() < SPARE * 2);
    }

    // Precisa de uma saída de som. Só abre; não lê nada do que está tocando.
    #[test]
    #[ignore]
    fn abre_a_referencia_do_eco() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            assert!(Tap::speakers().is_ok() && Tap::devices()[1].is_some());
        }
    }

    #[test]
    fn speech_survives_the_trip() {
        let (mut enc, mut pack, mut q) = (
            unsafe { Encoder::speech() },
            Packer::default(),
            Queue::new(),
        );
        let mut heard = vec![];
        for i in 0..200 {
            let pcm: Vec<f32> = (0..PART)
                .map(|n| {
                    ((i * PART + n) as f32 * 440.0 / RATE as f32 * std::f32::consts::TAU).sin()
                })
                .map(|x| x * 0.4)
                .collect();
            let m = pack.pack(unsafe { enc.pack(&pcm) });
            assert!(m.len() < 300, "{} bytes", m.len());
            q.feed(&m);
            let mut out = vec![0.0; PART * 2];
            q.pull(&mut out, 1.0);
            heard.extend(out.chunks(2).map(|c| c[1]));
        }
        assert!(tone(&heard[48000..52800], 440.0) > 0.3);
    }

    #[test]
    fn each_person_has_a_volume() {
        let mut m = Mixer::default();
        for (id, hz) in [(1, 1000.0), (2, 3000.0)] {
            let mut q = Queue::new();
            q.buf = (0..4800)
                .map(|i| [(i as f32 * hz / RATE as f32 * std::f32::consts::TAU).sin() * 0.4; 2])
                .collect();
            m.voices.insert(id, q);
        }
        m.gains.insert(2, 0.0);
        let mut out = vec![0.0; 9000];
        m.pull(&mut out, false);
        let left: Vec<f32> = out.chunks(2).skip(1500).map(|c| c[0]).collect();
        let (one, two) = (tone(&left[..2880], 1000.0), tone(&left[..2880], 3000.0));
        assert!(one > 0.35 && two < 0.01, "{one} {two}");
    }

    #[test]
    fn a_weak_voice_gets_louder_without_bursting() {
        for (force, least) in [(0.05, 0.19), (0.8, 0.8)] {
            let (mut m, mut q) = (Mixer::default(), Queue::new());
            q.buf = (0..4800)
                .map(|i| {
                    [(i as f32 * 1000.0 / RATE as f32 * std::f32::consts::TAU).sin() * force; 2]
                })
                .collect();
            m.voices.insert(1 | SPEECH, q);
            m.gains.insert(1 | SPEECH, 4.0);
            let mut out = vec![0.0; 9000];
            m.pull(&mut out, false);
            let peak = out[4000..].iter().fold(0.0f32, |p, x| p.max(x.abs()));
            assert!(peak > least && peak <= 1.0, "{force}: {peak}");
        }
    }

    fn start(exe: &std::path::Path, args: &[&str]) -> std::process::Child {
        std::process::Command::new(exe).args(args).spawn().unwrap()
    }

    fn listen(t: Target, silent: &[&str]) -> Vec<f32> {
        let silent = Arc::new(Mutex::new(silent.iter().map(|s| s.to_string()).collect()));
        let (stop, q) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(Mutex::new((Packer::default(), Queue::new(), vec![]))),
        );
        let c = q.clone();
        capture(
            t,
            silent,
            stop.clone(),
            || panic!("sem captura"),
            move |p| {
                let mut g = c.lock().unwrap();
                let m = g.0.pack(p);
                g.1.feed(&m);
                let v: Vec<f32> = g.1.buf.drain(..).map(|s| s[0]).collect();
                g.2.extend(v);
            },
        );
        thread::sleep(Duration::from_millis(1800));
        stop.store(true, Relaxed);
        let g = q.lock().unwrap();
        println!("{t:?}: {} amostras", g.2.len());
        g.2[g.2.len().saturating_sub(48000)..].to_vec()
    }

    #[test]
    #[ignore]
    fn separa_programas() {
        let exe = std::env::var("TOM").unwrap();
        let (mut a, mut b) = (
            start(exe.as_ref(), &["15000", "7"]),
            start(exe.as_ref(), &["17000", "7"]),
        );
        thread::sleep(Duration::from_secs(1));
        let hear = |t| {
            let s = listen(t, &[]);
            let r = (tone(&s, 15000.0), tone(&s, 17000.0));
            println!("15 kHz {:.5}, 17 kHz {:.5}", r.0, r.1);
            r
        };
        let (one, all, not) = (
            hear(Target::Only(a.id())),
            hear(Target::AllBut(std::process::id())),
            hear(Target::AllBut(a.id())),
        );
        let _ = (a.wait(), b.wait());
        let on = |x: f32| x > 0.0004;
        assert!(on(one.0) && !on(one.1), "só o jogo");
        assert!(not.1 > not.0 * 5.0, "todos menos um");
        // Os tons saem de processos filhos deste teste, então somem junto com ele.
        assert!(!on(all.0) && !on(all.1), "sem eco do próprio app");
    }

    // CALAR=programas separados por vírgula: os que não devem ser ouvidos nem no teste.
    #[test]
    #[ignore]
    fn cala_um_programa() {
        let exe = std::env::var("TOM").unwrap();
        let other = std::env::temp_dir().join("skavurska-tom2.exe");
        std::fs::copy(&exe, &other).unwrap();
        let (mut a, mut b) = (
            start(exe.as_ref(), &["5000", "5"]),
            start(&other, &["6500", "5"]),
        );
        thread::sleep(Duration::from_secs(1));
        let more = std::env::var("CALAR").unwrap_or_default();
        let mut silent: Vec<&str> = more.split(',').collect();
        silent.push("skavurska-tom2.exe");
        let s = listen(Target::AllBut(0), &silent);
        let _ = (a.wait(), b.wait(), std::fs::remove_file(&other));
        let r = (tone(&s, 5000.0), tone(&s, 6500.0));
        let holes = s
            .chunks(480)
            .filter(|c| c.iter().all(|x| x.abs() < 1e-6))
            .count();
        println!(
            "permitido {:.5}, silenciado {:.5}, buracos {holes}",
            r.0, r.1
        );
        assert!(r.0 > 0.0004 && r.1 < r.0 / 50.0 && holes == 0);
    }
}
