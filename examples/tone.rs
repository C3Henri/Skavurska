// Toca um tom quase inaudível: tom <hz> <segundos>

use windows::Win32::{Media::Audio::*, System::Com::*};
fn main() -> windows::core::Result<()> {
    unsafe {
        let a: Vec<f32> = std::env::args()
            .skip(1)
            .map(|s| s.parse().unwrap())
            .collect();
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let l: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let c: IAudioClient = l
            .GetDefaultAudioEndpoint(eRender, eConsole)?
            .Activate(CLSCTX_ALL, None)?;
        let f = WAVEFORMATEX {
            wFormatTag: 3,
            nChannels: 2,
            nSamplesPerSec: 48000,
            nAvgBytesPerSec: 384000,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        c.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            1_000_000,
            0,
            &f,
            None,
        )?;
        let r: IAudioRenderClient = c.GetService()?;
        let size = c.GetBufferSize()?;
        c.Start()?;
        let (t, mut n) = (std::time::Instant::now(), 0u64);
        while t.elapsed().as_secs_f32() < a[1] {
            let k = size - c.GetCurrentPadding()?;
            let p = std::slice::from_raw_parts_mut(r.GetBuffer(k)? as *mut f32, k as usize * 2);
            for s in p.chunks_mut(2) {
                let v =
                    (n as f64 * a[0] as f64 / 48000.0 * std::f64::consts::TAU).sin() as f32 * 0.001;
                s.fill(v);
                n += 1;
            }
            r.ReleaseBuffer(k, 0)?;
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Ok(())
    }
}
