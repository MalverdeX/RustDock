use super::*;
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Target {
    pub hwnd: HWND,
    pub pid: u32,
    pub close: bool,
}
struct Card {
    h: HWND,
    pid: u32,
    title: String,
    thumb: isize,
}
impl Drop for Card {
    fn drop(&mut self) {
        if self.thumb != 0 {
            unsafe {
                DwmUnregisterThumbnail(self.thumb);
            }
        }
    }
}
#[derive(Default)]
pub struct Gallery {
    cards: Vec<Card>,
    surface: Option<Surface>,
    left: i32,
    top: i32,
    cols: usize,
    cell: i32,
    row: i32,
    head: i32,
    offset: usize,
    hover: Option<Target>,
    pressed: Option<Target>,
    seen: Option<Instant>,
    pub source: Option<usize>,
    pub explicit: bool,
}
fn grid(n: usize, w: i32, h: i32, s: f32) -> (usize, usize, i32, i32) {
    let mut cols = n.min((w / (225. * s) as i32).max(1) as usize);
    let maxcols = (w / (146. * s) as i32).max(1) as usize;
    let maxrows = (h / (114. * s) as i32).max(1) as usize;
    while cols < maxcols && n > cols * maxrows {
        cols += 1;
    }
    let rows = n.div_ceil(cols).min(maxrows);
    let cw = (w / cols as i32).min((236. * s) as i32);
    let ch = (h / rows as i32).min(cw * 3 / 5 + (32. * s) as i32);
    (cols, rows, cw, ch)
}
impl Gallery {
    pub fn active(&self) -> bool {
        self.source.is_some()
    }
    pub unsafe fn clear(&mut self, window: HWND) {
        if self.active() {
            if GetCapture() == window {
                ReleaseCapture();
            }
            ShowWindow(window, SW_HIDE);
            SetWindowLongPtrW(window, GWLP_USERDATA, 0);
        }
        *self = Self::default();
    }
    pub fn matches(&self, apps: &[App]) -> bool {
        self.source.and_then(|i| apps.get(i)).is_some_and(|a| {
            a.wins.len() == self.cards.len() && self.cards.iter().all(|c| a.wins.contains(&c.h))
        })
    }
    pub fn inside(&self, p: POINT) -> bool {
        self.surface.as_ref().is_some_and(|s| {
            p.x >= self.left
                && p.x < self.left + s.width
                && p.y >= self.top
                && p.y < self.top + s.height
        })
    }
    pub fn corridor(&self, p: POINT) -> bool {
        self.surface.as_ref().is_some_and(|c| {
            p.y >= self.top + c.height && p.x >= self.left && p.x < self.left + c.width
        })
    }
    pub fn keep(&mut self, p: POINT, icon: bool) -> bool {
        if !self.active() {
            return false;
        }
        if self.inside(p) || icon {
            self.seen = Some(Instant::now());
            return true;
        }
        self.seen.is_some_and(|t| t.elapsed().as_millis() < 310)
    }
    fn capacity(&self) -> usize {
        self.cols * ((self.surface.as_ref().unwrap().height - 16) / self.row) as usize
    }
    fn target(&self, p: POINT) -> Option<Target> {
        if !self.inside(p) {
            return None;
        }
        let x = p.x - self.left - 8;
        let y = p.y - self.top - 8;
        if x < 4
            || y < 4
            || x >= self.cell * self.cols as i32
            || x % self.cell < 4
            || x % self.cell >= self.cell - 4
            || y % self.row < 4
            || y % self.row >= self.row - 4
        {
            return None;
        }
        let slot = y as usize / self.row as usize * self.cols + x as usize / self.cell as usize;
        if slot >= self.capacity() {
            return None;
        }
        let c = self.cards.get(self.offset + slot)?;
        Some(Target {
            hwnd: c.h,
            pid: c.pid,
            close: x % self.cell >= self.cell - self.head - 4 && y % self.row < self.head + 4,
        })
    }
    pub unsafe fn begin(
        &mut self,
        window: HWND,
        i: usize,
        wins: &[HWND],
        area: RECT,
        anchor: i32,
        bottom: i32,
        scale: f32,
        light: bool,
    ) {
        if wins.is_empty() {
            return;
        }
        self.clear(window);
        let s = scale.clamp(0.8, 1.7);
        let (cols, rows, cw, ch) = grid(
            wins.len(),
            (area.right - area.left - 48).max(180),
            (bottom - area.top - 40).max(140),
            s,
        );
        self.cols = cols;
        self.row = ch;
        self.cell = cw;
        self.head = (32. * s) as i32;
        let width = 16 + cw * cols as i32;
        let height = 16 + ch * rows as i32;
        self.left =
            (anchor - width / 2).clamp(area.left + 6, (area.right - width - 6).max(area.left + 6));
        self.top = bottom - height;
        self.surface = Some(Surface::new(width, height));
        self.source = Some(i);
        self.seen = Some(Instant::now());
        for (k, &h) in wins.iter().enumerate() {
            let mut pid = 0;
            GetWindowThreadProcessId(h, &mut pid);
            let mut b = [0; 256];
            let len = GetWindowTextW(h, b.as_mut_ptr(), 256);
            let title = if len > 0 {
                String::from_utf16_lossy(&b[..len as usize])
            } else {
                format!("Ventana {}", k + 1)
            };
            self.cards.push(Card {
                h,
                pid,
                title,
                thumb: 0,
            });
        }
        let r = (26. * s) as i32;
        SetWindowRgn(
            window,
            CreateRoundRectRgn(0, 0, width + 1, height + 1, r, r),
            0,
        );
        SetWindowLongPtrW(
            window,
            GWLP_USERDATA,
            self.surface.as_ref().unwrap().dc as isize,
        );
        SetWindowPos(
            window,
            HWND_TOPMOST,
            self.left,
            self.top,
            width,
            height,
            SWP_NOACTIVATE,
        );
        self.render(window, light, true);
        SetWindowPos(
            window,
            HWND_TOPMOST,
            self.left,
            self.top,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        InvalidateRect(window, null(), 1);
        UpdateWindow(window);
    }
    unsafe fn render(&mut self, window: HWND, light: bool, register: bool) {
        let capacity = self.capacity();
        let c = self.surface.as_ref().unwrap();
        let ui = control::Paint::new(c, 1., light);
        let fg = ui.fg;
        c.fill(
            0,
            0,
            c.width,
            c.height,
            0,
            if light { 0xffe1e8f7 } else { 0xff1b2030 },
        );
        ui.rect(
            0.,
            0.,
            c.width as f32,
            c.height as f32,
            self.head as f32 * 0.42,
            ui.sub,
            0.33,
            1.,
        );
        let head = self.head;
        for (idx, item) in self.cards.iter_mut().enumerate() {
            if register && item.thumb != 0 {
                DwmUnregisterThumbnail(item.thumb);
                item.thumb = 0;
            }
            if idx < self.offset || idx >= self.offset + capacity {
                continue;
            }
            let k = idx - self.offset;
            let x = 8 + (k % self.cols) as i32 * self.cell;
            let y = 8 + (k / self.cols) as i32 * self.row;
            let selected = self.hover.is_some_and(|t| t.hwnd == item.h);
            let red = selected && self.hover.unwrap().close;
            let a = self.cell - 8;
            let b = self.row - 8;
            ui.card(
                (x + 4) as f32,
                (y + 4) as f32,
                a as f32,
                b as f32,
                head as f32 * 0.37,
                if selected { 1. } else { 0. },
            );
            ui.label(
                x + 14,
                y + 4,
                a - head - 12,
                head,
                head * 44 / 100,
                600,
                false,
                &item.title,
                fg,
            );
            let cx = (x + self.cell - 4 - head / 2) as f32;
            let cy = (y + 4 + head / 2) as f32;
            let r = head as f32 * 0.34;
            ui.rect(
                cx - r,
                cy - r,
                r * 2.,
                r * 2.,
                r,
                if red { 0xdf3952 } else { fg },
                if red { 1. } else { 0.09 },
                0.,
            );
            ui.symbol(
                25,
                cx,
                cy,
                head as f32 * 0.5,
                if red { 0xffffff } else { fg },
            );
            let left = x + 10;
            let top = y + head + 4;
            let w = self.cell - 20;
            let h = self.row - head - 14;
            c.fill(
                left,
                top,
                w,
                h,
                5,
                if light { 0xffdce5ef } else { 0xff171a20 },
            );
            if register {
                let mut thumb = 0;
                if DwmRegisterThumbnail(window, item.h, &mut thumb) == 0 {
                    let mut size: SIZE = zeroed();
                    DwmQueryThumbnailSourceSize(thumb, &mut size);
                    let scale =
                        (w as f32 / size.cx.max(1) as f32).min(h as f32 / size.cy.max(1) as f32);
                    let tw = (size.cx as f32 * scale) as i32;
                    let th = (size.cy as f32 * scale) as i32;
                    let l = left + (w - tw) / 2;
                    let t = top + (h - th) / 2;
                    let attrs = DWM_THUMBNAIL_PROPERTIES {
                        dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
                        rcDestination: RECT {
                            left: l,
                            top: t,
                            right: l + tw,
                            bottom: t + th,
                        },
                        fVisible: 1,
                        opacity: 255,
                        ..zeroed()
                    };
                    if tw > 0 && th > 0 && DwmUpdateThumbnailProperties(thumb, &attrs) == 0 {
                        item.thumb = thumb;
                    } else {
                        DwmUnregisterThumbnail(thumb);
                    }
                }
            }
            if item.thumb == 0 {
                ui.label(
                    left,
                    top,
                    w,
                    h,
                    head * 40 / 100,
                    400,
                    true,
                    "Abrir ventana",
                    fg,
                );
            }
        }
        if self.cards.len() > capacity {
            let span = c.height - 24;
            let total = self.cards.len().div_ceil(self.cols) as i32;
            let pos = self.offset as i32 / self.cols as i32;
            c.fill(
                c.width - 7,
                12 + span * pos / total,
                4,
                (span * (capacity / self.cols) as i32 / total).max(6),
                2,
                0xff42c5ff,
            );
        }
        InvalidateRect(window, null(), 0);
        UpdateWindow(window);
    }
    // Exercise hit testing and selection without activating or closing real windows.
    pub unsafe fn verify(&mut self, window: HWND, light: bool) -> (usize, usize) {
        let visible = self.capacity().min(self.cards.len());
        for slot in 0..visible {
            let p = POINT {
                x: self.left + 8 + (slot % self.cols) as i32 * self.cell + self.cell / 2,
                y: self.top + 8 + (slot / self.cols) as i32 * self.row + self.row / 2,
            };
            assert_eq!(WindowFromPoint(p), window);
            self.input(window, WM_LBUTTONDOWN, p, 0, light);
            let pick = self.input(window, WM_LBUTTONUP, p, 0, light).unwrap();
            assert_eq!(pick.hwnd, self.cards[slot].h);
            assert_eq!(pick.pid, self.cards[slot].pid);
            assert!(!pick.close);
        }
        (visible, self.cards.iter().filter(|c| c.thumb != 0).count())
    }
    pub unsafe fn input(
        &mut self,
        window: HWND,
        m: u32,
        p: POINT,
        delta: i32,
        light: bool,
    ) -> Option<Target> {
        if !self.active() {
            return None;
        }
        let hit = self.target(p);
        match m {
            WM_MOUSEMOVE => {
                if self.hover != hit {
                    self.hover = hit;
                    self.render(window, light, false);
                }
            }
            WM_LBUTTONDOWN => {
                self.pressed = hit;
                SetCapture(window);
            }
            WM_LBUTTONUP => {
                let valid = GetCapture() == window;
                ReleaseCapture();
                let pressed = self.pressed.take();
                if valid && hit == pressed {
                    return hit;
                }
            }
            WM_MOUSEWHEEL | WM_APP_WHEEL => {
                let max = self
                    .cards
                    .len()
                    .div_ceil(self.cols)
                    .saturating_sub(self.capacity() / self.cols)
                    * self.cols;
                let old = self.offset;
                self.offset = if delta > 0 {
                    old.saturating_sub(self.cols)
                } else {
                    (old + self.cols).min(max)
                };
                if old != self.offset {
                    self.hover = None;
                    self.pressed = None;
                    self.render(window, light, true);
                }
            }
            _ => {}
        }
        None
    }
}
const WM_APP_WHEEL: u32 = WM_APP + 2;
#[test]
fn grid_limits() {
    for n in 1..=100 {
        for (w, h) in [(760, 410), (1850, 880), (3200, 1700)] {
            let (cols, rows, x, y) = grid(n, w, h, 1.25);
            assert!(cols * x as usize <= w as usize && rows * y as usize <= h as usize);
            if n <= 8 && w > 1000 {
                assert!(cols * rows >= n)
            }
        }
    }
}
#[test]
fn three_native_windows_have_independent_targets() {
    unsafe {
        let class = w("STATIC");
        let make = || {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class.as_ptr(),
                w("RustDock test").as_ptr(),
                WS_POPUP,
                -3000,
                -3000,
                380,
                240,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            )
        };
        let wins = [make(), make(), make()];
        let dest = make();
        assert!(!dest.is_null() && wins.iter().all(|h| !h.is_null()));
        let mut g = Gallery::default();
        g.begin(
            dest,
            0,
            &wins,
            RECT {
                left: -5000,
                right: -3000,
                top: -3000,
                bottom: -2000,
            },
            -4000,
            -2200,
            1.,
            false,
        );
        assert_eq!(g.cards.iter().filter(|c| c.thumb != 0).count(), 3);
        for (i, h) in wins.iter().enumerate() {
            let pt = POINT {
                x: g.left + 8 + g.cell * i as i32 + 40,
                y: g.top + 80,
            };
            let close = POINT {
                x: g.left + 8 + g.cell * (i as i32 + 1) - 16,
                y: g.top + 22,
            };
            assert_eq!(g.target(pt).unwrap().hwnd, *h);
            assert!(!g.target(pt).unwrap().close);
            assert!(g.input(dest, WM_LBUTTONDOWN, pt, 0, false).is_none());
            let picked = g.input(dest, WM_LBUTTONUP, pt, 0, false).unwrap();
            assert_eq!(picked.hwnd, *h);
            assert!(!picked.close);
            assert_eq!(g.target(close).unwrap().hwnd, *h);
            assert!(g.target(close).unwrap().close);
        }
        let c = &g.cards[1];
        assert!(request_close(c.h, c.pid));
        let mut message: MSG = zeroed();
        assert_ne!(
            PeekMessageW(&mut message, c.h, WM_CLOSE, WM_CLOSE, PM_REMOVE),
            0
        );
        DispatchMessageW(&message);
        assert_eq!(IsWindow(wins[1]), 0);
        assert_ne!(IsWindow(wins[0]), 0);
        assert_ne!(IsWindow(wins[2]), 0);
        g.clear(dest);
        DestroyWindow(wins[0]);
        DestroyWindow(wins[2]);
        DestroyWindow(dest);
    }
}
