// O que o app lembra neste PC. Fica no registro do usuário, que o desinstalador limpa.

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::System::Registry::*;

const PLACE: PCWSTR = w!("Software\\Skavurska");

pub(super) fn read(name: &str) -> Option<Vec<u8>> {
    // Os testes não leem nem mudam as escolhas da pessoa.
    if cfg!(test) {
        return None;
    }
    let mut b = vec![0u8; 16 << 10];
    let mut n = b.len() as u32;
    let (name, to) = (HSTRING::from(name), Some(b.as_mut_ptr() as _));
    let kind = RRF_RT_REG_BINARY;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PLACE,
            &name,
            kind,
            None,
            to,
            Some(&mut n),
        )
    }
    .ok()
    .ok()?;
    b.truncate(n as usize);
    Some(b)
}

pub(super) fn write(name: &str, data: &[u8]) {
    if !cfg!(test) {
        let (name, from) = (HSTRING::from(name), Some(data.as_ptr() as _));
        let (kind, size) = (REG_BINARY.0, data.len() as u32);
        let _ = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, PLACE, &name, kind, from, size) };
    }
}

pub(super) fn forget(name: &str) {
    if !cfg!(test) {
        let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, PLACE, &HSTRING::from(name)) };
    }
}
