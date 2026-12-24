// Simula um jogo sem limite de fps: ocupa a GPU em 100%. Uso: jogo <segundos> <peso>

use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{
            Direct3D::{Fxc::*, *},
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
        UI::WindowsAndMessaging::*,
    },
};
extern "system" fn wp(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, m, w, l) }
}
const SRC: &str = "cbuffer C:register(b0){float t;float n;float2 z;};
float4 vs(uint i:SV_VertexID):SV_Position{return float4((i==2)*4.0-1,(i==1)*4.0-1,0,1);}
float4 ps(float4 p:SV_Position):SV_Target{float3 c=p.xyx*0.01+t;for(int i=0;i<(int)n;i++)c=sin(c.yzx*1.7+float3(1,2,3)+t);return float4(c*0.5+0.5,1);}";
unsafe fn compile(e: PCSTR, m: PCSTR) -> Vec<u8> {
    let mut b = None;
    D3DCompile(
        SRC.as_ptr() as _,
        SRC.len(),
        None,
        None,
        None,
        e,
        m,
        0,
        0,
        &mut b,
        None,
    )
    .unwrap();
    let b: ID3DBlob = b.unwrap();
    std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()).to_vec()
}
fn main() -> Result<()> {
    unsafe {
        let arg = |i, d: f32| {
            std::env::args()
                .nth(i)
                .and_then(|s| s.parse().ok())
                .unwrap_or(d)
        };
        let (secs, weight) = (arg(1, 8.0), arg(2, 100.0));
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wp),
            lpszClassName: w!("jogo"),
            ..Default::default()
        });
        let h = CreateWindowExW(
            WS_EX_NOACTIVATE,
            w!("jogo"),
            w!("jogo"),
            WS_POPUP | WS_VISIBLE,
            -1850,
            40,
            1920,
            1080,
            None,
            None,
            None,
            None,
        )?;
        let d = DXGI_SWAP_CHAIN_DESC {
            BufferDesc: DXGI_MODE_DESC {
                Width: 1920,
                Height: 1080,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                ..Default::default()
            },
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 3,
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
        let (mut vs, mut ps, mut cb) = (None, None, None);
        dev.CreateVertexShader(&compile(s!("vs"), s!("vs_5_0")), None, Some(&mut vs))?;
        dev.CreatePixelShader(&compile(s!("ps"), s!("ps_5_0")), None, Some(&mut ps))?;
        dev.CreateBuffer(
            &D3D11_BUFFER_DESC {
                ByteWidth: 16,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            },
            None,
            Some(&mut cb),
        )?;
        let cb: ID3D11Buffer = cb.unwrap();
        let t = std::time::Instant::now();
        let mut n = 0u32;
        while t.elapsed().as_secs_f32() < secs {
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
            let b: ID3D11Texture2D = s.GetBuffer(0)?;
            let mut v = None;
            dev.CreateRenderTargetView(&b, None, Some(&mut v))?;
            ctx.UpdateSubresource(
                &cb,
                0,
                None,
                [t.elapsed().as_secs_f32(), weight, 0.0, 0.0].as_ptr() as _,
                0,
                0,
            );
            ctx.OMSetRenderTargets(Some(&[v]), None);
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: 1920.0,
                Height: 1080.0,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(vs.as_ref(), None);
            ctx.PSSetShader(ps.as_ref(), None);
            ctx.PSSetConstantBuffers(0, Some(&[Some(cb.clone())]));
            ctx.Draw(3, 0);
            s.Present(0, DXGI_PRESENT(0)).ok()?;
            n += 1;
        }
        println!("jogo {:.0} fps", n as f32 / t.elapsed().as_secs_f32());
        Ok(())
    }
}
