use super::stage::Stage;
use super::{WM_FRAME, WM_WAKE};
use crate::media::capture::{Control, Glance};
use crate::media::decode::{Decoder, Picture};
use crate::media::gpu::{self, Converter, Shared};
use crate::net::protocol::sees;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use windows::core::{Interface, Result};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::IDXGISurface;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

const QUEUE: usize = 120;

pub(super) enum Job {
    Frame(u8, Vec<u8>, u32),
    Watch(u8),
}

pub(super) struct Screen {
    hwnd: Shared<HWND>,
    latest: Mutex<HashMap<u8, Shared<Picture>>>,
    mirror: Mutex<Option<Glance>>,
    queued: AtomicBool,
    pub(super) lost: AtomicBool,
    pub(super) control: Mutex<Option<Arc<Control>>>,
}

impl Screen {
    pub(super) fn new(hwnd: HWND) -> Arc<Self> {
        Arc::new(Self {
            hwnd: Shared(hwnd),
            latest: Default::default(),
            mirror: Default::default(),
            queued: Default::default(),
            lost: Default::default(),
            control: Default::default(),
        })
    }

    fn post(&self, msg: u32) {
        unsafe {
            let _ = PostMessageW(Some(self.hwnd.0), msg, WPARAM(0), LPARAM(0));
        }
    }

    pub(super) fn wake(&self) {
        self.post(WM_WAKE);
    }

    pub(super) fn take(&self) -> HashMap<u8, Shared<Picture>> {
        self.queued.store(false, Relaxed);
        std::mem::take(&mut *self.latest.lock().unwrap())
    }

    pub(super) fn reflect(&self, g: Glance) {
        *self.mirror.lock().unwrap() = Some(g);
        if !self.queued.swap(true, Relaxed) {
            self.post(WM_FRAME);
        }
    }

    pub(super) fn reflection(&self) -> Option<Glance> {
        self.mirror.lock().unwrap().take()
    }

    fn show(&self, stream: u8, p: Picture) {
        self.latest.lock().unwrap().insert(stream, Shared(p));
        if !self.queued.swap(true, Relaxed) {
            self.post(WM_FRAME);
        }
    }
}

pub(super) fn decoder(dev: &ID3D11Device, screen: Arc<Screen>) -> mpsc::SyncSender<Job> {
    let (tx, rx) = mpsc::sync_channel(QUEUE);
    let dev = Shared(dev.clone());
    thread::spawn(move || unsafe {
        let dev = dev;
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        let mut decoders: HashMap<u8, Decoder> = HashMap::new();
        let mut watching = crate::net::NOBODY;
        for job in rx {
            match job {
                Job::Watch(w) => {
                    watching = w;
                    decoders.retain(|id, _| sees(w, *id));
                    screen.latest.lock().unwrap().retain(|id, _| sees(w, *id));
                }
                Job::Frame(id, data, ts) if sees(watching, id) => {
                    let d = match decoders.remove(&id) {
                        Some(d) => Ok(d),
                        None => Decoder::new(&dev.0),
                    };
                    let done = d.and_then(|mut d| d.feed(&data, ts).map(|p| (d, p)));
                    match done {
                        Ok((d, p)) => {
                            decoders.insert(id, d);
                            if let Some(p) = p {
                                screen.show(id, p);
                            }
                        }
                        Err(_) => screen.lost.store(true, Relaxed),
                    }
                }
                Job::Frame(..) => {}
            }
        }
    });
    tx
}

pub(super) struct Video {
    pub(super) size: (u32, u32),
    pub(super) bmp: ID2D1Bitmap1,
    conv: Converter,
    out: ID3D11VideoProcessorOutputView,
}

impl Video {
    pub(super) unsafe fn new(s: &Stage, size: (u32, u32)) -> Result<Self> {
        let tex = gpu::texture(
            &s.dev,
            size.0,
            size.1,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
        )?;
        let bmp = s
            .canvas
            .ctx
            .CreateBitmapFromDxgiSurface(&tex.cast::<IDXGISurface>()?, None)?;
        let conv = Converter::new(&s.dev, &s.ctx, size, size, false)?;
        let out = conv.output(&tex)?;
        Ok(Self {
            size,
            bmp,
            conv,
            out,
        })
    }

    pub(super) unsafe fn update(&self, p: &Picture) -> Result<()> {
        let r = RECT {
            right: p.size.0 as _,
            bottom: p.size.1 as _,
            ..Default::default()
        };
        self.conv
            .blit(&self.conv.input(&p.tex, p.slice)?, &self.out, r, r)
    }
}
