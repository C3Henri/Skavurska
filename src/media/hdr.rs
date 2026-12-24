// Monitor em HDR: traz a imagem para as cores comuns antes de codificar.
// O Windows entrega luz linear, em que 1.0 = 80 nits e o branco dos programas
// fica onde a pessoa ajustou. Sem converter, tudo acima de 1.0 vira clarão.

use windows::core::{s, Interface, Result};
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Graphics::Direct3D::Fxc::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

const SHADER: &str = r#"
Texture2D<float4> img : register(t0);
cbuffer C : register(b0) { float white; float peak; float2 pad; };

float4 vs(uint i : SV_VertexID) : SV_Position {
    return float4(i == 1 ? 3 : -1, i == 2 ? -3 : 1, 0, 1);
}

float4 ps(float4 p : SV_Position) : SV_Target {
    float3 c = max(img.Load(int3(p.xy, 0)).rgb, 0) / white;
    // Até o joelho nada muda; daí em diante o brilho é comprimido até o pico.
    const float k = 0.75;
    float m = max(c.r, max(c.g, c.b));
    if (m > k && peak > 1) {
        float t = (m - k) / (1 - k), top = (peak - k) / (1 - k);
        c *= (k + (1 - k) * min(t * (1 + t / (top * top)) / (1 + t), 1)) / m;
    }
    c = saturate(c);
    return float4(c <= 0.0031308 ? c * 12.92 : 1.055 * pow(c, 1 / 2.4) - 0.055, 1);
}
"#;

pub struct Tone {
    dev: ID3D11Device,
    ctx: ID3D11DeviceContext,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    levels: ID3D11Buffer,
    to: ID3D11RenderTargetView,
    size: (u32, u32),
}

unsafe fn compile(entry: windows::core::PCSTR, target: windows::core::PCSTR) -> Result<Vec<u8>> {
    let mut code = None;
    D3DCompile(
        SHADER.as_ptr() as _,
        SHADER.len(),
        None,
        None,
        None,
        entry,
        target,
        D3DCOMPILE_OPTIMIZATION_LEVEL3,
        0,
        &mut code,
        None,
    )?;
    let b: ID3DBlob = code.unwrap();
    Ok(std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()).to_vec())
}

impl Tone {
    pub unsafe fn new(
        dev: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
        to: &ID3D11Texture2D,
        size: (u32, u32),
        white: f32,
        peak: f32,
    ) -> Result<Self> {
        let (mut vs, mut ps, mut levels, mut view) = (None, None, None, None);
        dev.CreateVertexShader(&compile(s!("vs"), s!("vs_5_0"))?, None, Some(&mut vs))?;
        dev.CreatePixelShader(&compile(s!("ps"), s!("ps_5_0"))?, None, Some(&mut ps))?;
        let data = [white, peak, 0.0, 0.0];
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: 16,
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let init = D3D11_SUBRESOURCE_DATA {
            pSysMem: data.as_ptr() as _,
            ..Default::default()
        };
        dev.CreateBuffer(&desc, Some(&init), Some(&mut levels))?;
        dev.CreateRenderTargetView(to, None, Some(&mut view))?;
        Ok(Self {
            dev: dev.clone(),
            ctx: ctx.clone(),
            vs: vs.unwrap(),
            ps: ps.unwrap(),
            levels: levels.unwrap(),
            to: view.unwrap(),
            size,
        })
    }

    pub unsafe fn draw(&self, from: &ID3D11Texture2D) -> Result<()> {
        let mut view = None;
        self.dev
            .CreateShaderResourceView(from, None, Some(&mut view))?;
        let c = &self.ctx;
        let area = D3D11_VIEWPORT {
            Width: self.size.0 as f32,
            Height: self.size.1 as f32,
            MaxDepth: 1.0,
            ..Default::default()
        };
        c.IASetInputLayout(None);
        c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        c.VSSetShader(&self.vs, None);
        c.GSSetShader(None, None);
        c.PSSetShader(&self.ps, None);
        c.PSSetConstantBuffers(0, Some(&[Some(self.levels.clone())]));
        c.PSSetShaderResources(0, Some(&[view]));
        c.RSSetState(None);
        c.RSSetViewports(Some(&[area]));
        c.OMSetBlendState(None, None, u32::MAX);
        c.OMSetDepthStencilState(None, 0);
        c.OMSetRenderTargets(Some(&[Some(self.to.clone())]), None);
        c.Draw(3, 0);
        c.PSSetShaderResources(0, Some(&[None]));
        c.OMSetRenderTargets(None, None);
        Ok(())
    }
}

pub unsafe fn levels(out: &IDXGIOutput1) -> Option<(f32, f32)> {
    let d = out.cast::<IDXGIOutput6>().ok()?.GetDesc1().ok()?;
    if d.ColorSpace != DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 {
        return None;
    }
    let white = white(&d.DeviceName).unwrap_or(2.5).clamp(1.0, 10.0);
    // Alguns monitores informam um pico absurdo ou zero.
    let top = if d.MaxLuminance > 100.0 {
        d.MaxLuminance.min(2000.0)
    } else {
        1000.0
    };
    Some((white, (top / (white * 80.0)).max(1.5)))
}

unsafe fn white(name: &[u16; 32]) -> Option<f32> {
    let (mut np, mut nm) = (0, 0);
    if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) != ERROR_SUCCESS {
        return None;
    }
    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
    if QueryDisplayConfig(
        QDC_ONLY_ACTIVE_PATHS,
        &mut np,
        paths.as_mut_ptr(),
        &mut nm,
        modes.as_mut_ptr(),
        None,
    ) != ERROR_SUCCESS
    {
        return None;
    }
    for p in &paths[..np as usize] {
        let mut src = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
        src.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
        src.header.size = size_of_val(&src) as u32;
        (src.header.adapterId, src.header.id) = (p.sourceInfo.adapterId, p.sourceInfo.id);
        if DisplayConfigGetDeviceInfo(&mut src.header) != 0 || src.viewGdiDeviceName != *name {
            continue;
        }
        let mut w = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
        w.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
        w.header.size = size_of_val(&w) as u32;
        (w.header.adapterId, w.header.id) = (p.targetInfo.adapterId, p.targetInfo.id);
        if DisplayConfigGetDeviceInfo(&mut w.header) == 0 && w.SDRWhiteLevel > 0 {
            return Some(w.SDRWhiteLevel as f32 / 1000.0);
        }
    }
    None
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::media::gpu;

    pub unsafe fn read(
        dev: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
        t: &ID3D11Texture2D,
    ) -> Vec<[u8; 4]> {
        let mut d = D3D11_TEXTURE2D_DESC::default();
        t.GetDesc(&mut d);
        (d.Usage, d.BindFlags, d.CPUAccessFlags, d.MiscFlags) =
            (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32, 0);
        let mut s = None;
        dev.CreateTexture2D(&d, None, Some(&mut s)).unwrap();
        let s = s.unwrap();
        ctx.CopyResource(&s, t);
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        ctx.Map(&s, 0, D3D11_MAP_READ, 0, Some(&mut m)).unwrap();
        let v = (0..d.Height as usize)
            .flat_map(|y| {
                std::slice::from_raw_parts(
                    (m.pData as *const u8).add(y * m.RowPitch as usize) as *const [u8; 4],
                    d.Width as usize,
                )
                .to_vec()
            })
            .collect();
        ctx.Unmap(&s, 0);
        v
    }

    #[test]
    fn cores_hdr() {
        unsafe {
            let (dev, ctx) = gpu::device(None).unwrap();
            let linear = |v: f32| ((v / 255.0 + 0.055) / 1.055).powf(2.4) * 2.5;
            // preto, cinza 64, cinza 128, cinza 200, branco, brilho 2x, pico
            let input = [
                0.0,
                linear(64.0),
                linear(128.0),
                linear(200.0),
                2.5,
                5.0,
                12.5,
            ];
            let px: Vec<[f32; 4]> = input
                .iter()
                .map(|v| [*v, *v, *v, 1.0])
                .chain([[2.5, 0.0, -0.2, 1.0]])
                .collect();
            let desc = D3D11_TEXTURE2D_DESC {
                Width: 8,
                Height: 1,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            let mut src = None;
            let init = D3D11_SUBRESOURCE_DATA {
                pSysMem: px.as_ptr() as _,
                SysMemPitch: 128,
                ..Default::default()
            };
            dev.CreateTexture2D(&desc, Some(&init), Some(&mut src))
                .unwrap();
            let out = gpu::texture(
                &dev,
                8,
                1,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                D3D11_BIND_RENDER_TARGET,
            )
            .unwrap();
            Tone::new(&dev, &ctx, &out, (8, 1), 2.5, 5.0)
                .unwrap()
                .draw(&src.unwrap())
                .unwrap();
            let got = read(&dev, &ctx, &out);
            let g: Vec<u8> = got[..7].iter().map(|p| p[1]).collect();
            println!("cores: {g:?}, vermelho {:?}", got[7]);
            for (i, want) in [(0, 0), (1, 64), (2, 128), (3, 200)] {
                assert!(g[i].abs_diff(want) <= 1, "o que não é brilho fica igual");
            }
            assert!(
                g[4] >= 235 && g[4] < g[5] && g[5] < g[6] && g[6] >= 254,
                "brilho sem estourar"
            );
            assert!(
                got[7][2] >= 235 && got[7][1] == 0 && got[7][0] == 0,
                "cor preservada"
            );
        }
    }

    #[test]
    #[ignore]
    fn captura_hdr() {
        unsafe {
            use windows::Win32::UI::HiDpi::*;
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let (ad, out) = crate::media::capture::outputs().into_iter().next().unwrap();
            println!("este monitor em HDR agora: {:?}", levels(&out));
            println!(
                "nivel de branco: {:?}",
                white(&out.GetDesc().unwrap().DeviceName)
            );
            let (dev, ctx) = gpu::device(Some(&ad.cast().unwrap())).unwrap();
            let mean = |dup: IDXGIOutputDuplication| {
                let m = dup.GetDesc().ModeDesc;
                let desk = gpu::texture(
                    &dev,
                    m.Width,
                    m.Height,
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                    D3D11_BIND_RENDER_TARGET,
                )
                .unwrap();
                let tone = Tone::new(&dev, &ctx, &desk, (m.Width, m.Height), 1.0, 1.0).unwrap();
                for _ in 0..100 {
                    let (mut i, mut r) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
                    if dup.AcquireNextFrame(50, &mut i, &mut r).is_err() {
                        continue;
                    }
                    let t: ID3D11Texture2D = r.unwrap().cast().unwrap();
                    let mut d = D3D11_TEXTURE2D_DESC::default();
                    t.GetDesc(&mut d);
                    if i.LastPresentTime != 0 {
                        if d.Format == DXGI_FORMAT_R16G16B16A16_FLOAT {
                            tone.draw(&t).unwrap()
                        } else {
                            ctx.CopyResource(&desk, &t)
                        }
                        let v = read(&dev, &ctx, &desk);
                        let mut s = [0u64; 3];
                        v.iter()
                            .for_each(|p| (0..3).for_each(|k| s[k] += p[k] as u64));
                        return (d.Format.0, s.map(|x| x as f64 / v.len() as f64));
                    }
                    dup.ReleaseFrame().unwrap();
                }
                panic!("sem quadro");
            };
            println!("comum: {:?}", mean(out.DuplicateOutput(&dev).unwrap()));
            match out.cast::<IDXGIOutput5>().unwrap().DuplicateOutput1(
                &dev,
                0,
                &[DXGI_FORMAT_R16G16B16A16_FLOAT],
            ) {
                Ok(d) => println!("hdr:   {:?}", mean(d)),
                Err(e) => println!("hdr: {e:?}"),
            }
        }
    }
}
