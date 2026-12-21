//! Genie: the foot reaches the icon while the top is still broad. The rest
//! of the window then travels down the same curved envelope, in either direction.
use super::*;

fn ease(t: f32) -> f32 {
    let x = t.clamp(0., 1.);
    x * x * (3. - 2. * x)
}
fn lerp(a: i32, b: i32, t: f32) -> i32 {
    a + ((b - a) as f32 * t).round() as i32
}
struct Funnel {
    source: RECT,
    tip: i32,
    top: i32,
    bottom: i32,
    travel: f32,
    pinch: f32,
}
impl Funnel {
    fn new(source: RECT, dst: RECT, t: f32) -> Self {
        let tip = (dst.left + dst.right) / 2;
        let foot = (dst.top + dst.bottom) / 2;
        let travel = ease((t - 0.31) / 0.69);
        let pinch = ease(t / 0.49);
        let top = lerp(source.top, foot - 2, travel);
        let bottom = lerp(source.bottom, foot, ease(t / 0.46)).max(top + 1);
        Self {
            source,
            tip,
            top,
            bottom,
            travel,
            pinch,
        }
    }
    fn edges(&self, y: i32) -> (i32, i32) {
        let (a, b) = self.edges_f(y);
        (a.round() as i32, b.round() as i32)
    }
    fn edges_f(&self, y: i32) -> (f32, f32) {
        let v = (y - self.top) as f32 / (self.bottom - self.top) as f32;
        let u = self.travel + (1. - self.travel) * v;
        let bend = self.pinch * ease(u);
        (
            self.source.left as f32 + (self.tip - 2 - self.source.left) as f32 * bend,
            self.source.right as f32 + (self.tip + 2 - self.source.right) as f32 * bend,
        )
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
#[cfg(test)]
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

// Only a bounded, short-lived image of the foreground window. No files,
// no compositor thumbnail fan-out and no frame-by-frame window region changes.
use std::rc::Rc;
// Temporarily omit our own layered window when the target intersects it.
// Restore its original capture policy before returning to the message loop.
struct CaptureGuard(HWND, u32);
impl Drop for CaptureGuard {
    fn drop(&mut self) {
        unsafe {
            SetWindowDisplayAffinity(self.0, self.1);
        }
    }
}
unsafe fn exclude_dock(dock: HWND, rect: &mut RECT) -> Option<CaptureGuard> {
    if dock.is_null() || IsWindowVisible(dock) == 0 {
        return None;
    }
    let mut bounds: RECT = zeroed();
    let mut overlap: RECT = zeroed();
    if GetWindowRect(dock, &mut bounds) == 0 || IntersectRect(&mut overlap, rect, &bounds) == 0 {
        return None;
    }
    let mut previous = 0;
    if GetWindowDisplayAffinity(dock, &mut previous) != 0
        && SetWindowDisplayAffinity(dock, WDA_EXCLUDEFROMCAPTURE) != 0
    {
        let guard = CaptureGuard(dock, previous);
        if DwmFlush() == 0 {
            return Some(guard);
        }
    }
    // Some compositors cannot exclude a layered window. Don't warp the dock
    // into the image in that case; leave the overlapping strip out instead.
    rect.bottom = bounds.top;
    None
}

pub struct Shot {
    rect: RECT,
    pid: u32,
    time: Instant,
    pixels: Surface,
    artwork: bool,
}
impl Shot {
    // A cold restore (already minimized when RustDock started) has no visible
    // pixels. Use the application's own artwork, never an unrelated window.
    unsafe fn artwork(h: HWND, app: &App, light: bool) -> Option<Rc<Self>> {
        let mut pid = 0;
        GetWindowThreadProcessId(h, &mut pid);
        if pid == 0 {
            return None;
        }
        let mut rect = geometry(h)?;
        let mut info: MONITORINFO = zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut info) == 0 {
            return None;
        }
        let work = info.rcMonitor;
        let mut visible: RECT = zeroed();
        if IntersectRect(&mut visible, &rect, &work) == 0 {
            rect = work
        } else {
            rect = visible
        }
        let w = rect.right - rect.left;
        let ht = rect.bottom - rect.top;
        if w < 48 || ht < 32 {
            return None;
        }
        let k = (720. / w as f32).min(480. / ht as f32).min(1.);
        let (pw, ph) = (
            (w as f32 * k).round().max(1.) as i32,
            (ht as f32 * k).round().max(1.) as i32,
        );
        let pixels = Surface::try_new(pw, ph)?;
        let color = if light { 0xffdae5f5 } else { 0xff232d41 };
        std::slice::from_raw_parts_mut(pixels.data, (pw * ph) as usize).fill(color);
        let d = (pw.min(ph) / 4).clamp(1, 96);
        app.draw_icon(&pixels, (pw - d) / 2, (ph - d) / 2, d, light);
        Some(Rc::new(Self {
            rect,
            pid,
            time: Instant::now(),
            pixels,
            artwork: true,
        }))
    }
    pub unsafe fn fresh(&self, h: HWND) -> bool {
        let mut pid = 0;
        GetWindowThreadProcessId(h, &mut pid);
        self.pid == pid && self.time.elapsed().as_secs() < 120
    }
    unsafe fn capture(h: HWND, rect: RECT, dock: HWND) -> Option<Rc<Self>> {
        if IsIconic(h) != 0 || GetForegroundWindow() != h {
            return None;
        }
        let mut visible: RECT = zeroed();
        let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let bounds = RECT {
            left,
            top,
            right: left + GetSystemMetrics(SM_CXVIRTUALSCREEN),
            bottom: top + GetSystemMetrics(SM_CYVIRTUALSCREEN),
        };
        if IntersectRect(&mut visible, &rect, &bounds) == 0 {
            return None;
        }
        let _guard = exclude_dock(dock, &mut visible);
        Self::capture_visible(h, visible)
    }
    unsafe fn capture_visible(h: HWND, rect: RECT) -> Option<Rc<Self>> {
        let focus = GetForegroundWindow();
        let (w, hgt) = (rect.right - rect.left, rect.bottom - rect.top);
        if w < 48 || hgt < 32 || w > 4096 || hgt > 4096 || w * hgt > 4200000 {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(h, &mut pid);
        if pid == 0 {
            return None;
        }
        let pixels = Surface::try_new(w, hgt)?;
        let mut bounds: RECT = zeroed();
        if GetWindowRect(h, &mut bounds) == 0 {
            return None;
        }
        // GPU-backed windows can return a successful but entirely black GDI
        // copy. Retry only the visible bounds of the active, unprotected HWND.
        let mut valid = false;
        for desktop in [false, true] {
            let owner = if desktop { null_mut() } else { h };
            if desktop {
                let mut affinity = 0;
                if focus != h
                    || GetForegroundWindow() != h
                    || IsIconic(h) != 0
                    || GetWindowDisplayAffinity(h, &mut affinity) == 0
                    || affinity != 0
                {
                    break;
                }
            }
            let dc = if desktop {
                GetDC(null_mut())
            } else {
                GetWindowDC(h)
            };
            if dc.is_null() {
                continue;
            }
            let (x, y) = if desktop {
                (rect.left, rect.top)
            } else {
                (rect.left - bounds.left, rect.top - bounds.top)
            };
            let ok = BitBlt(pixels.dc, 0, 0, w, hgt, dc, x, y, SRCCOPY);
            ReleaseDC(owner, dc);
            GdiFlush();
            if GetForegroundWindow() != focus {
                return None;
            }
            if ok == 0 {
                continue;
            }
            let data = std::slice::from_raw_parts_mut(pixels.data, (w * hgt) as usize);
            if !has_pixels(data) {
                continue;
            }
            for p in data {
                *p |= 0xff000000;
            }
            valid = true;
            break;
        }
        if !valid {
            return None;
        }
        Some(Rc::new(Self {
            rect,
            pid,
            time: Instant::now(),
            pixels,
            artwork: false,
        }))
    }
}
#[inline(always)]
fn sample(a: u32, b: u32, k: u32) -> u32 {
    let lo = ((a & 0xff00ff) * (256 - k) + (b & 0xff00ff) * k) >> 8;
    let hi = ((a & 0xff00) * (256 - k) + (b & 0xff00) * k) >> 8;
    0xff000000 | (lo & 0xff00ff) | (hi & 0xff00)
}
#[inline]
fn coverage(v: u32, a: f32) -> u32 {
    let k = (a.clamp(0., 1.) * 256.) as u32;
    (((v & 0xff00ff) * k >> 8) & 0xff00ff) | ((((v >> 8) & 0xff00ff) * k) & 0xff00ff00)
}
// Vectorize the horizontal resampling without assuming AVX2 on older PCs.
// Each gather index is clamped to the current input row before the load.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn vector_row(line: &[u32], dest: &mut [u32], mut u: i64, step: i64) {
    use std::arch::x86_64::*;
    let end = ((line.len() - 1) << 16) as i64;
    let mut chunks = dest.chunks_exact_mut(8);
    let strides = _mm256_mullo_epi32(
        _mm256_set1_epi32(step as i32),
        _mm256_setr_epi32(0, 1, 2, 3, 4, 5, 6, 7),
    );
    let zero = _mm256_setzero_si256();
    let max = _mm256_set1_epi32(line.len() as i32 - 1);
    let mask = _mm256_set1_epi32(0xff00ff);
    let green = _mm256_set1_epi32(0xff00);
    for block in chunks.by_ref() {
        let z = _mm256_min_epi32(
            _mm256_set1_epi32(end as i32),
            _mm256_max_epi32(zero, _mm256_add_epi32(_mm256_set1_epi32(u as i32), strides)),
        );
        let index = _mm256_srli_epi32::<16>(z);
        let right = _mm256_min_epi32(max, _mm256_add_epi32(index, _mm256_set1_epi32(1)));
        let a = _mm256_i32gather_epi32::<4>(line.as_ptr().cast(), index);
        let b = _mm256_i32gather_epi32::<4>(line.as_ptr().cast(), right);
        let k = _mm256_and_si256(_mm256_srli_epi32::<8>(z), _mm256_set1_epi32(255));
        let weight = _mm256_sub_epi32(_mm256_set1_epi32(256), k);
        let blend = |m| {
            _mm256_and_si256(
                m,
                _mm256_srli_epi32::<8>(_mm256_add_epi32(
                    _mm256_mullo_epi32(_mm256_and_si256(a, m), weight),
                    _mm256_mullo_epi32(_mm256_and_si256(b, m), k),
                )),
            )
        };
        let color = _mm256_or_si256(
            _mm256_set1_epi32(-16777216),
            _mm256_or_si256(blend(mask), blend(green)),
        );
        _mm256_storeu_si256(block.as_mut_ptr().cast(), color);
        u += step * 8;
    }
    scalar_row(line, chunks.into_remainder(), u, step);
}
fn scalar_row(line: &[u32], dest: &mut [u32], mut u: i64, step: i64) {
    let end = ((line.len() - 1) << 16) as i64;
    for pixel in dest {
        let z = u.clamp(0, end) as usize;
        let i = z >> 16;
        *pixel = sample(
            line[i],
            line[(i + 1).min(line.len() - 1)],
            ((z >> 8) & 255) as u32,
        );
        u += step;
    }
}
#[test]
#[cfg(target_arch = "x86_64")]
fn identical_rows() {
    if !is_x86_feature_detected!("avx2") {
        return;
    }
    let src = (0..1920u32)
        .map(|i| i.wrapping_mul(45671))
        .collect::<Vec<_>>();
    for w in [2, 7, 8, 11, 90, 333, 1891, 1920] {
        let mut a = vec![0; w];
        let mut b = vec![0; w];
        let step = (1920 << 16) / w as i64;
        scalar_row(&src, &mut a, -8000, step);
        unsafe {
            vector_row(&src, &mut b, -8000, step);
        }
        assert_eq!(a, b);
    }
}

pub struct Prepared {
    target: HWND,
    close: bool,
    shot: Rc<Shot>,
    _pause: Option<NativePause>,
}
impl Prepared {
    pub fn expired(&self) -> bool {
        self.shot.time.elapsed().as_millis() > 650
    }
}

pub struct Flight {
    pub target: HWND,
    overlay: HWND,
    dock: HWND,
    shot: Rc<Shot>,
    frame: Surface,
    source: RECT,
    destination: RECT,
    origin: POINT,
    start: Instant,
    pub restoring: bool,
    focus: HWND,
    handoff: Option<Instant>,
    pause: Option<NativePause>,
    waiting: bool,
    closing: bool,
}
impl Drop for Flight {
    fn drop(&mut self) {
        unsafe {
            if !self.overlay.is_null() {
                DestroyWindow(self.overlay);
            }
        }
    }
}
const DOWN: f32 = 0.440;
const UP: f32 = 0.405;
fn reverse_elapsed(elapsed: f32, restoring: bool) -> f32 {
    let (before, after) = if restoring { (UP, DOWN) } else { (DOWN, UP) };
    after * (1. - (elapsed / before).clamp(0., 1.))
}
#[test]
fn reverse_is_continuous() {
    for i in 0..=100 {
        let x = i as f32 / 100.;
        let y = reverse_elapsed(x * DOWN, false);
        assert!((1. - y / UP - x).abs() < 0.00001);
        assert!((reverse_elapsed(y, true) - x * DOWN).abs() < 0.00001);
    }
}
impl Flight {
    unsafe fn new(
        h: HWND,
        shot: Rc<Shot>,
        anchor: RECT,
        restoring: bool,
        dock: HWND,
    ) -> Option<Self> {
        let rect = shot.rect;
        let x = rect.left.min(anchor.left);
        let y = rect.top.min(anchor.top);
        let width = rect.right.max(anchor.right) - x;
        let height = rect.bottom.max(anchor.bottom) - y;
        if width <= 0
            || height <= 0
            || width > 5000
            || height > 4200
            || width * height > 5000000
            || anchor.top <= rect.top
        {
            return None;
        }
        let frame = Surface::try_new(width, height)?;
        let overlay = win(
            &w("RustDock.Glass.1"),
            WS_EX_LAYERED | WS_EX_TRANSPARENT,
            null_mut(),
        );
        if overlay.is_null() {
            return None;
        }
        let local = |mut r: RECT| {
            OffsetRect(&mut r, -x, -y);
            r
        };
        let f = Self {
            target: h,
            overlay,
            dock,
            shot,
            frame,
            source: local(rect),
            destination: local(anchor),
            origin: POINT { x, y },
            start: Instant::now(),
            restoring,
            focus: GetForegroundWindow(),
            handoff: None,
            pause: None,
            waiting: false,
            closing: false,
        };
        if !f.draw(if restoring { 1. } else { 0. }) {
            return None;
        }
        f.raise();
        Some(f)
    }
    unsafe fn render(&self, t: f32) -> Option<(POINT, SIZE)> {
        let curve = Funnel::new(self.source, self.destination, t);
        let height = curve.bottom - curve.top;
        let (l, r) = curve.edges(curve.top);
        let (l2, r2) = curve.edges(curve.bottom);
        let left = (l.min(l2) - 1).max(0);
        let right = (r.max(r2) + 1).min(self.frame.width);
        let width = right - left;
        if width <= 0 || height <= 0 || height > self.frame.height {
            return None;
        }
        let src = &self.shot.pixels;
        let sw = src.width as usize;
        let sh = src.height as usize;
        let stride = self.frame.width as usize;
        let data = std::slice::from_raw_parts(src.data, sw * sh);
        let out = std::slice::from_raw_parts_mut(self.frame.data, stride * height as usize);
        let mut prev = curve.edges_f(curve.top);
        for (j, row) in out.chunks_exact_mut(stride).enumerate() {
            let next = curve.edges_f(curve.top + j as i32 + 1);
            let x0 = (prev.0 + next.0) * 0.5 - left as f32;
            let x1 = (prev.1 + next.1) * 0.5 - left as f32;
            prev = next;
            let a = (x0.floor() as usize).min(width as usize);
            let b = (x1.ceil() as usize).min(width as usize);
            row[..a].fill(0);
            row[b..width as usize].fill(0);
            if b <= a {
                continue;
            }
            let sy = (((2 * j + 1) * sh) / (2 * height as usize)).min(sh - 1);
            let line = &data[sy * sw..(sy + 1) * sw];
            let dest = &mut row[a..b];
            if b - a == sw && x0 == a as f32 && x1 == b as f32 {
                dest.copy_from_slice(line);
                continue;
            }
            let step = (sw as f32 * 65536. / (x1 - x0).max(1.)) as i64;
            let u = ((a as f32 + 0.5 - x0) * step as f32) as i64 - 32768;
            #[cfg(target_arch = "x86_64")]
            if is_x86_feature_detected!("avx2") {
                vector_row(line, dest, u, step)
            } else {
                scalar_row(line, dest, u, step)
            }
            #[cfg(not(target_arch = "x86_64"))]
            scalar_row(line, dest, u, step);
            dest[0] = coverage(dest[0], a as f32 + 1. - x0);
            let last = dest.len() - 1;
            dest[last] = coverage(dest[last], x1 - (b - 1) as f32);
        }
        Some((
            POINT {
                x: self.origin.x + left,
                y: self.origin.y + curve.top,
            },
            SIZE {
                cx: width,
                cy: height,
            },
        ))
    }
    unsafe fn draw(&self, t: f32) -> bool {
        let Some((pos, size)) = self.render(t) else {
            return false;
        };
        let opacity = if self.shot.artwork {
            (195. * ease(t / 0.28)) as u8
        } else {
            255
        };
        self.present(&pos, &size, opacity)
    }
    unsafe fn present(&self, pos: *const POINT, size: *const SIZE, opacity: u8) -> bool {
        UpdateLayeredWindow(
            self.overlay,
            null_mut(),
            pos,
            size,
            self.frame.dc,
            &POINT { x: 0, y: 0 },
            0,
            &BLENDFUNCTION {
                BlendOp: 0,
                BlendFlags: 0,
                SourceConstantAlpha: opacity,
                AlphaFormat: AC_SRC_ALPHA as u8,
            },
            ULW_ALPHA,
        ) != 0
    }
    unsafe fn valid(&self) -> bool {
        let mut pid = 0;
        GetWindowThreadProcessId(self.target, &mut pid);
        self.shot.pid == pid && IsWindowVisible(self.target) != 0
    }
    unsafe fn finish(&mut self) {
        if self.restoring && self.valid() && IsIconic(self.target) != 0 {
            let ok = self.draw(0.);
            restore(self.target);
            self.raise();
            if ok && !self.shot.artwork {
                self.handoff = Some(Instant::now());
            }
        }
    }
    unsafe fn raise(&self) {
        let flags = SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOMOVE;
        let above = if !self.dock.is_null() && IsWindowVisible(self.dock) != 0 {
            SetWindowPos(self.dock, HWND_TOPMOST, 0, 0, 0, 0, flags);
            self.dock
        } else {
            HWND_TOPMOST
        };
        SetWindowPos(self.overlay, above, 0, 0, 0, 0, flags | SWP_SHOWWINDOW);
    }
    unsafe fn handing_off(&self) -> bool {
        let Some(s) = self.handoff else { return false };
        let ms = s.elapsed().as_millis();
        if ms > 160 || !self.valid() {
            return false;
        }
        if IsIconic(self.target) != 0 {
            return true;
        }
        if ms < 45 {
            if GetWindow(self.overlay, GW_HWNDPREV) == self.target {
                self.raise();
            }
            return true;
        }
        if ms >= 105 {
            return false;
        }
        self.present(
            std::ptr::null(),
            std::ptr::null(),
            ((105 - ms) * 255 / 60) as u8,
        )
    }
}
unsafe fn restore(h: HWND) {
    let mut wp: WINDOWPLACEMENT = zeroed();
    wp.length = size_of::<WINDOWPLACEMENT>() as u32;
    let cmd = if GetWindowPlacement(h, &mut wp) != 0 && wp.flags & WPF_RESTORETOMAXIMIZED != 0 {
        SW_SHOWMAXIMIZED
    } else {
        SW_RESTORE
    };
    if GetWindowThreadProcessId(h, null_mut()) == GetCurrentThreadId() {
        ShowWindow(h, cmd);
    } else {
        ShowWindowAsync(h, cmd);
    }
    SetForegroundWindow(h);
}

impl Dock {
    pub unsafe fn travel(&mut self, h: HWND, i: usize, minimize: bool, external: bool) {
        // A minimize initiated outside the dock may already be in progress.
        // Never resubmit it or synthesize artwork after the real window disappeared.
        if external
            && (!minimize
                || self.flight.is_some()
                || IsIconic(h) != 0
                || GetForegroundWindow() != h)
        {
            return;
        }
        // Reverse in place if the user clicks again mid-flight. Reusing the
        // same frame avoids a gap and a second full-size capture.
        if let Some(f) = self.flight.as_mut() {
            if !f.closing
                && f.target == h
                && f.handoff.is_none()
                && !minimize
                && IsIconic(h) != 0
                && f.valid()
            {
                let elapsed = if f.waiting {
                    0.
                } else {
                    f.start.elapsed().as_secs_f32()
                };
                let reverse = reverse_elapsed(elapsed, f.restoring);
                if !f.restoring {
                    if f.pause.is_none() {
                        f.pause = NativePause::acquire(h);
                    }
                    self.origins.remove(&(h as usize));
                } else {
                    if self
                        .origins
                        .values()
                        .map(|s| s.pixels.width * s.pixels.height * 4)
                        .sum::<i32>()
                        + f.shot.pixels.width * f.shot.pixels.height * 4
                        > 24 * 1024 * 1024
                        || self.origins.len() >= 4
                    {
                        self.origins.clear();
                    }
                    self.origins.insert(h as usize, f.shot.clone());
                    f.pause.take();
                }
                f.restoring = !f.restoring;
                f.focus = GetForegroundWindow();
                f.waiting = false;
                f.start = Instant::now() - std::time::Duration::from_secs_f32(reverse);
                return;
            }
        }
        self.flight.take();
        if !minimize && IsIconic(h) == 0 {
            SetForegroundWindow(h);
            return;
        }
        self.hide_preview();
        self.away = Instant::now();
        let cx = self.left + self.center(i);
        let cy = self.bottom - self.bar / 2;
        let anchor = RECT {
            left: cx - 12,
            right: cx + 12,
            top: cy - 12,
            bottom: cy + 12,
        };
        let mut affinity = 0;
        let allowed = motion::enabled() && IsHungAppWindow(h) == 0;
        let can_capture = GetWindowDisplayAffinity(h, &mut affinity) != 0 && affinity == 0;
        let key = h as usize;
        if allowed {
            let shot = if !can_capture {
                self.origins.remove(&key);
                None
            } else if minimize {
                self.origins.remove(&key);
                geometry(h).and_then(|r| Shot::capture(h, r, self.h))
            } else {
                self.origins.remove(&key).filter(|s| {
                    s.fresh(h)
                        && MonitorFromRect(&s.rect, MONITOR_DEFAULTTONULL)
                            == MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST)
                })
            };
            if external && shot.is_none() {
                return;
            }
            let shot = shot.or_else(|| Shot::artwork(h, &self.apps[i], self.light));
            if let Some(shot) = shot {
                if let Some(pause) = NativePause::acquire(h) {
                    if let Some(mut f) = Flight::new(h, shot.clone(), anchor, !minimize, self.h) {
                        f.pause = Some(pause);
                        if minimize {
                            // Limit retained frames to 24 MiB, discarding the oldest first.
                            let bytes = |s: &Shot| s.pixels.width * s.pixels.height * 4;
                            while self.origins.values().map(|s| bytes(s)).sum::<i32>()
                                + bytes(&shot)
                                > 24 * 1024 * 1024
                                || self.origins.len() >= 4
                            {
                                let Some(old) = self
                                    .origins
                                    .iter()
                                    .min_by_key(|(_, s)| s.time)
                                    .map(|(k, _)| *k)
                                else {
                                    break;
                                };
                                self.origins.remove(&old);
                            }
                            self.origins.insert(key, shot);
                            f.waiting = true;
                            if !external {
                                ShowWindowAsync(h, SW_MINIMIZE);
                            }
                        }
                        f.start = Instant::now();
                        self.flight = Some(f);
                        return;
                    }
                }
            }
        }
        if external {
            return;
        }
        if minimize {
            ShowWindowAsync(h, SW_MINIMIZE);
        } else {
            restore(h);
        }
    }

    pub unsafe fn prepare_caption(&mut self, h: HWND, p: POINT, client_close: bool) {
        if self.flight.is_some()
            || h != GetForegroundWindow()
            || IsIconic(h) != 0
            || !motion::enabled()
        {
            return;
        }
        let Some(r) = geometry(h) else { return };
        let close = if client_close {
            true
        } else {
            let dpi = windows_sys::Win32::UI::HiDpi::GetDpiForWindow(h).max(96) as i32;
            if p.y < r.top
                || p.y > r.top + 60 * dpi / 96
                || (p.x < r.right - 190 * dpi / 96 && p.x > r.left + 190 * dpi / 96)
            {
                return;
            }
            let pos = ((p.y as u16 as u32) << 16) | (p.x as u16 as u32);
            let mut hit = 0;
            if SendMessageTimeoutW(
                h,
                WM_NCHITTEST,
                0,
                pos as isize,
                SMTO_BLOCK | SMTO_ABORTIFHUNG,
                5,
                &mut hit,
            ) == 0
            {
                return;
            }
            match hit as u32 {
                HTMINBUTTON => false,
                HTCLOSE => true,
                _ => return,
            }
        };
        let mut affinity = 0;
        if GetWindowDisplayAffinity(h, &mut affinity) == 0
            || affinity != 0
            || IsHungAppWindow(h) != 0
        {
            return;
        }
        if let Some(shot) = Shot::capture(h, r, self.h) {
            self.prepared = None;
            self.prepared = Some(Prepared {
                target: h,
                close,
                shot,
                _pause: NativePause::acquire(h),
            });
        }
    }
    pub unsafe fn caption_transition(&mut self, h: HWND, close: bool) -> bool {
        let Some(item) = self.prepared.as_ref() else {
            return false;
        };
        if item.target != h || item.close != close || item.expired() || self.flight.is_some() {
            return false;
        }
        let Some(item) = self.prepared.take() else {
            return false;
        };
        if close {
            if IsWindowVisible(h) != 0 {
                return false;
            }
            let mut anchor = item.shot.rect;
            anchor.top = anchor.bottom - 1;
            if let Some(mut f) = Flight::new(h, item.shot, anchor, false, self.h) {
                f.closing = true;
                self.flight = Some(f);
                return true;
            }
        } else if let Some(i) = self.apps.iter().position(|a| a.wins.contains(&h)) {
            let mut pid = 0;
            GetWindowThreadProcessId(h, &mut pid);
            if pid != item.shot.pid {
                return false;
            }
            let cx = self.left + self.center(i);
            let cy = self.bottom - self.bar / 2;
            let anchor = RECT {
                left: cx - 12,
                top: cy - 12,
                right: cx + 12,
                bottom: cy + 12,
            };
            if let Some(mut f) = Flight::new(h, item.shot.clone(), anchor, false, self.h) {
                f.waiting = true;
                f.pause = item._pause;
                if self
                    .origins
                    .values()
                    .map(|s| s.pixels.width * s.pixels.height * 4)
                    .sum::<i32>()
                    + item.shot.pixels.width * item.shot.pixels.height * 4
                    <= 24 * 1024 * 1024
                    && self.origins.len() < 4
                {
                    self.origins.insert(h as usize, item.shot);
                }
                self.flight = Some(f);
                return true;
            }
        }
        false
    }
    pub unsafe fn close_with_fade(&mut self, h: HWND, pid: u32) {
        let mut affinity = 0;
        let candidate = if self.flight.is_none()
            && motion::enabled()
            && GetForegroundWindow() == h
            && IsIconic(h) == 0
            && IsHungAppWindow(h) == 0
            && GetWindowDisplayAffinity(h, &mut affinity) != 0
            && affinity == 0
        {
            geometry(h)
                .and_then(|r| Shot::capture(h, r, self.h))
                .filter(|s| s.pid == pid)
        } else {
            None
        };
        if let Some(shot) = candidate {
            let mut anchor = shot.rect;
            anchor.top = anchor.bottom - 1;
            if let Some(mut f) = Flight::new(h, shot, anchor, false, self.h) {
                f.closing = true;
                f.waiting = true;
                f.pause = NativePause::acquire(h);
                if tray::close_app(h, pid) {
                    f.start = Instant::now();
                    self.flight = Some(f);
                }
                return;
            }
        }
        tray::close_app(h, pid);
    }
    pub unsafe fn advance_flight(&mut self) {
        if let Some(f) = &mut self.flight {
            if f.closing {
                if f.waiting && f.valid() {
                    // A save prompt, a veto or a slow app must immediately regain its UI.
                    if f.start.elapsed().as_millis() < 75 && GetForegroundWindow() == f.target {
                        return;
                    }
                } else {
                    if f.waiting {
                        f.pause.take();
                        f.waiting = false;
                        f.start = Instant::now();
                    }
                    let alpha = close_alpha(f.start.elapsed().as_secs_f32());
                    if alpha > 0 && f.present(null(), null(), alpha) {
                        return;
                    }
                }
            } else if f.handoff.is_some() {
                if f.handing_off() {
                    return;
                }
            } else if f.valid() {
                if f.waiting && IsIconic(f.target) == 0 {
                    if f.start.elapsed().as_millis() < 120 {
                        return;
                    }
                } else {
                    if f.waiting {
                        f.pause.take();
                        f.waiting = false;
                        f.start = Instant::now();
                    }
                    let fg = GetForegroundWindow();
                    let cancelled = IsIconic(f.target) == 0
                        || (f.restoring
                            && fg != f.focus
                            && fg != self.h
                            && fg != f.target
                            && !fg.is_null());
                    if !cancelled {
                        let t =
                            f.start.elapsed().as_secs_f32() / if f.restoring { UP } else { DOWN };
                        if t < 1. && f.draw(if f.restoring { 1. - t } else { t }) {
                            return;
                        }
                        f.finish();
                        if f.handoff.is_some() {
                            return;
                        }
                    }
                }
            }
        }
        self.flight.take();
        self.away = Instant::now();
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
    let start = Funnel::new(a, b, 0.);
    assert_eq!(start.edges(a.top), (a.left, a.right));
    assert_eq!(start.edges(a.bottom), (a.left, a.right));
    let mid = Funnel::new(a, b, 0.49);
    let (l, r) = mid.edges(mid.top);
    assert!(r - l > 1300);
    assert_eq!(mid.edges(mid.bottom), (828, 832));
    for k in 0..=1000 {
        let c = Funnel::new(a, b, k as f32 / 1000.);
        assert!(c.bottom > c.top);
        let mut width = 1600;
        for y in c.top..=c.bottom {
            let (l, r) = c.edges(y);
            assert!(r > l && r - l <= width);
            width = r - l;
        }
    }
    let end = Funnel::new(a, b, 1.);
    assert_eq!(end.edges(end.top), (828, 832));
    assert_eq!(end.bottom - end.top, 2);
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
        check("base");
        SetForegroundWindow(h);
        DwmFlush();
        // Exercise a partial overlap with a separate, high-contrast dock.
        let dock = win(&class, WS_EX_LAYERED, null_mut());
        let marker = Surface::new(320, 64);
        marker.fill(0, 0, 320, 64, 0, 0xffff00ff);
        marker.show(dock, 910, 590);
        ShowWindow(dock, SW_SHOWNOACTIVATE);
        let sample = Surface::new(1, 1);
        let dock_pixel = || {
            DwmFlush();
            assert_ne!(
                BitBlt(
                    sample.dc,
                    0,
                    0,
                    1,
                    1,
                    screen,
                    940,
                    604,
                    SRCCOPY | CAPTUREBLT
                ),
                0
            );
            GdiFlush();
            *sample.data & 0xffffff
        };
        let magenta = dock_pixel();
        assert!(magenta & 0xff00ff >= 0xf000f0 && magenta & 0xff00 < 0x1000);
        assert_eq!(dock_pixel(), magenta);
        let mut separate = RECT {
            left: 10,
            top: 20,
            right: 600,
            bottom: 540,
        };
        assert!(exclude_dock(dock, &mut separate).is_none());
        assert_eq!(separate.bottom, 540);
        let mut overlap = r;
        let shot = {
            let _guard = exclude_dock(dock, &mut overlap);
            assert_ne!(dock_pixel(), magenta);
            Shot::capture_visible(h, overlap).expect("capture visible test pattern")
        };
        assert_eq!(dock_pixel(), magenta);
        assert_eq!(shot.rect.bottom, r.bottom);
        let anchor = RECT {
            left: 700,
            right: 750,
            top: 850,
            bottom: 900,
        };
        let down = Flight::new(h, shot.clone(), anchor, false, dock).unwrap();
        switch(h, true);
        for k in 0..30 {
            assert!(down.draw(k as f32 / 30.));
            assert_eq!(dock_pixel(), magenta);
            DwmFlush();
        }
        drop(down);
        let mut f = Flight::new(h, shot, anchor, true, dock).unwrap();
        f.pause = Some(pause);
        assert!(f.draw(0.49));
        let curve = Funnel::new(f.source, f.destination, 0.49);
        let (pos, _) = f.render(0.49).unwrap();
        for y in curve.top + 2..curve.bottom - 3 {
            let (l, r) = curve.edges(y);
            let line = f.frame.data.add(((y - curve.top) * f.frame.width) as usize);
            let center = (l + r) / 2 - (pos.x - f.origin.x);
            assert_eq!(*line.add(center as usize) >> 24, 255);
        }
        for k in (0..15).rev() {
            f.draw(k as f32 / 15.);
            assert_eq!(dock_pixel(), magenta);
            DwmFlush();
        }
        check("end");
        let diff = || read().iter().zip(&base).filter(|(x, y)| *x != *y).count();
        DwmFlush();
        let before = diff();
        f.finish();
        let mut msg: MSG = zeroed();
        while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
            DispatchMessageW(&msg);
        }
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
        assert!(f.handoff.is_some());
        assert!(f.handing_off());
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
        DestroyWindow(dock);
        let after = diff();
        ReleaseDC(null_mut(), screen);
        DestroyWindow(h);
        assert!(
            before < 2560 && after < 2560,
            "before {before} after {after}"
        );
    }
}

#[test]
fn stress_funnel() {
    unsafe {
        let mut all = vec![];
        for (w, h, tip) in [
            (1920, 1080, 320),
            (1920, 1080, 1710),
            (820, 550, 955),
            (440, 290, 10),
            (2560, 1440, 1280),
        ] {
            let src = RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            };
            let pixels = Surface::new(w, h);
            for (i, p) in std::slice::from_raw_parts_mut(pixels.data, (w * h) as usize)
                .iter_mut()
                .enumerate()
            {
                *p = 0xff000000 | ((i as u32 * 31) & 0xffffff);
            }
            let dest = RECT {
                left: tip - 2,
                right: tip + 2,
                top: h - 20,
                bottom: h - 16,
            };
            let f = Flight {
                target: null_mut(),
                overlay: null_mut(),
                dock: null_mut(),
                shot: Rc::new(Shot {
                    pid: 0,
                    rect: src,
                    time: Instant::now(),
                    pixels,
                    artwork: false,
                }),
                frame: Surface::new(w.max(tip + 2), h),
                origin: zeroed(),
                source: src,
                destination: dest,
                start: Instant::now(),
                restoring: false,
                focus: null_mut(),
                handoff: None,
                pause: None,
                waiting: false,
                closing: false,
            };
            let mut samples = vec![];
            for k in (0..=60).chain((0..60).rev()) {
                let t = k as f32 / 60.;
                let begin = Instant::now();
                let (pos, sz) = f.render(t).unwrap();
                samples.push(begin.elapsed().as_secs_f64() * 1000.);
                let bend = Funnel::new(src, dest, t);
                for y in 0..sz.cy {
                    let (l, r) = bend.edges(y + pos.y);
                    let mid = (l + r) / 2 - pos.x;
                    assert!(mid >= 0 && mid < sz.cx);
                    assert_eq!(
                        *f.frame.data.add((y * f.frame.width + mid) as usize) >> 24,
                        255
                    );
                }
            }
            all.extend_from_slice(&samples);
            samples.sort_by(f64::total_cmp);
            eprintln!(
                "render {w}x{h} median {:.2} ms p95 {:.2} max {:.2}",
                samples[60], samples[114], samples[120]
            );
        }
        assert_eq!(all.len(), 605);
    }
}

// A successful BitBlt on a GPU surface can still contain no RGB data.
fn has_pixels(pixels: &[u32]) -> bool {
    pixels.iter().step_by(71).any(|p| p & 0xffffff != 0)
}
#[test]
fn black_gpu_frame_is_not_a_capture() {
    assert!(!has_pixels(&[0xff000000; 1024]));
    assert!(!has_pixels(&[0; 1024]));
    assert!(has_pixels(&[0xff131824; 1024]));
}

fn close_alpha(elapsed: f32) -> u8 {
    (255. * (1. - (elapsed / 0.135).clamp(0., 1.)).powi(2)).round() as u8
}
#[test]
fn close_fades_without_rebound() {
    assert_eq!(close_alpha(0.), 255);
    assert_eq!(close_alpha(0.135), 0);
    assert!(
        (1..200).all(|ms| close_alpha(ms as f32 / 1000.) <= close_alpha((ms - 1) as f32 / 1000.))
    );
}
