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
fn last(path: &Path) -> Option<Quota> {
    let mut file = fs::File::open(path).ok()?;
    let start = file.metadata().ok()?.len().saturating_sub(256 * 1024);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    file.take(256 * 1024).read_to_end(&mut buf).ok()?;
    buf.rsplit(|b| *b == b'\n').find_map(event)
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
pub fn read() -> Option<Quota> {
    let base = base_dir()?;
    let mut files = Vec::new();
    recent(&base.join("sessions"), 3, &mut files);
    files.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    let time = now();
    files
        .iter()
        .take(4)
        .filter_map(|(_, p)| last(p))
        .max_by_key(|q| q.observed)
        .filter(|q| q.observed <= time && time < q.reset && time - q.observed < 604800)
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

// Activity is inferred from local turn boundaries, not from the quota delta.
// Ignore stale sessions if Codex exited before writing the completion event.
fn activity(bytes: &[u8]) -> Option<bool> {
    for line in bytes.rsplit(|b| *b == b'\n') {
        if !line.starts_with(b"{") {
            continue;
        }
        let prefix = String::from_utf8_lossy(&line[..line.len().min(180)]);
        let Some((_, kind)) = prefix.split_once(r#""type":"event_msg","payload":{"type":""#) else {
            continue;
        };
        match kind.split('"').next()? {
            "task_started" | "turn_started" => return Some(true),
            "task_complete" | "turn_complete" | "turn_aborted" | "task_aborted" => {
                return Some(false)
            }
            _ => {}
        }
    }
    None
}
#[derive(Default)]
pub struct Tracker {
    files: Vec<(SystemTime, std::path::PathBuf)>,
    scanned: u64,
    states: std::collections::HashMap<std::path::PathBuf, (u64, bool)>,
}
impl Tracker {
    pub fn working(&mut self) -> bool {
        let time = now();
        if self.scanned == 0 || time.abs_diff(self.scanned) >= 5 {
            self.files.clear();
            if let Some(root) = base_dir() {
                recent(&root.join("sessions"), 3, &mut self.files);
            }
            self.files.sort_unstable_by(|a, b| b.0.cmp(&a.0));
            self.files.truncate(4);
            self.states
                .retain(|p, _| self.files.iter().any(|(_, path)| path == p));
            self.scanned = time;
        }
        for (_, path) in &self.files {
            let Ok(mut file) = fs::File::open(path) else {
                continue;
            };
            let Ok(meta) = file.metadata() else { continue };
            if !meta
                .modified()
                .ok()
                .and_then(|m| m.elapsed().ok())
                .is_some_and(|a| a.as_secs() < 180)
            {
                continue;
            }
            let state = self.states.entry(path.clone()).or_default();
            let end = meta.len();
            if state.0 != end {
                let start = if state.0 > end || state.0 == 0 {
                    end.saturating_sub(2 * 1024 * 1024)
                } else {
                    state
                        .0
                        .saturating_sub(256)
                        .max(end.saturating_sub(2 * 1024 * 1024))
                };
                let mut buf = Vec::new();
                if file.seek(SeekFrom::Start(start)).is_err()
                    || file.take(end - start).read_to_end(&mut buf).is_err()
                {
                    continue;
                }
                state.1 = activity(&buf).unwrap_or(state.1);
                state.0 = end;
            }
            if state.1 {
                return true;
            }
        }
        false
    }
}
#[test]
fn turn_activity() {
    let begin = br#"{"type":"event_msg","payload":{"type":"task_started"}}"#;
    assert_eq!(activity(begin), Some(true));
    for end in ["task_complete", "turn_aborted"] {
        let mut bytes = begin.to_vec();
        bytes.extend_from_slice(b"\n");
        bytes.extend_from_slice(
            String::from_utf8_lossy(begin)
                .replace("task_started", end)
                .as_bytes(),
        );
        assert_eq!(activity(&bytes), Some(false));
    }
}
