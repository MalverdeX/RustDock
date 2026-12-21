use super::*;
use std::{collections::BTreeMap, rc::Rc};
use windows::{
    core::Interface,
    Win32::{
        Media::Audio::*,
        System::Com::{CoCreateInstance, CLSCTX_ALL},
    },
};

pub unsafe fn path(pid: u32) -> Option<String> {
    let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if h.is_null() {
        return None;
    }
    let mut buf = [0u16; 2048];
    let mut n = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n);
    CloseHandle(h);
    (ok != 0).then(|| String::from_utf16_lossy(&buf[..n as usize]))
}
pub unsafe fn image(p: &str) -> Option<Rc<Raster>> {
    if !p.to_lowercase().ends_with(".exe") {
        return None;
    }
    let alt = if stem(p).eq_ignore_ascii_case("RustWallPlayer") {
        Some(
            Path::new(p)
                .with_file_name("RustWall.ico")
                .to_string_lossy()
                .into_owned(),
        )
        .filter(|f| Path::new(f).exists())
    } else {
        companion(p)
    };
    let h = icon(alt.as_deref().unwrap_or(p));
    if h.is_null() {
        return None;
    }
    let r = Raster::from(h);
    DestroyIcon(h);
    usable(&r.src).then(|| Rc::new(r))
}
struct Row {
    key: String,
    name: String,
    icon: Option<Rc<Raster>>,
    vol: Vec<ISimpleAudioVolume>,
    level: i32,
    mute: bool,
}
#[derive(Default)]
pub struct Mixer {
    rows: Vec<Row>,
    page: usize,
    drag: Option<usize>,
    down: i32,
    hot: i32,
    failed: bool,
}
const COUNT: usize = 5;
impl Mixer {
    pub unsafe fn refresh(&mut self) {
        if self.drag.is_some() || self.down != 0 {
            return;
        }
        let mut rows = BTreeMap::new();
        let result = sessions(|pid, sys, vol, level, mute, _| {
            let key = if sys {
                "~system".to_string()
            } else {
                path(pid).unwrap_or_else(|| format!("Proceso {pid}"))
            };
            let row = rows.entry(key.clone()).or_insert_with(|| {
                let name = if sys {
                    "Sonidos del sistema".into()
                } else {
                    match stem(&key).as_str() {
                        "RustWallPlayer" => "RustWall".into(),
                        "azahar" => "Azahar".into(),
                        _ => stem(&key),
                    }
                };
                let icon = if let Some(old) = self.rows.iter().find(|r| r.key == key) {
                    old.icon.clone()
                } else {
                    image(&key)
                };
                Row {
                    key,
                    name,
                    icon,
                    vol: vec![],
                    level: 0,
                    mute: true,
                }
            });
            row.level = row.level.max((level * 100.).round() as i32);
            row.mute &= mute;
            row.vol.push(vol);
        });
        self.failed = result.is_err();
        self.rows = rows.into_values().collect();
        self.page = self.page.min(self.rows.len().saturating_sub(1) / COUNT);
    }
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }
    fn height(&self) -> i32 {
        76 + 64 * (self.rows.len().clamp(1, COUNT) as i32)
    }
    unsafe fn draw(&self, c: &Surface, k: f32, light: bool) {
        let v = |x: i32| (x as f32 * k).round() as i32;
        let p = control::Paint::new(c, k, light);
        let fg = p.fg;
        for (id, x, g) in [(1, 14, 18), (2, 248, 19), (3, 286, 20)] {
            if id == 2 && self.page == 0 || id == 3 && (self.page + 1) * COUNT >= self.rows.len() {
                continue;
            }
            p.card(
                x as f32,
                14.,
                34.,
                34.,
                17.,
                if self.hot == id { 1. } else { 0. },
            );
            p.symbol(g, x as f32 + 17., 31., 17., fg);
        }
        p.label(58, 12, 190, 38, 16, 600, false, "Mezclador de volumen", fg);
        if self.rows.is_empty() {
            p.label(
                0,
                62,
                336,
                56,
                14,
                400,
                true,
                if self.failed {
                    "Audio no disponible"
                } else {
                    "Sin sesiones de audio"
                },
                p.sub,
            );
        }
        for (i, row) in self
            .rows
            .iter()
            .skip(self.page * COUNT)
            .take(COUNT)
            .enumerate()
        {
            let y = 60 + i as i32 * 64;
            let id = 10 + 2 * i as i32;
            p.card(
                14.,
                y as f32,
                308.,
                57.,
                20.,
                if self.hot == id || self.hot == id + 1 {
                    0.45
                } else {
                    0.
                },
            );
            if self.hot == id || row.mute {
                p.rect(
                    21.,
                    (y + 8) as f32,
                    41.,
                    41.,
                    20.5,
                    if row.mute { 0xff5863 } else { p.accent },
                    0.23,
                    0.,
                );
            }
            if let Some(r) = &row.icon {
                r.draw(c, v(28), v(y + 15), v(27))
            } else {
                p.symbol(5, 41., (y + 28) as f32, 22., fg);
            }
            if row.mute {
                p.rect(44., (y + 31) as f32, 18., 18., 9., 0xd7324b, 1., 0.);
                p.symbol(15, 53., (y + 40) as f32, 12., 0xffffff);
            }
            p.label(74, y + 3, 176, 25, 14, 600, false, &row.name, fg);
            p.label(
                252,
                y + 3,
                62,
                25,
                13,
                400,
                true,
                &if row.mute {
                    "Silencio".into()
                } else {
                    format!("{} %", row.level)
                },
                p.sub,
            );
            p.slider(
                78.,
                302.,
                (y + 39) as f32,
                row.level,
                row.mute,
                if self.hot == id + 1 { 1. } else { 0. },
            );
        }
    }
    unsafe fn input(&mut self, h: HWND, m: &MSG, r: RECT) -> bool {
        let x = (m.pt.x - r.left) * 336 / (r.right - r.left).max(1);
        let y = (m.pt.y - r.top) * self.height() / (r.bottom - r.top).max(1);
        let slot = (y - 60).max(0) / 64;
        let ix = self.page * COUNT + slot as usize;
        let id = if (14..48).contains(&y) {
            match x {
                14..=48 => 1,
                248..=282 => 2,
                286..=320 => 3,
                _ => 0,
            }
        } else if y >= 60 && (y - 60) % 64 < 57 && ix < self.rows.len() && (14..322).contains(&x) {
            10 + slot * 2 + (x >= 66) as i32
        } else {
            0
        };
        self.hot = id;
        match m.message {
            WM_LBUTTONDOWN => {
                self.down = id;
                SetCapture(h);
                if id >= 10 && id % 2 == 1 {
                    self.drag = Some(ix)
                }
            }
            WM_LBUTTONUP => {
                let was = self.down;
                self.down = 0;
                ReleaseCapture();
                if self.drag.is_none() && id == was {
                    match id {
                        1 => return true,
                        2 => self.page = self.page.saturating_sub(1),
                        3 if (self.page + 1) * COUNT < self.rows.len() => self.page += 1,
                        n if n >= 10 && n % 2 == 0 => {
                            let row = &mut self.rows[ix];
                            let mute = !row.mute;
                            for v in &row.vol {
                                if v.SetMute(mute, null()).is_ok() {
                                    row.mute = mute;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            WM_CAPTURECHANGED => {
                self.drag = None;
                self.down = 0;
            }
            WM_MOUSEWHEEL if self.drag.is_none() => {
                if (m.wParam >> 16) as i16 > 0 {
                    self.page = self.page.saturating_sub(1)
                } else if (self.page + 1) * COUNT < self.rows.len() {
                    self.page += 1
                }
            }
            _ => {}
        }
        if let Some(i) = self.drag {
            let row = &mut self.rows[i];
            let level = ((x - 78) as f32 * 100. / 224.).round().clamp(0., 100.) as i32;
            for v in &row.vol {
                if v.SetMasterVolume(level as f32 / 100., null()).is_ok() {
                    row.level = level;
                }
            }
            if m.message == WM_LBUTTONUP {
                self.drag = None;
            }
        }
        false
    }
}
impl Panel {
    pub unsafe fn mixer_input(&mut self, d: &Dock, m: &MSG) {
        let mix = self.mixer.as_mut().unwrap();
        let old = mix.hot;
        if mix.input(self.hw, m, self.rect) {
            self.switch_page();
            self.mixer = None;
        } else if m.message == WM_MOUSEMOVE && old == mix.hot && !mix.dragging() {
            return;
        }
        self.draw(d)
    }
    pub fn mix_height(&self) -> i32 {
        self.mixer
            .as_ref()
            .map_or(control::H, |m| (m.height() * control::W + 168) / 336)
    }
    pub unsafe fn mix_draw(&self, c: &Surface, k: f32, d: &Dock) {
        self.mixer.as_ref().unwrap().draw(c, k, d.light)
    }
}

#[test]
#[ignore = "Requires an interactive Windows audio device"]
fn isolated_volume_and_mute() {
    unsafe {
        assert!(CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) >= 0);
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
        let dev = devices
            .GetDefaultAudioEndpoint(eRender, eMultimedia)
            .unwrap();
        let manager = dev
            .Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)
            .unwrap();
        let guid = windows::core::GUID::new().unwrap();
        let vol = manager.GetSimpleAudioVolume(Some(&guid), 0).unwrap();
        let mut mixer = Mixer::default();
        mixer.rows.push(Row {
            key: String::new(),
            name: String::new(),
            icon: None,
            vol: vec![vol.clone()],
            level: 0,
            mute: false,
        });
        let rect = RECT {
            left: -336,
            top: 10,
            right: 0,
            bottom: 150,
        };
        let mut click = |x: i32| {
            let mut msg: MSG = zeroed();
            msg.pt = POINT { x: x - 336, y: 109 };
            for m in [WM_LBUTTONDOWN, WM_LBUTTONUP] {
                msg.message = m;
                mixer.input(null_mut(), &msg, rect);
            }
        };
        for (x, v) in [(78, 0.), (190, 0.5), (302, 1.)] {
            click(x);
            assert!((vol.GetMasterVolume().unwrap() - v).abs() < 0.001);
        }
        click(40);
        assert!(vol.GetMute().unwrap().as_bool());
        click(40);
        assert!(!vol.GetMute().unwrap().as_bool());
    }
}

unsafe fn sessions(
    mut visit: impl FnMut(u32, bool, ISimpleAudioVolume, f32, bool, bool),
) -> windows::core::Result<()> {
    let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let endpoints = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
    for i in 0..endpoints.GetCount()? {
        let Ok(dev) = endpoints.Item(i) else { continue };
        let Ok(manager) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
            continue;
        };
        let Ok(list) = manager.GetSessionEnumerator() else {
            continue;
        };
        for j in 0..list.GetCount().unwrap_or(0) {
            let Ok(session) = list.GetSession(j) else {
                continue;
            };
            if session.GetState().ok() == Some(AudioSessionStateExpired) {
                continue;
            }
            let (Ok(ctrl), Ok(vol)) = (
                session.cast::<IAudioSessionControl2>(),
                session.cast::<ISimpleAudioVolume>(),
            ) else {
                continue;
            };
            let (Ok(level), Ok(mute)) = (vol.GetMasterVolume(), vol.GetMute()) else {
                continue;
            };
            let pid = ctrl.GetProcessId().unwrap_or(0);
            let sys = ctrl.IsSystemSoundsSession().0 == 0;
            visit(
                pid,
                sys,
                vol,
                level,
                mute.as_bool(),
                session.GetState().ok() == Some(AudioSessionStateActive),
            );
        }
    }
    Ok(())
}

#[derive(Default)]
pub struct PlayerVolume {
    source: String,
    handles: Vec<ISimpleAudioVolume>,
}
impl PlayerVolume {
    pub unsafe fn refresh(&mut self, source: &str) -> Option<u8> {
        self.handles.clear();
        self.source = source.to_owned();
        if source.is_empty() {
            return None;
        }
        let mut active = false;
        let mut level = 0.;
        let _ = sessions(|pid, sys, vol, n, mute, playing| {
            if sys || pid == 0 || (!playing && active) {
                return;
            }
            let Some(file) = path(pid) else { return };
            let exe = stem(&file);
            if !island::source_matches(source, &exe)
                && !(source.contains('!') && package_matches(pid, source))
            {
                return;
            }
            if playing && !active {
                self.handles.clear();
                active = true;
                level = 0.;
            }
            self.handles.push(vol);
            if !mute {
                level = f32::max(level, n);
            }
        });
        (!self.handles.is_empty()).then_some((level * 100.).round() as u8)
    }
    pub unsafe fn set(&self, source: &str, n: u8) -> bool {
        if source != self.source || self.handles.is_empty() {
            return false;
        }
        let mut ok = true;
        for v in &self.handles {
            if v.SetMasterVolume(n.min(100) as f32 / 100., null()).is_err() {
                ok = false;
                continue;
            }
            if n > 0 && v.GetMute().is_ok_and(|m| m.as_bool()) {
                ok &= v.SetMute(false, null()).is_ok();
            }
        }
        ok
    }
}
unsafe fn package_matches(pid: u32, id: &str) -> bool {
    let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if h.is_null() {
        return false;
    }
    let mut buf = [0u16; 512];
    let mut n = 512;
    let ok = windows_sys::Win32::Storage::Packaging::Appx::GetApplicationUserModelId(
        h,
        &mut n,
        buf.as_mut_ptr(),
    );
    CloseHandle(h);
    ok == 0
        && (2..=512).contains(&n)
        && String::from_utf16_lossy(&buf[..n as usize - 1]).eq_ignore_ascii_case(id)
}
