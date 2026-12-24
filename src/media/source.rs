use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use windows::core::{factory, Interface, Result, BOOL};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::*;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Source {
    Screen(u32),
    Window(isize),
}

pub unsafe fn refuses(w: HWND) -> bool {
    let mut a = 0;
    GetWindowDisplayAffinity(w, &mut a).is_ok() && a != WDA_NONE.0
}

#[derive(Clone)]
pub struct Item {
    pub source: Source,
    pub name: String,
}

pub fn handle(w: isize) -> HWND {
    HWND(w as _)
}

pub unsafe fn list() -> Vec<Item> {
    let screens = crate::media::capture::outputs().len() as u32;
    let mut v: Vec<_> = (0..screens)
        .map(|i| Item {
            source: Source::Screen(i),
            name: if screens > 1 {
                format!("Tela {}", i + 1)
            } else {
                "Tela inteira".into()
            },
        })
        .collect();
    let _ = EnumWindows(Some(each), LPARAM(&mut v as *mut _ as isize));
    v
}

unsafe extern "system" fn each(w: HWND, v: LPARAM) -> BOOL {
    let v = &mut *(v.0 as *mut Vec<Item>);
    let mut hidden = 0u32;
    let _ = DwmGetWindowAttribute(w, DWMWA_CLOAKED, &mut hidden as *mut _ as _, 4);
    let style = GetWindowLongPtrW(w, GWL_EXSTYLE) as u32;
    let tool = style & WS_EX_TOOLWINDOW.0 != 0 && style & WS_EX_APPWINDOW.0 == 0;
    let mut r = RECT::default();
    let _ = GetWindowRect(w, &mut r);
    let small = r.right - r.left < 200 || r.bottom - r.top < 150;
    let owned = GetWindow(w, GW_OWNER).is_ok_and(|o| !o.is_invalid());
    if !IsWindowVisible(w).as_bool()
        || IsIconic(w).as_bool()
        || hidden != 0
        || tool
        || small
        || owned
        || owner(w) == std::process::id()
    {
        return true.into();
    }
    let mut b = [0u16; 256];
    let n = GetWindowTextW(w, &mut b) as usize;
    let name = String::from_utf16_lossy(&b[..n]).trim().to_string();
    let mut c = [0u16; 64];
    let k = GetClassNameW(w, &mut c) as usize;
    if !name.is_empty() && String::from_utf16_lossy(&c[..k]) != "Progman" {
        v.push(Item {
            source: Source::Window(w.0 as isize),
            name,
        });
    }
    true.into()
}

pub unsafe fn owner(w: HWND) -> u32 {
    let mut pid = 0;
    GetWindowThreadProcessId(w, Some(&mut pid));
    let mut c = [0u16; 64];
    let k = GetClassNameW(w, &mut c) as usize;
    if String::from_utf16_lossy(&c[..k]) == "ApplicationFrameWindow" {
        unsafe extern "system" fn child(w: HWND, p: LPARAM) -> BOOL {
            let p = &mut *(p.0 as *mut (u32, u32));
            let mut pid = 0;
            GetWindowThreadProcessId(w, Some(&mut pid));
            if pid != p.0 {
                p.1 = pid;
            }
            (pid == p.0).into()
        }
        let mut p = (pid, 0u32);
        let _ = EnumChildWindows(Some(w), Some(child), LPARAM(&mut p as *mut _ as isize));
        if p.1 != 0 {
            return p.1;
        }
    }
    pid
}

pub type Grabbed = (Direct3D11CaptureFrame, ID3D11Texture2D, (u32, u32));

pub struct Window {
    _item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    ready: Arc<(Mutex<bool>, Condvar)>,
    window: isize,
    pub size: (u32, u32),
}

impl Window {
    pub unsafe fn open(w: HWND, dev: &ID3D11Device, deep: bool) -> Result<Self> {
        let item: GraphicsCaptureItem =
            factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?.CreateForWindow(w)?;
        let size = item.Size()?;
        let d3d: IDirect3DDevice =
            CreateDirect3D11DeviceFromDXGIDevice(&dev.cast::<IDXGIDevice>()?)?.cast()?;
        let format = if deep {
            DirectXPixelFormat::R16G16B16A16Float
        } else {
            DirectXPixelFormat::B8G8R8A8UIntNormalized
        };
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &d3d,
            format,
            3,
            SizeInt32 {
                Width: size.Width.max(1),
                Height: size.Height.max(1),
            },
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        let ready = Arc::new((Mutex::new(false), Condvar::new()));
        let r = ready.clone();
        pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
            *r.0.lock().unwrap() = true;
            r.1.notify_one();
            Ok(())
        }))?;
        // Sem a moldura amarela e sem o limite de 60 por segundo, onde o Windows deixa.
        let _ = session.SetIsBorderRequired(false);
        let _ = session.SetMinUpdateInterval(TimeSpan { duration: 10_000 });
        session.StartCapture()?;
        Ok(Self {
            _item: item,
            pool,
            session,
            ready,
            window: w.0 as isize,
            size: (size.Width.max(1) as u32, size.Height.max(1) as u32),
        })
    }

    pub fn gone(&self) -> bool {
        unsafe { !IsWindow(Some(handle(self.window))).as_bool() }
    }

    pub unsafe fn next(&self, wait: Duration) -> Result<Option<Grabbed>> {
        let g = self.ready.0.lock().unwrap();
        let (mut g, _) = self.ready.1.wait_timeout_while(g, wait, |r| !*r).unwrap();
        *g = false;
        drop(g);
        let mut last = None;
        while let Ok(f) = self.pool.TryGetNextFrame() {
            last = Some(f);
        }
        let Some(f) = last else { return Ok(None) };
        let size = f.ContentSize()?;
        let tex = f
            .Surface()?
            .cast::<IDirect3DDxgiInterfaceAccess>()?
            .GetInterface()?;
        Ok(Some((
            f,
            tex,
            (size.Width.max(1) as u32, size.Height.max(1) as u32),
        )))
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
