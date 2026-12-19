//! DWM keeps the window contents in the compositor. Each band samples a
//! different source rectangle, so the lower edge can lead the upper edge.
use super::*;
// Explicit thumbnail source rectangles include invisible resize borders.
unsafe fn inset(h: HWND, r: RECT) -> POINT {
    let mut raw = zeroed();
    if IsIconic(h) == 0 && GetWindowRect(h, &mut raw) != 0 {
        return POINT {
            x: r.left - raw.left,
            y: r.top - raw.top,
        };
    }
    POINT { x: 0, y: 0 }
}
const FLAT: f32 = 0.085;
const BANDS: usize = 48;
fn ease(t: f32) -> f32 {
    let k = t.clamp(0., 1.);
    k * k * (3. - 2. * k)
}
fn lerp(a: i32, b: i32, t: f32) -> i32 {
    a + ((b - a) as f32 * t).round() as i32
}
fn band(src: RECT, dst: RECT, i: usize, n: usize, t: f32) -> RECT {
    let u = (i as f32 + 0.5) / n as f32;
    let x = ease((t - 0.24 * (1. - u)) / 0.76) * ease((t - FLAT) / 0.16);
    let top = lerp(src.top, dst.top, ease((t - 0.11) / 0.89));
    let bottom = lerp(src.bottom, dst.bottom, ease(t / 0.89));
    let h = (bottom - top).max(1);
    let y = |j: usize| top + h * j as i32 / n as i32;
    RECT {
        left: lerp(src.left, dst.left, x),
        right: lerp(src.right, dst.right, x),
        top: y(i),
        bottom: y(i + 1),
    }
}
unsafe fn geometry(h: HWND) -> Option<RECT> {
    let mut r: RECT = zeroed();
    if IsIconic(h) == 0 {
        if DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            &mut r as *mut _ as _,
            size_of::<RECT>() as u32,
        ) != 0
        {
            GetWindowRect(h, &mut r);
        }
    } else {
        let mut wp: WINDOWPLACEMENT = zeroed();
        wp.length = size_of::<WINDOWPLACEMENT>() as u32;
        if GetWindowPlacement(h, &mut wp) == 0 {
            return None;
        }
        let mut m: MONITORINFO = zeroed();
        m.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut m);
        if wp.flags & WPF_RESTORETOMAXIMIZED != 0 {
            r = m.rcWork;
        } else {
            r = wp.rcNormalPosition;
            OffsetRect(
                &mut r,
                m.rcWork.left - m.rcMonitor.left,
                m.rcWork.top - m.rcMonitor.top,
            );
        }
    }
    (r.right - r.left >= 48 && r.bottom - r.top >= 32 && r.left > -30000).then_some(r)
}
// TRANSITIONS_FORCEDISABLED is write-only on Windows 11. A failed read
// must not prevent the scoped write. Keep the override through composition.
struct NativePause {
    window: HWND,
    pid: u32,
    reset: bool,
}
impl NativePause {
    unsafe fn acquire(window: HWND) -> Option<Self> {
        let attr = DWMWA_TRANSITIONS_FORCEDISABLED as u32;
        let mut pid = 0;
        if GetWindowThreadProcessId(window, &mut pid) == 0 {
            return None;
        }
        let mut prior = 0i32;
        let already_off =
            DwmGetWindowAttribute(window, attr, &mut prior as *mut _ as _, 4) == 0 && prior != 0;
        let yes = 1i32;
        if !already_off && DwmSetWindowAttribute(window, attr, &yes as *const _ as _, 4) != 0 {
            return None;
        }
        Some(Self {
            window,
            pid,
            reset: !already_off,
        })
    }
}
impl Drop for NativePause {
    fn drop(&mut self) {
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(self.window, &mut pid);
            if self.reset && pid == self.pid {
                let no = 0i32;
                DwmSetWindowAttribute(
                    self.window,
                    DWMWA_TRANSITIONS_FORCEDISABLED as u32,
                    &no as *const _ as _,
                    4,
                );
            }
        }
    }
}
unsafe fn switch(h: HWND, minimize: bool) {
    let mut placement: WINDOWPLACEMENT = zeroed();
    placement.length = size_of::<WINDOWPLACEMENT>() as u32;
    let command = if minimize {
        SW_MINIMIZE
    } else if GetWindowPlacement(h, &mut placement) != 0
        && placement.flags & WPF_RESTORETOMAXIMIZED != 0
    {
        SW_SHOWMAXIMIZED
    } else {
        SW_RESTORE
    };
    ShowWindow(h, command);
    if !minimize && GetForegroundWindow() != h {
        SetForegroundWindow(h);
    }
    DwmFlush();
}

// A live DWM thumbnail changes backing surfaces when its owner is restored.
// Keep one independent frame over the switch, then fade to the actual window.
struct Cover {
    hwnd: HWND,
    _frame: Surface,
    start: Instant,
}
impl Drop for Cover {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}
impl Cover {
    unsafe fn capture(overlay: HWND, mut r: RECT) -> Option<Self> {
        let mut bounds = zeroed();
        if GetWindowRect(overlay, &mut bounds) == 0 {
            return None;
        }
        OffsetRect(&mut r, bounds.left, bounds.top);
        let mut visible: RECT = zeroed();
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        if IntersectRect(
            &mut visible,
            &r,
            &RECT {
                left: x,
                top: y,
                right: x + GetSystemMetrics(SM_CXVIRTUALSCREEN),
                bottom: y + GetSystemMetrics(SM_CYVIRTUALSCREEN),
            },
        ) == 0
        {
            return None;
        }
        let r = visible;
        let (width, height) = (r.right - r.left, r.bottom - r.top);
        if width as i64 * height as i64 > 10000000 {
            return None;
        }
        let frame = Surface::new(width, height);
        DwmFlush();
        let dc = GetDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let ok = BitBlt(
            frame.dc,
            0,
            0,
            width,
            height,
            dc,
            r.left,
            r.top,
            SRCCOPY | CAPTUREBLT,
        );
        ReleaseDC(null_mut(), dc);
        if ok == 0 {
            return None;
        }
        let hwnd = win(
            &w("RustDock.Glass.1"),
            WS_EX_LAYERED | WS_EX_TRANSPARENT,
            null_mut(),
        );
        if hwnd.is_null() {
            return None;
        }
        let cover = Self {
            hwnd,
            _frame: frame,
            start: Instant::now(),
        };
        let yes = 1i32;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED as u32,
            &yes as *const _ as _,
            4,
        );
        if !cover.present(
            255,
            &POINT {
                x: r.left,
                y: r.top,
            },
        ) {
            return None;
        }
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        DwmFlush();
        Some(cover)
    }
    unsafe fn present(&self, alpha: u8, pos: *const POINT) -> bool {
        UpdateLayeredWindow(
            self.hwnd,
            null_mut(),
            pos,
            &SIZE {
                cx: self._frame.width,
                cy: self._frame.height,
            },
            self._frame.dc,
            &POINT { x: 0, y: 0 },
            0,
            &BLENDFUNCTION {
                BlendOp: 0,
                BlendFlags: 0,
                SourceConstantAlpha: alpha,
                AlphaFormat: 0,
            },
            ULW_ALPHA,
        ) != 0
    }
    unsafe fn fade(&self) -> bool {
        let t = (self.start.elapsed().as_secs_f32() - 0.030) / 0.065;
        if t >= 1. {
            return false;
        }
        t <= 0. || self.present((255. * (1. - ease(t))).round() as u8, null())
    }
}
pub struct Flight {
    pub target: HWND,
    pid: u32,
    overlay: HWND,
    thumbs: Vec<isize>,
    whole: isize,
    offset: POINT,
    source: RECT,
    destination: RECT,
    size: SIZE,
    start: Instant,
    pub restoring: bool,
    focus: HWND,
    cover: Option<Cover>,
    handoff: Option<u8>,
    pause: Option<NativePause>,
}
impl Drop for Flight {
    fn drop(&mut self) {
        unsafe {
            ShowWindow(self.overlay, SW_HIDE);
            if self.whole != 0 {
                DwmUnregisterThumbnail(self.whole);
            }
            for h in self.thumbs.drain(..) {
                DwmUnregisterThumbnail(h);
            }
            DestroyWindow(self.overlay);
        }
    }
}
impl Flight {
    unsafe fn new(
        h: HWND,
        rect: RECT,
        anchor: RECT,
        restoring: bool,
        offset: POINT,
    ) -> Option<Self> {
        if !motion::enabled() || IsHungAppWindow(h) != 0 {
            return None;
        }
        let mut affinity = 0;
        if GetWindowDisplayAffinity(h, &mut affinity) != 0 && affinity != 0 {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(h, &mut pid);
        if pid == 0 {
            return None;
        }
        let x = rect.left.min(anchor.left);
        let y = rect.top.min(anchor.top);
        let width = rect.right.max(anchor.right) - x;
        let height = rect.bottom.max(anchor.bottom) - y;
        if width > 10000 || height > 6500 {
            return None;
        }
        let local = |mut r: RECT| {
            OffsetRect(&mut r, -x, -y);
            r
        };
        let overlay = win(&w("RustDock.Glass.1"), WS_EX_TRANSPARENT, null_mut());
        if overlay.is_null() {
            return None;
        }
        let mut f = Self {
            pause: None,
            target: h,
            pid,
            overlay,
            thumbs: vec![],
            whole: 0,
            offset,
            source: local(rect),
            destination: local(anchor),
            size: zeroed(),
            start: Instant::now(),
            restoring,
            focus: GetForegroundWindow(),
            cover: None,
            handoff: None,
        };
        let yes = 1i32;
        DwmSetWindowAttribute(
            overlay,
            DWMWA_TRANSITIONS_FORCEDISABLED as u32,
            &yes as *const _ as _,
            4,
        );
        SetWindowPos(overlay, HWND_TOPMOST, x, y, width, height, SWP_NOACTIVATE);
        for j in 0..BANDS {
            let mut thumb = 0;
            if DwmRegisterThumbnail(overlay, h, &mut thumb) != 0 {
                if j == 0 {
                    return None;
                }
                break;
            }
            f.thumbs.push(thumb);
            if j == 0 {
                if DwmQueryThumbnailSourceSize(thumb, &mut f.size) != 0
                    || f.size.cx <= 0
                    || f.size.cy <= 0
                {
                    return None;
                }
            }
            if f.thumbs.len() >= f.size.cy as usize {
                break;
            }
        }
        DwmRegisterThumbnail(overlay, h, &mut f.whole);
        if !f.draw(if restoring { 1. } else { 0. }) {
            return None;
        }
        ShowWindow(overlay, SW_SHOWNOACTIVATE);
        f.start = Instant::now();
        Some(f)
    }
    unsafe fn draw(&self, t: f32) -> bool {
        let n = self.thumbs.len();
        // In the nearly rectangular part of the curve use one uncut surface.
        // This avoids band filtering changes when the minimized texture goes live.
        if self.whole != 0 {
            let full = t <= FLAT;
            let mut rect = self.source;
            rect.bottom = band(self.source, self.destination, n - 1, n, t).bottom;
            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_VISIBLE | DWM_TNP_RECTDESTINATION,
                fVisible: full as i32,
                rcDestination: rect,
                ..zeroed()
            };
            if DwmUpdateThumbnailProperties(self.whole, &props) != 0 {
                return false;
            }
            if full {
                let off = DWM_THUMBNAIL_PROPERTIES {
                    dwFlags: DWM_TNP_VISIBLE,
                    fVisible: 0,
                    ..zeroed()
                };
                for &thumb in &self.thumbs {
                    DwmUpdateThumbnailProperties(thumb, &off);
                }
                let mask = CreateRectRgn(rect.left, rect.top, rect.right, rect.bottom);
                if mask.is_null() {
                    return false;
                }
                if SetWindowRgn(self.overlay, mask, 0) == 0 {
                    DeleteObject(mask);
                    return false;
                }
                return true;
            }
        }
        let mut points = [POINT { x: 0, y: 0 }; BANDS * 4];
        let mut used = 0;
        let counts = [4i32; BANDS];
        for (i, &thumb) in self.thumbs.iter().enumerate() {
            let r = band(self.source, self.destination, i, n, t);
            if r.bottom <= r.top {
                let a = DWM_THUMBNAIL_PROPERTIES {
                    dwFlags: DWM_TNP_VISIBLE,
                    fVisible: 0,
                    ..zeroed()
                };
                DwmUpdateThumbnailProperties(thumb, &a);
                continue;
            }
            let src = RECT {
                left: self.offset.x,
                right: self.size.cx + self.offset.x,
                top: self.offset.y + i as i32 * self.size.cy / n as i32,
                bottom: self.offset.y + (i + 1) as i32 * self.size.cy / n as i32,
            };
            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_VISIBLE | DWM_TNP_RECTSOURCE | DWM_TNP_RECTDESTINATION,
                fVisible: 1,
                rcSource: src,
                rcDestination: r,
                ..zeroed()
            };
            if DwmUpdateThumbnailProperties(thumb, &props) != 0 {
                return false;
            }
            for (x, y) in [
                (r.left, r.top),
                (r.right, r.top),
                (r.right, r.bottom),
                (r.left, r.bottom),
            ] {
                points[used] = POINT { x, y };
                used += 1;
            }
        }
        let mask =
            CreatePolyPolygonRgn(points.as_ptr(), counts.as_ptr(), (used / 4) as i32, WINDING);
        if mask.is_null() {
            return false;
        }
        if SetWindowRgn(self.overlay, mask, 0) == 0 {
            DeleteObject(mask);
            return false;
        }
        true
    }
    unsafe fn valid(&self) -> bool {
        let mut pid = 0;
        GetWindowThreadProcessId(self.target, &mut pid);
        pid == self.pid && IsWindowVisible(self.target) != 0
    }
    // Give the restored window two compositor pulses to present. Hide the overlay
    // separately from releasing its thumbnails so it never paints an empty frame.
    unsafe fn handing_off(&mut self) -> bool {
        if let Some(cover) = &self.cover {
            return self.valid() && IsIconic(self.target) == 0 && cover.fade();
        }
        let Some(left) = self.handoff else {
            return false;
        };
        if left == 0
            || !self.valid()
            || IsIconic(self.target) != 0
            || GetForegroundWindow() != self.target
        {
            return false;
        }
        if left == 1 {
            ShowWindow(self.overlay, SW_HIDE);
        }
        self.handoff = Some(left - 1);
        true
    }
    unsafe fn finish(&mut self) {
        if self.restoring && self.valid() && IsIconic(self.target) != 0 {
            if self.draw(0.) {
                self.cover = Cover::capture(self.overlay, self.source);
                if self.cover.is_some() {
                    ShowWindow(self.overlay, SW_HIDE);
                }
            }
            switch(self.target, false);
            if let Some(c) = self.cover.as_mut() {
                SetWindowPos(
                    c.hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE,
                );
                c.start = Instant::now();
            }
            if IsIconic(self.target) == 0 {
                self.handoff = Some(2);
            }
        }
    }
}
impl Dock {
    pub unsafe fn travel(&mut self, h: HWND, i: usize, minimize: bool, external: bool) {
        if self
            .flight
            .as_ref()
            .is_some_and(|f| f.target == h && f.restoring && !minimize)
        {
            return;
        }
        if !external && !minimize && IsIconic(h) == 0 {
            self.flight.take();

            SetForegroundWindow(h);
            return;
        }
        if self
            .flight
            .as_ref()
            .is_some_and(|f| f.target == h && external)
        {
            return;
        }
        self.flight.take();

        self.hide_preview();
        self.away = Instant::now();
        let start = geometry(h);
        let cx = self.left + self.center(i);
        let cy = self.bottom - self.bar / 2;
        let r = (self.step() * 31 / 100).max(10);
        let anchor = RECT {
            left: cx - r,
            right: cx + r,
            top: cy - r,
            bottom: cy + r,
        };
        if let Some(rect) = start {
            let measured = (rect, inset(h, rect));
            let (rect, offset) = if minimize {
                self.origins.insert(h as usize, measured);
                measured
            } else {
                self.origins.remove(&(h as usize)).unwrap_or(measured)
            };
            let pause = if external {
                None
            } else {
                NativePause::acquire(h)
            };
            // If the target refuses the override, let Windows animate it alone.
            if external || pause.is_some() {
                self.flight = Flight::new(h, rect, anchor, !minimize, offset);
                if let Some(f) = self.flight.as_mut() {
                    f.pause = pause;
                }
            }
        }
        if self.flight.is_some() {
            if !external && minimize {
                switch(h, true);
                if let Some(f) = self.flight.as_mut() {
                    f.pause.take();
                }
            }
            if let Some(f) = self.flight.as_mut() {
                f.start = Instant::now();
            }
        } else if !external {
            if minimize {
                ShowWindowAsync(h, SW_MINIMIZE);
            } else {
                ShowWindow(h, SW_RESTORE);
                SetForegroundWindow(h);
            }
        }
    }
    pub unsafe fn advance_flight(&mut self) {
        if let Some(f) = &mut self.flight {
            if f.handoff.is_some() {
                if f.handing_off() {
                    return;
                }
                self.flight.take();
                self.pending = true;
                return;
            }
            let t =
                (f.start.elapsed().as_secs_f32() / if f.restoring { 0.335 } else { 0.375 }).min(1.);
            let fg = GetForegroundWindow();
            let cancelled = !f.valid()
                || (f.restoring && IsIconic(f.target) == 0)
                || (f.restoring
                    && fg != f.focus
                    && fg != self.h
                    && fg != f.target
                    && !fg.is_null());
            if !cancelled {
                if t < 1. && f.draw(if f.restoring { 1. - t } else { t }) {
                    return;
                }
                f.finish();
                if f.handoff.is_some() {
                    return;
                }
            }
        }
        self.flight.take();

        self.pending = true;
    }
}
#[test]
fn trajectory_is_seamless_and_reversible() {
    let a = RECT {
        left: 10,
        top: 30,
        right: 1610,
        bottom: 940,
    };
    let b = RECT {
        left: 810,
        top: 860,
        right: 850,
        bottom: 900,
    };
    for k in 0..=100 {
        let t = k as f32 / 100.;
        let mut last = None;
        for i in 0..BANDS {
            let r = band(a, b, i, BANDS, t);
            assert!(r.right > r.left && r.bottom >= r.top);
            if let Some(y) = last {
                assert_eq!(r.top, y);
            }
            last = Some(r.bottom);
            if t <= FLAT {
                assert_eq!(r.left, a.left);
                assert_eq!(r.right, a.right);
            }
            if k == 100 {
                assert_eq!(r.left, b.left);
                assert_eq!(r.right, b.right);
            }
        }
    }
}
#[cfg(test)]
#[test]
fn compositor_can_animate_a_minimized_window() {
    unsafe {
        let class = w("RustDock.Glass.1");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: GetModuleHandleW(null()),
            lpszClassName: class.as_ptr(),
            ..zeroed()
        };
        RegisterClassW(&wc);
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w("STATIC").as_ptr(),
            w("RustDock animation test").as_ptr(),
            WS_OVERLAPPEDWINDOW,
            -3000,
            -2400,
            1520,
            856,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        assert!(!window.is_null());
        ShowWindow(window, SW_SHOWNOACTIVATE);
        let src = geometry(window).unwrap();
        let dst = RECT {
            left: -2800,
            top: -1800,
            right: -2750,
            bottom: -1750,
        };
        let mut old = 0i32;
        let get = DwmGetWindowAttribute(
            window,
            DWMWA_TRANSITIONS_FORCEDISABLED as u32,
            &mut old as *mut _ as _,
            4,
        );
        eprintln!(
            "Transitions get={get} previous={old}, animations enabled={}",
            motion::enabled()
        );
        if motion::enabled() {
            let f =
                Flight::new(window, src, dst, false, inset(window, src)).expect("register source");
            let overlay = f.overlay;
            eprintln!(
                "Bands: {} source size: {}x{}",
                f.thumbs.len(),
                f.size.cx,
                f.size.cy
            );
            assert_eq!(f.thumbs.len(), BANDS);
            let pause = NativePause::acquire(window).expect("per-window suppression");
            switch(window, true);
            drop(pause);
            assert_ne!(IsIconic(window), 0);
            let mut pulse = clock::Clock::new(window);
            let mut msg: MSG = zeroed();
            let mut measure = |f: &Flight| {
                let mut samples = vec![];
                let mut last = Instant::now();
                pulse.request();
                for k in 0..=54 {
                    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                        if msg.message == clock::FRAME {
                            break;
                        }
                        DispatchMessageW(&msg);
                    }
                    pulse.received();
                    if k < 54 {
                        pulse.request();
                    }
                    let t = k as f32 / 54.;
                    assert!(f.draw(if f.restoring { 1. - t } else { t }));
                    let now = Instant::now();
                    if k > 0 {
                        samples.push((now - last).as_secs_f64() * 1000.);
                    }
                    last = now;
                }
                samples.sort_by(f64::total_cmp);
                eprintln!(
                    "Restore={} 54 intervals {:.2}ms, median {:.2}ms p95 {:.2}ms",
                    f.restoring,
                    samples.iter().sum::<f64>(),
                    samples[27],
                    samples[51]
                );
            };
            measure(&f);
            drop(f);
            assert_eq!(IsWindow(overlay), 0);
            let mut f = Flight::new(window, src, dst, true, zeroed()).expect("minimized thumbnail");
            f.pause = Some(NativePause::acquire(window).expect("restore suppression"));
            eprintln!("Minimized source size: {}x{}", f.size.cx, f.size.cy);
            measure(&f);
            f.finish();
            assert_eq!(f.handoff, Some(2));
            if f.cover.is_none() && GetForegroundWindow() == window {
                assert!(f.handing_off());
                DwmFlush();
                assert!(f.handing_off());
                assert_eq!(IsWindowVisible(f.overlay), 0);
                DwmFlush();
                assert!(!f.handing_off());
            }
            drop(f);
            assert_eq!(IsIconic(window), 0);
        }
        DestroyWindow(window);
    }
}
#[test]
fn maximized_window_restores_once() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static MAX: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "system" fn count(h: HWND, m: u32, a: WPARAM, b: LPARAM) -> LRESULT {
        // Ignore zero-height notifications sent while Windows reorders the minimized shell window.
        if m == WM_SIZE
            && a == SIZE_MAXIMIZED as usize
            && (b & 65535) != 0
            && ((b >> 16) & 65535) != 0
        {
            MAX.fetch_add(1, Ordering::Relaxed);
        }
        DefWindowProcW(h, m, a, b)
    }
    unsafe {
        let name = w("RustDock.Test.Maximized");
        let instance = GetModuleHandleW(null());
        let class = WNDCLASSW {
            lpfnWndProc: Some(count),
            hInstance: instance,
            lpszClassName: name.as_ptr(),
            ..zeroed()
        };
        RegisterClassW(&class);
        let h = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            name.as_ptr(),
            name.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            512,
            360,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        assert!(!h.is_null());
        SetLayeredWindowAttributes(h, 0, 0, LWA_ALPHA);
        let pause = NativePause::acquire(h).unwrap();
        ShowWindow(h, SW_MAXIMIZE);
        assert_ne!(IsZoomed(h), 0);
        switch(h, true);
        assert_ne!(IsIconic(h), 0);
        drop(pause);
        MAX.store(0, Ordering::Relaxed);
        let restore = NativePause::acquire(h).unwrap();
        switch(h, false);
        drop(restore);
        let zoomed = IsZoomed(h);
        DestroyWindow(h);
        assert_ne!(zoomed, 0);
        assert_eq!(MAX.load(Ordering::Relaxed), 1);
    }
}

#[test]
#[ignore = "briefly displays a patterned test window"]
fn screen_swap() {
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let class = w("RustDock.Glass.1");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: GetModuleHandleW(null()),
            lpszClassName: class.as_ptr(),
            ..zeroed()
        };
        RegisterClassW(&wc);
        let h = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class.as_ptr(),
            w("Dock test").as_ptr(),
            WS_OVERLAPPEDWINDOW,
            170,
            120,
            820,
            555,
            null_mut(),
            null_mut(),
            wc.hInstance,
            null(),
        );
        let pattern = Surface::new(840, 600);
        for i in 0..84 {
            for j in 0..60 {
                pattern.fill(
                    i * 10,
                    j * 10,
                    10,
                    10,
                    0,
                    if (i + j) % 2 == 0 {
                        0xff2786ef
                    } else {
                        0xff213460
                    },
                );
            }
        }
        SetWindowLongPtrW(h, GWLP_USERDATA, pattern.dc as isize);
        let pause = NativePause::acquire(h).unwrap();
        ShowWindow(h, SW_SHOW);
        UpdateWindow(h);
        DwmFlush();
        DwmFlush();
        let r = geometry(h).unwrap();
        let screen = GetDC(null_mut());
        let snap = Surface::new(640, 400);
        let read = || {
            BitBlt(
                snap.dc,
                0,
                0,
                640,
                400,
                screen,
                250,
                220,
                SRCCOPY | CAPTUREBLT,
            );
            GdiFlush();
            std::slice::from_raw_parts(snap.data, 256000).to_vec()
        };
        let base = read();
        let check = |s: &str| {
            DwmFlush();
            let b = read();
            eprintln!(
                "{} diff {}% center {:x}",
                s,
                b.iter().zip(&base).filter(|(x, y)| *x != *y).count() / 2560,
                b[127999]
            );
        };
        let offset = inset(h, r);
        check("base");
        switch(h, true);
        let mut f = Flight::new(
            h,
            r,
            RECT {
                left: 700,
                top: 850,
                right: 750,
                bottom: 900,
            },
            true,
            offset,
        )
        .unwrap();
        eprintln!(
            "bounds {}x{} thumb {}x{}",
            r.right - r.left,
            r.bottom - r.top,
            f.size.cx,
            f.size.cy
        );
        f.pause = Some(pause);
        for k in (0..15).rev() {
            f.draw(k as f32 / 15.);
            DwmFlush();
        }
        check("end");
        let diff = || read().iter().zip(&base).filter(|(x, y)| *x != *y).count();
        DwmFlush();
        let before = diff();
        f.finish();
        UpdateWindow(h);
        let new = geometry(h).unwrap();
        eprintln!(
            "pos {},{} -> {},{} fg {}",
            r.left,
            r.top,
            new.left,
            new.top,
            GetForegroundWindow() == h
        );
        assert!(f.cover.is_some());
        check("restore");
        // Simulate an app clearing its client area on restore.
        let client = GetDC(h);
        PatBlt(client, 0, 0, 800, 500, WHITENESS);
        GdiFlush();
        DwmFlush();
        let flash = diff();
        BitBlt(client, 0, 0, 800, 500, pattern.dc, 0, 0, SRCCOPY);
        ReleaseDC(h, client);
        GdiFlush();
        eprintln!("Transient white frame: {flash} changed pixels");
        assert!(flash < 2560);
        f.handing_off();
        check("hold");
        f.handing_off();
        check("hide");
        while f.handing_off() {
            DwmFlush();
        }
        drop(f);
        check("drop");
        check("after");
        check("later");
        let after = diff();
        ReleaseDC(null_mut(), screen);
        DestroyWindow(h);
        assert!(
            before < 2560 && after < 2560,
            "before {before} after {after}"
        );
    }
}
