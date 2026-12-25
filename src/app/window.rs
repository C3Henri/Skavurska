use super::*;

pub(super) const FAST: usize = 2;

pub fn run() -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let inst = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(proc),
            hInstance: inst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: LoadIconW(Some(inst.into()), windows::core::PCWSTR(1 as _)).unwrap_or_default(),
            lpszClassName: w!("skavurska"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let k = GetDpiForSystem() as f32 / 96.0;

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("skavurska"),
            w!("Skavurska"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            (1240.0 * k) as i32,
            (790.0 * k) as i32,
            None,
            None,
            Some(inst.into()),
            None,
        )?;
        for (a, c) in [
            (DWMWA_CAPTION_COLOR, 0x001d0c10u32),
            (DWMWA_TEXT_COLOR, 0x00daf5ff),
            (DWMWA_BORDER_COLOR, 0x00daf5ff),
        ] {
            let _ = DwmSetWindowAttribute(hwnd, a, &c as *const _ as _, 4);
        }
        let stage = Stage::new(hwnd)?;
        let mut app = Box::new(App::new(hwnd, stage));
        let to = hwnd.0 as isize;
        app.update = update::watch(move || {
            let _ = PostMessageW(Some(source::handle(to)), WM_FRAME, WPARAM(0), LPARAM(0));
        });
        let app = Box::into_raw(app);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, app as isize);
        SetTimer(Some(hwnd), 1, 80, None);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        let app = Box::from_raw(app);
        drop(app);

        Ok(())
    }
}
impl App {
    pub(super) unsafe fn fullscreen(&mut self, on: bool) {
        if on == self.windowed.is_some() {
            return;
        }
        let style = GetWindowLongPtrW(self.hwnd, GWL_STYLE);
        let frame = WS_OVERLAPPEDWINDOW.0 as isize;
        if on {
            let mut p = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            let _ = GetWindowPlacement(self.hwnd, &mut p);
            let mut m = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(
                MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST),
                &mut m,
            );
            self.windowed = Some(p);
            SetWindowLongPtrW(self.hwnd, GWL_STYLE, style & !frame);
            let r = m.rcMonitor;
            let _ = SetWindowPos(
                self.hwnd,
                None,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_FRAMECHANGED,
            );
        } else if let Some(p) = self.windowed.take() {
            SetWindowLongPtrW(self.hwnd, GWL_STYLE, style | frame);
            let _ = SetWindowPlacement(self.hwnd, &p);
            let _ = SetWindowPos(
                self.hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
            );
        }
    }
}
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let app = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
    if app.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let app = &mut *app;
    let k = GetDpiForWindow(hwnd) as f32 / 96.0;
    let k = k
        .min(app.stage.size.0.max(1) as f32 / 890.)
        .min(app.stage.size.1.max(1) as f32 / 575.);
    let pos = || {
        (
            (lp.0 & 0xffff) as i16 as f32 / k,
            (lp.0 >> 16 & 0xffff) as i16 as f32 / k,
        )
    };
    match msg {
        WM_PAINT => {
            let _ = ValidateRect(Some(hwnd), None);
            app.draw();
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_SIZE => {
            if let Some(s) = &mut app.session {
                s.suspend(wp.0 == SIZE_MINIMIZED as usize);
            }
            app.draw();
        }
        WM_DPICHANGED => {
            let r = &*(lp.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                None,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        WM_GETMINMAXINFO => {
            let m = &mut *(lp.0 as *mut MINMAXINFO);
            m.ptMinTrackSize = POINT {
                x: (880.0 * k) as i32,
                y: (600.0 * k) as i32,
            };
        }
        WM_WAKE => app.poll(),
        WM_FRAME => {
            app.frame_shown();
            app.draw()
        }
        // Relógio das animações: só trabalha se o vídeo já não redesenhar a tela.
        WM_TIMER if wp.0 == FAST => {
            if app.drawn.elapsed() > Duration::from_millis(30) {
                app.draw()
            }
            if IsIconic(hwnd).as_bool() {
                let _ = KillTimer(Some(hwnd), FAST);
            }
        }
        WM_TIMER => app.poll(),
        WM_HOTKEY => app.overlay_edit(!app.over.edit),
        WM_MOUSEMOVE => {
            let old = app.hit();
            let idle = app.idle();
            app.mouse = pos();
            app.last = Instant::now();
            if app.drag {
                app.pip = Some(pos())
            }
            app.slide();
            let moved = app.crop_move();
            if app.drag || moved || app.sliding.is_some() || old != app.hit() || idle {
                app.draw()
            }
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            app.mouse = pos();
            app.pressed = app.hit();
            if matches!(app.pressed, Some(Act::Pip(_))) {
                app.drag = true;
                let _ = SetCapture(hwnd);
            }
            if app.grab() || app.crop_grab() {
                let _ = SetCapture(hwnd);
            }
            app.draw()
        }
        WM_LBUTTONUP => {
            app.mouse = pos();
            let held = app.card.hold.take().is_some();
            if app.drag || held || app.sliding.take().is_some() {
                app.drag = false;
                let _ = ReleaseCapture();
            }
            if let Some(a) = app.pressed.take() {
                if Some(a) == app.hit() {
                    app.act(a)
                }
            }
            app.draw()
        }
        WM_RBUTTONUP => {
            app.mouse = pos();
            if app.hit() == Some(Act::Mic) {
                app.act(Act::Profile)
            }
            app.draw()
        }
        WM_MOUSEWHEEL => {
            let d = if (wp.0 >> 16) as i16 > 0 { 1 } else { -1 };
            if app.crop_wheel(d) {
            } else if app.picker.is_some() {
                app.turn(-d)
            } else {
                app.chat_wheel(d)
            }
            app.draw()
        }
        // A tecla de falar pode ser Alt, F10 ou um botão do mouse.
        WM_SYSKEYDOWN if app.card.binding => {
            app.bind(VIRTUAL_KEY(wp.0 as _));
            app.draw()
        }
        WM_MBUTTONDOWN | WM_XBUTTONDOWN if app.card.binding => {
            app.bind(match (msg, wp.0 >> 16) {
                (WM_MBUTTONDOWN, _) => VK_MBUTTON,
                (_, 1) => VK_XBUTTON1,
                _ => VK_XBUTTON2,
            });
            app.draw()
        }
        WM_KEYDOWN => {
            app.key(VIRTUAL_KEY(wp.0 as _));
            app.draw()
        }
        WM_CHAR => {
            app.typed(wp.0 as u16);
            app.draw()
        }
        WM_CLOSE => {
            app.session = None;
            let _ = DestroyWindow(hwnd);
        }
        WM_DESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            PostQuitMessage(0)
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}
