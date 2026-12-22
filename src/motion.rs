use super::*;
// Normalized height, measured in icon slots. Finish the current arc on arrival.
pub struct Launch {
    pub start: Instant,
    pub failed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    landing: Option<f32>,
    enabled: bool,
}
impl Launch {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
            failed: Default::default(),
            landing: None,
            enabled: enabled(),
        }
    }
    fn arc(t: f32) -> f32 {
        let k = t.clamp(0., 1.);
        4. * k * (1. - k)
    }
    fn end(t: f32) -> f32 {
        let base = (t / 0.78).floor() * 0.78;
        let phase = t - base;
        if phase < 0.48 {
            base + 0.48
        } else if phase < 0.66 {
            base + 0.66
        } else {
            t
        }
    }
    pub fn ready(&mut self) {
        let t = self.start.elapsed().as_secs_f32();
        self.landing
            .get_or_insert(if self.enabled { Self::end(t) } else { t });
    }
    pub fn done(&self) -> bool {
        self.start.elapsed().as_secs_f32() >= self.landing.unwrap_or(15.60)
    }
    fn height(t: f32) -> f32 {
        let phase = t % 0.78;
        let peak = if t < 0.78 { 0.65 } else { 0.52 };
        peak * Self::arc(phase / 0.48) + 0.115 * Self::arc((phase - 0.48) / 0.18)
    }
    pub fn lift(&self) -> f32 {
        let t = self.start.elapsed().as_secs_f32();
        if self.enabled && t < self.landing.unwrap_or(15.60) {
            Self::height(t)
        } else {
            0.
        }
    }
    pub fn pending(&self) -> bool {
        self.landing.is_none()
    }
}
#[test]
fn launch_lands_without_another_jump() {
    assert!(Launch::height(0.24) > 0.6);
    assert!(Launch::height(1.02) > 0.5);
    for t in [0.01, 0.24, 0.50, 0.70, 1.02, 3.34, 5.6, 10.4] {
        let end = Launch::end(t);
        assert!(end >= t && end - t <= 0.481);
        assert!(Launch::height(end) < 0.0001);
    }
}
pub struct Motion {
    start: Instant,
    from: f32,
    goal: f32,
    span: f32,
}
impl Motion {
    pub fn settled() -> Self {
        Self {
            from: 1.,
            goal: 1.,
            start: Instant::now(),
            span: 0.,
        }
    }
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
            from: 0.,
            goal: 0.,
            span: 0.,
        }
    }
    pub fn fraction(&self) -> f32 {
        if self.span <= 0. {
            1.
        } else {
            (self.start.elapsed().as_secs_f32() / self.span).min(1.)
        }
    }
    pub fn value(&self) -> f32 {
        let t = self.fraction();
        let t = if self.goal > self.from {
            let k = t - 1.;
            1. + 2.23 * k * k * k + 1.23 * k * k
        } else {
            t * t * (3. - 2. * t)
        };
        self.from + (self.goal - self.from) * t
    }
    pub fn dock_change(&mut self, show: bool) {
        self.change(show);
        if !show {
            self.span *= 0.60;
        }
    }
    pub fn panel_change(&mut self, show: bool) {
        self.change(show);
        self.span *= if show { 0.78 } else { 0.76 };
    }
    pub fn panel_value(&self) -> f32 {
        let f = self.fraction();
        let t = if self.goal > self.from {
            1. - (1. - f).powi(4)
        } else {
            f * f * (3. - 2. * f)
        };
        self.from + (self.goal - self.from) * t
    }
    pub fn change(&mut self, show: bool) {
        self.from = self.value();
        self.goal = if show { 1. } else { 0. };
        self.span = if enabled() {
            (self.goal - self.from).abs().sqrt() * if show { 0.34 } else { 0.235 }
        } else {
            0.
        };
        self.start = Instant::now();
    }
}
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}
#[test]
fn ease_endpoints() {
    assert_eq!([ease(-1.), ease(0.5), ease(2.)], [0., 0.5, 1.]);
}
pub fn enabled() -> bool {
    unsafe {
        let mut on = 1i32;
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut _ as _, 0);
        on != 0
    }
}
fn mix(a: u32, b: u32, t: u32) -> u32 {
    let mask = 0xff00ff;
    let u = 256 - t;
    ((((a & mask) * u + (b & mask) * t) >> 8) & mask)
        | ((((a >> 8) & mask) * u + ((b >> 8) & mask) * t) & 0xff00ff00)
}
// Scale in premultiplied BGRA to preserve the transparent corners.
pub unsafe fn present(
    c: &Surface,
    h: HWND,
    x: i32,
    y: i32,
    p: f32,
    menu: bool,
    anchor: i32,
    drop: i32,
) {
    present_scaled(c, h, x, y, p, menu, anchor, drop, false);
}
pub unsafe fn present_scaled(
    c: &Surface,
    h: HWND,
    x: i32,
    y: i32,
    p: f32,
    menu: bool,
    anchor: i32,
    drop: i32,
    panel: bool,
) {
    let k = if panel {
        0.90 + 0.10 * p
    } else if menu {
        0.78 + 0.22 * p
    } else {
        0.17 + 0.83 * p
    };
    let ky = if panel {
        k
    } else if menu {
        0.48 + 0.52 * p
    } else {
        0.32 + 0.68 * p
    };
    let a = ((c.width as f32 * k).round() as i32).max(1);
    let b = ((c.height as f32 * ky).round() as i32).max(1);
    let frame = Surface::new(a, b);
    GdiFlush();
    let pos = |i: i32, src: i32, dst: i32| {
        (((2 * i + 1) as i64 * src as i64 * 128 / dst as i64 - 128)
            .clamp(0, ((src - 1) * 256) as i64)) as usize
    };
    let cols = (0..a).map(|i| pos(i, c.width, a)).collect::<Vec<_>>();
    for j in 0..b {
        let sy = pos(j, c.height, b);
        let row = c.data.add((sy >> 8) * c.width as usize);
        let next = if sy >> 8 < (c.height - 1) as usize {
            row.add(c.width as usize)
        } else {
            row
        };
        for (i, &sx) in cols.iter().enumerate() {
            let l = sx >> 8;
            let r = (l + 1).min(c.width as usize - 1);
            let t = (sx & 255) as u32;
            *frame.data.add((j * a) as usize + i) = mix(
                mix(*row.add(l), *row.add(r), t),
                mix(*next.add(l), *next.add(r), t),
                (sy & 255) as u32,
            );
        }
    }
    let left = x + anchor - (anchor as f32 * k).round() as i32;
    let top = y + c.height - b + ((1. - p) * drop as f32) as i32;
    UpdateLayeredWindow(
        h,
        null_mut(),
        &POINT { x: left, y: top },
        &SIZE { cx: a, cy: b },
        frame.dc,
        &POINT { x: 0, y: 0 },
        0,
        &BLENDFUNCTION {
            BlendOp: 0,
            BlendFlags: 0,
            SourceConstantAlpha: (255.
                * if panel {
                    p.clamp(0., 1.)
                } else {
                    p.clamp(0., 1.).sqrt()
                }) as u8,
            AlphaFormat: 1,
        },
        ULW_ALPHA,
    );
}
#[test]
fn transitions() {
    let mut m = Motion::new();
    assert_eq!(m.value(), 0.);
    m.change(true);
    m.start -= std::time::Duration::from_secs(1);
    assert_eq!(m.value(), 1.);
    m.change(false);
    m.start -= std::time::Duration::from_secs(1);
    assert_eq!(m.value(), 0.);
    assert_eq!(mix(0xff112233, 0xff112233, 131), 0xff112233);
}

// Interpolate premultiplied colors with both pages anchored above the dock.
// Keep their text at native resolution for the whole transition.
pub unsafe fn change_page(old: &Surface, new: &Surface, h: HWND, x: i32, bottom: i32, t: f32) {
    let u = t * t * (3. - 2. * t);
    let height = (old.height as f32 + (new.height - old.height) as f32 * u).round() as i32;
    let frame = Surface::new(new.width, height);
    let w = new.width as usize;
    let amount = (256. * u).round() as u32;
    for y in 0..height {
        let line = |s: &Surface| {
            let j = (s.height - height + y).clamp(0, s.height - 1);
            s.data.add(j as usize * w)
        };
        let a = line(old);
        let b = line(new);
        let dest = frame.data.add(y as usize * w);
        for i in 0..w {
            let from = if y < height - old.height {
                0
            } else {
                *a.add(i)
            };
            let to = if y < height - new.height {
                0
            } else {
                *b.add(i)
            };
            *dest.add(i) = mix(from, to, amount);
        }
    }
    frame.show(h, x, bottom - height);
}
