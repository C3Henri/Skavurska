use crate::media::gpu::{self, Converter, Shared};
use crate::media::hdr;
use crate::media::source::{self, Source};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::{Interface, Result, PCWSTR};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

pub struct Packet {
    pub data: Vec<u8>,
    pub key: bool,
    pub ts: u32,
}

pub struct Control {
    pub stop: AtomicBool,
    pub active: AtomicBool,
    pub key: AtomicBool,
    pub bitrate: AtomicU32,
    pub source: Mutex<Source>,
    pub gone: AtomicBool,
    pub deaf: AtomicBool,
    pub no_encoder: AtomicBool,
    pub size: Mutex<(u32, u32)>,
    pub pace: AtomicU32,
    pub mirror: AtomicU32,
    pub look: Mutex<Option<Look>>,
}

pub struct Glance {
    pub size: (u32, u32),
    pub px: Vec<u8>,
}
pub type Look = Arc<dyn Fn(Glance) + Send + Sync>;

impl Control {
    pub fn new(source: Source) -> Arc<Self> {
        Arc::new(Self {
            stop: AtomicBool::new(false),
            active: AtomicBool::new(false),
            key: AtomicBool::new(true),
            bitrate: AtomicU32::new(18_000_000),
            source: Mutex::new(source),
            gone: AtomicBool::new(false),
            deaf: AtomicBool::new(false),
            no_encoder: AtomicBool::new(false),
            size: Mutex::new((0, 0)),
            pace: AtomicU32::new(0),
            mirror: AtomicU32::new(0),
            look: Mutex::new(None),
        })
    }
}

type Sink = Arc<dyn Fn(Packet) + Send + Sync>;

pub unsafe fn outputs() -> Vec<(IDXGIAdapter1, IDXGIOutput1)> {
    let mut v = vec![];
    let Ok(f) = CreateDXGIFactory1::<IDXGIFactory1>() else {
        return v;
    };
    let mut a = 0;
    while let Ok(ad) = f.EnumAdapters1(a) {
        a += 1;
        let mut o = 0;
        while let Ok(out) = ad.EnumOutputs(o) {
            o += 1;
            if let Ok(out) = out.cast() {
                v.push((ad.clone(), out));
            }
        }
    }
    v
}

pub fn start(ctl: Arc<Control>, sink: Sink) -> thread::JoinHandle<()> {
    thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, MFSTARTUP_LITE);
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        // Alt+Tab em tela cheia, troca de resolução e UAC derrubam a captura:
        // nesses casos tudo é recriado e a transmissão continua.
        while !ctl.stop.load(Relaxed) && !ctl.gone.load(Relaxed) {
            if let Err(e) = session(&ctl, &sink) {
                if std::env::var_os("SKAVURSKA_LOG").is_some() {
                    eprintln!("captura: {e:?}");
                }
                if e.code() == MF_E_TOPO_CODEC_NOT_FOUND {
                    ctl.no_encoder.store(true, Relaxed);
                    break;
                }
                thread::sleep(Duration::from_millis(150));
            }
        }
    })
}

unsafe fn session(ctl: &Arc<Control>, sink: &Sink) -> Result<()> {
    let list = outputs();
    let source = *ctl.source.lock().unwrap();
    let index = match source {
        Source::Screen(i) => i as usize,
        Source::Window(w) => {
            if !IsWindow(Some(source::handle(w))).as_bool() {
                ctl.gone.store(true, Relaxed);
                return Ok(());
            }
            let m = MonitorFromWindow(source::handle(w), MONITOR_DEFAULTTONEAREST);
            list.iter()
                .position(|(_, o)| o.GetDesc().is_ok_and(|d| d.Monitor == m))
                .unwrap_or(0)
        }
    };
    let (adapter, output) = list
        .get(index)
        .or(list.first())
        .ok_or(DXGI_ERROR_NOT_FOUND)?;
    let (dev, ctx) = gpu::device(Some(&adapter.cast()?))?;
    let levels = hdr::levels(output);
    if let Source::Window(w) = source {
        let win = source::Window::open(source::handle(w), &dev, levels.is_some())?;
        let mut mode = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        let _ = EnumDisplaySettingsW(
            PCWSTR(output.GetDesc()?.DeviceName.as_ptr()),
            ENUM_CURRENT_SETTINGS,
            &mut mode,
        );
        let hz = if mode.dmDisplayFrequency > 1 {
            mode.dmDisplayFrequency
        } else {
            60
        };
        return stream(
            ctl,
            sink,
            source,
            adapter,
            &dev,
            &ctx,
            levels,
            win.size,
            hz,
            Grab::Window(win),
        );
    }
    let deep = levels.and_then(|_| {
        output
            .cast::<IDXGIOutput5>()
            .ok()?
            .DuplicateOutput1(&dev, 0, &[DXGI_FORMAT_R16G16B16A16_FLOAT])
            .ok()
    });
    let dup = match &deep {
        Some(d) => d.clone(),
        None => output.DuplicateOutput(&dev)?,
    };
    let mode = dup.GetDesc().ModeDesc;
    let hz = (mode.RefreshRate.Numerator as f64 / mode.RefreshRate.Denominator.max(1) as f64)
        .round() as u32;
    let levels = levels.filter(|_| deep.is_some());
    stream(
        ctl,
        sink,
        source,
        adapter,
        &dev,
        &ctx,
        levels,
        (mode.Width, mode.Height),
        hz,
        Grab::Screen(dup),
    )
}

enum Grab {
    Screen(IDXGIOutputDuplication),
    Window(source::Window),
}

#[allow(clippy::too_many_arguments)]
unsafe fn stream(
    ctl: &Arc<Control>,
    sink: &Sink,
    source: Source,
    adapter: &IDXGIAdapter1,
    dev: &ID3D11Device,
    ctx: &ID3D11DeviceContext,
    levels: Option<(f32, f32)>,
    (w, h): (u32, u32),
    hz: u32,
    grab: Grab,
) -> Result<()> {
    // Acima de 1080p o envio não cabe em internet residencial a 120 fps.
    let scale = (1080.0 / h.min(w) as f64).min(1.0);
    let (ew, eh) = (
        (((w as f64 * scale) as u32) & !1).max(160),
        (((h as f64 * scale) as u32) & !1).max(120),
    );
    let fps = hz.clamp(30, 360);
    *ctl.size.lock().unwrap() = (ew, eh);

    let frame = gpu::texture(
        dev,
        w,
        h,
        DXGI_FORMAT_B8G8R8A8_UNORM,
        D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
    )?;
    let desk = gpu::texture(
        dev,
        w,
        h,
        DXGI_FORMAT_B8G8R8A8_UNORM,
        D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
    )?;
    let tone = match levels {
        Some((white, peak)) => Some(hdr::Tone::new(dev, ctx, &desk, (w, h), white, peak)?),
        _ => None,
    };
    let keep = |r: &ID3D11Texture2D| -> Result<()> {
        match &tone {
            Some(t) => t.draw(r)?,
            None => ctx.CopyResource(&desk, r),
        }
        Ok(())
    };
    let mut cursor = Cursor::new(dev, &frame)?;
    let conv = Converter::new(dev, ctx, (w, h), (ew, eh), true)?;
    let from = conv.input(&frame, 0)?;
    let ring = (0..10)
        .map(|_| {
            let t = gpu::texture(dev, ew, eh, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET)?;
            let v = conv.output(&t)?;
            Ok((t, v))
        })
        .collect::<Result<Vec<_>>>()?;

    let mut mirror = Mirror::new(dev, ctx, &frame, (w, h))?;
    let mut rate = ctl.bitrate.load(Relaxed);
    let enc = Encoder::new(dev, adapter, (ew, eh), fps, rate, sink.clone())?;
    let (src, dst) = (rect(w, h), rect(ew, eh));
    let (mut slot, mut have, mut dirty) = (0usize, false, false);
    let tick = Duration::from_secs_f64(1.5 / fps as f64);
    let mut last = Instant::now();
    let (mut pace, mut count, mut since) = (fps as f64, 0u32, Instant::now());
    let mut last_key = Instant::now() - Duration::from_secs(1);
    ctl.key.store(true, Relaxed);

    while !ctl.stop.load(Relaxed) && *ctl.source.lock().unwrap() == source {
        // Sem ninguém assistindo, só o espelho trabalha, e devagar.
        let sending = ctl.active.load(Relaxed);
        if !sending {
            thread::sleep(Duration::from_millis(15));
            if ctl.mirror.load(Relaxed) == 0 {
                continue;
            }
        }
        if enc.dead.load(Relaxed) {
            return Err(MF_E_SHUTDOWN.into());
        }
        if sending && !enc.wait_ready(Duration::from_millis(100)) {
            continue;
        }
        let mut image = false;
        match &grab {
            Grab::Screen(dup) => {
                let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
                let mut res = None;
                match dup.AcquireNextFrame(8, &mut info, &mut res) {
                    Ok(()) => {
                        if info.LastPresentTime != 0 || !have {
                            if let Some(r) = &res {
                                keep(&r.cast()?)?;
                                have = true;
                            }
                        }
                        cursor.update(dup, &info);
                        dup.ReleaseFrame()?;
                        image = info.LastPresentTime != 0;
                        dirty |= image || info.LastMouseUpdateTime != 0;
                    }
                    Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {}
                    Err(e) => return Err(e),
                }
            }
            Grab::Window(win) => {
                if win.gone() {
                    ctl.gone.store(true, Relaxed);
                    return Ok(());
                }
                if let Some((_frame, tex, size)) = win.next(Duration::from_millis(8))? {
                    if size != (w, h) {
                        // Mudou de tamanho: recomeça quando a pessoa parar de arrastar.
                        thread::sleep(Duration::from_millis(200));
                        return Ok(());
                    }
                    keep(&tex)?;
                    (have, image, dirty) = (true, true, true);
                }
            }
        }
        let want_key = ctl.key.load(Relaxed) && last_key.elapsed() > Duration::from_millis(700);
        // Só o mouse mexeu: espera a imagem, para não intercalar quadros extras.
        let fresh = image || (dirty && last.elapsed() >= tick);
        if !have || !(fresh || want_key || last.elapsed() > Duration::from_millis(100)) {
            continue;
        }
        let ts = gpu::now_us();
        ctx.CopyResource(&frame, &desk);
        cursor.draw();
        mirror.step(ctl)?;
        if !sending {
            (last, dirty) = (Instant::now(), false);
            continue;
        }
        let (tex, view) = &ring[slot];
        slot = (slot + 1) % ring.len();
        conv.blit(&from, view, src, dst)?;

        count += 1;
        if since.elapsed() > Duration::from_millis(250) {
            let now = count as f64 / since.elapsed().as_secs_f64();
            ctl.pace.store(now.round() as u32, Relaxed);
            pace = if now > pace { now } else { (pace + now) / 2.0 };
            (count, since) = (0, Instant::now());
        }
        let target = budget(ctl.bitrate.load(Relaxed), fps, pace);
        if target.abs_diff(rate) > rate / 25 {
            rate = target;
            enc.set(&CODECAPI_AVEncCommonBufferSize, (rate / 10).into());
            enc.set(&CODECAPI_AVEncCommonMeanBitRate, rate.into());
        }
        if want_key {
            ctl.key.store(false, Relaxed);
            last_key = Instant::now();
            enc.set(&CODECAPI_AVEncVideoForceKeyFrame, 1u32.into());
        }
        enc.submit(tex, ts, fps)?;
        last = Instant::now();
        dirty = false;
    }
    Ok(())
}

// Cópia pequena para quem transmite ver o que está no ar. Lê da placa sem
// esperar por ela: se ainda não ficou pronta, busca na próxima volta.
struct Mirror {
    ctx: ID3D11DeviceContext,
    conv: Converter,
    from: ID3D11VideoProcessorInputView,
    small: ID3D11Texture2D,
    to: ID3D11VideoProcessorOutputView,
    read: ID3D11Texture2D,
    rects: (RECT, RECT),
    pending: bool,
    last: Instant,
}

impl Mirror {
    unsafe fn new(
        dev: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
        frame: &ID3D11Texture2D,
        (w, h): (u32, u32),
    ) -> Result<Self> {
        let k = (960.0 / w.max(h) as f32).min(1.0);
        let fit = |x: u32| ((x as f32 * k) as u32).max(16) & !1;
        let (sw, sh) = (fit(w), fit(h));
        let small = gpu::texture(
            dev,
            sw,
            sh,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
        )?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        small.GetDesc(&mut desc);
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut read = None;
        dev.CreateTexture2D(&desc, None, Some(&mut read))?;
        let conv = Converter::new(dev, ctx, (w, h), (sw, sh), false)?;
        Ok(Self {
            ctx: ctx.clone(),
            from: conv.input(frame, 0)?,
            to: conv.output(&small)?,
            conv,
            small,
            read: read.unwrap(),
            rects: (rect(w, h), rect(sw, sh)),
            pending: false,
            last: Instant::now() - Duration::from_secs(1),
        })
    }

    unsafe fn step(&mut self, ctl: &Control) -> Result<()> {
        if self.pending {
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            let wait = D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32;
            if self
                .ctx
                .Map(&self.read, 0, D3D11_MAP_READ, wait, Some(&mut m))
                .is_err()
            {
                return Ok(());
            }
            let (w, h) = (self.rects.1.right as usize, self.rects.1.bottom as usize);
            let mut px = Vec::with_capacity(w * h * 4);
            for y in 0..h {
                let row = (m.pData as *const u8).add(y * m.RowPitch as usize);
                px.extend_from_slice(std::slice::from_raw_parts(row, w * 4));
            }
            self.ctx.Unmap(&self.read, 0);
            self.pending = false;
            if let Some(look) = &*ctl.look.lock().unwrap() {
                look(Glance {
                    size: (w as u32, h as u32),
                    px,
                })
            }
        }
        let fps = ctl.mirror.load(Relaxed);
        if fps == 0 || self.last.elapsed().as_secs_f32() < 0.9 / fps as f32 {
            return Ok(());
        }
        self.last = Instant::now();
        self.conv
            .blit(&self.from, &self.to, self.rects.0, self.rects.1)?;
        self.ctx.CopyResource(&self.read, &self.small);
        self.pending = true;
        Ok(())
    }
}

// O codificador reparte a taxa pelos quadros que espera receber (os do monitor).
// Se o jogo entrega menos, sobraria banda e faltaria imagem: pede mais.
fn budget(target: u32, fps: u32, pace: f64) -> u32 {
    (target as f64 * (fps as f64 / pace.max(1.0)).clamp(1.0, 2.5)) as u32
}

fn rect(w: u32, h: u32) -> RECT {
    RECT {
        left: 0,
        top: 0,
        right: w as i32,
        bottom: h as i32,
    }
}

struct Encoder {
    mft: IMFTransform,
    api: ICodecAPI,
    credits: Arc<(Mutex<u32>, Condvar)>,
    dead: Arc<AtomicBool>,
    clock: std::cell::Cell<i64>,
    reader: Option<thread::JoinHandle<()>>,
}

impl Encoder {
    unsafe fn new(
        dev: &ID3D11Device,
        adapter: &IDXGIAdapter1,
        size: (u32, u32),
        fps: u32,
        bitrate: u32,
        sink: Sink,
    ) -> Result<Self> {
        let mft = find_encoder(adapter)?;
        let attrs = mft.GetAttributes()?;
        attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
        let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
        let mgr = gpu::manager(dev)?;
        mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, mgr.as_raw() as usize)?;

        let api: ICodecAPI = mft.cast()?;
        let set = |k, v: VARIANT| {
            let _ = api.SetValue(k, &v);
        };
        set(
            &CODECAPI_AVEncCommonRateControlMode,
            (eAVEncCommonRateControlMode_CBR.0 as u32).into(),
        );
        set(&CODECAPI_AVEncCommonMeanBitRate, bitrate.into());
        set(&CODECAPI_AVLowLatencyMode, true.into());
        set(&CODECAPI_AVEncMPVDefaultBPictureCount, 0u32.into());
        set(&CODECAPI_AVEncMPVGOPSize, 100_000u32.into());
        // Sem folga grande, uma cena difícil não vira rajada que entope a rede.
        set(&CODECAPI_AVEncCommonBufferSize, (bitrate / 10).into());
        #[cfg(test)]
        tests::TUNE.with_borrow(|t| {
            t.iter().for_each(|(k, v)| {
                if api.SetValue(k, &(*v).into()).is_err() {
                    println!("   recusou {k:?}={v}");
                }
            })
        });

        let pack = |a: u32, b: u32| ((a as u64) << 32) | b as u64;
        let kind = |sub| -> Result<IMFMediaType> {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, sub)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, pack(size.0, size.1))?;
            t.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
            t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
            t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
            t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
            Ok(t)
        };
        let out = kind(&MFVideoFormat_H264)?;
        out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
        out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
        mft.SetOutputType(0, &out, 0)?;
        mft.SetInputType(0, &kind(&MFVideoFormat_NV12)?, 0)?;

        let credits = Arc::new((Mutex::new(0u32), Condvar::new()));
        let dead = Arc::new(AtomicBool::new(false));
        let reader = {
            let (m, credits, dead) = (Shared(mft.clone()), credits.clone(), dead.clone());
            thread::spawn(move || {
                let m = m;
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
                let _ = read_loop(&m.0, &credits, &sink);
                dead.store(true, Relaxed);
                credits.1.notify_all();
            })
        };
        let enc = Self {
            mft,
            api,
            credits,
            dead,
            clock: 0.into(),
            reader: Some(reader),
        };
        enc.mft
            .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        enc.mft
            .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        Ok(enc)
    }

    unsafe fn set(&self, key: &windows::core::GUID, v: VARIANT) {
        let _ = self.api.SetValue(key, &v);
    }

    fn wait_ready(&self, t: Duration) -> bool {
        let g = self.credits.0.lock().unwrap();
        let (g, _) = self
            .credits
            .1
            .wait_timeout_while(g, t, |n| *n == 0 && !self.dead.load(Relaxed))
            .unwrap();
        *g > 0
    }

    unsafe fn submit(&self, tex: &ID3D11Texture2D, ts: u32, fps: u32) -> Result<()> {
        let buf = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, tex, 0, false)?;
        buf.SetCurrentLength(buf.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
        let s = MFCreateSample()?;
        s.AddBuffer(&buf)?;
        // O tempo da amostra carrega o instante da captura, para medir atraso.
        let mut t = self.clock.get();
        let prev = (t / 10) as u32;
        t += (ts.wrapping_sub(prev) as i64).max(1) * 10;
        self.clock.set(t);
        s.SetSampleTime(t)?;
        s.SetSampleDuration(10_000_000 / fps as i64)?;
        *self.credits.0.lock().unwrap() -= 1;
        self.mft.ProcessInput(0, &s, 0)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            if let Ok(s) = self.mft.cast::<IMFShutdown>() {
                let _ = s.Shutdown();
            }
        }
        if let Some(r) = self.reader.take() {
            let _ = r.join();
        }
    }
}

unsafe fn find_encoder(adapter: &IDXGIAdapter1) -> Result<IMFTransform> {
    let info = |g| MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: g,
    };
    let (i, o) = (info(MFVideoFormat_NV12), info(MFVideoFormat_H264));
    let flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER;
    let mut attrs = None;
    MFCreateAttributes(&mut attrs, 1)?;
    let attrs: IMFAttributes = attrs.unwrap();
    let luid = adapter.GetDesc1()?.AdapterLuid;
    attrs.SetBlob(
        &MFT_ENUM_ADAPTER_LUID,
        std::slice::from_raw_parts(&luid as *const _ as *const u8, 8),
    )?;
    let (mut list, mut n) = (std::ptr::null_mut(), 0);
    MFTEnum2(
        MFT_CATEGORY_VIDEO_ENCODER,
        flags,
        Some(&i),
        Some(&o),
        &attrs,
        &mut list,
        &mut n,
    )?;
    let mut found = None;
    for k in 0..n as usize {
        let a: Option<IMFActivate> = std::ptr::read(list.add(k));
        if found.is_none() {
            found = a.and_then(|a| a.ActivateObject::<IMFTransform>().ok());
        }
    }
    CoTaskMemFree(Some(list as _));
    found.ok_or(MF_E_TOPO_CODEC_NOT_FOUND.into())
}

unsafe fn read_loop(
    mft: &IMFTransform,
    credits: &(Mutex<u32>, Condvar),
    sink: &Sink,
) -> Result<()> {
    let events: IMFMediaEventGenerator = mft.cast()?;
    loop {
        let e = events.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0))?;
        let kind = e.GetType()?;
        if kind == METransformNeedInput.0 as u32 {
            *credits.0.lock().unwrap() += 1;
            credits.1.notify_one();
        } else if kind == METransformHaveOutput.0 as u32 {
            let mut out = [MFT_OUTPUT_DATA_BUFFER::default()];
            let mut status = 0;
            let r = mft.ProcessOutput(0, &mut out, &mut status);
            let sample = std::mem::ManuallyDrop::take(&mut out[0].pSample);
            drop(std::mem::ManuallyDrop::take(&mut out[0].pEvents));
            if let Err(e) = r {
                if e.code() == MF_E_TRANSFORM_STREAM_CHANGE {
                    mft.SetOutputType(0, &mft.GetOutputAvailableType(0, 0)?, 0)?;
                    continue;
                }
                return Err(e);
            }
            let Some(s) = sample else { continue };
            let ts = (s.GetSampleTime()? / 10) as u32;
            let buf = s.ConvertToContiguousBuffer()?;
            let (mut p, mut len) = (std::ptr::null_mut(), 0);
            buf.Lock(&mut p, None, Some(&mut len))?;
            let mut data = std::slice::from_raw_parts(p, len as usize).to_vec();
            buf.Unlock()?;
            let (key, sps) = scan(&data);
            if key && !sps {
                // Sem SPS/PPS no quadro-chave, quem entra depois não decodifica.
                let t = mft.GetOutputCurrentType(0)?;
                if let Ok(n) = t.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) {
                    let mut head = vec![0; n as usize];
                    t.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut head, None)?;
                    head.extend_from_slice(&data);
                    data = head;
                }
            }
            sink(Packet { data, key, ts });
        }
    }
}

fn scan(d: &[u8]) -> (bool, bool) {
    let (mut sps, mut i) = (false, 0);
    while i + 3 < d.len() {
        if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1 {
            match d[i + 3] & 31 {
                7 => sps = true,
                5 => return (true, sps),
                1 => return (false, sps),
                _ => {}
            }
            i += 3;
        }
        i += 1;
    }
    (false, sps)
}

struct Cursor {
    d2d: ID2D1DeviceContext,
    image: Option<ID2D1Bitmap1>,
    pos: (i32, i32),
    visible: bool,
}

impl Cursor {
    unsafe fn new(dev: &ID3D11Device, target: &ID3D11Texture2D) -> Result<Self> {
        let f: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let d2d = f
            .CreateDevice(&dev.cast::<IDXGIDevice>()?)?
            .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
        let bmp = d2d.CreateBitmapFromDxgiSurface(&target.cast::<IDXGISurface>()?, None)?;
        d2d.SetTarget(&bmp);
        d2d.SetDpi(96.0, 96.0);
        Ok(Self {
            d2d,
            image: None,
            pos: (0, 0),
            visible: false,
        })
    }

    unsafe fn update(&mut self, dup: &IDXGIOutputDuplication, info: &DXGI_OUTDUPL_FRAME_INFO) {
        if info.LastMouseUpdateTime != 0 {
            self.visible = info.PointerPosition.Visible.as_bool();
            self.pos = (
                info.PointerPosition.Position.x,
                info.PointerPosition.Position.y,
            );
        }
        if info.PointerShapeBufferSize == 0 {
            return;
        }
        let mut buf = vec![0u8; info.PointerShapeBufferSize as usize];
        let mut shape = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
        let mut need = 0;
        if dup
            .GetFramePointerShape(
                buf.len() as u32,
                buf.as_mut_ptr() as _,
                &mut need,
                &mut shape,
            )
            .is_err()
        {
            return;
        }
        let (w, pitch) = (shape.Width as usize, shape.Pitch as usize);
        let mono = shape.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32;
        let h = shape.Height as usize / if mono { 2 } else { 1 };
        let mut px = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let c: [u8; 4] = if mono {
                    let bit = |row: usize| buf[row * pitch + x / 8] >> (7 - x % 8) & 1;
                    match (bit(y), bit(y + h)) {
                        (0, 0) => [0, 0, 0, 255],
                        (0, _) => [255; 4],
                        (_, 0) => [0; 4],
                        _ => [0, 0, 0, 255],
                    }
                } else {
                    let o = y * pitch + x * 4;
                    let c = [buf[o], buf[o + 1], buf[o + 2], buf[o + 3]];
                    if shape.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32 {
                        match (c[3], c[0] | c[1] | c[2]) {
                            (0, _) => [c[0], c[1], c[2], 255],
                            (_, 0) => [0; 4],
                            _ => [0, 0, 0, 255],
                        }
                    } else {
                        let a = |v: u8| (v as u32 * c[3] as u32 / 255) as u8;
                        [a(c[0]), a(c[1]), a(c[2]), c[3]]
                    }
                };
                px[(y * w + x) * 4..][..4].copy_from_slice(&c);
            }
        }
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        let size = D2D_SIZE_U {
            width: w as u32,
            height: h as u32,
        };
        self.image = self
            .d2d
            .CreateBitmap(size, Some(px.as_ptr() as _), w as u32 * 4, &props)
            .ok();
    }

    unsafe fn draw(&self) {
        let (true, Some(img)) = (self.visible, &self.image) else {
            return;
        };
        let s = img.GetPixelSize();
        let x = self.pos.0 as f32;
        let y = self.pos.1 as f32;
        let r = D2D_RECT_F {
            left: x,
            top: y,
            right: x + s.width as f32,
            bottom: y + s.height as f32,
        };
        self.d2d.BeginDraw();
        self.d2d.DrawBitmap(
            img,
            Some(&r),
            1.0,
            D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
            None,
            None,
        );
        let _ = self.d2d.EndDraw(None, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe fn taxa(fps: u32, real: u32, rate: u32, asked: u32) -> f64 {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, MFSTARTUP_LITE);
        let (ad, _) = outputs().into_iter().next().unwrap();
        let (dev, ctx) = gpu::device(Some(&ad.cast().unwrap())).unwrap();
        let (w, h) = (1920u32, 1080u32);
        // Ruído que salta a cada quadro: sempre falta banda, então a taxa é que manda.
        let mut seed = 9u32;
        let noise: Vec<u8> = (0..(w as usize + 512) * h as usize * 3 / 2)
            .map(|i| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                if i < (w as usize + 512) * h as usize {
                    30 + (seed >> 26) as u8
                } else {
                    128
                }
            })
            .collect();
        let bytes = Arc::new(Mutex::new(0usize));
        let b = bytes.clone();
        let enc = Encoder::new(
            &dev,
            &ad,
            (w, h),
            fps,
            rate,
            Arc::new(move |p| *b.lock().unwrap() += p.data.len()),
        )
        .unwrap();
        enc.set(&CODECAPI_AVEncCommonMeanBitRate, asked.into());
        let ring: Vec<_> = (0..10)
            .map(|_| gpu::texture(&dev, w, h, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET).unwrap())
            .collect();
        let (t0, secs) = (Instant::now(), 5);
        let mut mark = 0;
        for n in 0..real * secs {
            if n == real {
                mark = *bytes.lock().unwrap();
            }
            while !enc.wait_ready(Duration::from_millis(100)) {}
            let t = &ring[n as usize % 10];
            ctx.UpdateSubresource(
                t,
                0,
                None,
                noise.as_ptr().add((n as usize * 7919 % 512) & !1) as _,
                w + 512,
                0,
            );
            enc.submit(t, gpu::now_us(), fps).unwrap();
            let due = Duration::from_secs_f64((n + 1) as f64 / real as f64);
            thread::sleep(due.saturating_sub(t0.elapsed()));
        }
        thread::sleep(Duration::from_millis(100));
        let total = *bytes.lock().unwrap() - mark;
        total as f64 * 8.0 / (secs - 1) as f64 / 1e6
    }

    thread_local! {
        pub static TUNE: std::cell::RefCell<Vec<(windows::core::GUID, u32)>> = const { std::cell::RefCell::new(vec![]) };
    }

    const W: usize = 1920;
    const H: usize = 1080;

    struct Scene(Vec<u8>, Vec<i8>);
    impl Scene {
        fn new() -> Self {
            let (bw, bh) = (W + 1200, H + 400);
            let hash = |x: usize, y: usize, s: usize| {
                let mut h = (x as u32)
                    .wrapping_mul(374761393)
                    .wrapping_add((y as u32).wrapping_mul(668265263))
                    .wrapping_add((s as u32).wrapping_mul(1013904223));
                h = (h ^ h >> 13).wrapping_mul(1274126177);
                (h ^ h >> 16) as u8 as f32 / 255.0
            };
            let mut img = vec![0f32; bw * bh];
            for (k, cell) in [96usize, 37, 13, 5, 2].into_iter().enumerate() {
                let gain = [60.0, 34.0, 22.0, 14.0, 8.0][k];
                for y in 0..bh {
                    for x in 0..bw {
                        let (cx, cy, fx, fy) = (
                            x / cell,
                            y / cell,
                            (x % cell) as f32 / cell as f32,
                            (y % cell) as f32 / cell as f32,
                        );
                        let a = hash(cx, cy, k) * (1.0 - fx) + hash(cx + 1, cy, k) * fx;
                        let b = hash(cx, cy + 1, k) * (1.0 - fx) + hash(cx + 1, cy + 1, k) * fx;
                        img[y * bw + x] += (a * (1.0 - fy) + b * fy) * gain;
                    }
                }
            }
            let grain = (0..1 << 16)
                .map(|i| (hash(i, 7, 9) * 3.0) as i8 - 1)
                .collect();
            Self(
                img.iter()
                    .map(|v| (16.0 + (v - 25.0).max(0.0) * 1.1).min(235.0) as u8)
                    .collect(),
                grain,
            )
        }
        fn frame(&self, n: usize) -> Vec<u8> {
            let bw = W + 1200;
            let mut out = vec![128u8; W * H * 3 / 2];
            let (dx, dy) = (n * 13 % 1100, n * 5 % 390);
            for y in 0..H {
                let row = &self.0[(y + dy) * bw + dx..][..W];
                out[y * W..][..W].copy_from_slice(row);
            }
            for y in 300..900 {
                let row = &self.0[(y - 250) * bw + 40..][..420];
                out[y * W + 700 + n * 3 % 300..][..420].copy_from_slice(row);
            }
            let g = n * 7919;
            for (i, p) in out[..W * H].iter_mut().enumerate() {
                *p =
                    p.saturating_add_signed(self.1[(i.wrapping_mul(31) + i / W * 17 + g) & 0xffff]);
            }
            out
        }
    }

    unsafe fn luma(
        dev: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
        p: &crate::media::decode::Picture,
    ) -> Vec<u8> {
        let mut d = D3D11_TEXTURE2D_DESC::default();
        p.tex.GetDesc(&mut d);
        (
            d.Usage,
            d.BindFlags,
            d.CPUAccessFlags,
            d.MiscFlags,
            d.ArraySize,
        ) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32, 0, 1);
        let mut s = None;
        dev.CreateTexture2D(&d, None, Some(&mut s)).unwrap();
        let s = s.unwrap();
        ctx.CopySubresourceRegion(&s, 0, 0, 0, 0, &p.tex, p.slice, None);
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        ctx.Map(&s, 0, D3D11_MAP_READ, 0, Some(&mut m)).unwrap();
        let v = (0..H)
            .flat_map(|y| {
                std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), W)
                    .to_vec()
            })
            .collect();
        ctx.Unmap(&s, 0);
        v
    }

    unsafe fn nota(scene: &[Vec<u8>], fps: u32, rate: u32) -> Option<(f64, f64, f64, f64)> {
        let (ad, _) = outputs().into_iter().next().unwrap();
        let (dev, ctx) = gpu::device(Some(&ad.cast().unwrap())).unwrap();
        let got = Arc::new(Mutex::new(vec![]));
        let g = got.clone();
        let step = 1_000_000 / fps;
        let enc = Encoder::new(
            &dev,
            &ad,
            (W as u32, H as u32),
            fps,
            rate,
            Arc::new(move |p| g.lock().unwrap().push(p)),
        )
        .ok()?;
        let ring: Vec<_> = (0..10)
            .map(|_| {
                gpu::texture(
                    &dev,
                    W as u32,
                    H as u32,
                    DXGI_FORMAT_NV12,
                    D3D11_BIND_RENDER_TARGET,
                )
                .unwrap()
            })
            .collect();
        let mut spent = Duration::ZERO;
        for (n, f) in scene.iter().enumerate() {
            ctx.UpdateSubresource(&ring[n % 10], 0, None, f.as_ptr() as _, W as u32, 0);
            let t = Instant::now();
            while !enc.wait_ready(Duration::from_millis(100)) {}
            enc.submit(&ring[n % 10], 1000 + n as u32 * step, fps)
                .unwrap();
            while got.lock().unwrap().len() <= n && t.elapsed() < Duration::from_millis(200) {
                thread::yield_now();
            }
            spent += t.elapsed();
        }
        let got = got.lock().unwrap();
        let bytes: usize = got.iter().skip(60).map(|p| p.data.len()).sum();
        let mbps = bytes as f64 * 8.0 * fps as f64 / (got.len() - 60) as f64 / 1e6;
        let mut dec = crate::media::decode::Decoder::new(&dev).unwrap();
        let mut notes = vec![];
        for p in got.iter() {
            if let Some(pic) = dec.feed(&p.data, p.ts).unwrap() {
                let n = ((pic.ts + step / 2 - 1000) / step) as usize;
                if n >= 60 && n.is_multiple_of(4) {
                    let y = luma(&dev, &ctx, &pic);
                    let e: u64 = y
                        .iter()
                        .zip(&scene[n])
                        .map(|(a, b)| (*a as i64 - *b as i64).pow(2) as u64)
                        .sum();
                    notes.push(10.0 * (255.0 * 255.0 / (e as f64 / y.len() as f64)).log10());
                }
            }
        }
        let mean = notes.iter().sum::<f64>() / notes.len().max(1) as f64;
        Some((
            mean,
            notes.iter().copied().fold(99.0, f64::min),
            mbps,
            spent.as_secs_f64() * 1000.0 / scene.len() as f64,
        ))
    }

    #[test]
    #[ignore]
    fn qualidade() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let _ = MFStartup(MF_VERSION, MFSTARTUP_LITE);
            let s = Scene::new();
            let clip: Vec<_> = (0..200).map(|n| s.frame(n)).collect();
            for r in [12, 25, 40, 60, 80] {
                println!("{r} Mbps: {:.2?}", nota(&clip, 120, r * 1_000_000));
            }
        }
    }

    #[test]
    #[ignore]
    fn taxa_real() {
        for (fps, real, want) in [(170, 85, 12), (85, 85, 20), (170, 85, 20)] {
            let want = want * 1_000_000;
            let got = unsafe { taxa(fps, real, want, budget(want, fps, real as f64)) };
            println!(
                "monitor {fps} Hz, jogo a {real} fps, meta {} Mbps -> {got:.1} Mbps",
                want / 1_000_000
            );
            assert!((got * 1e6 / want as f64 - 1.0).abs() < 0.2);
        }
    }

    #[test]
    #[ignore]
    fn mede() {
        let want = std::env::var("PRIO")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(4);
        let level = gpu::prioritize(want);
        // JANELA=título mede só aquela janela, e confere o aviso ao fechar.
        let title = std::env::var("JANELA").ok();
        let pick = title.as_ref().map(|t| {
            unsafe { source::list() }
                .into_iter()
                .find(|i| i.name == *t)
                .expect("janela")
                .source
        });
        let ctl = Control::new(pick.unwrap_or(Source::Screen(0)));
        ctl.active.store(true, Relaxed);
        let stats = Arc::new(Mutex::new((0u32, 0u64, 0usize)));
        let s = stats.clone();
        let t = start(
            ctl.clone(),
            Arc::new(move |p| {
                let mut s = s.lock().unwrap();
                s.0 += 1;
                s.1 += gpu::now_us().wrapping_sub(p.ts) as u64;
                s.2 += p.data.len();
            }),
        );
        thread::sleep(Duration::from_secs(1));
        *stats.lock().unwrap() = (0, 0, 0);
        thread::sleep(Duration::from_secs(5));
        let (n, us, bytes) = *stats.lock().unwrap();
        if title.is_some() {
            thread::sleep(Duration::from_secs(4));
            assert!(ctl.gone.load(Relaxed), "não percebeu a janela fechar");
            println!("percebeu a janela fechar");
        }
        ctl.stop.store(true, Relaxed);
        t.join().unwrap();
        println!(
            "prioridade {level}: {} fps, {} us por quadro, {:.1} Mbps",
            n / 5,
            us / n.max(1) as u64,
            bytes as f64 * 8.0 / 5e6
        );
    }
}
