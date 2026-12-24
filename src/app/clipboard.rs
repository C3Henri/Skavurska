use windows::core::Result;
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_UNICODETEXT;

pub(super) unsafe fn copy(hwnd: HWND, s: &str) -> Result<()> {
    let text: Vec<u16> = s.encode_utf16().chain([0]).collect();
    OpenClipboard(Some(hwnd))?;
    let r = (|| {
        EmptyClipboard()?;
        let g = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2)?;
        let p = GlobalLock(g) as *mut u16;
        if p.is_null() {
            return Err(windows::core::Error::from_thread());
        }
        p.copy_from_nonoverlapping(text.as_ptr(), text.len());
        let _ = GlobalUnlock(g);
        SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(g.0))).map(|_| ())
    })();
    let _ = CloseClipboard();
    r
}

pub(super) unsafe fn paste(hwnd: HWND) -> Result<String> {
    OpenClipboard(Some(hwnd))?;
    let r = GetClipboardData(CF_UNICODETEXT.0 as u32).map(|h| {
        let g = HGLOBAL(h.0);
        let p = GlobalLock(g) as *const u16;
        let max = (GlobalSize(g) / 2).min(4096);
        let n = (0..max)
            .take_while(|i| !p.is_null() && *p.add(*i) != 0)
            .count();
        let s = if n == 0 {
            String::new()
        } else {
            String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
        };
        let _ = GlobalUnlock(g);
        s
    });
    let _ = CloseClipboard();
    r
}
