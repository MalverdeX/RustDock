use super::{control::Paint, *};

// Dimensions are in DIPs. Drawing, hover, wheel and tray clicks use the same origin.
pub const WIDTH: i32 = 222;
pub const TRAY: u8 = 3;
const ZONES: [(u8, i32, i32); 5] = [
    (TRAY, 0, 36),
    (1, 36, 70),
    (2, 70, 104),
    (4, 104, 158),
    (5, 158, WIDTH),
];
pub fn zone(local: f32) -> u8 {
    ZONES
        .iter()
        .find(|(_, l, r)| local >= *l as f32 && local < *r as f32)
        .map_or(0, |v| v.0)
}
#[test]
fn zones_for_all_displays() {
    for scale in [0.85, 1., 1.25, 1.5, 2.] {
        for (x, part) in [(18, TRAY), (53, 1), (87, 2), (131, 4), (187, 5)] {
            let origin = -1680;
            let screen = origin + (x as f32 * scale).round() as i32;
            assert_eq!(zone((screen - origin) as f32 / scale), part)
        }
    }
    assert_eq!(zone(-1.), 0);
    assert_eq!(zone(WIDTH as f32), 0);
}
impl Dock {
    pub unsafe fn paint_status(&self, c: &Surface, u: i32, mid: i32) {
        let k = self.scale;
        let p = Paint::new(c, k, self.light);
        let x = u as f32 / k;
        let y = mid as f32 / k;
        let left = x.round() as i32;
        let center = y.round() as i32;
        let fg = p.fg;
        let live = &self.status.live;
        let h = &self.status_hover;
        let muted = live.sound.is_none_or(|(_, muted)| muted);
        let alert = if self.light { 0xbe3341 } else { 0xff939d };
        let green = if self.light { 0x008953 } else { 0x6df0b2 };
        let blue = if self.light { 0x006bd5 } else { 0x88dbff };
        let bg = if self.light { 0xffffff } else { 0xe3e9ff };
        let shade = if self.light { 0.46 } else { 0.095 };
        let seam = if self.light { 0x34527a } else { 0xd7e4ff };
        let tray = h[3];
        let r = 13. + 1.3 * tray;
        p.rect(
            x + 18. - r,
            y - r,
            r * 2.,
            r * 2.,
            r,
            bg,
            shade + tray * 0.12,
            0.,
        );
        p.symbol(19, x + 18., y - 0.8 * tray, 16. + tray * 2., fg);

        let half = ((self.bar as f32 / k) * 0.5 - 6.).min(21.);
        p.rect(x + 36., y - half, 122., half * 2., half, bg, shade, 0.);
        p.rect(x + 36., y - half, 122., half * 2., half, seam, 0.12, 0.9);
        for &(part, l, r) in &ZONES {
            let t = h[part as usize];
            if part == TRAY || t < 0.005 {
                continue;
            }
            let inset = if part == 5 { 2. } else { 3. };
            p.rect(
                x + l as f32 + inset,
                y - half + 3.,
                (r - l) as f32 - 2. * inset,
                2. * half - 6.,
                half - 3.,
                blue,
                0.17 * t,
                0.,
            );
        }
        let network = if live.online() {
            blue
        } else {
            if self.light {
                0xaf5502
            } else {
                0xffbe70
            }
        };
        p.symbol(live.signal(), x + 53., y, 20. + h[1] * 2., network);
        if !live.online() {
            p.rect(x + 55., y + 1., 10., 10., 5., network, 1., 0.);
            p.symbol(
                25,
                x + 60.,
                y + 6.,
                8.,
                if self.light { 0xffffff } else { 0x2c203a },
            );
        }
        p.symbol(
            live.speaker(),
            x + 87.,
            y,
            20. + h[2] * 2.,
            if muted { alert } else { fg },
        );
        let value = self
            .status
            .bat
            .trim_end_matches('%')
            .parse::<u32>()
            .ok()
            .map(|n| n.min(100));
        let ac = self.status.ac;
        let charge = if ac {
            green
        } else if value.is_some_and(|n| n <= 15) {
            alert
        } else if value.is_some_and(|n| n <= 30) {
            if self.light {
                0xab5600
            } else {
                0xffbd64
            }
        } else {
            fg
        };
        let b = x + 117.;
        let by = y - 14.;
        p.rect(b, by, 26., 13., 3.8, charge, 0.93, 1.4);
        p.rect(b + 27., by + 3.9, 2., 5.2, 1., charge, 0.92, 0.);
        if let Some(n) = value {
            let len = 21. * n as f32 / 100.;
            if len > 0. {
                p.rect(b + 2.5, by + 2.5, len.max(1.), 8., 1.6, charge, 1., 0.)
            }
        }
        if ac {
            let bolt = if value.unwrap_or(0) > 62 {
                if self.light {
                    0xf1fff6
                } else {
                    0x183941
                }
            } else {
                fg
            };
            p.symbol(4, b + 13., by + 6.5, 11., bolt)
        }
        p.label(
            left + 108,
            center,
            46,
            17,
            12,
            600,
            true,
            &self.status.bat,
            fg,
        );
        p.label(
            left + 157,
            center - 21,
            63,
            24,
            18,
            600,
            true,
            &self.status.time,
            fg,
        );
        let date = super::control::date(&self.status.date);
        let short = date.rsplit_once(' ').map_or(date.as_str(), |(s, _)| s);
        p.label(left + 157, center + 2, 63, 18, 12, 400, true, short, p.sub);
        if self.part != 0
            && self.hot.is_none()
            && self.pin_hot.is_none()
            && !self.drag
            && self.launch_notice.is_none()
        {
            let (dx, label) = match self.part {
                1 => (53, live.network()),
                2 => (87, live.volume()),
                TRAY => (18, "Iconos ocultos".to_owned()),
                4 => (
                    131,
                    format!(
                        "{} · {}",
                        if ac {
                            "Conectado a la corriente"
                        } else {
                            "Batería"
                        },
                        self.status.bat
                    ),
                ),
                _ => (188, "Centro de control".to_owned()),
            };
            c.label(
                u + (dx as f32 * k) as i32,
                (c.height - self.bar - (37. * k) as i32).max(0),
                &label,
                k,
                self.light,
            );
        }
    }
}

// Count the same top-level windows offered by the preview gallery.
// This is painted inside the icon's existing target, never as a separate button.
pub unsafe fn count_badge(c: &Surface, light: bool, k: f32, right: i32, top: i32, count: usize) {
    if count < 2 {
        return;
    }
    let ui = Paint::new(c, 1., light);
    let digits = if count > 999 {
        "999+".to_owned()
    } else {
        count.to_string()
    };
    let h = (16. * k).round().max(11.) as i32;
    let w = h + (digits.len() as i32 - 1) * (6.5 * k).round() as i32;
    let x = right - w + (4. * k).round() as i32;
    let y = top - (4. * k).round() as i32;
    let r = h as f32 * 0.5;
    let edge = if light { 0xf5f8ff } else { 0x141c2a };
    let fill = if light { 0x126bd2 } else { 0xa1e4ff };
    let fg = if light { 0xffffff } else { 0x0d2540 };
    let l = x as f32;
    let t = y as f32;
    let b = (1.3 * k).max(1.);
    ui.rect(
        l - b,
        t - b,
        w as f32 + 2. * b,
        h as f32 + 2. * b,
        r + b,
        edge,
        0.96,
        0.,
    );
    ui.rect(l, t, w as f32, h as f32, r, fill, 1., 0.);
    ui.label(
        x,
        y,
        w,
        h,
        (11.5 * k).round().max(8.) as i32,
        700,
        true,
        &digits,
        fg,
    );
}

#[test]
fn only_multiple_windows_have_badges() {
    unsafe {
        for light in [false, true] {
            let c = Surface::new(72, 72);
            c.clear();
            let pixels = || std::slice::from_raw_parts(c.data, 72 * 72).to_vec();
            let empty = pixels();
            for n in 0..2 {
                count_badge(&c, light, 1., 52, 12, n);
                assert!(pixels() == empty)
            }
            let mut last = empty;
            for n in [2, 3, 12, 108, 1300] {
                c.clear();
                count_badge(&c, light, 1., 52, 12, n);
                let next = pixels();
                assert!(next != last);
                last = next;
            }
        }
    }
}
