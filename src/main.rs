#![windows_subsystem = "windows"]
mod app;
mod gifs;
mod http;
mod media;
mod msn;
mod net;
mod update;

use windows::core::{w, HSTRING};
use windows::Win32::{Media::MediaFoundation::*, System::Com::*, UI::WindowsAndMessaging::*};

// Testes e `SKAVURSKA_LOCAL` ficam neste PC: sem túnel e sem STUN.
fn local() -> bool {
    cfg!(test) || std::env::var_os("SKAVURSKA_LOCAL").is_some()
}

fn main() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        media::gpu::prioritize(4);
        let result = MFStartup(MF_VERSION, MFSTARTUP_LITE).and_then(|_| app::run());
        if let Err(e) = result {
            let _ = MessageBoxW(
                None,
                &HSTRING::from(format!(
                    "Falha ao iniciar Direct3D ou Media Foundation. {e}"
                )),
                w!("Skavurska"),
                MB_ICONERROR,
            );
        }
        net::shutdown();
    }
}
