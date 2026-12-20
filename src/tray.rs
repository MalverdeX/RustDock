use super::*;
use rf_tray::{
    tray_wire::{click::HostEvent, Point},
    trayhost::{ClickRequest, TrayHost, TrayIcon},
};
// The grid is shared by drawing, pointer routing and drag targets.
const PAGE: usize = 25;
fn columns(n: usize) -> usize {
    match n {
        0..=3 | 5 | 6 | 9 => 3,
        4 | 7 | 8 | 11 | 12 | 16 => 4,
        _ => 5,
    }
}
fn center(n: usize, slot: usize, width: i32, step: i32) -> (i32, i32) {
    let cols = columns(n);
    let row = slot / cols;
    let used = (n - row * cols).min(cols);
    (
        (width - used as i32 * step) / 2 + (slot % cols) as i32 * step + step / 2,
        step + row as i32 * step + step / 2,
    )
}
#[test]
fn grid_stays_centered() {
    for n in 1..=PAGE {
        for step in [49, 58, 73, 87, 116] {
            let width = (columns(n) as i32 * step + step / 2).max(step * 4);
            for i in 0..n {
                let (x, y) = center(n, i, width, step);
                assert!(x >= step / 2 && x <= width - step / 2 && y >= step);
                for j in 0..i {
                    let (a, b) = center(n, j, width, step);
                    assert!((x - a).abs() >= step || (y - b).abs() >= step)
                }
            }
            let first = (n - 1) / columns(n) * columns(n);
            assert!(
                (center(n, first, width, step).0 + center(n, n - 1, width, step).0 - width).abs()
                    <= 2
            );
        }
    }
}
pub struct Tray {
    keys: Vec<String>,
    ghost: HWND,
    start: POINT,
    drag: bool,
    from_pin: bool,
    pub h: HWND,
    pub open: bool,
    host: Option<TrayHost>,
    icons: Vec<TrayIcon>,
    rect: RECT,
    hot: Option<usize>,
    zoom: [f32; PAGE],
    changed: Instant,
    motion: motion::Motion,
    surface: Option<Surface>,
    moving: bool,
    anchor: i32,
    animate: bool,
    down: Option<(u64, u32)>,
    step: i32,
    page: usize,
    gen: u64,
    last: Option<(u64, Instant)>,
}
impl Tray {
    pub unsafe fn new(owner: HWND) -> Self {
        Self {
            keys: if env::args().any(|x| x == "--check") {
                vec![]
            } else {
                read("tray-pins.txt").lines().map(String::from).collect()
            },
            ghost: win(
                &w("RustDock.Glass.1"),
                WS_EX_LAYERED | WS_EX_TRANSPARENT,
                owner,
            ),
            start: zeroed(),
            drag: false,
            from_pin: false,
            h: win(&w("RustDock.Glass.1"), WS_EX_LAYERED, owner),
            open: false,
            host: None,
            icons: vec![],
            rect: zeroed(),
            hot: None,
            zoom: [0.; PAGE],
            changed: Instant::now(),
            motion: motion::Motion::new(),
            surface: None,
            moving: false,
            anchor: 0,
            animate: false,
            down: None,
            step: 48,
            page: 0,
            gen: 0,
            last: None,
        }
    }
    fn begin(&mut self) {
        self.hot = None;
        self.zoom.fill(0.);
        self.animate = motion::enabled();
        self.open = true;
        self.motion.panel_change(true);
    }
    pub unsafe fn close(&mut self) {
        if !self.open {
            return;
        }
        self.open = false;
        self.hot = None;
        self.down = None;
        self.motion.panel_change(false);
        self.present();
    }
    pub fn animating(&self) -> bool {
        self.moving
            || self.open
                && self.zoom.iter().enumerate().any(|(i, z)| {
                    *z != if self.hot == Some(self.page * PAGE + i) {
                        1.
                    } else {
                        0.
                    }
                })
    }
    pub unsafe fn frame(&mut self, d: &Dock) {
        let now = Instant::now();
        let f = if self.animate {
            1. - (-25. * (now - self.changed).as_secs_f32().min(0.033)).exp()
        } else {
            1.
        };
        self.changed = now;
        let mut dirty = false;
        if self.open {
            for (i, z) in self.zoom.iter_mut().enumerate() {
                let goal = if self.hot == Some(self.page * PAGE + i) {
                    1.
                } else {
                    0.
                };
                if *z != goal {
                    *z += f * (goal - *z);
                    if (*z - goal).abs() < 0.012 {
                        *z = goal
                    }
                    dirty = true;
                }
            }
        }
        if dirty {
            self.draw(d)
        } else if self.moving {
            self.present()
        }
    }
    unsafe fn present(&mut self) {
        self.moving = self.motion.fraction() < 1.;
        if !self.open && !self.moving {
            ShowWindow(self.h, SW_HIDE);
            self.surface = None;
            return;
        }
        if let Some(c) = &self.surface {
            if self.moving {
                motion::present_scaled(
                    c,
                    self.h,
                    self.rect.left,
                    self.rect.top,
                    self.motion.panel_value(),
                    true,
                    self.anchor,
                    14,
                    true,
                );
            } else {
                c.show(self.h, self.rect.left, self.rect.top);
            }
            ShowWindow(self.h, SW_SHOWNOACTIVATE);
        }
    }
    pub unsafe fn toggle(&mut self, d: &mut Dock) {
        if self.open {
            self.close();
            return;
        }
        if self.host.is_none() {
            self.host = TrayHost::start(Default::default()).ok();
        }
        self.page = 0;
        self.begin();
        self.refresh(d);
    }
    unsafe fn refresh(&mut self, d: &mut Dock) {
        if let Some(host) = &self.host {
            let view = host.view();
            view.sweep();
            let snap = view.snapshot();
            self.gen = snap.generation;
            self.icons = snap
                .icons
                .into_iter()
                .filter(|i| !i.hidden() && i.callback.is_some())
                .collect();
        }
        let mut pins = vec![];
        for key in &self.keys {
            if let Some(i) = self.icons.iter().position(|v| key_of(v) == *key) {
                pins.push(self.icons.remove(i));
            }
        }
        let resize = d.pins.len() != pins.len();
        d.pins = pins;
        d.pin_hot = None;
        if resize {
            d.layout();
        }
        d.dirty = true;
        self.page = self.page.min(self.icons.len().saturating_sub(1) / 25);
        if self
            .hot
            .is_some_and(|i| i >= self.icons.len() || i / PAGE != self.page)
        {
            self.hot = None;
        }
        if self.open {
            self.draw(d);
        }
    }
    fn count(&self) -> usize {
        self.icons.len().saturating_sub(self.page * PAGE).min(PAGE)
    }
    fn cell(&self, i: usize) -> (i32, i32) {
        center(
            self.count(),
            i % PAGE,
            self.rect.right - self.rect.left,
            self.step,
        )
    }
    fn hit(&self, p: POINT) -> Option<usize> {
        if !self.open {
            return None;
        }
        let half = self.step * 46 / 100;
        (0..self.count()).map(|i| i + self.page * PAGE).find(|&i| {
            let (cx, cy) = self.cell(i);
            (p.x - self.rect.left - cx).abs() <= half && (p.y - self.rect.top - cy).abs() <= half
        })
    }
    pub unsafe fn tick(&mut self, d: &mut Dock, p: POINT) {
        if self.down.is_some() {
            d.away = Instant::now();
            if self.tracking() && GetAsyncKeyState(27) >= 0 {
                if GetAsyncKeyState(1) < 0 {
                    self.move_drag(d, p);
                } else if self.drag
                    || (p.x - self.start.x).abs().max((p.y - self.start.y).abs()) >= 6
                {
                    let mut m: MSG = zeroed();
                    m.pt = p;
                    m.message = WM_LBUTTONUP;
                    self.input(d, &m);
                } else if GetCapture().is_null() {
                    self.cancel();
                }
            } else if GetAsyncKeyState(27) < 0
                || GetCapture() != if self.from_pin { d.h } else { self.h }
            {
                self.cancel();
                self.close();
            }
            return;
        }
        if !self.open {
            if !self.keys.is_empty() {
                if self.host.is_none()
                    && !FindWindowW(w("Shell_TrayWnd").as_ptr(), null()).is_null()
                {
                    self.host = TrayHost::start(Default::default()).ok();
                }
                if self
                    .host
                    .as_ref()
                    .is_some_and(|h| h.view().generation() != self.gen)
                {
                    self.refresh(d);
                }
            }
            return;
        }
        d.away = Instant::now();
        if !d.visible
            || GetAsyncKeyState(27) < 0
            || ((GetAsyncKeyState(1) < 0 || GetAsyncKeyState(2) < 0)
                && PtInRect(&self.rect, p) == 0
                && !d.status_hit(p))
        {
            self.close();
            return;
        }
        if self.down.is_none()
            && self
                .host
                .as_ref()
                .is_some_and(|h| h.view().generation() != self.gen)
        {
            self.refresh(d);
        }
        let hot = self.hit(p);
        if hot != self.hot {
            if !self.animating() {
                self.changed = Instant::now();
            }
            self.hot = hot;
            self.draw(d);
        }
    }
    unsafe fn draw(&mut self, d: &Dock) {
        let n = self.count();
        let cols = columns(n);
        let rows = n.max(1).div_ceil(cols);
        let logical_width = (cols as i32 * 58 + 28).max(224);
        let logical_height = 58 + rows as i32 * 58 + 40;
        let k = d
            .scale
            .clamp(0.85, 2.)
            .min((d.bottom - d.bar - d.area.top - 18) as f32 / logical_height as f32)
            .min((d.area.right - d.area.left) as f32 / logical_width as f32)
            .max(0.5);
        let v = |n: i32| (n as f32 * k).round() as i32;
        self.step = v(58);
        let width = v(logical_width);
        let height = v(logical_height);
        let anchor = d.left + d.canvas.width - d.margin() - d.step() / 3 - d.tail()
            + (18. * d.scale).round() as i32;
        let x = (anchor - width / 2).clamp(d.area.left, (d.area.right - width).max(d.area.left));
        let y = d.bottom - d.bar - height - v(12);
        self.anchor = (anchor - x).clamp(0, width);
        self.rect = RECT {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        };
        let c = Surface::new(width, height);
        c.clear();
        let ui = control::Paint::new(&c, k, d.light);
        ui.backdrop();
        ui.symbol(10, 30., 30., 20., ui.accent);
        ui.label(
            51,
            12,
            logical_width - 105,
            36,
            16,
            600,
            false,
            "Iconos ocultos",
            ui.fg,
        );
        let count = if self.icons.len() > PAGE {
            format!("{}/{}", self.page + 1, self.icons.len().div_ceil(PAGE))
        } else {
            self.icons.len().to_string()
        };
        let badge = if count.len() > 2 { 42 } else { 30 };
        let left = logical_width - 16 - badge;
        ui.rect(
            left as f32,
            18.,
            badge as f32,
            24.,
            12.,
            ui.accent,
            0.15,
            0.,
        );
        ui.label(left, 18, badge, 24, 13, 600, true, &count, ui.accent);
        if n == 0 {
            ui.symbol(19, logical_width as f32 / 2., 85., 27., ui.sub);
        }
        for i in self.page * PAGE..self.page * PAGE + n {
            let item = &self.icons[i];
            let (cx, cy) = self.cell(i);
            let z = self.zoom[i % PAGE];
            let size = 49. + 4. * z;
            let lift = 1.5 * z;
            ui.card(
                cx as f32 / k - size / 2.,
                cy as f32 / k - size / 2. - lift,
                size,
                size,
                16. + z,
                z,
            );
            let s = v(50) + (6. * k * z).round() as i32;
            picture(
                &c,
                item,
                cx - s / 2,
                cy - s / 2 - (lift * k).round() as i32,
                s,
                d.light,
            );
        }
        let label = if self.host.is_none() {
            "Bandeja no disponible".into()
        } else if self.drag && self.from_pin {
            "Suelta aquí para ocultar".into()
        } else if n == 0 {
            if d.pins.is_empty() {
                "Sin iconos ocultos".into()
            } else {
                "Arrastra aquí para ocultar".into()
            }
        } else if let Some(item) = self.hot.and_then(|i| self.icons.get(i)) {
            item.tip
                .lines()
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .unwrap_or_else(|| stem(&item.owner_exe))
        } else if self.icons.len() > PAGE {
            "Usa la rueda para cambiar de página".into()
        } else {
            "Arrastra al dock para anclar".into()
        };
        ui.label(
            12,
            logical_height - 36,
            logical_width - 24,
            26,
            13,
            400,
            true,
            &label,
            if self.hot.is_some() { ui.fg } else { ui.sub },
        );
        self.surface = Some(c);
        self.present();
    }
    pub unsafe fn input(&mut self, d: &mut Dock, m: &MSG) {
        let p = m.pt;
        if m.hwnd == self.h && !self.open && self.down.is_none() {
            return;
        }
        match m.message {
            WM_MOUSEMOVE => {
                if self.down.is_some() {
                    self.move_drag(d, p)
                } else {
                    self.tick(d, p)
                }
            }
            WM_MOUSEWHEEL => {
                if self.down.is_some() {
                    return;
                }
                self.hot = None;
                self.zoom.fill(0.);
                self.page = self
                    .page
                    .saturating_add_signed(if (m.wParam >> 16) as i16 > 0 { -1 } else { 1 });
                self.refresh(d);
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                self.start = p;
                self.drag = false;
                self.from_pin = m.hwnd == d.h;
                self.down = if self.from_pin {
                    d.pin_at(p).map(|i| (d.pins[i].id.0, m.message))
                } else {
                    self.hit(p).map(|i| (self.icons[i].id.0, m.message))
                };
                if self.down.is_some() {
                    SetCapture(if self.from_pin { d.h } else { self.h });
                }
            }
            WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
                self.move_drag(d, p);
                let down = self.down;
                let dragged = self.drag;
                self.cancel();
                if dragged {
                    if let Some((id, WM_LBUTTONDOWN)) = down {
                        self.finish(d, p, id);
                    }
                    return;
                }
                let Some(item) = (if self.from_pin {
                    d.pin_at(p).map(|i| &d.pins[i])
                } else {
                    self.hit(p).map(|i| &self.icons[i])
                }) else {
                    return;
                };
                if down != Some((item.id.0, m.message - 1)) {
                    return;
                }
                let event = match m.message {
                    WM_RBUTTONUP => HostEvent::RightClick,
                    WM_MBUTTONUP => HostEvent::MiddleClick,
                    _ => {
                        if self.last.take().is_some_and(|(id, t)| {
                            id == item.id.0
                                && t.elapsed().as_millis() < GetDoubleClickTime() as u128
                        }) {
                            HostEvent::DoubleClick
                        } else {
                            self.last = Some((item.id.0, Instant::now()));
                            HostEvent::LeftClick
                        }
                    }
                };
                let pos = Point { x: p.x, y: p.y };
                if let Some(host) = &self.host {
                    host.view().click_expecting(
                        &ClickRequest {
                            id: item.id,
                            event,
                            cursor: pos,
                            icon_top_left: pos,
                            opts: Default::default(),
                        },
                        (item.hwnd_handle(), item.owner_pid),
                    );
                }
                if event != HostEvent::LeftClick {
                    self.close();
                }
            }
            _ => {}
        }
    }
}
impl Tray {
    pub unsafe fn check(&mut self, d: &mut Dock) {
        let bar = FindWindowW(w("Shell_TrayWnd").as_ptr(), null());
        self.toggle(d);
        let mut n: NOTIFYICONDATAW = zeroed();
        n.cbSize = size_of::<NOTIFYICONDATAW>() as _;
        n.hWnd = d.h;
        n.uID = 754;
        n.uFlags = NIF_MESSAGE | NIF_ICON;
        n.uCallbackMessage = WM_APP + 98;
        n.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
        let added = Shell_NotifyIconW(NIM_ADD, &n);
        let mut events = vec![];
        let mut visible = false;
        for i in 0..100u32 {
            let mut m: MSG = zeroed();
            while PeekMessageW(&mut m, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if m.message == n.uCallbackMessage || m.message == WM_APP + 99 {
                    events.push(m.lParam as u32 & 65535);
                } else {
                    DispatchMessageW(&m);
                }
            }
            visible |= IsWindowVisible(bar) != 0;
            if i == 60 || i == 70 {
                self.refresh(d);
                if let Some(j) = self
                    .icons
                    .iter()
                    .position(|v| v.hwnd_handle() == d.h as isize && v.uid == 754)
                {
                    events.push(i);
                    self.page = j / 25;
                    self.draw(d);
                    let (cx, cy) = self.cell(j);
                    m.pt = POINT {
                        x: self.rect.left + cx,
                        y: self.rect.top + cy,
                    };
                    m.message = if i == 60 {
                        WM_LBUTTONDOWN
                    } else {
                        WM_RBUTTONDOWN
                    };
                    self.input(d, &m);
                    m.message += 1;
                    self.input(d, &m);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(22));
        }
        self.begin();
        self.refresh(d);
        if let Some(j) = self
            .icons
            .iter()
            .position(|v| v.uid == 754 && v.hwnd_handle() == d.h as isize)
        {
            self.page = j / 25;
            self.draw(d);
            let mut m: MSG = zeroed();
            m.hwnd = self.h;
            m.message = WM_LBUTTONDOWN;
            let (cx, cy) = self.cell(j);
            m.pt = POINT {
                x: self.rect.left + cx,
                y: self.rect.top + cy,
            };
            self.input(d, &m);
            m.pt = POINT {
                x: d.left + d.canvas.width / 2,
                y: d.bottom - d.bar / 2,
            };
            m.message = WM_MOUSEMOVE;
            self.input(d, &m);
            m.message = WM_LBUTTONUP;
            self.input(d, &m);
            if d.pins.len() == 1 {
                events.push(8001);
                d.pin_hot = Some(0);
                let b = d.pin_bounds(0);
                let point = POINT {
                    x: (b.left + b.right) / 2,
                    y: (b.top + b.bottom) / 2,
                };
                assert_eq!(d.pin_cross(point), Some(0));
                let exe = env::current_exe().unwrap();
                let mut child = std::process::Command::new(&exe)
                    .arg("--test-pin-window")
                    .spawn()
                    .unwrap();
                let title = w(&format!("RustDock test {}", child.id()));
                let mut hwnd = null_mut();
                for _ in 0..150 {
                    hwnd = FindWindowW(w("STATIC").as_ptr(), title.as_ptr());
                    if !hwnd.is_null() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(15));
                }
                assert!(!hwnd.is_null());
                assert!(!terminate_owner(hwnd, child.id(), "wrong.exe"));
                assert!(terminate_owner(
                    hwnd,
                    child.id(),
                    exe.file_name().unwrap().to_str().unwrap()
                ));
                assert_eq!(child.wait().unwrap().code(), Some(1));
                events.push(8004);
                events.push(8003);
                d.pin_hot = None;
                m.hwnd = d.h;
                m.pt.x = d.pin_left() + d.pin_step() / 2;
                m.message = WM_LBUTTONDOWN;
                self.input(d, &m);
                m.message = WM_MOUSEMOVE;
                m.pt.y -= d.bar * 2;
                self.input(d, &m);
                m.pt.x = self.rect.left + self.step;
                m.pt.y = self.rect.top + self.step;
                m.message = WM_LBUTTONUP;
                self.input(d, &m);
                if d.pins.is_empty() {
                    events.push(8002);
                }
            }
        }
        Shell_NotifyIconW(NIM_DELETE, &n);
        self.refresh(d);
        self.begin();
        self.refresh(d);
        for i in 0..self.count() {
            let (x, y) = self.cell(i);
            assert_eq!(
                self.hit(POINT {
                    x: self.rect.left + x,
                    y: self.rect.top + y
                }),
                Some(i)
            );
        }
        for light in [false, true] {
            d.light = light;
            self.hot = None;
            self.zoom.fill(0.);
            self.draw(d);
            self.surface.as_ref().unwrap().strip_snapshot(
                if light {
                    "tray-light.pam"
                } else {
                    "tray-dark.pam"
                },
                self.rect.bottom - self.rect.top,
            );
        }
        if self.count() > 0 {
            self.hot = Some(self.page * PAGE);
            for _ in 0..60 {
                self.frame(d);
                if !self.animating() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(6));
            }
            assert_eq!(self.zoom[0], 1.);
        }
        fs::write("tray-test.txt",format!("added {added} events {events:?} taskbar visible {visible} icons {} images {} host {}",self.icons.len(),self.icons.iter().filter(|v|v.image.is_some()).count(),self.host.is_some())).unwrap();
        self.close();
        for _ in 0..60 {
            self.frame(d);
            if !self.animating() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(6));
        }
        assert_eq!(IsWindowVisible(self.h), 0);
    }
}

fn key_of(item: &TrayIcon) -> String {
    format!("{:?}", item.stable_key())
}
unsafe fn picture(c: &Surface, item: &TrayIcon, l: i32, t: i32, s: i32, light: bool) {
    let n = (s * 57 / 100).max(1);
    let offset = (s - n) / 2;
    if (item.owner_exe.eq_ignore_ascii_case("chatgpt.exe")
        || item.tip.eq_ignore_ascii_case("chatgpt"))
        && chat_mark(c, l + offset, t + offset, n, light)
    {
        return;
    }
    // Use the executable resource for low-resolution static app logos. Retain
    // live indicators and badges when the tray image changes.
    thread_local! {static CACHE:std::cell::RefCell<std::collections::HashMap<(u32,u64),(u64,Option<std::rc::Rc<Raster>>)>>=Default::default();}
    let key = (item.owner_pid, item.id.0);
    let hash = item.image.as_ref().map_or(0, |pic| {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        pic.bgra.hash(&mut h);
        h.finish()
    });
    if item.image.as_ref().is_none_or(|p| p.width < n as u32)
        && !item.owner_exe.to_lowercase().contains("battery")
    {
        let logo = CACHE.with(|cache| {
            let mut map = cache.borrow_mut();
            if map.len() > 64 {
                map.clear();
            }
            let (first, logo) = map.entry(key).or_insert_with(|| {
                (
                    hash,
                    mixer::path(item.owner_pid).and_then(|p| mixer::image(&p)),
                )
            });
            if *first != hash {
                *logo = None;
            }
            logo.clone()
        });
        if let Some(r) = logo {
            r.draw(c, l + offset, t + offset, n);
            return;
        }
    }
    if let Some(pic) = item.image.as_ref().filter(|p| {
        p.width > 0 && p.height > 0 && p.bgra.len() >= 4 * p.width as usize * p.height as usize
    }) {
        // Bilinear sampling in premultiplied space avoids dark transparent edges.
        let axis = |z: i32, size: u32| {
            let u =
                (((z as f32 + 0.5) * size as f32 / n as f32) - 0.5).clamp(0., (size - 1) as f32);
            let a = u as usize;
            (a, (a + 1).min(size as usize - 1), u - a as f32)
        };
        for yy in 0..n {
            let (y0, y1, fy) = axis(yy, pic.height);
            for xx in 0..n {
                let (x0, x1, fx) = axis(xx, pic.width);
                let (x, y) = (l + offset + xx, t + offset + yy);
                if x < 0 || x >= c.width || y < 0 || y >= c.height {
                    continue;
                }
                let dst = c.data.add((y * c.width + x) as usize);
                let bg = *dst;
                let mut rgb = [0f32; 3];
                let mut coverage = 0.;
                for (x, y, weight) in [
                    (x0, y0, (1. - fx) * (1. - fy)),
                    (x1, y0, fx * (1. - fy)),
                    (x0, y1, (1. - fx) * fy),
                    (x1, y1, fx * fy),
                ] {
                    let j = 4 * (y * pic.width as usize + x);
                    let alpha = pic.bgra[j + 3] as f32 / 255.;
                    coverage += weight * alpha;
                    for k in 0..3 {
                        rgb[k] += weight
                            * (pic.bgra[j + k] as f32 * alpha
                                + ((bg >> (8 * k)) & 255) as f32 * (1. - alpha));
                    }
                }
                let a = (bg >> 24) as f32;
                *dst = rgb.iter().enumerate().fold(
                    ((a + (255. - a) * coverage).round() as u32) << 24,
                    |p, (i, v)| p | ((v.round() as u32) << (8 * i)),
                );
            }
        }
    } else {
        c.text(
            l,
            t,
            s,
            s,
            s / 3,
            &item.owner_exe.chars().take(2).collect::<String>(),
            false,
            if light { 0x302010 } else { 0xffffff },
        );
    }
}
impl Dock {
    fn pin_bounds(&self, i: usize) -> RECT {
        let side = (18. * self.scale).round().max(14.) as i32;
        let right = self.pin_left() + (i as i32 + 1) * self.pin_step();
        let bottom = self.bottom - self.bar + 1;
        RECT {
            left: right - side,
            right,
            top: bottom - side,
            bottom,
        }
    }
    pub fn pin_cross(&self, p: POINT) -> Option<usize> {
        let i = self.pin_hot?;
        if i >= self.pins.len() || self.drag || self.grab.is_some() {
            return None;
        }
        let b = self.pin_bounds(i);
        (p.x >= b.left && p.x < b.right && p.y >= b.top && p.y < b.bottom).then_some(i)
    }
    pub fn pin_step(&self) -> i32 {
        (30. * self.scale).round().max(1.) as i32
    }
    fn pin_left(&self) -> i32 {
        self.left + self.canvas.width
            - self.step() / 3
            - self.margin()
            - self.tail()
            - self.pin_step() * self.pins.len() as i32
    }
    pub fn pin_at(&self, p: POINT) -> Option<usize> {
        let x = p.x - self.pin_left();
        let i = (x / self.pin_step()) as usize;
        (x >= 0 && p.y >= self.bottom - self.bar && p.y < self.bottom && i < self.pins.len())
            .then_some(i)
    }
    pub unsafe fn paint_pins(&self, c: &Surface, u: i32, mid: i32) {
        let s = self.pin_step();
        for (i, item) in self.pins.iter().enumerate() {
            let l = u - (self.pins.len() - i) as i32 * s;
            let hot = self.pin_hot == Some(i);
            let bg = match (self.light, hot) {
                (true, true) => 0xffcce7ff,
                (true, false) => 0xffe4eaf3,
                (false, true) => 0xff394f64,
                _ => 0xff252d3c,
            };
            let p = control::Paint::new(c, 1., self.light);
            let side = (s - 2).max(1) as f32;
            p.rect(
                (l + 1) as f32,
                mid as f32 - side / 2.,
                side,
                side,
                side * 0.5,
                bg,
                1.,
                0.,
            );
            picture(c, item, l, mid - s / 2, s, self.light);
            if hot {
                let name = item
                    .tip
                    .lines()
                    .next()
                    .filter(|v| !v.is_empty())
                    .unwrap_or(&item.owner_exe);
                c.label(
                    l + s / 2,
                    5,
                    if self.close_hover {
                        "Forzar cierre"
                    } else {
                        name
                    },
                    self.scale,
                    self.light,
                );
                self.paint_cross(c, self.pin_bounds(i));
            }
        }
    }
}
impl Tray {
    pub unsafe fn close_pin(&self, d: &Dock, i: usize) {
        let item = &d.pins[i];
        let hwnd = item.hwnd_handle() as HWND;
        let pid = item.owner_pid;
        let name = mixer::path(pid)
            .and_then(|p| {
                Path::new(&p)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| item.owner_exe.clone());
        if !terminate_owner(hwnd, pid, &name) && !ask_close(hwnd, pid) {
            MessageBoxW(d.h,w("No se pudo cerrar la aplicación. Puede estar protegida o requerir permisos adicionales.").as_ptr(),w("RustDock").as_ptr(),MB_ICONWARNING);
        }
    }
    pub fn tracking(&self) -> bool {
        matches!(self.down, Some((_, WM_LBUTTONDOWN)))
    }
    pub fn route(&self, d: &Dock, m: &MSG) -> bool {
        self.down.is_some()
            || (matches!(m.message, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN)
                && d.pin_at(m.pt).is_some())
    }
    unsafe fn cancel(&mut self) {
        self.down = None;
        self.drag = false;
        ShowWindow(self.ghost, SW_HIDE);
        if GetCapture() == self.h || (self.from_pin && GetCapture() == GetWindow(self.h, GW_OWNER))
        {
            ReleaseCapture();
        }
    }
    unsafe fn move_drag(&mut self, d: &mut Dock, p: POINT) {
        let Some((id, WM_LBUTTONDOWN)) = self.down else {
            return;
        };
        if !self.drag && (p.x - self.start.x).abs().max((p.y - self.start.y).abs()) < 6 {
            return;
        }
        self.drag = true;
        d.away = Instant::now();
        if self.from_pin && !self.open {
            self.begin();
            self.draw(d);
        }
        let Some(item) = self.icons.iter().chain(&d.pins).find(|i| i.id.0 == id) else {
            return;
        };
        let s = self.step;
        let c = Surface::new(s, s);
        c.clear();
        let paint = control::Paint::new(&c, 1., d.light);
        let size = s as f32;
        let ok = self.over_dock(d, p) || self.from_pin && PtInRect(&self.rect, p) != 0;
        paint.rect(
            1.,
            1.,
            size - 2.,
            size - 2.,
            size * 0.32,
            if d.light { 0xe7f3ff } else { 0x1b2539 },
            0.95,
            0.,
        );
        paint.card(
            1.,
            1.,
            size - 2.,
            size - 2.,
            size * 0.32,
            if ok { 1. } else { 0. },
        );
        picture(&c, item, 0, 0, s, d.light);
        c.show(self.ghost, p.x - s / 2, p.y - s / 2);
        ShowWindow(self.ghost, SW_SHOWNOACTIVATE);
    }
    fn over_dock(&self, d: &Dock, p: POINT) -> bool {
        p.x >= d.left + d.margin()
            && p.x < d.left + d.canvas.width - d.margin()
            && p.y >= d.bottom - d.bar
            && p.y <= d.bottom + 3
    }
    unsafe fn finish(&mut self, d: &mut Dock, p: POINT, id: u64) {
        let Some(icon) = self.icons.iter().chain(&d.pins).find(|i| i.id.0 == id) else {
            return;
        };
        let key = key_of(icon);
        let hide = self.from_pin
            && (PtInRect(&self.rect, p) != 0
                || (d.status_hit(p)
                    && p.x < d.pin_left() + d.pin_step() * (d.pins.len() as i32 + 1)));
        if !hide && !self.over_dock(d, p) {
            return;
        }
        let target = d.pin_at(p).map(|i| key_of(&d.pins[i]));
        if target.as_ref() == Some(&key) {
            return;
        }
        let pos = target.and_then(|k| self.keys.iter().position(|s| *s == k));
        self.keys.retain(|s| *s != key);
        if !hide {
            self.keys
                .insert(pos.unwrap_or(self.keys.len()).min(self.keys.len()), key);
        }
        if !env::args().any(|x| x == "--check") {
            save("tray-pins.txt", &self.keys.join("\n"));
        }
        self.refresh(d);
        self.close();
    }
}

// Hold the process handle across validation and termination to avoid PID reuse.
unsafe fn terminate_owner(hwnd: HWND, pid: u32, exe: &str) -> bool {
    if pid <= 4 || pid == GetCurrentProcessId() || exe.is_empty() {
        return false;
    }
    let handle = OpenProcess(
        PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
        0,
        pid,
    );
    if handle.is_null() {
        return false;
    }
    let mut owner = 0;
    GetWindowThreadProcessId(hwnd, &mut owner);
    let mut critical = 1;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = owner == pid
        && IsProcessCritical(handle, &mut critical) != 0
        && critical == 0
        && QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) != 0
        && {
            let path = String::from_utf16_lossy(&buf[..len as usize]).to_lowercase();
            let win = env::var("SystemRoot")
                .unwrap_or_else(|_| r"C:\Windows".into())
                .to_lowercase();
            !std::path::Path::new(&path).starts_with(win)
                && std::path::Path::new(&path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    == Some(exe.to_lowercase().as_str())
                && TerminateProcess(handle, 1) != 0
        };
    CloseHandle(handle);
    ok
}

// UAC is requested only for a user-initiated close. Bind the request to the
// same window, process and creation time. Never target a service or a tree.
unsafe fn identity(hwnd: HWND, pid: u32) -> Option<(u64, String)> {
    let mut owner = 0;
    if pid <= 4
        || pid == GetCurrentProcessId()
        || GetWindowThreadProcessId(hwnd, &mut owner) == 0
        || owner != pid
    {
        return None;
    }
    let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if h.is_null() {
        return None;
    }
    let mut times: [FILETIME; 4] = zeroed();
    let mut critical = 1;
    let ok = GetProcessTimes(
        h,
        &mut times[0],
        &mut times[1],
        &mut times[2],
        &mut times[3],
    ) != 0
        && IsProcessCritical(h, &mut critical) != 0
        && critical == 0;
    let path = mixer::path(pid);
    CloseHandle(h);
    if !ok {
        return None;
    }
    let path = path?.to_lowercase();
    if Path::new(&path).starts_with(env::var("SystemRoot").ok()?.to_lowercase()) {
        return None;
    }
    let exe = Path::new(&path).file_name()?.to_str()?.to_string();
    if exe == "argus-service.exe" || exe == "rustdock.exe" {
        return None;
    }
    Some((
        ((times[0].dwHighDateTime as u64) << 32) | times[0].dwLowDateTime as u64,
        exe,
    ))
}
pub unsafe fn ask_close(hwnd: HWND, pid: u32) -> bool {
    let Some((time, _)) = identity(hwnd, pid) else {
        return false;
    };
    let Ok(app) = env::current_exe() else {
        return false;
    };
    let args = format!("--close-window {} {} {}", hwnd as usize, pid, time);
    let rc = ShellExecuteW(
        null_mut(),
        w("runas").as_ptr(),
        w(&app.to_string_lossy()).as_ptr(),
        w(&args).as_ptr(),
        null(),
        SW_SHOWNORMAL,
    );
    rc as isize > 32 || GetLastError() == ERROR_CANCELLED
}
pub unsafe fn close_window() {
    let mut args = env::args().skip(2);
    let (Some(id), Some(pid), Some(stamp)) = (
        args.next().and_then(|a| a.parse::<usize>().ok()),
        args.next().and_then(|a| a.parse::<u32>().ok()),
        args.next().and_then(|a| a.parse::<u64>().ok()),
    ) else {
        return;
    };
    let hwnd = id as HWND;
    let Some((time, exe)) = identity(hwnd, pid) else {
        return;
    };
    if time != stamp {
        return;
    }
    let ok = if exe == "argus-admin.exe" {
        terminate_owner(hwnd, pid, &exe)
    } else {
        PostMessageW(hwnd, WM_CLOSE, 0, 0) != 0
    };
    if !ok {
        MessageBoxW(
            null_mut(),
            w("Windows no permitió cerrar esta ventana.").as_ptr(),
            w("RustDock").as_ptr(),
            MB_ICONWARNING,
        );
    }
}
pub unsafe fn close_app(hwnd: HWND, pid: u32) -> bool {
    if let Some((_, exe)) = identity(hwnd, pid) {
        if exe == "argus-admin.exe" {
            return terminate_owner(hwnd, pid, &exe) || ask_close(hwnd, pid);
        }
    }
    if request_close(hwnd, pid) {
        return true;
    }
    GetLastError() == ERROR_ACCESS_DENIED && ask_close(hwnd, pid)
}
