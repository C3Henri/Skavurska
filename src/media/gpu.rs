use windows::core::{Interface, Result};
use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Media::MediaFoundation::*;

// Permite mover ponteiros COM entre threads. Só é usado com objetos que
// aceitam isso: D3D11 em modo multithread e MFTs da Media Foundation.
pub struct Shared<T>(pub T);
unsafe impl<T> Send for Shared<T> {}
unsafe impl<T> Sync for Shared<T> {}
impl<T: Clone> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Shared(self.0.clone())
    }
}

#[link(name = "gdi32")]
extern "system" {
    fn D3DKMTSetProcessSchedulingPriorityClass(process: *mut core::ffi::c_void, class: i32) -> i32;
}

// Põe este processo na frente do jogo na fila da GPU. O Windows não permite
// reservar uma fatia fixa. Devolve o nível aceito: 4 alto, 3 acima do normal.
// O nível 5 (tempo real) fica de fora porque pode travar o PC inteiro.
pub fn prioritize(max: i32) -> i32 {
    let me = unsafe { windows::Win32::System::Threading::GetCurrentProcess() };
    (3..=max)
        .rev()
        .find(|c| unsafe { D3DKMTSetProcessSchedulingPriorityClass(me.0, *c) } >= 0)
        .unwrap_or(2)
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

pub fn now_us() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_micros() as u32)
        .unwrap_or(0)
}

pub unsafe fn device(
    adapter: Option<&IDXGIAdapter>,
) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut dev, mut ctx) = (None, None);
    D3D11CreateDevice(
        adapter,
        if adapter.is_some() {
            D3D_DRIVER_TYPE_UNKNOWN
        } else {
            D3D_DRIVER_TYPE_HARDWARE
        },
        HMODULE::default(),
        D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
        Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
        D3D11_SDK_VERSION,
        Some(&mut dev),
        None,
        Some(&mut ctx),
    )?;
    let (dev, ctx) = (dev.unwrap(), ctx.unwrap());
    let _ = dev
        .cast::<ID3D11Multithread>()?
        .SetMultithreadProtected(true);
    let dxgi: IDXGIDevice1 = dev.cast()?;
    let _ = dxgi.SetMaximumFrameLatency(1);
    // Com o jogo usando 100% da GPU, a captura precisa passar na frente.
    let _ = dxgi.SetGPUThreadPriority(7);
    Ok((dev, ctx))
}

pub unsafe fn manager(dev: &ID3D11Device) -> Result<IMFDXGIDeviceManager> {
    let (mut token, mut m) = (0, None);
    MFCreateDXGIDeviceManager(&mut token, &mut m)?;
    let m: IMFDXGIDeviceManager = m.unwrap();
    m.ResetDevice(dev, token)?;
    Ok(m)
}

pub unsafe fn texture(
    dev: &ID3D11Device,
    w: u32,
    h: u32,
    format: DXGI_FORMAT,
    bind: D3D11_BIND_FLAG,
) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind.0 as u32,
        ..Default::default()
    };
    let mut t = None;
    dev.CreateTexture2D(&desc, None, Some(&mut t))?;
    Ok(t.unwrap())
}

pub struct Converter {
    video: ID3D11VideoDevice,
    ctx: ID3D11VideoContext1,
    list: ID3D11VideoProcessorEnumerator,
    vp: ID3D11VideoProcessor,
}

impl Converter {
    pub unsafe fn new(
        dev: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
        input: (u32, u32),
        output: (u32, u32),
        encode: bool,
    ) -> Result<Self> {
        let video: ID3D11VideoDevice = dev.cast()?;
        let ctx: ID3D11VideoContext1 = ctx.cast()?;
        let rate = DXGI_RATIONAL {
            Numerator: 120,
            Denominator: 1,
        };
        let list = video.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: input.0,
            InputHeight: input.1,
            OutputFrameRate: rate,
            OutputWidth: output.0,
            OutputHeight: output.1,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        })?;
        let vp = video.CreateVideoProcessor(&list, 0)?;
        let (rgb, yuv) = (
            DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
        );
        ctx.VideoProcessorSetStreamColorSpace1(&vp, 0, if encode { rgb } else { yuv });
        ctx.VideoProcessorSetOutputColorSpace1(&vp, if encode { yuv } else { rgb });
        ctx.VideoProcessorSetStreamAutoProcessingMode(&vp, 0, false);
        ctx.VideoProcessorSetStreamFrameFormat(&vp, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
        Ok(Self {
            video,
            ctx,
            list,
            vp,
        })
    }

    pub unsafe fn input(
        &self,
        tex: &ID3D11Texture2D,
        slice: u32,
    ) -> Result<ID3D11VideoProcessorInputView> {
        let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: slice,
                },
            },
        };
        let mut v = None;
        self.video
            .CreateVideoProcessorInputView(tex, &self.list, &desc, Some(&mut v))?;
        Ok(v.unwrap())
    }

    pub unsafe fn output(&self, tex: &ID3D11Texture2D) -> Result<ID3D11VideoProcessorOutputView> {
        let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut v = None;
        self.video
            .CreateVideoProcessorOutputView(tex, &self.list, &desc, Some(&mut v))?;
        Ok(v.unwrap())
    }

    pub unsafe fn blit(
        &self,
        from: &ID3D11VideoProcessorInputView,
        to: &ID3D11VideoProcessorOutputView,
        src: RECT,
        dst: RECT,
    ) -> Result<()> {
        self.ctx
            .VideoProcessorSetStreamSourceRect(&self.vp, 0, true, Some(&src));
        self.ctx
            .VideoProcessorSetStreamDestRect(&self.vp, 0, true, Some(&dst));
        let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            ..Default::default()
        };
        stream.pInputSurface = std::mem::ManuallyDrop::new(Some(from.clone()));
        let r = self
            .ctx
            .VideoProcessorBlt(&self.vp, to, 0, std::slice::from_ref(&stream));
        std::mem::ManuallyDrop::drop(&mut stream.pInputSurface);
        r
    }
}
