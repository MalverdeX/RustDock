//! Read only Codex's local weekly usage events. No credentials or network.
use serde_json::Value;
use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    System::Time::{SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime},
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Quota {
    pub working: bool,
    pub remaining: u8,
    pub observed: u64,
    pub reset: u64,
    pub hour: u16,
    pub minute: u16,
}

fn timestamp(text: &str) -> Option<(u64, SYSTEMTIME)> {
    if !text.ends_with('Z') {
        return None;
    }
    let field = |i, j| text.get(i..j)?.parse::<u16>().ok();
    let utc = SYSTEMTIME {
        wYear: field(0, 4)?,
        wMonth: field(5, 7)?,
        wDay: field(8, 10)?,
        wHour: field(11, 13)?,
        wMinute: field(14, 16)?,
        wSecond: field(17, 19)?,
        wMilliseconds: 0,
        wDayOfWeek: 0,
    };
    unsafe {
        let mut ft: FILETIME = std::mem::zeroed();
        let mut local: SYSTEMTIME = std::mem::zeroed();
        if SystemTimeToFileTime(&utc, &mut ft) == 0
            || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0
        {
            return None;
        }
        let raw = (ft.dwHighDateTime as u64) << 32 | ft.dwLowDateTime as u64;
        Some(((raw / 10_000_000).checked_sub(11644473600)?, local))
    }
}
fn event(line: &[u8]) -> Option<Quota> {
    if line.len() > 16384
        || !line.starts_with(b"{")
        || !line.windows(13).any(|w| w == br#""token_count""#)
    {
        return None;
    }
    let json: Value = serde_json::from_slice(line).ok()?;
    if json["type"] != "event_msg" || json["payload"]["type"] != "token_count" {
        return None;
    }
    let limits = &json["payload"]["rate_limits"];
    if limits["limit_id"] != "codex" {
        return None;
    }
    let week = ["primary", "secondary"]
        .iter()
        .map(|key| &limits[*key])
        .find(|w| w["window_minutes"] == 10080)?;
    let used = week["used_percent"].as_f64()?;
    if !(0.0..=100.).contains(&used) {
        return None;
    }
    let (observed, local) = timestamp(json["timestamp"].as_str()?)?;
    Some(Quota {
        working: false,
        remaining: (100. - used).round() as u8,
        observed,
        reset: week["resets_at"].as_u64()?,
        hour: local.wHour,
        minute: local.wMinute,
    })
}
fn recent(dir: &Path, depth: usize, files: &mut Vec<(SystemTime, std::path::PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if depth > 0
            && kind.is_dir()
            && entry
                .file_name()
                .to_string_lossy()
                .bytes()
                .all(|b| b.is_ascii_digit())
        {
            recent(&path, depth - 1, files)
        } else if depth == 0 && kind.is_file() && path.extension().is_some_and(|e| e == "jsonl") {
            if let Ok(time) = entry.metadata().and_then(|m| m.modified()) {
                if time.elapsed().is_ok_and(|age| age.as_secs() < 604800) {
                    files.push((time, path))
                }
            }
        }
    }
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn base_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("CODEX_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE").map(|v| std::path::PathBuf::from(v).join(".codex"))
        })
}
#[test]
fn weekly_only() {
    let sample = r#"{"timestamp":"2026-12-20T17:24:15.153Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":{"window_minutes":300},"secondary":{"window_minutes":10080,"used_percent":14.0,"resets_at":1798327668}}}}"#;
    let q = event(sample.as_bytes()).unwrap();
    assert_eq!(q.remaining, 86);
    assert_eq!(q.observed, 1797787455);
    assert!(event(sample.replace("10080", "300").as_bytes()).is_none());
    assert!(event(sample.replace("codex", "other").as_bytes()).is_none());
}

// Read backwards in bounded blocks. Retain only the quota and activity marker,
// even if a single image or tool result spans several megabytes.
#[derive(Default, Clone, Copy)]
struct Session {
    end: u64,
    modified: Option<SystemTime>,
    quota: Option<Quota>,
    active: Option<bool>,
}
impl Session {
    fn update(&mut self, path: &Path, need_activity: bool) -> std::io::Result<()> {
        let mut f = fs::File::open(path)?;
        let meta = f.metadata()?;
        let end = meta.len();
        let modified = meta.modified().ok();
        if self.end == end && self.modified == modified {
            return Ok(());
        }
        let append = self.end > 0 && end > self.end;
        let mut cursor = end;
        let mut quota = None;
        let mut active = None;
        let mut carry = Vec::new();
        let mut block = vec![0u8; 65536];
        let floor = if append {
            self.end.saturating_sub(16384)
        } else {
            0
        }
        .max(end.saturating_sub(16 * 1024 * 1024));
        while cursor > floor {
            let count = (cursor - floor).min(block.len() as u64) as usize;
            cursor -= count as u64;
            f.seek(SeekFrom::Start(cursor))?;
            f.read_exact(&mut block[..count])?;
            let mut bytes = block[..count].to_vec();
            bytes.append(&mut carry);
            let mut lines = bytes.split(|b| *b == b'\n');
            if cursor > 0 {
                let first = lines.next().unwrap_or_default();
                carry.extend_from_slice(&first[..first.len().min(16384)]);
            }
            for line in lines.rev() {
                if !line.starts_with(b"{") {
                    continue;
                }
                let head = &line[..line.len().min(256)];
                if !head.windows(11).any(|w| w == br#""event_msg""#) {
                    continue;
                }
                if quota.is_none() {
                    quota = event(line);
                }
                if need_activity && active.is_none() {
                    active = activity(head);
                }
                if quota.is_some() && (active.is_some() || !need_activity) {
                    break;
                }
            }
            if quota.is_some() && (active.is_some() || !need_activity) {
                break;
            }
            if append && cursor <= self.end.saturating_sub(16384) {
                break;
            }
        }
        if !append {
            *self = Self::default();
        }
        self.quota = quota.or(self.quota);
        self.active = active.or(self.active);
        self.end = end;
        self.modified = modified;
        Ok(())
    }
}
fn activity(head: &[u8]) -> Option<bool> {
    let text = String::from_utf8_lossy(head);
    let (_, payload) = text.split_once(r#""payload""#)?;
    let (_, kind) = payload.split_once(r#""type""#)?;
    match kind.split('"').nth(1)? {
        "task_started" | "turn_started" | "user_message" | "agent_reasoning" => Some(true),
        "task_complete" | "turn_complete" | "turn_aborted" | "task_aborted" | "turn_failed"
        | "task_failed" | "turn_cancelled" => Some(false),
        _ => None,
    }
}

#[derive(Default)]
struct Tracker {
    files: Vec<(SystemTime, std::path::PathBuf)>,
    scanned: Option<std::time::Instant>,
    states: std::collections::HashMap<std::path::PathBuf, Session>,
    latest: Option<Quota>,
}
impl Tracker {
    fn poll(&mut self, root: &Path) -> Option<Quota> {
        let time = now();
        let discover = self
            .scanned
            .is_none_or(|at| at.elapsed().as_millis() >= 600);
        if discover {
            self.files.clear();
            recent(root, 3, &mut self.files);
            self.files.sort_unstable_by(|a, b| b.0.cmp(&a.0));
            self.states
                .retain(|path, _| self.files.iter().any(|(_, p)| p == path));
            self.scanned = Some(std::time::Instant::now());
        }
        let mut working = false;
        let mut best = self.latest.filter(|q| q.reset > time);
        for (mtime, path) in &self.files {
            let age = mtime.elapsed().unwrap_or_default().as_secs();
            let live = age < 600;
            if !live
                && (!discover
                    || best.is_some_and(|q| {
                        q.observed > 0
                            && mtime
                                .duration_since(UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs()
                                < q.observed
                    }))
            {
                continue;
            }
            let state = self.states.entry(path.clone()).or_default();
            if state.modified != Some(*mtime) || live {
                let _ = state.update(path, live);
            }
            if let Some(q) = state
                .quota
                .filter(|q| q.observed <= time && time < q.reset && time - q.observed < 604800)
            {
                if best.is_none_or(|old| {
                    q.observed > old.observed
                        || (q.observed == old.observed && q.remaining < old.remaining)
                }) {
                    best = Some(q);
                }
            }
            working |= live
                && state
                    .active
                    .unwrap_or_else(|| state.quota.is_some_and(|q| time.abs_diff(q.observed) < 45));
        }
        self.latest = best;
        best.map(|mut q| {
            q.working = working;
            q
        })
    }
}

// Independent of the media and performance queries. No polling while hidden.
pub struct Monitor {
    request: std::sync::mpsc::SyncSender<()>,
    updates: std::sync::mpsc::Receiver<Option<Quota>>,
    last: Option<std::time::Instant>,
}
impl Monitor {
    pub fn new() -> Self {
        let (request, rx) = std::sync::mpsc::sync_channel(1);
        let (tx, updates) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let Some(root) = base_dir().map(|p| p.join("sessions")) else {
                return;
            };
            let mut tracker = Tracker::default();
            let mut previous = None;
            while rx.recv().is_ok() {
                let next = tracker.poll(&root);
                if next != previous {
                    if tx.send(next).is_err() {
                        break;
                    }
                    previous = next;
                }
            }
        });
        Self {
            request,
            updates,
            last: None,
        }
    }
    pub fn refresh(&mut self) -> Option<Option<Quota>> {
        if self.last.is_none_or(|t| t.elapsed().as_millis() >= 175) {
            let _ = self.request.try_send(());
            self.last = Some(std::time::Instant::now());
        }
        self.updates.try_iter().last()
    }
}

#[test]
fn concurrent_usage_and_large_events() {
    use std::io::Write;
    let root = std::env::temp_dir().join(format!("dock-quota-{}-{}", std::process::id(), now()));
    let folder = root.join("2026/12/21");
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join("session.jsonl");
    let begin = r#"{"type":"event_msg","payload":{"type":"task_started"}}"#;
    let end = r#"{"type":"event_msg","payload":{"type":"task_complete"}}"#;
    let q = r#"{"timestamp":"2026-12-20T17:24:15.153Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":{"window_minutes":10080,"used_percent":37,"resets_at":2798327668}}}}"#;
    fs::write(
        &file,
        format!("{begin}\n{q}\n{}\n", "x".repeat(3 * 1024 * 1024)),
    )
    .unwrap();
    let mut state = Session::default();
    state.update(&file, true).unwrap();
    assert_eq!(state.quota.unwrap().remaining, 63);
    assert_eq!(state.active, Some(true));
    let mut f = fs::OpenOptions::new().append(true).open(&file).unwrap();
    writeln!(f, "{end}").unwrap();
    state.update(&file, true).unwrap();
    assert_eq!(state.active, Some(false));
    writeln!(f, "{begin}").unwrap();
    state.update(&file, true).unwrap();
    assert_eq!(state.active, Some(true));
    drop(f);
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn end_markers() {
    for kind in [
        "task_complete",
        "turn_aborted",
        "task_failed",
        "turn_cancelled",
    ] {
        let line = format!(r#"{{"type": "event_msg", "payload": {{"type": "{kind}"}}}}"#);
        assert_eq!(activity(line.as_bytes()), Some(false));
    }
}
#[test]
#[ignore = "Local integration check; prints only quota and activity"]
fn live_status() {
    let start = std::time::Instant::now();
    let value = Tracker::default()
        .poll(&base_dir().unwrap().join("sessions"))
        .unwrap();
    println!(
        "remaining={} working={} age={}s poll={:?}",
        value.remaining,
        value.working,
        now().abs_diff(value.observed),
        start.elapsed()
    );
}
