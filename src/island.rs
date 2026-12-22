use super::*;
use std::{sync::mpsc, time::Duration};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Playback,
};
use windows_sys::Win32::System::Performance::*;

#[derive(Default, PartialEq)]
struct Data {
    quota: Option<quota::Quota>,
    cover: Arc<[u8]>,
    track: (String, String, String),

    seekable: bool,
    position: i64,
    duration: i64,
    shuffle: bool,
    repeat: bool,
    title: String,
    artist: String,
    playing: bool,
    cpu: Option<u8>,
    gpu: Option<u8>,
    ram: Option<u8>,
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Action {
    Shuffle,
    Repeat,
    Previous,
    Toggle,
    Next,
    Focus,
    Reset,
    Source,
    Tasks,
    Chat,
    Clock,
    Power,
}
enum Request {
    Refresh(bool),
    Media(Action),
    Seek((String, String, String), i64),
}

#[derive(Default)]
struct Counters {
    query: isize,
    cpu: isize,
    gpu: isize,
}
impl Drop for Counters {
    fn drop(&mut self) {
        unsafe {
            if self.query != 0 {
                PdhCloseQuery(self.query);
            }
        }
    }
}
impl Counters {
    unsafe fn sample(&mut self, out: &mut Data) {
        let mut memory: MEMORYSTATUSEX = std::mem::zeroed();
        memory.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        out.ram =
            (GlobalMemoryStatusEx(&mut memory) != 0).then_some(memory.dwMemoryLoad.min(100) as u8);
        if self.query == 0 {
            if PdhOpenQueryW(null(), 0, &mut self.query) != 0 {
                return;
            }
            PdhAddEnglishCounterW(
                self.query,
                w(r"\Processor(_Total)\% Processor Time").as_ptr(),
                0,
                &mut self.cpu,
            );
            PdhAddEnglishCounterW(
                self.query,
                w(r"\GPU Engine(*)\Utilization Percentage").as_ptr(),
                0,
                &mut self.gpu,
            );
            PdhCollectQueryData(self.query);
            return;
        }
        if PdhCollectQueryData(self.query) != 0 {
            return;
        }
        let mut val = zeroed::<PDH_FMT_COUNTERVALUE>();
        if self.cpu != 0
            && PdhGetFormattedCounterValue(self.cpu, PDH_FMT_DOUBLE, null_mut(), &mut val) == 0
            && val.CStatus <= 1
        {
            out.cpu = Some(val.Anonymous.doubleValue.round().clamp(0., 100.) as u8)
        }
        if self.gpu == 0 {
            return;
        }
        let (mut bytes, mut n) = (0, 0);
        PdhGetFormattedCounterArrayW(self.gpu, PDH_FMT_DOUBLE, &mut bytes, &mut n, null_mut());
        if bytes == 0 || bytes > 16_777_216 {
            return;
        }
        let mut buf = vec![0u64; (bytes as usize).div_ceil(8)];
        let ptr = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        if PdhGetFormattedCounterArrayW(self.gpu, PDH_FMT_DOUBLE, &mut bytes, &mut n, ptr) != 0 {
            return;
        }
        // Sum per-process loads on each physical engine, report busiest engine.
        let mut loads = std::collections::HashMap::<String, f64>::new();
        for item in std::slice::from_raw_parts(ptr, n as usize) {
            if item.FmtValue.CStatus > 1 || item.szName.is_null() {
                continue;
            }
            let name = windows::core::PCWSTR(item.szName)
                .to_string()
                .unwrap_or_default();
            if let Some((_, engine)) = name.split_once("_luid_") {
                *loads.entry(engine.to_owned()).or_default() += item.FmtValue.Anonymous.doubleValue;
            }
        }
        out.gpu = loads
            .into_values()
            .reduce(f64::max)
            .map(|v| v.round().clamp(0., 100.) as u8);
    }
}
fn worker(rx: mpsc::Receiver<Request>, tx: mpsc::Sender<Data>) {
    unsafe {
        CoInitializeEx(null(), COINIT_MULTITHREADED as u32);
    }
    let mut manager = None;
    let mut cached = None;
    let mut counters = Counters::default();
    let mut expanded = false;
    while let Ok(req) = rx.recv() {
        let mut data = Data::default();
        if let Request::Refresh(open) = req {
            expanded = open;
        }
        if expanded {
            unsafe { counters.sample(&mut data) }
        } else if counters.query != 0 {
            counters = Counters::default()
        }
        if !expanded {
            continue;
        }
        if manager.is_none() {
            manager = Manager::RequestAsync().and_then(|a| a.get()).ok()
        }
        if let Some(session) = manager.as_ref().and_then(|m| m.GetCurrentSession().ok()) {
            if let Request::Media(a) = req {
                let _ = match a {
                    Action::Shuffle => session.TryChangeShuffleActiveAsync(
                        !session
                            .GetPlaybackInfo()
                            .and_then(|i| i.IsShuffleActive()?.Value())
                            .unwrap_or(false),
                    ),
                    Action::Repeat => session.TryChangeAutoRepeatModeAsync(
                        if session
                            .GetPlaybackInfo()
                            .and_then(|i| i.AutoRepeatMode()?.Value())
                            .unwrap_or(Repeat::None)
                            == Repeat::None
                        {
                            Repeat::List
                        } else {
                            Repeat::None
                        },
                    ),
                    Action::Previous => session.TrySkipPreviousAsync(),
                    Action::Next => session.TrySkipNextAsync(),
                    _ => session.TryTogglePlayPauseAsync(),
                }
                .and_then(|v| v.get());
            }
            data.playing = session
                .GetPlaybackInfo()
                .and_then(|p| p.PlaybackStatus())
                .is_ok_and(|s| s == Playback::Playing);
            if let Ok(props) = session.TryGetMediaPropertiesAsync().and_then(|a| a.get()) {
                data.title = props.Title().unwrap_or_default().to_string_lossy();
                data.artist = props.Artist().unwrap_or_default().to_string_lossy();
                let key = (
                    data.title.clone(),
                    data.artist.clone(),
                    session
                        .SourceAppUserModelId()
                        .unwrap_or_default()
                        .to_string_lossy(),
                );
                data.track = key.clone();

                if cached.as_ref().is_none_or(|(k, _)| k != &key) {
                    cached = Some((key, cover(&props).unwrap_or_default()));
                }
                if let Some((_, art)) = &cached {
                    data.cover = Arc::clone(art)
                }
                if let Ok(info) = session.GetPlaybackInfo() {
                    data.seekable = info
                        .Controls()
                        .and_then(|c| c.IsPlaybackPositionEnabled())
                        .unwrap_or(false);
                    data.shuffle = info
                        .IsShuffleActive()
                        .and_then(|i| i.Value())
                        .unwrap_or(false);
                    data.repeat = info
                        .AutoRepeatMode()
                        .and_then(|i| i.Value())
                        .unwrap_or(Repeat::None)
                        != Repeat::None;
                }
                if let Ok(t) = session.GetTimelineProperties() {
                    let start = t.StartTime().unwrap_or_default().Duration;
                    data.position = t
                        .Position()
                        .unwrap_or_default()
                        .Duration
                        .saturating_sub(start);
                    data.duration = t
                        .EndTime()
                        .unwrap_or_default()
                        .Duration
                        .saturating_sub(start);
                    data.seekable &= data.duration > 0;
                    // GSMTC players often send a position only when playback changes.
                    if data.playing && data.duration > 0 {
                        let rate = session
                            .GetPlaybackInfo()
                            .and_then(|i| i.PlaybackRate()?.Value())
                            .unwrap_or(1.);
                        if let Ok(stamp) = t.LastUpdatedTime() {
                            let now = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_nanos() as i64
                                / 100
                                + 116444736000000000;
                            data.position = playing_position(
                                data.position,
                                data.duration,
                                rate,
                                stamp.UniversalTime,
                                now,
                            );
                        }
                    }
                    if let Request::Seek(track, position) = &req {
                        if data.seekable && track == &data.track {
                            let target = seek_target(
                                start,
                                data.duration,
                                *position,
                                t.MinSeekTime().unwrap_or_default().Duration,
                                t.MaxSeekTime().unwrap_or_default().Duration,
                            );
                            if session
                                .TryChangePlaybackPositionAsync(target)
                                .and_then(|a| a.get())
                                .unwrap_or(false)
                            {
                                data.position = target.saturating_sub(start);
                            }
                        }
                    }
                }
            }
        }
        if tx.send(data).is_err() {
            break;
        }
    }
}
const SESSION: u64 = 1500;
struct Focus {
    left: Duration,
    start: Option<Instant>,
}
impl Focus {
    fn new() -> Self {
        Self {
            left: Duration::from_secs(SESSION),
            start: None,
        }
    }
    fn remaining(&self) -> Duration {
        self.left
            .saturating_sub(self.start.map_or(Duration::ZERO, |s| s.elapsed()))
    }
    fn toggle(&mut self) {
        self.left = self.remaining();
        if self.start.take().is_none() {
            if self.left.is_zero() {
                self.left = Duration::from_secs(SESSION)
            }
            self.start = Some(Instant::now())
        }
    }
    fn seconds(&self) -> u64 {
        self.remaining().as_secs_f64().ceil() as u64
    }
}
const W: i32 = 408;
const H: i32 = 218;
struct Button(i32, i32, i32, i32, Action);
const BUTTONS: [Button; 14] = [
    Button(120, 53, 45, 42, Action::Shuffle),
    Button(177, 53, 45, 42, Action::Previous),
    Button(234, 53, 45, 42, Action::Toggle),
    Button(291, 53, 45, 42, Action::Next),
    Button(348, 53, 45, 42, Action::Repeat),
    Button(14, 133, 141, 70, Action::Focus),
    Button(155, 133, 44, 70, Action::Reset),
    Button(14, 23, 81, 84, Action::Source),
    Button(120, 12, 162, 41, Action::Source),
    Button(282, 35, 110, 18, Action::Source),
    Button(282, 10, 56, 25, Action::Clock),
    Button(340, 10, 54, 25, Action::Power),
    Button(209, 132, 185, 72, Action::Tasks),
    Button(14, 214, 380, 48, Action::Chat),
];
fn hit(x: i32, y: i32) -> Option<Action> {
    BUTTONS
        .iter()
        .find(|b| (b.0..b.0 + b.2).contains(&x) && (b.1..b.1 + b.3).contains(&y))
        .map(|b| b.4)
}
pub(super) fn source_matches(source: &str, name: &str) -> bool {
    if name.is_empty() || source.is_empty() {
        return false;
    }
    let id = source.to_ascii_lowercase();
    let exe = name.to_ascii_lowercase();
    let exe = exe.strip_suffix(".exe").unwrap_or(&exe);
    let id = id.strip_suffix(".exe").unwrap_or(&id);
    id == exe
        || id
            .strip_prefix(exe)
            .is_some_and(|rest| rest.starts_with('.'))
        || matches!(
            (id, exe),
            ("microsoft.microsoftedge.stable", "msedge") | ("google.chrome", "chrome")
        )
}

unsafe fn show_source(d: &Dock, source: &str, title: &str) -> bool {
    let title = title.to_lowercase();
    let mut candidate = None;
    for (key, path, h) in d.windows() {
        let exe = Path::new(&path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        if !source_matches(source, exe)
            && !source_matches(source, &key)
            && !(source.contains('!')
                && app_link(h).is_some_and(|link| {
                    link.rsplit('\\')
                        .next()
                        .is_some_and(|id| id.eq_ignore_ascii_case(source))
                }))
        {
            continue;
        }
        candidate.get_or_insert(h);
        if title.is_empty() {
            break;
        }
        let mut buf = [0u16; 512];
        let n = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
        if String::from_utf16_lossy(&buf[..n.max(0) as usize])
            .to_lowercase()
            .contains(&title)
        {
            candidate = Some(h);
            break;
        }
    }
    if let Some(h) = candidate {
        if IsIconic(h) != 0 {
            ShowWindowAsync(h, SW_RESTORE);
        }
        if SetForegroundWindow(h) != 0 || GetForegroundWindow() == h {
            return true;
        }
    }
    false
}

#[test]
fn island_shortcuts() {
    assert_eq!(hit(50, 55), Some(Action::Source));
    assert_eq!(hit(170, 39), Some(Action::Source));
    assert_eq!(hit(310, 22), Some(Action::Clock));
    assert_eq!(hit(365, 24), Some(Action::Power));
    for y in [148, 168, 188] {
        assert_eq!(hit(260, y), Some(Action::Tasks));
    }
    assert_eq!(hit(280, 230), Some(Action::Chat));
    assert_eq!(hit(220, 110), None);
    assert!(source_matches("Brave", "brave.exe"));
    assert!(source_matches("Chrome.Default", "chrome.exe"));
    assert!(!source_matches("Brave", "brave-helper.exe"));
}

fn playing_position(pos: i64, duration: i64, rate: f64, stamp: i64, now: i64) -> i64 {
    let elapsed = if stamp > 0 && rate.is_finite() {
        now.saturating_sub(stamp).max(0)
    } else {
        0
    };
    pos.saturating_add((rate * elapsed as f64) as i64)
        .clamp(0, duration.max(0))
}
#[test]
fn timeline_advances() {
    assert_eq!(playing_position(14, 196, 1., 10, 119), 123);
    assert_eq!(playing_position(14, 196, 0., 10, 119), 14);
    assert_eq!(playing_position(14, 196, 2., 10, 119), 196);
    assert_eq!(playing_position(14, 196, 1., 0, 119), 14);
}
fn volume_hit(x: i32, y: i32) -> bool {
    (96..120).contains(&x) && (14..116).contains(&y)
}
fn volume_at(y: i32) -> u8 {
    (((94 - y).clamp(0, 72) * 100 + 36) / 72) as u8
}
#[test]
fn volume_limits() {
    for (y, n) in [(0, 100), (22, 100), (58, 50), (94, 0), (151, 0)] {
        assert_eq!(volume_at(y), n);
    }
    for x in 96..120 {
        for y in 14..116 {
            assert!(volume_hit(x, y));
            assert!(hit(x, y).is_none() && !seek_hit(x, y));
        }
    }
}
const SEEK_LEFT: i32 = 166;
const SEEK_WIDTH: i32 = 174;
fn seek_position(x: i32, duration: i64) -> i64 {
    let offset = (x - SEEK_LEFT).clamp(0, SEEK_WIDTH);
    (duration.max(0) as i128 * offset as i128 / SEEK_WIDTH as i128) as i64
}
fn seek_hit(x: i32, y: i32) -> bool {
    (SEEK_LEFT - 5..=SEEK_LEFT + SEEK_WIDTH + 5).contains(&x) && (96..=122).contains(&y)
}
fn seek_target(start: i64, duration: i64, position: i64, min: i64, max: i64) -> i64 {
    let end = start.saturating_add(duration.max(0));
    let raw = start.saturating_add(position.clamp(0, duration.max(0)));
    if min < max && min.max(start) <= max.min(end) {
        raw.clamp(min.max(start), max.min(end))
    } else {
        raw
    }
}
#[test]
fn seek_limits() {
    assert!(seek_hit(166, 108) && seek_hit(340, 108));
    assert!(!seek_hit(250, 90));
    assert_eq!(seek_position(0, 300), 0);
    assert_eq!(seek_position(253, 300), 150);
    assert_eq!(seek_position(500, 300), 300);
    assert_eq!(seek_target(10, 300, 150, 10, 310), 160);
    assert_eq!(seek_target(10, 300, 300, 10, 280), 280);
    assert_eq!(seek_target(10, 300, 0, 20, 280), 20);
    assert_eq!(seek_target(10, 300, 300, 0, 0), 310);
}

// Audio runs in its own COM apartment thread. Reads and writes carry a
// revision so delayed mixer samples cannot undo more recent input.
struct AudioRequest {
    source: String,
    revision: u64,
    level: Option<u8>,
}
impl AudioRequest {
    fn merge(&mut self, next: Self) {
        if self.source != next.source || next.level.is_some() || self.level.is_none() {
            *self = next;
        }
    }
}

struct AudioControl {
    tx: mpsc::Sender<AudioRequest>,
    rx: mpsc::Receiver<(u64, Option<u8>)>,
    source: String,
    revision: u64,
    level: Option<u8>,
}
impl AudioControl {
    fn new() -> Self {
        let (tx, requests) = mpsc::channel::<AudioRequest>();
        let (results, rx) = mpsc::channel();
        std::thread::spawn(move || unsafe {
            let hr = CoInitializeEx(null(), COINIT_MULTITHREADED as u32);
            if hr < 0 {
                return;
            }
            let mut audio = mixer::PlayerVolume::default();
            let mut pending = None;
            while let Some(mut req) = pending.take().or_else(|| requests.recv().ok()) {
                // Skip obsolete positions if an audio driver was busy.
                for newer in requests.try_iter() {
                    if newer.source != req.source {
                        pending = Some(newer);
                        break;
                    }
                    req.merge(newer);
                }
                if let Some(n) = req.level {
                    if !audio.set(&req.source, n) {
                        audio.refresh(&req.source);
                        if !audio.set(&req.source, n) {
                            let _ = results.send((req.revision, None));
                        }
                    }
                } else {
                    let level = audio.refresh(&req.source);
                    let _ = results.send((req.revision, level));
                }
            }
            drop(audio);
            CoUninitialize();
        });
        Self {
            tx,
            rx,
            source: String::new(),
            revision: 0,
            level: None,
        }
    }
    fn request(&self, level: Option<u8>) {
        let _ = self.tx.send(AudioRequest {
            source: self.source.clone(),
            revision: self.revision,
            level,
        });
    }
    fn bind(&mut self, source: &str) {
        if self.source != source {
            self.source = source.to_owned();
            self.revision = self.revision.wrapping_add(1);
            self.level = None;
            self.request(None);
        }
    }
    fn set(&mut self, n: u8) {
        self.revision = self.revision.wrapping_add(1);
        self.level = Some(n);
        self.request(Some(n));
    }
    fn update(&mut self, dragging: bool) -> bool {
        let old = self.level;
        for (rev, n) in self.rx.try_iter() {
            if rev == self.revision && !dragging {
                self.level = n;
            }
        }
        self.level != old
    }
}
#[test]
fn audio_latest_input_wins() {
    let cmd = |s: &str, level| AudioRequest {
        source: s.to_owned(),
        revision: 1,
        level,
    };
    let mut req = cmd("a", None);
    for n in 0..=100 {
        req.merge(cmd("a", Some(n)));
    }
    req.merge(cmd("a", None));
    assert_eq!(req.level, Some(100));
    req.merge(cmd("b", None));
    assert_eq!(req.level, None);
    assert_eq!(req.source, "b");
}
#[test]
fn audio_ignores_old_reads() {
    let (tx, _requests) = mpsc::channel();
    let (results, rx) = mpsc::channel();
    let mut control = AudioControl {
        tx,
        rx,
        source: "a".into(),
        revision: 0,
        level: Some(50),
    };
    control.set(23);
    results.send((0, Some(80))).unwrap();
    assert!(!control.update(false));
    assert_eq!(control.level, Some(23));
    control.bind("b");
    results.send((1, Some(23))).unwrap();
    assert!(!control.update(false));
    assert_eq!(control.level, None);
}

#[derive(Default, Clone, Copy)]
struct Feedback {
    from: f32,
    target: f32,
    start: Option<Instant>,
    tap: Option<Instant>,
}
impl Feedback {
    fn sample(&self, now: Instant) -> (f32, f32, bool) {
        let elapsed = |s: Instant| now.saturating_duration_since(s).as_secs_f32();
        let t = self.start.map_or(1., |s| {
            elapsed(s) / if self.target > 0. { 0.115 } else { 0.165 }
        });
        let u = self.tap.map_or(1., |s| elapsed(s) / 0.225);
        let pulse = if u < 0.25 {
            motion::ease(u * 4.)
        } else {
            1. - motion::ease((u - 0.25) / 0.75)
        };
        (
            self.from + (self.target - self.from) * motion::ease(t),
            pulse,
            t < 1. || u < 1.,
        )
    }
    fn set(&mut self, on: bool, now: Instant, animate: bool) {
        self.from = self.sample(now).0;
        self.target = if on { 1. } else { 0. };
        self.start = animate.then_some(now);
        if !animate {
            self.tap = None;
        }
    }
}
#[test]
fn feedback_reverses_without_jumps_and_settles() {
    let mut f = Feedback::default();
    let now = Instant::now();
    f.set(true, now, true);
    let mid = now + Duration::from_millis(55);
    let v = f.sample(mid).0;
    assert!(v > 0. && v < 1.);
    f.set(false, mid, true);
    assert_eq!(v, f.sample(mid).0);
    f.tap = Some(mid);
    assert!(f.sample(mid + Duration::from_millis(56)).1 > 0.99);
    assert_eq!(f.sample(mid + Duration::from_millis(240)), (0., 0., false));
    f.set(true, mid, false);
    assert_eq!(f.sample(mid), (1., 0., false));
}
pub struct Island {
    feedback: [Feedback; 16],
    slider: Option<usize>,
    quota_monitor: quota::Monitor,
    drag_volume: bool,
    audio: AudioControl,
    drag_time: Option<i64>,
    pub hwnd: HWND,
    motion: motion::Motion,
    open: bool,
    visible: bool,
    leave: Instant,
    entered: Option<Instant>,
    tx: mpsc::SyncSender<Request>,
    rx: mpsc::Receiver<Data>,
    next: Instant,
    data: Data,
    focus: Focus,
    dirty: bool,
    hover: Option<Action>,
    key: (i32, i32, u32, bool, String, String, u64),
    loading: bool,
    previous: Option<(Surface, Instant)>,
    magnet: (i32, i32),
    surface: Option<Surface>,
}
impl Island {
    pub unsafe fn new(class: &[u16], h: HWND) -> Self {
        let hwnd = win(class, WS_EX_LAYERED | WS_EX_TRANSPARENT, h);
        SetWindowTextW(hwnd, w("RustDock · Cristal").as_ptr());
        let (tx, requests) = mpsc::sync_channel(2);
        let (results, rx) = mpsc::channel();
        std::thread::spawn(move || worker(requests, results));
        Self {
            hwnd,
            quota_monitor: quota::Monitor::new(),
            motion: motion::Motion::new(),
            open: false,
            visible: false,
            leave: Instant::now(),
            entered: None,
            tx,
            rx,
            next: Instant::now(),
            data: Data::default(),
            focus: Focus::new(),
            dirty: true,
            hover: None,
            feedback: [Feedback::default(); 16],
            slider: None,
            drag_time: None,
            drag_volume: false,
            audio: AudioControl::new(),
            key: Default::default(),
            loading: true,
            previous: None,
            magnet: (0, 0),
            surface: None,
        }
    }
    pub fn animating(&self) -> bool {
        self.visible && (self.dirty || self.motion.fraction() < 1.)
    }
    fn change(&mut self, open: bool) {
        if open != self.open {
            self.open = open;
            // The resting clock never steals clicks from the tabs behind it.
            unsafe {
                let style = GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32;
                SetWindowLongW(
                    self.hwnd,
                    GWL_EXSTYLE,
                    if open {
                        style & !WS_EX_TRANSPARENT
                    } else {
                        style | WS_EX_TRANSPARENT
                    } as i32,
                );
            }
            if !open {
                self.audio.bind("");
            }
            self.previous = None;
            self.magnet = (0, 0);
            self.motion.change(open);
            self.next = Instant::now();
            self.dirty = true;
            self.hover = None;
            self.feedback = [Feedback::default(); 16];
            self.slider = None;
        }
    }
    pub unsafe fn tick(&mut self, d: &Dock, p: POINT, full: bool) {
        if self.hwnd.is_null() {
            return;
        }
        if (self.drag_volume || self.drag_time.is_some())
            && (GetCapture() != self.hwnd
                || full
                || self.key.0 != (d.area.left + d.area.right) / 2
                || self.key.2 != d.scale.to_bits())
        {
            self.cancel_seek();
        }
        if full {
            self.entered = None;
            if self.visible {
                ShowWindow(self.hwnd, SW_HIDE);
                self.visible = false;
                self.change(false);
                self.entered = None;
                let _ = self.tx.try_send(Request::Refresh(false));
            }
            return;
        }
        let now = Instant::now();
        let center = (d.area.left + d.area.right) / 2;
        let trigger = hotspot(p.x - center, p.y - d.area.top, d.scale) && GetAsyncKeyState(1) >= 0;
        if trigger || self.open {
            if let Some(update) = self.quota_monitor.refresh() {
                self.data.quota = update;
                self.dirty = true;
            }
        }
        let mut rect = zeroed::<RECT>();
        GetWindowRect(self.hwnd, &mut rect);
        let inside = trigger
            || (self.open
                && self.visible
                && PtInRect(&rect, p) != 0
                && p.y > d.area.top + 2
                && center == self.key.0);
        if inside || self.drag_volume || self.drag_time.is_some() {
            self.leave = now;
            if self.entered.get_or_insert(now).elapsed().as_millis() >= 150
                && GetAsyncKeyState(1) >= 0
            {
                self.change(true)
            }
        } else {
            self.entered = None;
            if self.leave.elapsed().as_millis() > 280 {
                self.change(false)
            }
        }
        let hover = if self.open && inside {
            hit(
                ((p.x - rect.left) as f32 / d.scale) as i32 - PAD,
                ((p.y - rect.top) as f32 / d.scale) as i32 - PAD,
            )
        } else {
            None
        };
        let magnet =
            if hover == Some(Action::Toggle) && motion::enabled() && self.motion.fraction() >= 1. {
                let b = &BUTTONS[2];
                let pull = |n: i32| (n / 7).clamp(-2, 2);
                (
                    pull(((p.x - rect.left) as f32 / d.scale) as i32 - PAD - b.0 - b.2 / 2),
                    pull(((p.y - rect.top) as f32 / d.scale) as i32 - PAD - 74),
                )
            } else {
                (0, 0)
            };
        if magnet != self.magnet {
            self.magnet = magnet;
            self.dirty = true;
        }
        self.highlight(
            hover,
            if inside && self.open {
                Some(self.local_point(d, p))
            } else {
                None
            },
            false,
        );
        if self.audio.update(self.drag_volume) {
            self.dirty = true;
        }
        if now >= self.next {
            if self.open && !self.drag_volume && !self.audio.source.is_empty() {
                self.audio.request(None);
            }
            let _ = self.tx.try_send(Request::Refresh(self.open));
            self.next = now + Duration::from_secs(if self.open { 1 } else { 3600 })
        }
        while let Ok(mut data) = self.rx.try_recv() {
            data.quota = self.data.quota;
            if self.open {
                self.audio.bind(&data.track.2);
            }
            if self.data.track.2 != data.track.2
                || (self.drag_time.is_some() && (self.data.track != data.track || !data.seekable))
            {
                self.cancel_seek();
            }
            if self.loading || self.data.track != data.track || self.data.cover != data.cover {
                if self.open && self.motion.fraction() >= 1. && motion::enabled() {
                    self.previous = self.surface.take().map(|c| (c, Instant::now()));
                }
                self.loading = false;
                self.dirty = true;
            }
            if self.data != data {
                self.data = data;
                self.dirty = true
            }
        }
        if self.focus.start.is_some() && self.focus.remaining().is_zero() {
            self.focus.start = None;
            self.focus.left = Duration::ZERO;
            self.dirty = true
        }
        let key = (
            (d.area.left + d.area.right) / 2,
            d.area.top,
            d.scale.to_bits(),
            d.light,
            d.status.time.clone(),
            if self.open {
                d.status.bat.clone()
            } else {
                String::new()
            },
            if self.open { self.focus.seconds() } else { 0 },
        );
        if !self.visible || key != self.key {
            self.key = key;
            self.dirty = true
        }
        self.visible = true;
        if self.dirty {
            self.frame(d)
        }
    }
    fn local_point(&self, d: &Dock, mut pt: POINT) -> (i32, i32) {
        unsafe {
            ScreenToClient(self.hwnd, &mut pt);
        }
        (
            (pt.x as f32 / d.scale).round() as i32 - PAD,
            (pt.y as f32 / d.scale).round() as i32 - PAD,
        )
    }
    fn change_volume(&mut self, n: u8) {
        if self.audio.level != Some(n) {
            self.audio.set(n);
            self.dirty = true;
        }
    }
    unsafe fn cancel_seek(&mut self) {
        if self.drag_time.take().is_some() || self.drag_volume {
            self.drag_volume = false;
            if GetCapture() == self.hwnd {
                ReleaseCapture();
            }
            self.dirty = true;
        }
    }
    fn highlight(&mut self, hover: Option<Action>, point: Option<(i32, i32)>, tap: bool) {
        let slider = point.and_then(|(x, y)| {
            if volume_hit(x, y) && self.audio.level.is_some() {
                Some(14)
            } else if seek_hit(x, y) && self.data.seekable {
                Some(15)
            } else {
                None
            }
        });
        let hover = if slider.is_some() { None } else { hover };
        if self.hover == hover && self.slider == slider && !tap {
            return;
        }
        self.hover = hover;
        self.slider = slider;
        let now = Instant::now();
        let animate = motion::enabled();
        for (i, f) in self.feedback.iter_mut().enumerate() {
            let on = slider == Some(i) || BUTTONS.get(i).is_some_and(|b| Some(b.4) == hover);
            if on != (f.target > 0.) {
                f.set(on, now, animate);
            }
            if tap && on && animate {
                f.tap = Some(now);
            }
        }
        self.dirty = true;
    }
    pub unsafe fn pointer(&mut self, d: &Dock, msg: &MSG) -> bool {
        if self.open
            && self.motion.fraction() >= 1.
            && matches!(msg.message, WM_MOUSEMOVE | WM_LBUTTONDOWN)
        {
            let (x, y) = self.local_point(d, msg.pt);
            self.highlight(hit(x, y), Some((x, y)), msg.message == WM_LBUTTONDOWN);
        }
        match msg.message {
            WM_LBUTTONDOWN if self.open && self.motion.fraction() >= 1. => {
                let (x, y) = self.local_point(d, msg.pt);
                if volume_hit(x, y) {
                    if self.audio.level.is_some() {
                        SetCapture(self.hwnd);
                        if GetCapture() == self.hwnd {
                            self.drag_volume = true;
                            self.change_volume(volume_at(y));
                            self.dirty = true;
                        }
                    }
                    return true;
                }
                if self.data.seekable && seek_hit(x, y) {
                    SetCapture(self.hwnd);
                    if GetCapture() == self.hwnd {
                        self.drag_time = Some(seek_position(x, self.data.duration));
                        self.dirty = true;
                    }
                    return true;
                }
            }
            WM_MOUSEMOVE | WM_LBUTTONUP if self.drag_volume => {
                if GetCapture() != self.hwnd {
                    self.cancel_seek();
                    return true;
                }
                let (_, y) = self.local_point(d, msg.pt);
                self.change_volume(volume_at(y));
                if msg.message == WM_LBUTTONUP {
                    self.cancel_seek();
                    self.leave = Instant::now();
                }
                return true;
            }
            WM_MOUSEWHEEL if self.open && self.motion.fraction() >= 1. => {
                let (x, y) = self.local_point(d, msg.pt);
                if volume_hit(x, y) {
                    if let Some(n) = self.audio.level {
                        let step = (msg.wParam >> 16) as i16 as i32;
                        self.change_volume((n as i32 + step.signum() * 3).clamp(0, 100) as u8);
                    }
                    return true;
                }
            }
            WM_MOUSEMOVE | WM_LBUTTONUP if self.drag_time.is_some() => {
                if GetCapture() != self.hwnd {
                    self.cancel_seek();
                    return true;
                }
                let (x, _) = self.local_point(d, msg.pt);
                let position = seek_position(x, self.data.duration);
                if msg.message == WM_LBUTTONUP {
                    self.cancel_seek();
                    self.leave = Instant::now();
                    if self
                        .tx
                        .try_send(Request::Seek(self.data.track.clone(), position))
                        .is_ok()
                    {
                        self.data.position = position;
                        self.next = Instant::now() + Duration::from_millis(350);
                    }
                } else if self.drag_time != Some(position) {
                    self.drag_time = Some(position);
                    self.dirty = true;
                }
                return true;
            }
            WM_CANCELMODE | WM_CAPTURECHANGED => self.cancel_seek(),
            WM_LBUTTONUP => {
                self.click(d, msg.pt);
                return true;
            }
            _ => {}
        }
        false
    }

    unsafe fn click(&mut self, d: &Dock, p: POINT) {
        if !self.open {
            self.change(true);
            return;
        }
        if self.motion.fraction() < 1. {
            return;
        }
        let mut q = p;
        ScreenToClient(self.hwnd, &mut q);
        match hit(
            (q.x as f32 / d.scale) as i32 - PAD,
            (q.y as f32 / d.scale) as i32 - PAD,
        ) {
            Some(Action::Tasks) => {
                if !show_source(d, "taskmgr", "") {
                    run("taskmgr.exe");
                }
            }
            Some(Action::Chat) if self.data.quota.is_some() => {
                if !show_source(d, "chatgpt", "") {
                    if let Some(app) = d.apps[..d.n].iter().find(|a| a.key == "chatgpt") {
                        run(&app.path);
                    } else if !try_open(r"shell:AppsFolder\OpenAI.Codex_2p2nqsd0c76g0!App") {
                        run("https://chatgpt.com/");
                    }
                }
            }
            Some(Action::Chat) => return,
            Some(Action::Source) => {
                let id = &self.data.track.2;
                if !show_source(d, id, &self.data.title) {
                    if id.is_empty()
                        || !id
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || ".-_!".contains(c))
                        || !try_open(&format!(r"shell:AppsFolder\{id}"))
                    {
                        run("ms-settings:sound");
                    }
                }
            }
            Some(Action::Clock) => key(78, true),
            Some(Action::Power) => run("ms-settings:powersleep"),
            Some(Action::Focus) => self.focus.toggle(),
            Some(Action::Reset) => self.focus = Focus::new(),
            Some(a) => {
                let _ = self.tx.try_send(Request::Media(a));
            }
            None => return,
        }
        self.dirty = true;
    }
    pub unsafe fn frame(&mut self, d: &Dock) {
        if !self.visible {
            return;
        }
        self.dirty = self.motion.fraction() < 1.;
        let now = Instant::now();
        let fx = self.feedback.map(|f| f.sample(now));
        self.dirty |= fx.iter().any(|v| v.2);
        let t = self.motion.value().max(0.);
        let k = d.scale;
        let width = CLOCK_W + ((W - CLOCK_W) as f32 * t).round() as i32;
        let expanded_height = H + if self.data.quota.is_some() { 58 } else { 0 };
        let height = CLOCK_H + ((expanded_height - CLOCK_H) as f32 * t).round() as i32;
        if t < 0.52 {
            let c = clock_tab(width, height, k, t, &d.status.time);
            c.show(
                self.hwnd,
                self.key.0 - c.width / 2,
                self.key.1 - ((PAD as f32 * k) * (1. - smooth((t - 0.19) / 0.33))).round() as i32,
            );
            if IsWindowVisible(self.hwnd) == 0 {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            return;
        }
        let v = |n: i32| (n as f32 * k).round() as i32;
        let (a, b) = (v(width), v(height));
        if self
            .surface
            .as_ref()
            .is_none_or(|s| s.width != a || s.height != b)
        {
            self.surface = Some(Surface::new(a, b))
        }
        let c = self.surface.as_ref().unwrap();
        let p = control::Paint::new(c, k, false);
        p.glass(0, 0, a, b, (20. + 6. * t) * k, false);
        let lilac = 0xc7afff;
        let mint = 0x72ebca;
        let secs = self.focus.seconds();
        let timer = format!("{:02}:{:02}", secs / 60, secs % 60);
        let fade = smooth((t - 0.52) / 0.32);
        let under = if fade < 1. {
            Some(std::slice::from_raw_parts(c.data, (a * b) as usize).to_vec())
        } else {
            None
        };
        {
            let zoom = t.min(1.04);
            let p = control::Paint::new(c, k * zoom, false);
            let x = ((width as f32 / zoom - W as f32) * 0.5).round() as i32;
            let y = 0;
            art(c, k * zoom, x + 16, y + 26, &self.data.cover);
            let vx = (x + 108) as f32;
            p.rect(vx - 3., 19., 6., 78., 3., p.sub, 0.28, 0.);
            if let Some(n) = self.audio.level {
                let vy = 94. - n as f32 * 0.72;
                p.rect(vx - 3., vy - 3., 6., 100. - vy, 3., lilac, 1., 0.);
                let r = if self.drag_volume { 6. } else { 4.5 + fx[14].0 };
                let halo = r + 4.;
                p.rect(
                    vx - halo,
                    vy - halo,
                    halo * 2.,
                    halo * 2.,
                    halo,
                    lilac,
                    0.22 * fx[14].0,
                    0.,
                );
                p.rect(vx - r, vy - r, 2. * r, 2. * r, r, p.fg, 1., 0.);
                p.label(x + 92, 99, 32, 17, 11, 600, true, &format!("{n}%"), lilac);
            } else {
                p.label(x + 92, 99, 32, 17, 11, 600, true, "—", p.sub);
            }
            if self.loading {
                p.rect((x + 126) as f32, 20., 119., 10., 5., p.sub, 0.24, 0.);
                p.rect((x + 126) as f32, 40., 76., 7., 3.5, p.sub, 0.16, 0.);
            } else {
                p.label(
                    x + 126,
                    y + 12,
                    157,
                    26,
                    17,
                    600,
                    false,
                    if self.data.title.is_empty() {
                        "Sin reproducción"
                    } else {
                        &self.data.title
                    },
                    p.fg,
                );
                p.label(
                    x + 126,
                    y + 36,
                    246,
                    17,
                    12,
                    400,
                    false,
                    &self.data.artist,
                    p.sub,
                );
            }
            p.label(x + 340, y + 14, 48, 21, 12, 600, true, &d.status.bat, mint);
            for (i, b) in BUTTONS[..5].iter().enumerate() {
                let (dx, dy) = if i == 2 { self.magnet } else { (0, 0) };
                let cx = x + b.0 + b.2 / 2 + dx;
                let (hot, tap, _) = fx[i];
                let cy = y + 74 + dy + (tap * 2. - hot).round() as i32;
                let color = if i == 0 && self.data.shuffle || i == 4 && self.data.repeat {
                    p.accent
                } else {
                    control::blend(p.fg, p.accent, hot)
                };
                let ring = 18. + 2. * hot - 3. * tap;
                if i == 2 {
                    for n in 0..7 {
                        let radius = ring + n as f32;
                        p.rect(
                            cx as f32 - radius,
                            cy as f32 - radius,
                            radius * 2.,
                            radius * 2.,
                            radius,
                            p.accent,
                            0.22 / (n + 1) as f32,
                            2.,
                        );
                    }
                    p.rect(
                        cx as f32 - ring,
                        cy as f32 - ring,
                        ring * 2.,
                        ring * 2.,
                        ring,
                        p.accent,
                        1.,
                        1.7,
                    );
                }
                if hot + tap > 0. {
                    let r = ring - 3. + 2. * hot;
                    p.rect(
                        cx as f32 - r,
                        cy as f32 - r,
                        r * 2.,
                        r * 2.,
                        r,
                        p.accent,
                        0.20 * hot + 0.16 * tap,
                        0.,
                    );
                }
                if i == 0 || i == 4 {
                    p.label(
                        cx - 20,
                        cy - 20,
                        40,
                        40,
                        19,
                        500,
                        true,
                        if i == 0 { "⤨" } else { "⟳" },
                        color,
                    );
                } else if i == 2 && self.data.playing {
                    for off in [-5, 2] {
                        p.rect(
                            (cx + off) as f32,
                            (cy - 7) as f32,
                            3.,
                            14.,
                            1.4,
                            color,
                            1.,
                            0.,
                        );
                    }
                } else {
                    let dir = if i == 1 { -1 } else { 1 };
                    for j in -6i32..=6 {
                        let len = (7 - j.abs()) as f32 * 1.6;
                        p.rect(
                            if dir == 1 {
                                (cx - 4) as f32
                            } else {
                                (cx + 4) as f32 - len
                            },
                            (cy + j) as f32,
                            len,
                            1.1,
                            0.,
                            color,
                            1.,
                            0.,
                        );
                    }
                    if i != 2 {
                        p.rect(
                            (cx + dir * 8 - 1) as f32,
                            (cy - 7) as f32,
                            2.,
                            14.,
                            1.,
                            color,
                            1.,
                            0.,
                        );
                    }
                }
            }
            let position = self.drag_time.unwrap_or(self.data.position);
            let ratio = if self.data.duration > 0 {
                (position as f32 / self.data.duration as f32).clamp(0., 1.)
            } else {
                0.
            };
            p.label(
                x + 117,
                y + 98,
                49,
                20,
                11,
                500,
                true,
                &timestamp(position),
                p.sub,
            );
            p.label(
                x + 342,
                y + 98,
                50,
                20,
                11,
                500,
                true,
                &timestamp(self.data.duration),
                p.sub,
            );
            let l = (x + SEEK_LEFT) as f32;
            let width = SEEK_WIDTH as f32;
            let top = (y + 106) as f32;
            p.rect(l, top, width, 4., 2., p.accent, 0.28, 0.);
            if ratio > 0. {
                p.rect(l, top, (width * ratio).max(4.), 4., 2., 0x30eaff, 1., 0.);
            }
            let pos = l + width * ratio;
            if self.data.seekable {
                let r = if self.drag_time.is_some() {
                    6.
                } else {
                    4. + 1.4 * fx[15].0
                };
                p.rect(
                    pos - 9.,
                    top - 7.,
                    18.,
                    18.,
                    9.,
                    0x5cecff,
                    0.22 + 0.18 * fx[15].0,
                    0.,
                );
                p.rect(pos - r, top + 2. - r, 2. * r, 2. * r, r, 0xffffff, 1., 0.);
            }
            p.card((14 + x) as f32, (132 + y) as f32, 185., 72., 18., fx[5].0);
            p.label(
                29 + x,
                139 + y,
                154,
                21,
                13,
                600,
                false,
                if secs == 0 {
                    "¡Sesión lista!"
                } else {
                    "Concentración"
                },
                lilac,
            );
            p.label(29 + x, 160 + y, 86, 34, 24, 600, false, &timer, p.fg);
            p.label(
                114 + x,
                160 + y,
                36,
                34,
                17,
                600,
                true,
                if self.focus.start.is_some() {
                    "Ⅱ"
                } else {
                    "▶"
                },
                lilac,
            );
            p.label(
                155 + x,
                160 + y,
                36,
                34,
                22,
                500,
                true,
                "↻",
                control::blend(p.sub, p.accent, fx[6].0),
            );
            p.card((209 + x) as f32, (132 + y) as f32, 185., 72., 18., 0.);
            for (i, (name, value, col)) in [
                ("CPU", self.data.cpu, p.accent),
                ("GPU", self.data.gpu, mint),
                ("RAM", self.data.ram, 0xc5abff),
            ]
            .into_iter()
            .enumerate()
            {
                let top = 136 + y + 20 * i as i32;
                p.label(222 + x, top, 36, 24, 13, 600, false, name, p.sub);
                p.rect(
                    (259 + x) as f32,
                    (top + 10) as f32,
                    74.,
                    5.,
                    2.5,
                    p.sub,
                    0.22,
                    0.,
                );
                if let Some(n) = value.filter(|n| *n > 0) {
                    p.rect(
                        (259 + x) as f32,
                        (top + 10) as f32,
                        (n as f32 * 0.74).max(5.),
                        5.,
                        2.5,
                        col,
                        1.,
                        0.,
                    )
                }
                p.label(
                    336 + x,
                    top,
                    50,
                    24,
                    13,
                    600,
                    true,
                    &value.map_or("—".into(), |n| format!("{n}%")),
                    col,
                );
            }
            if let Some(q) = self.data.quota {
                let col = if q.working {
                    0xff9c9f
                } else if q.remaining < 15 {
                    0xffb085
                } else {
                    mint
                };
                if q.working {
                    p.rect((14 + x) as f32, 214., 380., 48., 16., 0xe74b59, 0.19, 0.);
                    p.rect((14 + x) as f32, 214., 380., 48., 16., 0xff8994, 0.32, 0.95);
                } else {
                    p.card((14 + x) as f32, 214., 380., 48., 16., 0.);
                }
                p.label(
                    28 + x,
                    216,
                    150,
                    23,
                    14,
                    600,
                    false,
                    "Codex · semanal",
                    p.fg,
                );
                let age = quota::now().saturating_sub(q.observed);
                let label = if q.working {
                    format!("En curso · {:02}:{:02}", q.hour, q.minute)
                } else if age >= 86400 {
                    format!("Hace {} d", age / 86400)
                } else {
                    format!("Lectura {:02}:{:02}", q.hour, q.minute)
                };
                p.label(28 + x, 238, 152, 19, 12, 400, false, &label, p.sub);
                p.label(
                    280 + x,
                    218,
                    104,
                    40,
                    14,
                    600,
                    true,
                    &format!("{} % libre", q.remaining),
                    col,
                );
                p.rect((166 + x) as f32, 235., 114., 6., 3., p.sub, 0.22, 0.);
                if q.remaining > 0 {
                    p.rect(
                        (166 + x) as f32,
                        235.,
                        (1.14 * q.remaining as f32).max(6.),
                        6.,
                        3.,
                        col,
                        1.,
                        0.,
                    );
                }
            }
        }
        if self.open && self.motion.fraction() >= 1. {
            for (i, b) in BUTTONS.iter().enumerate().skip(5) {
                let (hot, tap, _) = fx[i];
                let alpha = if i == 5 { 0. } else { 0.11 * hot } + 0.13 * tap;
                if alpha > 0. && (b.4 != Action::Chat || self.data.quota.is_some()) {
                    let radius = if b.4 == Action::Source && b.0 == 14
                        || b.4 == Action::Tasks
                        || b.4 == Action::Chat
                    {
                        16.
                    } else {
                        8.
                    };
                    let inset = 2. * (1. - hot) + 1.5 * tap;
                    p.rect(
                        b.0 as f32 + inset,
                        b.1 as f32 + inset,
                        b.2 as f32 - 2. * inset,
                        b.3 as f32 - 2. * inset,
                        radius,
                        p.accent,
                        alpha,
                        0.,
                    );
                }
            }
        }
        if let Some(bg) = under {
            for (dst, src) in std::slice::from_raw_parts_mut(c.data, bg.len())
                .iter_mut()
                .zip(bg)
            {
                *dst = control::blend(src, *dst, fade);
            }
        }
        clock_title(&p, width, t, 0, &d.status.time);
        if let Some((old, start)) = &self.previous {
            let f = motion::ease(start.elapsed().as_secs_f32() / 0.16);
            if f < 1. && old.width == a && old.height == b {
                for (left, top, right, bottom) in
                    [(14, 24, 94, 106), (125, 10, 282, 54), (282, 36, 380, 54)]
                {
                    for j in v(top)..v(bottom).min(b) {
                        for i in v(left)..v(right).min(a) {
                            let idx = (j * a + i) as usize;
                            let dst = c.data.add(idx);
                            *dst = control::blend(*old.data.add(idx), *dst, f);
                        }
                    }
                }
                self.dirty = true;
            } else {
                self.previous = None;
            }
        }
        let out = glow(c, k, t);
        out.show(self.hwnd, self.key.0 - out.width / 2, self.key.1);
        if IsWindowVisible(self.hwnd) == 0 {
            ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
    }
}
#[test]
fn controls() {
    assert_eq!(hit(256, 74), Some(Action::Toggle));
    assert_eq!(hit(175, 177), Some(Action::Reset));
    assert_eq!(hit(205, 170), None);
    let mut f = Focus::new();
    f.toggle();
    f.start = Some(Instant::now() - Duration::from_secs(45));
    f.toggle();
    assert_eq!(f.seconds(), 1455);
    f.toggle();
    f.start = Some(Instant::now() - Duration::from_secs(SESSION));
    assert_eq!(f.seconds(), 0);
}

const CLOCK_W: i32 = 84;
const CLOCK_H: i32 = 24;
fn smooth(t: f32) -> f32 {
    let u = t.clamp(0., 1.);
    u * u * (3. - 2. * u)
}
// Signed distance to the lower corner and the concave shoulders meeting the bezel.
fn edge(x: f32, y: f32, w: f32, h: f32, t: f32) -> f32 {
    let side = x.abs() - w * 0.5;
    let shoulder = 10. * (1. - smooth(t / 0.19));
    if shoulder > 0. && y < shoulder {
        return shoulder - ((shoulder - side).max(0.).powi(2) + (shoulder - y).powi(2)).sqrt();
    }
    let bottom = 13. + (7. + 6. * t) * smooth(t / 0.52);
    let (v, r) = if y < h * 0.5 {
        (-y, (20. + 6. * t) * smooth((t - 0.19) / 0.33))
    } else {
        (y - h, bottom)
    };
    let (a, b) = (side + r, v + r);
    a.max(0.).hypot(b.max(0.)) + a.max(b).min(0.) - r
}
fn hotspot(dx: i32, dy: i32, scale: f32) -> bool {
    let x = (dx as f32 + 0.5) / scale;
    let y = (dy as f32 + 0.5) / scale;
    dy >= 0
        && x.abs() < CLOCK_W as f32 / 2.
        && y < CLOCK_H as f32
        && edge(x, y, CLOCK_W as f32, CLOCK_H as f32, 0.) <= 0.
}
unsafe fn clock_tab(w: i32, h: i32, k: f32, t: f32, time: &str) -> Surface {
    let pad = (PAD as f32 * k).round() as i32;
    let c = Surface::new(
        (w as f32 * k).round() as i32 + 2 * pad,
        (h as f32 * k).round() as i32 + 2 * pad,
    );
    let lift = smooth((t - 0.19) / 0.33);
    for j in 0..c.height {
        let y = (j as f32 + 0.5 - pad as f32) / k;
        for i in 0..c.width {
            let x = (i as f32 + 0.5 - c.width as f32 / 2.) / k;
            let u = (x / w as f32 + 0.5).clamp(0., 1.);
            let v = (y / h as f32).clamp(0., 1.);
            let d = edge(x, y, w as f32, h as f32, t);
            let hue = control::blend(0x32e6ff, 0xbf92ff, smooth((u - 0.18) / 0.64));
            let rim = (1. - (d + 0.42).abs() / 1.12).max(0.);
            let haze = (1. - d.abs() / 11.).max(0.).powi(3);
            let base = control::blend(0x101422, 0x1c2332, v);
            let tint = control::blend(base, hue, 0.13 * (2. * u - 1.).abs() + 0.09 * haze);
            let mut px = control::alpha(tint, 0.97 * (0.5 - d * k).clamp(0., 1.));
            if d > 0. {
                control::ink(&mut px, hue, haze * (0.25 + 0.31 * lift));
            }
            control::ink(&mut px, hue, rim * (0.74 + 0.17 * lift));
            *c.data.add((j * c.width + i) as usize) = px;
        }
    }
    let p = control::Paint::new(&c, k, false);
    clock_title(&p, w, t, PAD, time);
    c
}
unsafe fn clock_title(p: &control::Paint<'_>, width: i32, t: f32, pad: i32, time: &str) {
    let f = t.clamp(0., 1.);
    let cx = width / 2 + (105. * f).round() as i32;
    p.label(
        pad + cx - 27,
        pad + 1 + (13. * f).round() as i32,
        55,
        21,
        14 - (2. * f).round() as i32,
        600,
        true,
        time,
        control::blend(0xf4f8ff, p.sub, f),
    );
}
#[test]
fn trigger_bounds() {
    for k in [1, 2, 3] {
        let hit = |x, y| hotspot(x * k, y * k, k as f32);
        assert!(hit(0, 0) && hit(40, 1) && hit(-40, 1) && hit(0, 23));
        assert!(!hit(42, 0) && !hit(41, 23) && !hit(-44, 3) && !hit(0, 24) && !hit(0, -1));
    }
}
use std::sync::Arc;
use windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties as Properties;
use windows::Media::MediaPlaybackAutoRepeatMode as Repeat;
const PAD: i32 = 12;
fn cover(props: &Properties) -> windows::core::Result<Arc<[u8]>> {
    use windows::Graphics::Imaging::*;
    let stream = props.Thumbnail()?.OpenReadAsync()?.get()?;
    let decoder = BitmapDecoder::CreateAsync(&stream)?.get()?;
    let transform = BitmapTransform::new()?;
    let (w, h) = (decoder.PixelWidth()?, decoder.PixelHeight()?);
    let side = w.min(h);
    if side == 0 || w.max(h) > side.saturating_mul(10) {
        return Ok(Arc::from([]));
    }
    let width = (w as u64 * 192 / side as u64) as u32;
    let height = (h as u64 * 192 / side as u64) as u32;
    transform.SetScaledWidth(width)?;
    transform.SetScaledHeight(height)?;
    transform.SetBounds(BitmapBounds {
        X: (width - 192) / 2,
        Y: (height - 192) / 2,
        Width: 192,
        Height: 192,
    })?;
    let bytes = decoder
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Bgra8,
            BitmapAlphaMode::Premultiplied,
            &transform,
            ExifOrientationMode::IgnoreExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )?
        .get()?
        .DetachPixelData()?;
    Ok(Arc::from(bytes.as_slice()))
}
fn timestamp(n: i64) -> String {
    let s = n.max(0) / 10_000_000;
    format!("{}:{:02}", s / 60, s % 60)
}
unsafe fn art(c: &Surface, k: f32, x: i32, y: i32, bytes: &[u8]) {
    let size = (78. * k).round() as i32;
    let left = (x as f32 * k).round() as i32;
    let top = (y as f32 * k).round() as i32;
    for j in 0..size {
        for i in 0..size {
            let (u, v) = (i + left, j + top);
            if u < 0 || v < 0 || u >= c.width || v >= c.height {
                continue;
            }
            let r = 17. * k;
            let dx = (r - i.min(size - i - 1) as f32).max(0.);
            let dy = (r - j.min(size - j - 1) as f32).max(0.);
            let a = (r - (dx * dx + dy * dy).sqrt()).clamp(0., 1.);
            let idx = ((j * 192 / size) * 192 + i * 192 / size) as usize * 4;
            let color = if bytes.len() == 192 * 192 * 4 {
                u32::from_le_bytes(bytes[idx..idx + 4].try_into().unwrap())
            } else {
                let (s, t) = (i as f32 / size as f32, j as f32 / size as f32);
                let sky = control::blend(0x11385b, 0xb898ec, t);
                let ridge = 0.59 - 0.32 * (s * 4.).sin().abs() + 0.04 * (s * 24.).sin();
                if t > 0.72 {
                    control::blend(0x508ba8, 0x081929, t * 3. - 2.15)
                } else if t > ridge + 0.17 {
                    0x102a42
                } else if t > ridge {
                    control::blend(0xbdeaff, 0x25405e, (t - ridge) * 9.)
                } else {
                    sky
                }
            };
            control::ink(c.data.add((v * c.width + u) as usize), color, a);
        }
    }
}
// Premultiplied alpha halo. Only the perimeter requires distance calculations.
unsafe fn glow(c: &Surface, k: f32, t: f32) -> Surface {
    let pad = (PAD as f32 * k).round() as i32;
    let out = Surface::new(c.width + pad * 2, c.height + pad * 2);
    let r = (20. + 6. * t) * k;
    for j in 0..out.height {
        let y = j - pad;
        let dy = r - y.min(c.height - 1 - y) as f32;
        if y >= 0 && y < c.height {
            std::ptr::copy_nonoverlapping(
                c.data.add((y * c.width) as usize),
                out.data.add((j * out.width + pad) as usize),
                c.width as usize,
            );
        }
        let mut i = 0;
        while i < out.width {
            let x = i - pad;
            let dx = r - x.min(c.width - 1 - x) as f32;
            if dy < r - 10. * k && dx < r - 10. * k {
                i = (i + 1).max(pad + c.width - (10. * k).ceil() as i32);
                continue;
            }
            let d = ((if dx > 0. && dy > 0. {
                (dx * dx + dy * dy).sqrt()
            } else {
                dx.max(dy)
            }) - r)
                / k;
            let u = i as f32 / out.width as f32;
            let col = control::blend(0x21eaff, 0xc08aff, (u - 0.28) * 1.55);
            let dst = out.data.add((j * out.width + i) as usize);
            let light = (1. - d.abs() / 12.).max(0.).powi(3);
            let edge = (1. - (d + 0.35).abs() / 1.25).max(0.);
            if d > 0.5 {
                *dst = control::alpha(col, light * 0.56)
            } else {
                control::ink(dst, col, light * 0.18)
            }
            control::ink(dst, col, edge * 0.92);
            i += 1;
        }
    }
    out
}
