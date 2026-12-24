use crate::media::gpu;
use windows::core::{Interface, Result};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;

pub struct Picture {
    pub tex: ID3D11Texture2D,
    pub slice: u32,
    pub size: (u32, u32),
    #[cfg_attr(not(test), allow(dead_code))]
    pub ts: u32,
    _sample: IMFSample,
}

pub struct Decoder {
    mft: IMFTransform,
    size: (u32, u32),
    clock: i64,
}

impl Decoder {
    pub unsafe fn new(dev: &ID3D11Device) -> Result<Self> {
        let mft: IMFTransform =
            CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER)?;
        let a = mft.GetAttributes()?;
        a.SetUINT32(&MF_LOW_LATENCY, 1)?;
        let mgr = gpu::manager(dev)?;
        mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, mgr.as_raw() as usize)?;
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, (1920u64 << 32) | 1080)?;
        mft.SetInputType(0, &t, 0)?;
        let mut d = Self {
            mft,
            size: (1920, 1080),
            clock: 0,
        };
        d.pick_output()?;
        d.mft
            .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        d.mft
            .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        Ok(d)
    }

    unsafe fn pick_output(&mut self) -> Result<()> {
        let mut i = 0;
        loop {
            let t = self.mft.GetOutputAvailableType(0, i)?;
            i += 1;
            if t.GetGUID(&MF_MT_SUBTYPE)? != MFVideoFormat_NV12 {
                continue;
            }
            self.mft.SetOutputType(0, &t, 0)?;
            let full = t.GetUINT64(&MF_MT_FRAME_SIZE)?;
            self.size = ((full >> 32) as u32, full as u32);
            let mut area = MFVideoArea::default();
            let raw = std::slice::from_raw_parts_mut(
                &mut area as *mut _ as *mut u8,
                std::mem::size_of::<MFVideoArea>(),
            );
            // 1080p é codificado como 1088 linhas; a abertura diz o que mostrar.
            if t.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, raw, None)
                .is_ok()
                && area.Area.cx > 0
            {
                self.size = (area.Area.cx as u32, area.Area.cy as u32);
            }
            return Ok(());
        }
    }

    pub unsafe fn feed(&mut self, data: &[u8], ts: u32) -> Result<Option<Picture>> {
        let buf = MFCreateMemoryBuffer(data.len() as u32)?;
        let mut p = std::ptr::null_mut();
        buf.Lock(&mut p, None, None)?;
        std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
        buf.Unlock()?;
        buf.SetCurrentLength(data.len() as u32)?;
        let s = MFCreateSample()?;
        s.AddBuffer(&buf)?;
        self.clock += (ts.wrapping_sub((self.clock / 10) as u32) as i64).max(1) * 10;
        s.SetSampleTime(self.clock)?;
        let mut last = None;
        if let Err(e) = self.mft.ProcessInput(0, &s, 0) {
            if e.code() != MF_E_NOTACCEPTING {
                return Err(e);
            }
            last = self.drain()?;
            self.mft.ProcessInput(0, &s, 0)?;
        }
        Ok(self.drain()?.or(last))
    }

    unsafe fn drain(&mut self) -> Result<Option<Picture>> {
        let mut last = None;
        loop {
            let mut out = [MFT_OUTPUT_DATA_BUFFER::default()];
            let mut status = 0;
            let r = self.mft.ProcessOutput(0, &mut out, &mut status);
            let sample = std::mem::ManuallyDrop::take(&mut out[0].pSample);
            drop(std::mem::ManuallyDrop::take(&mut out[0].pEvents));
            match r {
                Ok(()) => {
                    let Some(s) = sample else { continue };
                    let b: IMFDXGIBuffer = s.GetBufferByIndex(0)?.cast()?;
                    let mut raw = std::ptr::null_mut();
                    b.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
                    last = Some(Picture {
                        tex: ID3D11Texture2D::from_raw(raw),
                        slice: b.GetSubresourceIndex()?,
                        size: self.size,
                        ts: (s.GetSampleTime()? / 10) as u32,
                        _sample: s,
                    });
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(last),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.pick_output()?,
                Err(e) => return Err(e),
            }
        }
    }
}
