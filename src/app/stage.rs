use super::ui::Canvas;
use crate::media::gpu;
use windows::core::{Interface, Result};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

pub(super) struct Stage {
    pub(super) dev: ID3D11Device,
    pub(super) ctx: ID3D11DeviceContext,
    pub(super) chain: IDXGISwapChain1,
    pub(super) canvas: Canvas,
    pub(super) target: Option<(
        ID3D11Texture2D,
        windows::Win32::Graphics::Direct2D::ID2D1Bitmap1,
    )>,

    pub(super) size: (u32, u32),
}

impl Stage {
    pub(super) unsafe fn new(hwnd: HWND) -> Result<Self> {
        let (dev, ctx) = gpu::device(None)?;
        let dxgi: IDXGIDevice = dev.cast()?;
        let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 3,
            Scaling: DXGI_SCALING_NONE,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            ..Default::default()
        };
        let chain =
            factory.CreateSwapChainForHwnd(&dev, hwnd, &desc, None, None::<&IDXGIOutput>)?;
        let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
        let canvas = Canvas::new(&dxgi)?;
        Ok(Self {
            dev,
            ctx,
            chain,
            canvas,
            target: None,
            size: (0, 0),
        })
    }

    pub(super) unsafe fn resize(&mut self, w: u32, h: u32) -> Result<()> {
        if self.target.is_some() && self.size == (w, h) {
            return Ok(());
        }
        self.canvas
            .ctx
            .SetTarget(None::<&windows::Win32::Graphics::Direct2D::ID2D1Image>);
        self.target = None;

        self.ctx.ClearState();
        self.ctx.Flush();
        self.chain
            .ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
        let back: ID3D11Texture2D = self.chain.GetBuffer(0)?;
        let bmp = self
            .canvas
            .ctx
            .CreateBitmapFromDxgiSurface(&back.cast::<IDXGISurface>()?, None)?;
        self.canvas.ctx.SetTarget(&bmp);
        self.target = Some((back, bmp));
        self.size = (w, h);
        Ok(())
    }
}
