use super::*;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::System::Registry::*;

const HOTKEY: i32 = 1;
const CLASS: PCWSTR = w!("skavurska-overlay");
const STORE: PCWSTR = w!("Software\\Skavurska");
const VALUE: PCWSTR = w!("Overlay");
const LEAST: (f32, f32) = (330., 340.);
const HEADER: f32 = 54.;

struct Surface {
    size: (i32, i32),
    draw: Bitmap,
    read: Bitmap,
    dc: HDC,
    dib: HBITMAP,
    bits: *mut u8,
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.dib.into());
        }
    }
}

pub(super) struct Overlay {
    pub(super) hwnd: HWND,
    pub(super) on: bool,
    pub(super) edit: bool,
    visible: bool,
    armed: bool,
    key: u32,
    back: HWND,
    place: RECT,
    mouse: (f32, f32),
    pressed: Option<Act>,
    hits: std::cell::RefCell<Vec<(Rect, Act)>>,
    surface: Option<Surface>,
}

impl Drop for Overlay {
    fn drop(&mut self) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

const LOCKED: WINDOW_EX_STYLE = WINDOW_EX_STYLE(
    WS_EX_LAYERED.0
        | WS_EX_TOPMOST.0
        | WS_EX_TOOLWINDOW.0
        | WS_EX_NOACTIVATE.0
        | WS_EX_TRANSPARENT.0,
);
const EDITING: WINDOW_EX_STYLE =
    WINDOW_EX_STYLE(WS_EX_LAYERED.0 | WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0);

fn parse(s: &str) -> Option<(bool, RECT)> {
    let n: Vec<i32> = s.split(' ').map_while(|x| x.parse().ok()).collect();
    let [on, x, y, w, h] = n[..] else { return None };
    if !(200..4000).contains(&w) || !(200..4000).contains(&h) || x.abs().max(y.abs()) > 30000 {
        return None;
    }
    let r = RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    };
    Some((on != 0, r))
}

unsafe fn stored() -> Option<(bool, RECT)> {
    let mut b = [0u16; 64];
    let mut n = size_of_val(&b) as u32;
    let to = Some(b.as_mut_ptr() as _);
    let r = RegGetValueW(
        HKEY_CURRENT_USER,
        STORE,
        VALUE,
        RRF_RT_REG_SZ,
        None,
        to,
        Some(&mut n),
    );
    if r.is_err() {
        return None;
    }
    let text = String::from_utf16_lossy(&b[..n as usize / 2]);
    let (on, place) = parse(text.trim_end_matches('\0'))?;
    // O monitor onde ele ficava pode não existir mais.
    (!MonitorFromRect(&place, MONITOR_DEFAULTTONULL).is_invalid()).then_some((on, place))
}

unsafe fn monitor(hwnd: HWND) -> RECT {
    let mut m = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut m);
    m.rcMonitor
}

unsafe fn covers(hwnd: HWND) -> bool {
    let (mut r, mut name) = (RECT::default(), [0u16; 32]);
    let n = GetClassNameW(hwnd, &mut name) as usize;
    let name = String::from_utf16_lossy(&name[..n]);
    GetWindowRect(hwnd, &mut r).is_ok()
        && r == monitor(hwnd)
        && !matches!(name.as_str(), "Progman" | "WorkerW")
}

impl Overlay {
    pub(super) unsafe fn new(main: HWND) -> Result<Self> {
        let inst = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: inst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS,
            ..Default::default()
        });
        let k = GetDpiForWindow(main) as f32 / 96.;
        let m = monitor(main);
        let (w, h) = ((360. * k) as i32, (440. * k) as i32);
        let y = m.top + (m.bottom - m.top - h) / 2;
        let default = RECT {
            left: m.left + 24,
            top: y,
            right: m.left + 24 + w,
            bottom: y + h,
        };
        let kept = if cfg!(test) { None } else { stored() };
        let (on, place) = kept.unwrap_or((true, default));
        let hwnd = CreateWindowExW(
            LOCKED,
            CLASS,
            w!("Skavurska"),
            WS_POPUP,
            place.left,
            place.top,
            place.right - place.left,
            place.bottom - place.top,
            None,
            None,
            Some(inst.into()),
            None,
        )?;
        // Quem assiste à tela inteira já tem a conversa: não a vê em dobro.
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        // A tecla abaixo do Esc, em qualquer teclado: ` nos EUA, ' no Brasil.
        let key = MapVirtualKeyW(0x29, MAPVK_VSC_TO_VK_EX);
        Ok(Self {
            hwnd,
            on,
            edit: false,
            visible: false,
            armed: false,
            key: if key == 0 { VK_OEM_3.0 as u32 } else { key },
            back: HWND::default(),
            place,
            mouse: (-1., -1.),
            pressed: None,
            hits: Default::default(),
            surface: None,
        })
    }

    pub(super) unsafe fn shortcut(&self) -> String {
        let c = char::from_u32(MapVirtualKeyW(self.key, MAPVK_VK_TO_CHAR) & 0xffff);
        format!("Shift + {}", c.filter(|c| *c > ' ').unwrap_or('`'))
    }

    unsafe fn store(&self) {
        if cfg!(test) {
            return;
        }
        let r = self.place;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let text = HSTRING::from(format!("{} {} {} {w} {h}", self.on as u8, r.left, r.top));
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            STORE,
            VALUE,
            REG_SZ.0,
            Some(text.as_ptr() as _),
            (text.len() as u32 + 1) * 2,
        );
    }

    unsafe fn arm(&mut self, main: HWND, want: bool) {
        if want == self.armed || cfg!(test) {
            return;
        }
        self.armed =
            want && RegisterHotKey(Some(main), HOTKEY, MOD_SHIFT | MOD_NOREPEAT, self.key).is_ok();
        if !want {
            let _ = UnregisterHotKey(Some(main), HOTKEY);
        }
    }

    unsafe fn show(&mut self, on: bool) {
        // Os testes nunca abrem nada na tela.
        if on == self.visible || cfg!(test) {
            return;
        }
        self.visible = on;
        let _ = ShowWindow(self.hwnd, if on { SW_SHOWNOACTIVATE } else { SW_HIDE });
        if on {
            let keep = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, keep);
        }
    }

    unsafe fn scale(&self) -> f32 {
        GetDpiForWindow(self.hwnd).max(96) as f32 / 96.
    }

    unsafe fn surface(&mut self, c: &Canvas) -> Result<()> {
        let r = self.place;
        let size = (r.right - r.left, r.bottom - r.top);
        if self.surface.as_ref().is_some_and(|s| s.size == size) {
            return Ok(());
        }
        self.surface = None;
        let make = |options| {
            let p = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.,
                dpiY: 96.,
                bitmapOptions: options,
                ..Default::default()
            };
            let size = D2D_SIZE_U {
                width: size.0 as u32,
                height: size.1 as u32,
            };
            c.ctx.CreateBitmap(size, None, 0, &p)
        };
        let draw = make(D2D1_BITMAP_OPTIONS_TARGET)?;
        let read = make(D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW)?;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.0,
                biHeight: -size.1,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let dib = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let dc = CreateCompatibleDC(None);
        SelectObject(dc, dib.into());
        self.surface = Some(Surface {
            size,
            draw,
            read,
            dc,
            dib,
            bits: bits as *mut u8,
        });
        Ok(())
    }

    unsafe fn present(&self) -> Result<()> {
        let Some(s) = &self.surface else {
            return Ok(());
        };
        s.read.CopyFromBitmap(None, &s.draw, None)?;
        let m = s.read.Map(D2D1_MAP_OPTIONS_READ)?;
        let row = s.size.0 as usize * 4;
        for y in 0..s.size.1 as usize {
            let from = m.bits.add(y * m.pitch as usize);
            std::ptr::copy_nonoverlapping(from, s.bits.add(y * row), row);
        }
        s.read.Unmap()?;
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
            ..Default::default()
        };
        UpdateLayeredWindow(
            self.hwnd,
            None,
            Some(&POINT {
                x: self.place.left,
                y: self.place.top,
            }),
            Some(&SIZE {
                cx: s.size.0,
                cy: s.size.1,
            }),
            Some(s.dc),
            Some(&POINT::default()),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        )
    }

    #[cfg(test)]
    pub(super) unsafe fn pixels(&self) -> (Vec<u8>, (i32, i32)) {
        let s = self.surface.as_ref().unwrap();
        let n = (s.size.0 * s.size.1 * 4) as usize;
        (std::slice::from_raw_parts(s.bits, n).to_vec(), s.size)
    }

    fn hit(&self) -> Option<Act> {
        let hits = self.hits.borrow();
        let found = hits.iter().rev().find(|(r, _)| r.has(self.mouse));
        found.map(|x| x.1)
    }

    fn grip(&self, p: (f32, f32), size: (f32, f32)) -> u32 {
        let (l, r) = (p.0 < 7., p.0 > size.0 - 7.);
        let (t, b) = (p.1 < 7., p.1 > size.1 - 7.);
        let free = || !self.hits.borrow().iter().any(|(r, _)| r.has(p));
        match (l, r, t, b) {
            (true, _, true, _) => HTTOPLEFT,
            (_, true, true, _) => HTTOPRIGHT,
            (true, _, _, true) => HTBOTTOMLEFT,
            (_, true, _, true) => HTBOTTOMRIGHT,
            (true, ..) => HTLEFT,
            (_, true, ..) => HTRIGHT,
            (_, _, true, _) => HTTOP,
            (.., true) => HTBOTTOM,
            _ if p.1 < HEADER && free() => HTCAPTION,
            _ => HTCLIENT,
        }
    }
}

impl App {
    // Decide se o overlay aparece, e quando o atalho é nosso: só com um jogo
    // na frente, para não roubar a tecla de quem está escrevendo em outro lugar.
    pub(super) unsafe fn overlay(&mut self) {
        let front = GetForegroundWindow();
        let ours = front == self.hwnd || front == self.over.hwnd;
        let s = self.session.as_ref().filter(|s| s.open_now());
        let Some(s) = s.filter(|_| self.over.on) else {
            self.over.edit = false;
            self.over.arm(self.hwnd, false);
            return self.over.show(false);
        };
        let game = !ours && !front.is_invalid() && (s.shows(front) || covers(front));
        let news = !ours && s.chat.news();
        let edit = self.over.edit;
        self.over.arm(self.hwnd, edit || game);
        if edit || news {
            self.overlay_draw()
        }
        self.over.show(edit || news)
    }

    pub(super) unsafe fn overlay_draw(&mut self) {
        if self.session.is_none() {
            return;
        }
        if self.over.surface(&self.stage.canvas).is_err() {
            return;
        }
        let k = self.over.scale();
        let r = self.over.place;
        let all = rc(
            0.,
            0.,
            (r.right - r.left) as f32 / k,
            (r.bottom - r.top) as f32 / k,
        );
        let ctx = self.stage.canvas.ctx.clone();
        let screen = ctx.GetTarget().ok();
        ctx.SetTarget(&self.over.surface.as_ref().unwrap().draw);
        self.over_swap();
        self.hits.borrow_mut().clear();
        self.stage.canvas.begin(k);
        ctx.Clear(None);
        if let Some(s) = &self.session {
            if self.over.edit {
                self.chat_panel(s, all);
                self.stage
                    .canvas
                    .stroke(rc(1., 1., all.w - 2., all.h - 2.), 16., view::PINK, 2.)
            } else {
                self.toasts(s, rc(-16., 0., all.w, all.h + 50.))
            }
        }
        let done = self.stage.canvas.end();
        self.over_swap();
        ctx.SetTarget(screen.as_ref());
        if done.and_then(|_| self.over.present()).is_err() {
            self.over.surface = None
        }
    }

    fn over_swap(&mut self) {
        std::mem::swap(&mut self.hits, &mut self.over.hits);
        std::mem::swap(&mut self.mouse, &mut self.over.mouse);
        std::mem::swap(&mut self.pressed, &mut self.over.pressed)
    }

    pub(super) unsafe fn overlay_toggle(&mut self) {
        self.over.on = !self.over.on;
        self.over.store();
        if self.over.on {
            let t = format!("Overlay ligado. No jogo: {}", self.over.shortcut());
            self.notify(&t);
            self.overlay_edit(true)
        } else {
            self.notify("Overlay desligado");
            self.overlay()
        }
    }

    pub(super) unsafe fn overlay_edit(&mut self, on: bool) {
        if on == self.over.edit || on && !self.over.on {
            return;
        }
        let Some(s) = &mut self.session else { return };
        (self.pop, self.focus) = (Pop::None, MESSAGE);
        self.over.edit = on;
        let style = if on { EDITING } else { LOCKED };
        SetWindowLongPtrW(self.over.hwnd, GWL_EXSTYLE, style.0 as isize);
        if on {
            s.chat.unread = false;
            self.over.back = GetForegroundWindow();
            // O App já está no lugar definitivo quando alguém consegue chegar aqui.
            SetWindowLongPtrW(self.over.hwnd, GWLP_USERDATA, self as *mut Self as isize);
            self.overlay();
            if !cfg!(test) {
                let _ = SetForegroundWindow(self.over.hwnd);
            }
        } else {
            if !cfg!(test) && GetForegroundWindow() == self.over.hwnd {
                let _ = SetForegroundWindow(self.over.back);
            }
            self.overlay()
        }
    }

    pub(super) unsafe fn overlay_key(&mut self, k: VIRTUAL_KEY) {
        if k == VK_ESCAPE && self.pop == Pop::None {
            return self.overlay_edit(false);
        }
        self.key(k)
    }

    unsafe fn overlay_click(&mut self, a: Act) {
        match a {
            Chat => self.overlay_edit(false),
            a => self.act(a),
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let app = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
    if app.is_null() || !(*app).over.edit {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let app = &mut *app;
    let k = app.over.scale();
    let at = ((lp.0 & 0xffff) as i16, (lp.0 >> 16 & 0xffff) as i16);
    let pos = (at.0 as f32 / k, at.1 as f32 / k);
    match msg {
        WM_NCHITTEST => {
            let r = app.over.place;
            let p = (
                (at.0 as i32 - r.left) as f32 / k,
                (at.1 as i32 - r.top) as f32 / k,
            );
            let size = ((r.right - r.left) as f32 / k, (r.bottom - r.top) as f32 / k);
            return LRESULT(app.over.grip(p, size) as isize);
        }
        WM_GETMINMAXINFO => {
            let m = &mut *(lp.0 as *mut MINMAXINFO);
            m.ptMinTrackSize = POINT {
                x: (LEAST.0 * k) as i32,
                y: (LEAST.1 * k) as i32,
            };
        }
        WM_MOVE | WM_SIZE => {
            let _ = GetWindowRect(hwnd, &mut app.over.place);
            if msg == WM_SIZE {
                app.overlay_draw()
            }
        }
        WM_EXITSIZEMOVE => app.over.store(),
        // Alt+Tab ou clique fora: volta a ficar travado.
        WM_ACTIVATE if wp.0 & 0xffff == 0 => app.overlay_edit(false),
        WM_MOUSEMOVE => {
            let old = app.over.hit();
            app.over.mouse = pos;
            if old != app.over.hit() {
                app.overlay_draw()
            }
        }
        WM_LBUTTONDOWN => {
            app.over.mouse = pos;
            app.over.pressed = app.over.hit();
            app.overlay_draw()
        }
        WM_LBUTTONUP => {
            app.over.mouse = pos;
            if let Some(a) = app
                .over
                .pressed
                .take()
                .filter(|a| Some(*a) == app.over.hit())
            {
                app.overlay_click(a)
            }
            app.overlay()
        }
        WM_MOUSEWHEEL => {
            app.chat_wheel(if (wp.0 >> 16) as i16 > 0 { 1 } else { -1 });
            app.overlay_draw()
        }
        WM_KEYDOWN => {
            app.overlay_key(VIRTUAL_KEY(wp.0 as _));
            app.overlay()
        }
        WM_CHAR => {
            app.typed(wp.0 as u16);
            app.overlay_draw()
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_accepts_shortcut_and_privacy() {
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let o = Overlay::new(GetDesktopWindow()).unwrap();
            let mut seen = 0;
            GetWindowDisplayAffinity(o.hwnd, &mut seen).unwrap();
            assert_eq!(seen, WDA_EXCLUDEFROMCAPTURE.0);
            assert!(!IsWindowVisible(o.hwnd).as_bool());
            println!("atalho: {}", o.shortcut());
            RegisterHotKey(None, 77, MOD_SHIFT | MOD_NOREPEAT, o.key).unwrap();
            UnregisterHotKey(None, 77).unwrap();
        }
    }

    #[test]
    fn remembers_only_sane_places() {
        let (on, r) = parse("1 -300 40 360 440").unwrap();
        assert!(on && (r.left, r.right, r.bottom) == (-300, 60, 480));
        for bad in [
            "",
            "1 2 3",
            "1 0 0 5 5",
            "1 99999 0 360 440",
            "x 0 0 360 440",
        ] {
            assert!(parse(bad).is_none(), "{bad}");
        }
    }
}
