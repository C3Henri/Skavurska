use std::ffi::c_void;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::*;

pub fn split(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("https://")?;
    let i = rest.find('/')?;
    Some((&rest[..i], &rest[i..]))
}

struct Handle(*mut c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

// Entrega a resposta aos pedaços; `part` devolve false para desistir.
pub fn fetch(url: &str, follow: bool, mut part: impl FnMut(&[u8]) -> bool) -> Option<()> {
    let (host, path) = split(url)?;
    let some = |h: *mut c_void| (!h.is_null()).then_some(Handle(h));
    unsafe {
        let s = some(WinHttpOpen(
            w!("Mozilla/5.0"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(s.0, 5000, 5000, 5000, 8000).ok()?;
        let c = some(WinHttpConnect(s.0, &HSTRING::from(host), 443, 0))?;
        let r = some(WinHttpOpenRequest(
            c.0,
            w!("GET"),
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        let set = |k: u32, v: u32| WinHttpSetOption(Some(r.0), k, Some(&v.to_ne_bytes())).is_ok();
        let policy = if follow {
            WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP
        } else {
            WINHTTP_OPTION_REDIRECT_POLICY_NEVER
        };
        if !set(WINHTTP_OPTION_REDIRECT_POLICY, policy) {
            return None;
        }
        set(WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_DISABLE_COOKIES);
        set(
            WINHTTP_OPTION_DECOMPRESSION,
            WINHTTP_DECOMPRESSION_FLAG_GZIP,
        );
        WinHttpSendRequest(r.0, None, None, 0, 0, 0).ok()?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut()).ok()?;
        let (mut code, mut n) = (0u32, 4u32);
        WinHttpQueryHeaders(
            r.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut code as *mut _ as _),
            &mut n,
            std::ptr::null_mut(),
        )
        .ok()?;
        if code != 200 {
            return None;
        }
        let mut buf = vec![0u8; 64 << 10];
        loop {
            let mut n = 0;
            WinHttpReadData(r.0, buf.as_mut_ptr() as _, buf.len() as u32, &mut n).ok()?;
            if n == 0 {
                return Some(());
            }
            if !part(&buf[..n as usize]) {
                return None;
            }
        }
    }
}
