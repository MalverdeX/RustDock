use super::*;
use std::{cell::RefCell, rc::Rc};
pub const W: i32 = 368;
pub const H: i32 = 434;
pub const LEFT: i32 = 82;
pub const RIGHT: i32 = 325;
const ROWS: [(i32, i32); 3] = [(2, 72), (3, 142), (9, 212)];
const FOOT: [(i32, i32, &str); 2] = [(7, 14, "Mezclador"), (10, 189, "Iconos ocultos")];
pub fn hit(x: i32, y: i32) -> i32 {
    let inside = |l, t, w, h| x >= l && x < l + w && y >= t && y < t + h;
    if inside(14, 10, 232, 54) || inside(254, 16, 42, 42) {
        return 0;
    }
    if inside(308, 16, 42, 42) {
        return 1;
    }
    for (id, t) in ROWS {
        if inside(14, t, 179, 60) {
            return id;
        }
    }
    if inside(203, 72, 151, 96) {
        return 4;
    }
    if inside(203, 178, 71, 94) {
        return 11;
    }
    if inside(283, 178, 71, 94) {
        return 12;
    }
    if inside(14, 282, 49, 78) {
        return 5;
    }
    if inside(63, 282, 291, 78) {
        return 6;
    }
    for (id, l, _) in FOOT {
        if inside(l, 370, 165, 50) {
            return id;
        }
    }
    -1
}
#[test]
fn controls_follow_geometry() {
    for (i, y) in ROWS {
        assert_eq!(hit(44, y + 30), i)
    }
    for (i, x, _) in FOOT {
        assert_eq!(hit(x + 73, 396), i)
    }
    for (x, y, id) in [
        (275, 37, 0),
        (329, 37, 1),
        (198, 118, -1),
        (46, 335, 5),
        (LEFT, 335, 6),
        (RIGHT, 335, 6),
        (220, 120, 4),
        (216, 222, 11),
        (316, 222, 12),
    ] {
        assert_eq!(hit(x, y), id)
    }
}
pub(super) fn blend(a: u32, b: u32, t: f32) -> u32 {
    let n = (256. * t.clamp(0., 1.)) as u32;
    let f = |a: u32, b: u32| (((a & 0xff00ff) * (256 - n) + (b & 0xff00ff) * n) >> 8) & 0xff00ff;
    f(a, b) | (f(a >> 8, b >> 8) << 8)
}
pub(super) fn alpha(rgb: u32, a: f32) -> u32 {
    blend(0, rgb | 0xff000000, a)
}
// Composite an antialiased foreground over premultiplied BGRA.
#[inline]
pub(super) unsafe fn ink(dst: *mut u32, color: u32, a: f32) {
    *dst = blend(*dst, color | 0xff000000, a)
}
type Mask = Rc<Vec<u8>>;
thread_local! {static TEXT:RefCell<Vec<((String,i32,i32,i32,i32,bool),Mask)>>=const{RefCell::new(Vec::new())};}
// Rasterize grayscale coverage, not ClearType subpixels, on translucent surfaces.
unsafe fn mask(s: &str, wid: i32, h: i32, px: i32, weight: i32, center: bool) -> Mask {
    TEXT.with(|cache| {
        let mut cache = cache.borrow_mut();
        let key = (s.to_owned(), wid, h, px, weight, center);
        if let Some((_, m)) = cache.iter().find(|(k, _)| k == &key) {
            return m.clone();
        }
        let tmp = Surface::new(wid * 2, h * 2);
        tmp.clear();
        let font = CreateFontW(
            -px * 2,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            1,
            0,
            0,
            4,
            0,
            w(if weight >= 600 {
                "Segoe UI Semibold"
            } else {
                "Segoe UI"
            })
            .as_ptr(),
        );
        let old = SelectObject(tmp.dc, font);
        SetBkMode(tmp.dc, TRANSPARENT as i32);
        SetTextColor(tmp.dc, 0xffffff);
        let mut r = RECT {
            left: 0,
            top: 0,
            right: wid * 2,
            bottom: h * 2,
        };
        DrawTextW(
            tmp.dc,
            w(s).as_ptr(),
            -1,
            &mut r,
            DT_SINGLELINE
                | DT_VCENTER
                | DT_NOPREFIX
                | DT_END_ELLIPSIS
                | if center { DT_CENTER } else { DT_LEFT },
        );
        GdiFlush();
        SelectObject(tmp.dc, old);
        DeleteObject(font);
        let mut m = Vec::with_capacity((wid * h) as usize);
        for y in 0..h {
            for x in 0..wid {
                let p = tmp.data.add((y * 4 * wid + x * 2) as usize);
                let q = p.add((wid * 2) as usize);
                m.push(
                    (((*p & 255) + (*p.add(1) & 255) + (*q & 255) + (*q.add(1) & 255) + 2) / 4)
                        as u8,
                )
            }
        }
        let m = Rc::new(m);
        if cache.len() >= 128 {
            cache.drain(..32);
        }
        cache.push((key, m.clone()));
        m
    })
}

pub struct Paint<'a> {
    c: &'a Surface,
    k: f32,
    light: bool,
    pub fg: u32,
    pub sub: u32,
    pub accent: u32,
}
impl<'a> Paint<'a> {
    pub fn new(c: &'a Surface, k: f32, light: bool) -> Self {
        Self {
            c,
            k,
            light,
            fg: if light { 0x122137 } else { 0xf5f8ff },
            sub: if light { 0x465672 } else { 0xb8c5d9 },
            accent: if light { 0x006eaa } else { 0x78d9ff },
        }
    }
    pub unsafe fn label(
        &self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        px: i32,
        weight: i32,
        center: bool,
        s: &str,
        col: u32,
    ) {
        let v = |n: i32| (n as f32 * self.k).round() as i32;
        let (l, t, a, b) = (v(x), v(y), v(w), v(h));
        let m = mask(s, a, b, v(px), weight, center);
        for j in 0.max(-t)..b.min(self.c.height - t) {
            for i in 0.max(-l)..a.min(self.c.width - l) {
                let a = m[(j * a + i) as usize];
                if a != 0 {
                    ink(
                        self.c.data.add(((j + t) * self.c.width + l + i) as usize),
                        col,
                        a as f32 / 255.,
                    );
                }
            }
        }
    }
    // SDF rounded outlines with fractional coordinates for smooth hover motion.
    pub unsafe fn rect(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        col: u32,
        opacity: f32,
        line: f32,
    ) {
        let k = self.k;
        let c = self.c;
        let (cx, cy, hw, hh) = (
            (x + w * 0.5) * k,
            (y + h * 0.5) * k,
            w * k * 0.5,
            h * k * 0.5,
        );
        let r = (r * k).min(hw).min(hh);
        for j in ((y * k).floor() as i32).max(0)..(((y + h) * k).ceil() as i32).min(c.height) {
            let dy = (j as f32 + 0.5 - cy).abs() - hh + r;
            for i in ((x * k).floor() as i32).max(0)..(((x + w) * k).ceil() as i32).min(c.width) {
                let dx = (i as f32 + 0.5 - cx).abs() - hw + r;
                let d = if dx > 0. && dy > 0. {
                    (dx * dx + dy * dy).sqrt()
                } else {
                    dx.max(dy)
                } - r;
                let mut a = (0.5 - d).clamp(0., 1.);
                if line > 0. {
                    a -= (0.5 - d - line * k).clamp(0., 1.)
                }
                if a > 0. {
                    ink(c.data.add((j * c.width + i) as usize), col, a * opacity)
                }
            }
        }
    }
    pub unsafe fn card(&self, x: f32, y: f32, w: f32, h: f32, r: f32, t: f32) {
        let col = if self.light { 0xffffff } else { 0xd6e5ff };
        self.rect(x, y, w, h, r, col, if self.light { 0.53 } else { 0.11 }, 0.);
        self.rect(
            x,
            y,
            w,
            h,
            r,
            if self.light { 0x304260 } else { 0xeaf6ff },
            if self.light { 0.08 } else { 0.16 },
            0.85,
        );
        if t > 0. {
            self.rect(x, y, w, h, r, self.accent, 0.13 * t, 0.);
            self.rect(x, y, w, h, r, self.accent, 0.34 * t, 1.);
        }
    }
    pub unsafe fn backdrop(&self) {
        self.glass(0, 0, self.c.width, self.c.height, 26. * self.k, false);
    }
    // The dock and panel have separate caches, so animating one does not
    // repeatedly invalidate the other's background.
    pub unsafe fn glass(
        &self,
        left: i32,
        top: i32,
        width: i32,
        height: i32,
        radius: f32,
        strip: bool,
    ) {
        let c = self.c;
        if width < 1
            || height < 1
            || left < 0
            || top < 0
            || left + width > c.width
            || top + height > c.height
        {
            return;
        }
        let light = self.light;
        type Cache = Option<((i32, i32, bool, u32), Vec<u32>)>;
        thread_local! {static BG:RefCell<[Cache;2]>=const{RefCell::new([None,None])};}
        BG.with(|cache| {
            let mut slots = cache.borrow_mut();
            let slot = &mut slots[strip as usize];
            let key = (width, height, light, radius.to_bits());
            if !slot.as_ref().is_some_and(|(k, _)| *k == key) {
                let mut image = vec![0; (width * height) as usize];
                for j in 0..height {
                    let y = (j as f32 + 0.5) / height as f32;
                    for i in 0..width {
                        let x = (i as f32 + 0.5) / width as f32;
                        let dx = radius - (i.min(width - 1 - i) as f32 + 0.5);
                        let dy = radius - (j.min(height - 1 - j) as f32 + 0.5);
                        let d = if dx > 0. && dy > 0. {
                            (dx * dx + dy * dy).sqrt()
                        } else {
                            dx.max(dy)
                        } - radius;
                        let vertical = if strip { 0.32 } else { 2.7 };
                        let a = (1. - ((x - 0.02).powi(2) * 1.55 + y * y * vertical))
                            .max(0.)
                            .powi(2);
                        let b = (1.
                            - ((x - 1.).powi(2) * 1.8 + (y - 0.18).powi(2) * vertical * 0.78))
                            .max(0.)
                            .powi(2);
                        let base = if light {
                            blend(blend(0xe4ebf7, 0xc5e9fc, a), 0xdcd4ff, b)
                        } else {
                            blend(blend(0x141824, 0x17384b, a), 0x312d50, b)
                        };
                        let shine = if strip { (1. - y).powi(3) * 0.055 } else { 0. };
                        let rim = (1.45 + d).clamp(0., 1.) * (0.17 + 0.18 * (1. - y));
                        let color = blend(
                            blend(base, 0xffffff, shine),
                            if light { 0xffffff } else { 0xb0c5e4 },
                            rim,
                        );
                        image[(j * width + i) as usize] = alpha(
                            color,
                            (0.5 - d).clamp(0., 1.) * if light { 0.955 } else { 0.94 },
                        );
                    }
                }
                *slot = Some((key, image));
            }
            let data = &slot.as_ref().unwrap().1;
            for (j, line) in data.chunks_exact(width as usize).enumerate() {
                std::ptr::copy_nonoverlapping(
                    line.as_ptr(),
                    c.data
                        .add((top as usize + j) * c.width as usize + left as usize),
                    width as usize,
                );
            }
        });
    }
    pub unsafe fn slider(&self, l: f32, r: f32, y: f32, percent: i32, muted: bool, t: f32) {
        let p = l + (r - l) * percent.clamp(0, 100) as f32 / 100.;
        let color = if muted { self.sub } else { self.accent };
        self.rect(
            l,
            y - 2.5,
            r - l,
            5.,
            2.5,
            if self.light { 0x192d4f } else { 0xe7f4ff },
            0.19,
            0.,
        );
        if p > l {
            self.rect(l, y - 2.5, p - l, 5., 2.5, color, 1., 0.)
        }
        let rad = 7. + 1.4 * t;
        self.rect(
            p - rad - 3.,
            y - rad - 3.,
            2. * rad + 6.,
            2. * rad + 6.,
            rad + 3.,
            color,
            0.12 + 0.14 * t,
            0.,
        );
        self.rect(
            p - rad,
            y - rad,
            rad * 2.,
            rad * 2.,
            rad,
            if self.light { color } else { 0xffffff },
            1.,
            0.,
        );
    }
}

impl Paint<'_> {
    // Strokes share a 24-unit grid, round caps, and subpixel edge coverage.
    pub unsafe fn symbol(&self, id: i32, x: f32, y: f32, size: f32, color: u32) {
        let k = self.k;
        let sc = size / 24.;
        let line = |ax: f32, ay: f32, bx: f32, by: f32, th: f32| {
            let x0 = (x + (ax - 12.) * sc) * k;
            let y0 = (y + (ay - 12.) * sc) * k;
            let dx = (bx - ax) * sc * k;
            let dy = (by - ay) * sc * k;
            let radius = th * sc * k * 0.5 + 0.5;
            let inv = 1. / (dx * dx + dy * dy).max(0.0001);
            for j in ((y0 + dy.min(0.) - radius) as i32).max(0)
                ..((y0 + dy.max(0.) + radius).ceil() as i32).min(self.c.height)
            {
                for i in ((x0 + dx.min(0.) - radius) as i32).max(0)
                    ..((x0 + dx.max(0.) + radius).ceil() as i32).min(self.c.width)
                {
                    let (px, py) = (i as f32 + 0.5 - x0, j as f32 + 0.5 - y0);
                    let t = ((px * dx + py * dy) * inv).clamp(0., 1.);
                    let a = radius - ((px - dx * t).powi(2) + (py - dy * t).powi(2)).sqrt();
                    if a > 0. {
                        ink(self.c.data.add((j * self.c.width + i) as usize), color, a)
                    }
                }
            }
        };
        let path = |p: &[(i32, i32)], th| {
            for q in p.windows(2) {
                line(
                    q[0].0 as f32,
                    q[0].1 as f32,
                    q[1].0 as f32,
                    q[1].1 as f32,
                    th,
                )
            }
        };
        let boxy = |l: f32, t: f32, w: f32, h: f32, r: f32, stroke: f32| {
            self.rect(
                x + (l - 12.) * sc,
                y + (t - 12.) * sc,
                w * sc,
                h * sc,
                r * sc,
                color,
                1.,
                stroke * sc,
            )
        };
        let arc = |cx: f32, cy: f32, r: f32, start: f32, end: f32, th: f32| {
            let p = |i: f32| {
                let a = (start + (end - start) * i / 12.).to_radians();
                (cx + r * a.cos(), cy + r * a.sin())
            };
            for i in 0..12 {
                let a = p(i as f32);
                let b = p(i as f32 + 1.);
                line(a.0, a.1, b.0, b.1, th);
            }
        };
        match id {
            0 => {
                path(
                    &[
                        (3, 17),
                        (5, 14),
                        (6, 8),
                        (7, 6),
                        (9, 4),
                        (12, 3),
                        (15, 4),
                        (17, 6),
                        (18, 8),
                        (19, 14),
                        (21, 17),
                        (3, 17),
                    ],
                    1.9,
                );
                arc(12., 19., 2., 25., 155., 1.9);
            }
            1 => {
                boxy(8., 8., 8., 8., 4., 1.9);
                for i in 0..8 {
                    let a = i as f32 * std::f32::consts::FRAC_PI_4;
                    let p = |delta: f32, r: f32| {
                        (12. + (a + delta).cos() * r, 12. + (a + delta).sin() * r)
                    };
                    let mut prev = p(-0.393, 8.);
                    for (ang, r) in [
                        (-0.23, 8.),
                        (-0.155, 10.),
                        (0.155, 10.),
                        (0.23, 8.),
                        (0.393, 8.),
                    ] {
                        let next = p(ang, r);
                        line(prev.0, prev.1, next.0, next.1, 1.75);
                        prev = next;
                    }
                }
            }
            2 => {
                boxy(1., 3., 22., 15., 3.2, 2.);
                path(&[(12, 17), (12, 21)], 2.);
                path(&[(8, 21), (16, 21)], 2.);
            }
            3 => {
                path(
                    &[(5, 6), (17, 17), (11, 22), (11, 2), (17, 7), (5, 18)],
                    2.1,
                );
            }
            4 => path(
                &[
                    (14, 2),
                    (5, 14),
                    (12, 14),
                    (10, 22),
                    (19, 10),
                    (12, 10),
                    (14, 2),
                ],
                2.,
            ),
            5 | 15 | 16 | 17 => {
                boxy(1., 8., 6., 8., 1.6, 0.);
                for i in 0..7 {
                    let t = i as f32;
                    line(5. + t, 9. - 0.85 * t, 5. + t, 15. + 0.85 * t, 1.75);
                }
                if id == 15 {
                    path(&[(16, 9), (22, 15)], 2.2);
                    path(&[(16, 15), (22, 9)], 2.2);
                } else {
                    arc(12., 12., 4., -39., 39., 2.);
                    if id != 16 {
                        arc(12., 12., 8., -43., 43., 2.);
                    }
                    if id == 17 {
                        arc(12., 12., 11.5, -45., 45., 1.8);
                    }
                }
            }
            7 => {
                for (x, h) in [(3., 3.), (7.5, 7.), (12., 10.), (16.5, 5.), (21., 2.5)] {
                    line(x, 12. - h, x, 12. + h, 2.45);
                }
            }
            8 | 21..=24 => {
                let count = if id == 8 { 3 } else { id - 21 };
                for &r in [5., 9., 13.].iter().take(count as usize) {
                    arc(12., 19., r, -136., -44., 2.65);
                }
                boxy(9.9, 16.9, 4.2, 4.2, 2.1, 0.);
            }
            25 => {
                path(&[(6, 6), (18, 18)], 2.35);
                path(&[(18, 6), (6, 18)], 2.35);
            }
            26 => {
                boxy(2., 2., 20., 20., 10., 1.9);
                boxy(7., 2., 10., 20., 5., 1.6);
                line(3., 12., 21., 12., 1.7);
            }
            27 => {
                boxy(1., 8., 6., 8., 1.6, 0.);
                for i in 0..7 {
                    let t = i as f32;
                    line(5. + t, 9. - 0.85 * t, 5. + t, 15. + 0.85 * t, 1.75);
                }
            }
            9 => {
                boxy(0.5, 4., 23., 16., 3.5, 1.85);
                for row in [8., 11.5] {
                    for col in 0..5 {
                        boxy(4. + col as f32 * 3.5, row, 1.9, 1.9, 0.6, 0.);
                    }
                }
                boxy(7., 15., 10., 1.7, 0.85, 0.);
            }
            10 => {
                for i in [2., 13.] {
                    for j in [2., 13.] {
                        boxy(i, j, 8.6, 8.6, 2.8, 1.95);
                    }
                }
            }
            11 => {
                path(&[(2, 11), (12, 3), (22, 11)], 2.25);
                path(
                    &[
                        (5, 9),
                        (5, 20),
                        (9, 20),
                        (9, 14),
                        (15, 14),
                        (15, 20),
                        (19, 20),
                        (19, 9),
                    ],
                    2.2,
                );
            }
            12 => {
                for (y, x) in [(3., 4.), (13., 13.)] {
                    boxy(1., y, 22., 8.5, 4.25, 1.8);
                    boxy(x, y + 2., 4.5, 4.5, 2.25, 0.);
                }
            }
            13 => path(&[(9, 5), (16, 12), (9, 19)], 2.3),
            18 => path(&[(14, 5), (7, 12), (14, 19)], 2.3),
            19 => path(&[(5, 15), (12, 8), (19, 15)], 2.3),
            20 => path(&[(5, 9), (12, 16), (19, 9)], 2.3),
            _ => {}
        }
    }
}
pub fn date(s: &str) -> String {
    let mut parts = s.split('/');
    let day = parts.next().unwrap_or("").trim_start_matches('0');
    let month = parts
        .next()
        .and_then(|x| x.parse::<usize>().ok())
        .unwrap_or(0);
    let year = parts.next().unwrap_or("");
    let names = [
        "", "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic",
    ];
    format!("{} {} {}", day, names.get(month).unwrap_or(&""), year)
}
impl Panel {
    pub unsafe fn control(&self, p: &Paint) {
        let fg = p.fg;
        let sub = p.sub;
        let t = |id: usize| self.hover_mix[id].clamp(0., 1.);
        let zoom = |id: usize| t(id) * 1.65 - if self.pressed == id as i32 { 2.2 } else { 0. };
        let tile = |id: usize, x: f32, y: f32, w: f32, h: f32, r: f32| {
            let a = zoom(id);
            p.card(x - a, y - a, w + 2. * a, h + 2. * a, r + a, t(id));
        };
        let blue = if p.light { 0x0079f5 } else { 0x148aff };
        let bubble = |id: usize, glyph, x, y, active| {
            let r = 18. + zoom(id);
            p.rect(
                x - r,
                y - r,
                2. * r,
                2. * r,
                r,
                if active { blue } else { fg },
                if active { 1. } else { 0.12 },
                0.,
            );
            p.symbol(
                glyph,
                x,
                y,
                21. + zoom(id),
                if active { 0xffffff } else { fg },
            )
        };
        p.label(21, 10, 103, 50, 34, 600, false, &self.clock.time, fg);
        p.label(
            126,
            16,
            125,
            42,
            15,
            400,
            false,
            &date(&self.clock.date),
            sub,
        );
        for (id, x) in [(0, 275.), (1, 329.)] {
            tile(id, x - 21., 16., 42., 42., 21.);
            p.symbol(id as i32, x, 37., 20. + zoom(id), fg);
        }
        let net = self.clock.live.network_title();
        for (i, y) in ROWS {
            let id = i as usize;
            let (name, detail, glyph) = match i {
                2 => (
                    net.as_str(),
                    self.clock.live.access(),
                    self.clock.live.signal(),
                ),
                3 => ("Bluetooth", "Dispositivos", 3),
                _ => ("Teclado", self.clock.lang.as_str(), 9),
            };
            tile(id, 14., y as f32, 179., 60., 30.);
            bubble(
                id,
                glyph,
                44.,
                y as f32 + 30.,
                i == 3 || i == 2 && self.clock.live.online(),
            );
            p.label(72, y + 8, 115, 24, 15, 600, false, name, fg);
            p.label(
                72,
                y + 30,
                112,
                20,
                if detail.len() > 14 { 12 } else { 13 },
                400,
                false,
                detail,
                sub,
            );
        }
        tile(4, 203., 72., 151., 96., 24.);
        let value = self
            .clock
            .bat
            .trim_end_matches('%')
            .parse::<u32>()
            .unwrap_or(0)
            .min(100);
        let juice = if value <= 15 && !self.clock.ac {
            0xff655e
        } else if p.light {
            0x169e61
        } else {
            0x61e8a7
        };
        p.label(218, 81, 84, 25, 15, 600, false, "Energía", fg);
        p.label(218, 107, 116, 28, 23, 600, false, &self.clock.bat, fg);
        if self.clock.ac {
            p.symbol(4, 322., 95., 18. + zoom(4), juice);
        }
        p.rect(219., 143., 118., 8., 4., fg, 0.14, 0.);
        if value > 0 {
            p.rect(219., 143., 1.18 * value as f32, 8., 4., juice, 1., 0.);
        }
        for (id, x, s) in [(11, 203, "Inicio"), (12, 283, "Ajustes")] {
            tile(id, x as f32, 178., 71., 94., 23.);
            p.symbol(id as i32, x as f32 + 35.5, 211., 27. + zoom(id), fg);
            p.label(x, 230, 71, 26, 13, 600, true, s, fg);
        }
        let (level, mute) = self.clock.live.sound.unwrap_or((0, true));
        p.card(14., 282., 340., 78., 24., 0.3 * t(6));
        p.label(
            31,
            288,
            180,
            27,
            15,
            600,
            false,
            match self.clock.live.sound {
                None => "Sin salida",
                Some((_, true)) => "Silencio",
                _ => "Sonido",
            },
            fg,
        );
        p.label(279, 288, 67, 27, 14, 600, true, &format!("{level} %"), sub);
        let tone = if mute { 0xff7886 } else { fg };
        p.rect(26., 317., 36., 36., 18., tone, 0.09 + t(5) * 0.12, 0.);
        p.symbol(self.clock.live.speaker(), 44., 335., 20. + zoom(5), tone);
        let l = LEFT as f32;
        let r = RIGHT as f32;
        let end = l + (r - l) * level as f32 / 100.;
        let bright = if p.light { 0x087efc } else { 0xf9fbff };
        p.rect(
            l - 12.,
            323.,
            r - l + 24.,
            24.,
            12.,
            if p.light { 0x1e3352 } else { 0x030611 },
            if p.light { 0.15 } else { 0.49 },
            0.,
        );
        p.rect(
            l - 12.,
            323.,
            end - l + 24.,
            24.,
            12.,
            if mute { sub } else { bright },
            if mute { 0.55 } else { 0.92 },
            0.,
        );
        let rad = 11.5 + zoom(6) * 0.55;
        p.rect(
            end - rad - 1.,
            335. - rad,
            2. * rad + 2.,
            2. * rad + 2.,
            rad + 1.,
            0x091429,
            0.20,
            0.,
        );
        p.rect(
            end - rad,
            335. - rad,
            2. * rad,
            2. * rad,
            rad,
            0xffffff,
            1.,
            0.,
        );
        for (id, x, name) in FOOT {
            let i = id as usize;
            tile(i, x as f32, 370., 165., 50., 25.);
            p.symbol(
                id,
                x as f32 + 25.,
                395.,
                21. + zoom(i),
                if id == 7 { p.accent } else { fg },
            );
            p.label(x + 44, 378, 103, 34, 14, 600, false, name, fg);
            p.symbol(13, x as f32 + 148. + t(i) * 2., 395., 13., sub);
        }
    }
}
