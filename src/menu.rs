use super::*;
pub type Row = (usize, String, bool);
fn hit_row(rows: &[Row], x: i32, y: i32, width: i32, row: i32) -> Option<usize> {
    if x < 7 || x >= width - 7 || y < 8 {
        return None;
    }
    let index = ((y - 8) / row) as usize;
    rows.get(index).filter(|item| item.0 != 0).map(|_| index)
}
fn clicked(rows: &[Row], down: Option<usize>, up: Option<usize>) -> i32 {
    down.filter(|i| Some(*i) == up)
        .and_then(|i| rows.get(i))
        .map_or(0, |item| item.0 as i32)
}
#[test]
fn click_uses_the_same_enabled_row_on_press_and_release() {
    for prefix in [0usize, 3, 6, 15] {
        let mut rows = vec![(1, String::new(), false); prefix];
        for id in [0, 4, 5, 6, 7, 8, 9, 0, 16, 10, 11, 12, 0, 15, 13, 17, 14] {
            rows.push((id, String::new(), false));
        }
        for row in [24, 32, 40, 48, 56] {
            for (i, item) in rows.iter().enumerate() {
                let top = 8 + i as i32 * row;
                let start = hit_row(&rows, 28, top, 395, row);
                let end = hit_row(&rows, 340, top + row - 1, 395, row);
                assert_eq!(clicked(&rows, start, end), item.0 as i32);
                assert_eq!(
                    clicked(&rows, start, hit_row(&rows, 90, top + row, 395, row)),
                    0
                );
                assert_eq!(clicked(&rows, None, end), 0);
            }
        }
    }
}
fn icon(id: usize) -> &'static str {
    match id {
        1 => "\u{e8a7}",
        2 => "\u{e77a}",
        3 => "\u{e718}",
        4 => "\u{e706}",
        5 => "\u{e8a3}",
        6 => "\u{ed1a}",
        7 => "\u{e7f4}",
        8 => "\u{e7b3}",
        9 => "\u{e737}",
        10 | 11 | 12 | 16 => "\u{e740}",
        17 => "\u{e895}",
        13 => "\u{e768}",
        14 => "\u{e7e8}",
        15 => "\u{e80f}",
        _ => "\u{e8b7}",
    }
}
pub unsafe fn popup(d: &Dock, p: POINT, rows: &[Row]) -> i32 {
    let scale = d.scale.clamp(0.8, 1.8);
    let width = (316. * scale) as i32;
    let row = ((32. * scale) as i32)
        .min((d.area.bottom - d.area.top - 32) / rows.len() as i32)
        .max(16);
    let height = row * rows.len() as i32 + 16;
    let x = (p.x - width / 2).clamp(d.area.left, (d.area.right - width).max(d.area.left));
    let y = (p.y - height - 12).max(d.area.top);
    let c = Surface::new(width, height);
    let fg = if d.light { 0x00332920 } else { 0x00faf8f5 };
    let accent = if d.light { 0x00925e00 } else { 0x00ffcb40 };
    let bg = if d.light { 0xfff8fafd } else { 0xff1d2026 };
    let draw = |hover: i32, position: f32, held: f32| {
        c.clear();
        c.fill(
            0,
            0,
            width,
            height,
            16,
            if d.light { 0xffbac5d0 } else { 0xff424853 },
        );
        c.fill(1, 1, width - 2, height - 2, 15, bg);
        if hover >= 0 {
            let top = 8 + (position * row as f32).round() as i32;

            c.fill(
                7,
                top,
                width - 14,
                row,
                7,
                if d.light { 0xffe3edf5 } else { 0xff30353c },
            );
            c.fill(
                7,
                top + row / 4,
                4,
                row / 2,
                2,
                if d.light { 0xff017ab6 } else { 0xff42c5ff },
            );
        }
        let mut group = 0;
        for (i, (id, name, checked)) in rows.iter().enumerate() {
            let top = 8 + row * i as i32;
            if *id == 0 {
                let title = match name.as_str() {
                    "" => ["Aspecto y comportamiento", "Tamaño", "Sistema"][group.min(2)],
                    other => other,
                };
                if name.is_empty() {
                    group += 1;
                }
                c.write_text(
                    20,
                    top,
                    width - 40,
                    row,
                    (row * 39 / 100).max(11),
                    title,
                    false,
                    if d.light { 0x00745f51 } else { 0x00b9aea5 },
                    true,
                );
                continue;
            }
            if *id == 14 && held > 0. {
                c.fill(
                    14,
                    top + row - 3,
                    ((width - 28) as f32 * held).round().max(1.) as i32,
                    2,
                    1,
                    0xffff7777,
                );
            }
            let tint = if *id == 14 {
                if d.light {
                    0x003030bd
                } else {
                    0x00a9a0ff
                }
            } else {
                accent
            };
            let step = (34. * scale) as i32;
            c.text(11, top, step, row, row / 2, icon(*id), true, tint);
            c.write_text(
                12 + step,
                top,
                width - 2 * step - 20,
                row,
                (row * 44 / 100).max(11),
                name,
                false,
                fg,
                true,
            );
            if *checked {
                c.text(
                    width - step - 10,
                    top,
                    step,
                    row,
                    row / 2,
                    "\u{e73e}",
                    true,
                    accent,
                );
            }
        }
    };
    if env::args().any(|a| a == "--check") {
        draw(3, 3., 0.);
        c.snapshot(if d.light { "light.ppm" } else { "menu.ppm" });
        return 0;
    }
    let class = w("RustDock.Glass.1");
    let h = win(&class, WS_EX_LAYERED, d.h);
    if h.is_null() {
        return 0;
    }
    draw(-1, -1., 0.);
    let transition = |opening: bool| {
        if !motion::enabled() {
            return;
        }
        let start = Instant::now();
        let duration = if opening { 0.155 } else { 0.110 };
        loop {
            let t = (start.elapsed().as_secs_f32() / duration).min(1.);
            let z = if opening {
                1. - (1. - t).powi(3)
            } else {
                1. - t * t
            };
            motion::present(&c, h, x, y, z, true, (p.x - x).clamp(0, width), 12);
            if opening && IsWindowVisible(h) == 0 {
                ShowWindow(h, SW_SHOWNOACTIVATE);
            }
            if t >= 1. {
                break;
            }
            if DwmFlush() != 0 {
                std::thread::sleep(std::time::Duration::from_millis(12));
            }
        }
    };
    SetForegroundWindow(d.h);
    SetCapture(d.h);
    transition(true);
    c.show(h, x, y);
    ShowWindow(h, SW_SHOWNOACTIVATE);
    let mut sel = -1i32;
    let mut msg: MSG = zeroed();
    let mut result = 0;
    let mut pressed = None;
    let mut hold: Option<Instant> = None;
    let mut confirmed = false;
    let mut glide: Option<(Instant, f32)> = None;
    let mut pos = -1f32;
    let animate = motion::enabled();
    let timer = SetTimer(h, 71, 16, None);
    loop {
        if GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 {
            PostQuitMessage(0);
            break;
        }
        let target = hit_row(rows, msg.pt.x - x, msg.pt.y - y, width, row);
        let hit = target.map_or(-1, |i| i as i32);
        let last = sel;
        match msg.message {
            WM_MOUSEMOVE => {
                if hit == sel {
                    continue;
                }
                sel = hit;
            }
            WM_RBUTTONDOWN | WM_RBUTTONUP => break,
            WM_LBUTTONDOWN => {
                if hit < 0 {
                    break;
                }
                pressed = target;
                if target.is_some_and(|i| rows[i].0 == 14) {
                    hold = Some(Instant::now());
                }
                sel = hit;
            }
            WM_LBUTTONUP => {
                result = clicked(rows, pressed, target);
                confirmed = hold.is_some_and(|s| s.elapsed().as_millis() >= 650);
                break;
            }
            WM_KEYDOWN => match msg.wParam as u16 {
                VK_ESCAPE => break,
                VK_RETURN | VK_SPACE => {
                    if sel >= 0 {
                        result = rows[sel as usize].0 as i32;
                    }
                    break;
                }
                VK_UP | VK_DOWN => {
                    let dir = if msg.wParam as u16 == VK_UP { -1 } else { 1 };
                    if sel < 0 && dir < 0 {
                        sel = 0
                    }
                    loop {
                        sel = (sel + dir).rem_euclid(rows.len() as i32);
                        if rows[sel as usize].0 != 0 {
                            break;
                        }
                    }
                }
                _ => continue,
            },
            WM_TIMER => {
                if GetCapture() != d.h || GetAsyncKeyState(VK_ESCAPE as i32) < 0 {
                    break;
                }
                if msg.hwnd != h || msg.wParam != timer || (hold.is_none() && glide.is_none()) {
                    continue;
                }
            }
            _ => {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
                continue;
            }
        }
        if last != sel {
            hold = None;
            glide = if animate && timer != 0 && last >= 0 && sel >= 0 && (last - sel).abs() == 1 {
                Some((Instant::now(), pos))
            } else {
                None
            };
        }
        pos = sel as f32;
        if let Some((start, from)) = glide {
            let f = motion::ease(start.elapsed().as_secs_f32() / 0.092);
            pos = from + (pos - from) * f;
            if f >= 1. {
                glide = None;
            }
        }
        draw(
            sel,
            pos,
            hold.map_or(0., |s| (s.elapsed().as_secs_f32() / 0.65).min(1.)),
        );
        c.show(h, x, y);
    }
    if timer != 0 {
        KillTimer(h, timer);
    }
    ReleaseCapture();
    transition(false);
    DestroyWindow(h);
    if result == 14
        && !confirmed
        && MessageBoxW(
            d.h,
            w("¿Salir de RustDock?").as_ptr(),
            w("RustDock").as_ptr(),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION,
        ) != IDYES
    {
        return 0;
    }
    result
}
