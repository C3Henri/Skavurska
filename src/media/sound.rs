use std::collections::VecDeque;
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
const PART: usize = 480;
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

struct Encoder(*mut OpusEncoder);
impl Encoder {
    unsafe fn new() -> Self {
        let mut e = 0;
        let st = opus_encoder_create(RATE as i32, 2, OPUS_APPLICATION_RESTRICTED_LOWDELAY, &mut e);
        opus_encoder_ctl!(st, OPUS_SET_BITRATE_REQUEST, 160_000);
        Self(st)
    }
    unsafe fn pack(&mut self, pcm: &[f32]) -> Vec<u8> {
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

pub fn capture(
    target: Target,
    stop: Arc<AtomicBool>,
    fail: impl Fn() + Send + 'static,
    send: impl Fn(Vec<u8>) + Send + 'static,
) {
    thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        for _ in 0..3 {
            match record(target, &stop, &send) {
                Ok(()) => return,
                Err(e) if std::env::var_os("SKAVURSKA_LOG").is_some() => eprintln!("som: {e:?}"),
                Err(_) => {}
            }
            thread::sleep(Duration::from_millis(300));
        }
        fail();
    });
}

unsafe fn record(target: Target, stop: &AtomicBool, send: &impl Fn(Vec<u8>)) -> Result<()> {
    let client = tap(target)?;
    client.Initialize(
        AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_LOOPBACK | FLOW,
        200_000,
        0,
        &format(),
        None,
    )?;
    let bell = Signal::new()?;
    client.SetEventHandle(bell.0)?;
    let from: IAudioCaptureClient = client.GetService()?;
    client.Start()?;
    let mut enc = Encoder::new();
    let (mut pcm, mut quiet) = (Vec::<f32>::with_capacity(PART * 8), 0u32);
    while !stop.load(Relaxed) {
        bell.wait(100);
        while from.GetNextPacketSize()? > 0 {
            let (mut p, mut n, mut flags) = (std::ptr::null_mut(), 0, 0);
            from.GetBuffer(&mut p, &mut n, &mut flags, None, None)?;
            let len = n as usize * 2;
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || p.is_null() {
                pcm.resize(pcm.len() + len, 0.0);
            } else {
                pcm.extend_from_slice(std::slice::from_raw_parts(p as *const f32, len));
            }
            from.ReleaseBuffer(n)?;
        }
        while pcm.len() >= PART * 2 {
            let part: Vec<f32> = pcm.drain(..PART * 2).collect();
            // Silêncio total não gasta internet.
            quiet = if part.iter().all(|x| *x == 0.0) {
                quiet + 1
            } else {
                0
            };
            if quiet < 50 {
                send(enc.pack(&part));
            }
        }
    }
    let _ = client.Stop();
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

    fn pull(&mut self, out: &mut [f32], mute: bool) {
        out.fill(0.0);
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
            if !mute {
                o[0] = a[0] + (b[0] - a[0]) * t;
                o[1] = a[1] + (b[1] - a[1]) * t;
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

pub struct Player {
    q: Arc<Mutex<Queue>>,
    pub mute: Arc<AtomicBool>,
}

impl Player {
    pub fn new() -> Self {
        let (q, mute) = (
            Arc::new(Mutex::new(Queue::new())),
            Arc::new(AtomicBool::new(false)),
        );
        let (a, b) = (q.clone(), mute.clone());
        thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            loop {
                // Só abre a placa de som quando há o que tocar.
                if a.lock().unwrap().buf.len() < SPARE {
                    thread::sleep(Duration::from_millis(5));
                } else if play(&a, &b).is_err() {
                    a.lock().unwrap().buf.clear();
                    thread::sleep(Duration::from_millis(500));
                }
            }
        });
        Self { q, mute }
    }

    pub fn waiting(&self) -> usize {
        self.q.lock().unwrap().buf.len() / 48
    }

    pub fn feed(&self, m: &[u8]) {
        self.q.lock().unwrap().feed(m);
    }

    pub fn reset(&self) {
        *self.q.lock().unwrap() = Queue::new();
    }
}

unsafe fn play(q: &Mutex<Queue>, mute: &AtomicBool) -> Result<()> {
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
    while q.lock().unwrap().fed.elapsed() < Duration::from_secs(3) {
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
                        "som tocando: volume {:.6}, fila {} ms",
                        (sum / count as f64).sqrt(),
                        g.buf.len() / 48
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
            q.pull(&mut out, false);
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

    #[test]
    #[ignore]
    fn separa_programas() {
        let exe = std::env::var("TOM").unwrap();
        let start = |hz: &str| {
            std::process::Command::new(&exe)
                .args([hz, "7"])
                .spawn()
                .unwrap()
        };
        let (mut a, mut b) = (start("15000"), start("17000"));
        thread::sleep(Duration::from_secs(1));
        let listen = |t: Target| {
            let (stop, q) = (
                Arc::new(AtomicBool::new(false)),
                Arc::new(Mutex::new((Packer::default(), Queue::new(), vec![]))),
            );
            let c = q.clone();
            capture(
                t,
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
            let s = &g.2[g.2.len().saturating_sub(48000)..];
            println!(
                "{t:?}: 15 kHz {:.5}, 17 kHz {:.5}, {} amostras",
                tone(s, 15000.0),
                tone(s, 17000.0),
                g.2.len()
            );
            (tone(s, 15000.0), tone(s, 17000.0))
        };
        let (one, all, not) = (
            listen(Target::Only(a.id())),
            listen(Target::AllBut(std::process::id())),
            listen(Target::AllBut(a.id())),
        );
        let _ = (a.wait(), b.wait());
        let on = |x: f32| x > 0.0004;
        assert!(on(one.0) && !on(one.1), "só o jogo");
        assert!(not.1 > not.0 * 5.0, "todos menos um");
        // Os tons saem de processos filhos deste teste, então somem junto com ele.
        assert!(!on(all.0) && !on(all.1), "sem eco do próprio app");
    }
}
