use super::*;
use rf_tray::{
    tray_wire::{click::HostEvent, Point},
    trayhost::{ClickRequest, TrayHost, TrayIcon},
};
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
            down: None,
            step: 48,
            page: 0,
            gen: 0,
            last: None,
        }
    }
    pub unsafe fn close(&mut self) {
        self.open = false;
        self.down = None;
        ShowWindow(self.h, SW_HIDE);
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
        self.hot = None;
        self.open = true;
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
        self.hot = None;
        if self.open {
            self.draw(d);
        }
    }
    fn hit(&self, p: POINT) -> Option<usize> {
        let x = p.x - self.rect.left - self.step / 4;
        let y = p.y - self.rect.top - self.step;
        if x < 0 || y < 0 || x >= 5 * self.step || y >= 5 * self.step {
            return None;
        }
        let i = self.page * 25 + (y / self.step * 5 + x / self.step) as usize;
        (i < self.icons.len()).then_some(i)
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
            self.hot = hot;
            self.draw(d);
        }
    }
    unsafe fn draw(&mut self, d: &Dock) {
        let s = (46. * d.scale.clamp(0.85, 2.)).round() as i32;
        self.step = s;
        let width = 5 * s + s / 2;
        let height = (self.icons.len().clamp(1, 25).div_ceil(5) as i32 + 1) * s + s / 4;
        let x = (d.left + d.canvas.width - d.margin() - d.step() / 3 - d.tail()
            + (18. * d.scale) as i32
            - width / 2)
            .clamp(d.area.left, (d.area.right - width).max(d.area.left));
        let y = d.bottom - d.bar - height - 10;
        self.rect = RECT {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        };
        let c = Surface::new(width, height);
        c.clear();
        c.fill(0, 0, width, height, s / 3, 0xff657489);
        c.fill(
            1,
            1,
            width - 2,
            height - 2,
            s / 3,
            if d.light { 0xfff4f7fc } else { 0xff1b2028 },
        );
        let label = self
            .hot
            .and_then(|i| self.icons.get(i))
            .map(|i| {
                if i.tip.trim().is_empty() {
                    i.owner_exe.clone()
                } else {
                    i.tip.lines().next().unwrap_or("").to_string()
                }
            })
            .unwrap_or_else(|| format!("Iconos ocultos  ·  {}", self.icons.len()));
        let fg = if d.light { 0x302010 } else { 0xfbf8f2 };
        c.write_text(
            s / 2,
            0,
            width - s,
            s,
            s * 30 / 100,
            &label,
            false,
            fg,
            true,
        );
        if self.icons.is_empty() {
            c.text(
                0,
                s,
                width,
                s,
                s / 4,
                if self.host.is_some() {
                    if d.pins.is_empty() {
                        "Esperando iconos…"
                    } else {
                        "Suelta aquí para ocultar"
                    }
                } else {
                    "Bandeja no disponible"
                },
                false,
                fg,
            );
        }
        for (i, item) in self.icons.iter().enumerate().skip(self.page * 25).take(25) {
            let l = s / 4 + (i % 5) as i32 * s;
            let t = s + (i % 25 / 5) as i32 * s;
            let bg = if d.light {
                if self.hot == Some(i) {
                    0xffcce7ff
                } else {
                    0xffe3ebf5
                }
            } else if self.hot == Some(i) {
                0xff394f64
            } else {
                0xff282f39
            };
            c.fill(l + 2, t + 2, s - 4, s - 4, s / 5, bg);
            picture(&c, item, l, t, s, bg, fg);
        }
        if env::args().any(|v| v == "--tray-check") {
            c.snapshot("tray.ppm");
        }
        c.show(self.h, x, y);
        ShowWindow(self.h, SW_SHOWNOACTIVATE);
    }
    pub unsafe fn input(&mut self, d: &mut Dock, m: &MSG) {
        let p = m.pt;
        match m.message {
            WM_MOUSEMOVE => {
                if self.down.is_some() {
                    self.move_drag(d, p)
                } else {
                    self.tick(d, p)
                }
            }
            WM_MOUSEWHEEL => {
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
                    m.pt = POINT {
                        x: self.rect.left + self.step / 2 + (j % 5) as i32 * self.step,
                        y: self.rect.top + self.step * 3 / 2 + (j % 25 / 5) as i32 * self.step,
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
        self.open = true;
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
            m.pt = POINT {
                x: self.rect.left + self.step / 2 + (j % 5) as i32 * self.step,
                y: self.rect.top + self.step * 3 / 2 + (j % 25 / 5) as i32 * self.step,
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
        fs::write("tray-test.txt",format!("added {added} events {events:?} taskbar visible {visible} icons {} images {} host {}",self.icons.len(),self.icons.iter().filter(|v|v.image.is_some()).count(),self.host.is_some())).unwrap();
        self.close();
    }
}

fn key_of(item: &TrayIcon) -> String {
    format!("{:?}", item.stable_key())
}
unsafe fn picture(c: &Surface, item: &TrayIcon, l: i32, t: i32, s: i32, bg: u32, fg: u32) {
    let width = c.width;
    if let Some(pic) = &item.image {
        let n = s / 2;
        for yy in 0..n {
            for xx in 0..n {
                let j = 4
                    * ((yy as u32 * pic.height / n as u32) * pic.width
                        + xx as u32 * pic.width / n as u32) as usize;
                let a = pic.bgra[j + 3] as u32;
                let mut pixel = 0xff000000;
                for k in 0..3 {
                    pixel |=
                        ((pic.bgra[j + k] as u32 * a + ((bg >> (k * 8)) & 255) * (255 - a) + 127)
                            / 255)
                            << (k * 8);
                }
                *c.data
                    .add(((t + s / 4 + yy) * width + l + s / 4 + xx) as usize) = pixel;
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
            fg,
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
            c.fill(l + 1, mid - s / 2, s - 2, s, s / 4, bg);
            picture(
                c,
                item,
                l,
                mid - s / 2,
                s,
                bg,
                if self.light { 0x302010 } else { 0xffffff },
            );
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
                );
                self.paint_cross(c, self.pin_bounds(i));
            }
        }
    }
}
impl Tray {
    pub unsafe fn close_pin(&self, d: &Dock, i: usize) {
        let item = &d.pins[i];
        if !terminate_owner(item.hwnd_handle() as HWND, item.owner_pid, &item.owner_exe) {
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
            self.open = true;
            self.draw(d);
        }
        let Some(item) = self.icons.iter().chain(&d.pins).find(|i| i.id.0 == id) else {
            return;
        };
        let s = self.step;
        let c = Surface::new(s, s);
        c.clear();
        let bg = if self.over_dock(d, p) || self.from_pin && PtInRect(&self.rect, p) != 0 {
            0xff215e86
        } else {
            0xff384252
        };
        c.fill(0, 0, s, s, s / 4, bg);
        picture(&c, item, 0, 0, s, bg, 0xffffff);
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
