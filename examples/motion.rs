use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{
            Direct3D::*,
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
        UI::WindowsAndMessaging::*,
    },
};
extern "system" fn wp(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, m, w, l) }
}
fn main() -> Result<()> {
    unsafe {
        let secs: u64 = std::env::args()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(10);
        let x: i32 = std::env::args()
            .nth(2)
            .and_then(|s| s.parse().ok())
            .unwrap_or(40);
        if let Some(tom) = std::env::args().nth(3) {
            let _ = std::process::Command::new(tom)
                .args(["15000", &secs.to_string()])
                .spawn();
        }
        let c = WNDCLASSW {
            lpfnWndProc: Some(wp),
            lpszClassName: w!("motion"),
            ..Default::default()
        };
        RegisterClassW(&c);
        let h = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            w!("motion"),
            w!("motion"),
            WS_POPUP | WS_VISIBLE,
            x,
            40,
            640,
            360,
            None,
            None,
            None,
            None,
        )?;
        let d = DXGI_SWAP_CHAIN_DESC {
            BufferDesc: DXGI_MODE_DESC {
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                ..Default::default()
            },
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            OutputWindow: h,
            Windowed: true.into(),
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            Flags: 0,
        };
        let (mut s, mut dev, mut ctx) = (None, None, None);
        D3D11CreateDeviceAndSwapChain(
            None::<&IDXGIAdapter>,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            Default::default(),
            None,
            D3D11_SDK_VERSION,
            Some(&d),
            Some(&mut s),
            Some(&mut dev),
            None,
            Some(&mut ctx),
        )?;
        let (s, dev, ctx): (IDXGISwapChain, ID3D11Device, ID3D11DeviceContext) =
            (s.unwrap(), dev.unwrap(), ctx.unwrap());
        let ctx: ID3D11DeviceContext1 = ctx.cast()?;
        let t = std::time::Instant::now();
        let mut n = 0i32;
        while t.elapsed().as_secs() < secs {
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
            let b: ID3D11Texture2D = s.GetBuffer(0)?;
            let mut v = None;
            dev.CreateRenderTargetView(&b, None, Some(&mut v))?;
            let v = v.unwrap();
            ctx.ClearRenderTargetView(&v, &[0.1, 0.4, 0.96, 1.0]);
            for i in 0..12 {
                let x = (n * (3 + i) + i * 90) % 700 - 60;
                ctx.ClearView(
                    &v,
                    &[1.0, 0.97, (i as f32) / 12.0, 1.0],
                    Some(&[RECT {
                        left: x.max(0),
                        top: i * 30,
                        right: (x + 60).max(0),
                        bottom: i * 30 + 24,
                    }]),
                );
            }
            s.Present(1, DXGI_PRESENT(0)).ok()?;
            n += 1;
        }
        println!("motion {:.1} fps", n as f32 / secs as f32);
        Ok(())
    }
}
