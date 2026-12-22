#![windows_subsystem = "windows"]
mod rustframe;
mod clock;
mod control;
mod events;
mod flight;
mod gallery;
mod island;
mod live;
mod menu;
mod mixer;
mod motion;
mod quota;
mod session;
mod strip;
mod tray;
mod updates;
mod webapp;
use std::{
    env, fs,
    mem::{size_of, zeroed},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    System::{Com::*, LibraryLoader::*, Threading::*},
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
};
fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn root() -> PathBuf {
    PathBuf::from(env::var_os("LOCALAPPDATA").unwrap()).join("RustDock")
}
fn read(k: &str) -> String {
    fs::read_to_string(root().join(k)).unwrap_or_default()
}
fn save(k: &str, s: &str) {
    let _ = fs::write(root().join(k), s);
}
fn stem(p: &str) -> String {
    Path::new(p)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string()
}
unsafe fn try_open(path: &str) -> bool {
    let file = w(path);
    let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
    info.cbSize = std::mem::size_of_val(&info) as u32;
    info.fMask = SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC;
    info.lpFile = file.as_ptr();
    info.nShow = SW_SHOWNORMAL;
    ShellExecuteExW(&mut info) != 0
}
#[test]
fn missing_executable_returns_failure() {
    let missing = std::env::temp_dir()
        .join(format!("rustdock-missing-{}", std::process::id()))
        .join("missing.exe");
    assert!(!missing.exists());
    assert!(!unsafe { try_open(&missing.to_string_lossy()) });
}
unsafe fn run(path: &str) {
    if !try_open(path) {
        PostThreadMessageW(GetCurrentThreadId(), WM_APP + 22, 0, 0);
    }
}
// Cache premultiplied pixels and area-filter each animation size only once.
struct Raster {
    src: Vec<u32>,
    cache: std::cell::RefCell<Vec<(i32, Vec<u32>)>>,
}
impl Raster {
    unsafe fn from(icon: HICON) -> Self {
        let c = Surface::new(256, 256);
        c.clear();
        DrawIconEx(c.dc, 0, 0, icon, 256, 256, 0, null_mut(), DI_NORMAL);
        GdiFlush();
        let mut src = std::slice::from_raw_parts(c.data, 65536).to_vec();
        // Older palette icons supply an AND mask instead of alpha. Reconstruct
        // coverage by drawing over white as well as over black.
        if !icon.is_null() && !src.iter().any(|p| p >> 24 != 0) {
            c.data.write_bytes(255, 65536);
            DrawIconEx(c.dc, 0, 0, icon, 256, 256, 0, null_mut(), DI_NORMAL);
            GdiFlush();
            for (p, q) in src
                .iter_mut()
                .zip(std::slice::from_raw_parts(c.data, 65536))
            {
                if (*p & 0xffffff) == (*q & 0xffffff) {
                    *p |= 0xff000000;
                } else {
                    *p = 0;
                }
            }
        }
        Self {
            src,
            cache: Default::default(),
        }
    }
    fn scaled(&self, d: i32) -> Vec<u32> {
        let mut out = Vec::with_capacity((d * d) as usize);
        for y in 0..d {
            for x in 0..d {
                let mut channels = [0u32; 4];
                for j in y * 256 / d..((y + 1) * 256 + d - 1) / d {
                    let h = ((j + 1) * d).min((y + 1) * 256) - (j * d).max(y * 256);
                    for i in x * 256 / d..((x + 1) * 256 + d - 1) / d {
                        let w = ((i + 1) * d).min((x + 1) * 256) - (i * d).max(x * 256);
                        let p = self.src[(j * 256 + i) as usize];
                        for (k, c) in channels.iter_mut().enumerate() {
                            *c += ((p >> (8 * k)) & 255) * (h * w) as u32;
                        }
                    }
                }
                out.push(
                    channels
                        .iter()
                        .enumerate()
                        .fold(0, |v, (k, c)| v | (((c + 32768) >> 16) << (8 * k))),
                );
            }
        }
        out
    }
    unsafe fn draw(&self, c: &Surface, x: i32, y: i32, d: i32) {
        if d < 1 {
            return;
        }
        let mut cache = self.cache.borrow_mut();
        if !cache.iter().any(|q| q.0 == d) {
            if cache.len() >= 24 {
                cache.remove(0);
            }
            cache.push((d, self.scaled(d)));
        }
        let src = &cache.iter().find(|q| q.0 == d).unwrap().1;
        for j in 0.max(-y)..d.min(c.height - y) {
            for i in 0.max(-x)..d.min(c.width - x) {
                let px = src[(j * d + i) as usize];
                let a = px >> 24;
                if a == 0 {
                    continue;
                }
                let dst = &mut *c.data.add(((j + y) * c.width + x + i) as usize);
                let inv = 255 - a;
                let mut col = 0;
                for k in [0, 8, 16, 24] {
                    col |=
                        (((px >> k) & 255) + (((*dst >> k) & 255) * inv + 127) / 255).min(255) << k;
                }
                *dst = col;
            }
        }
    }
}
struct App {
    title: String,
    path: String,
    key: String,
    source: String,
    icon: HICON,
    raster: Raster,
    retry_icon: Option<(Instant, u8)>,
    wins: Vec<HWND>,
    fx: Option<motion::Motion>,
    amount: f32,
    leaving: bool,
    launching: Option<motion::Launch>,
}
impl Drop for App {
    fn drop(&mut self) {
        unsafe {
            if !self.icon.is_null() {
                DestroyIcon(self.icon);
            }
        }
    }
}

// Store updates replace the versioned install directory, but keep the family ID.
unsafe fn package_icon(link: &str, old: &str) -> Option<String> {
    use windows_sys::Win32::Storage::Packaging::Appx::*;
    let family = link.strip_prefix(r"shell:AppsFolder\")?.split_once('!')?.0;
    let (_, part) = old.split_once(r"\WindowsApps\")?;
    let relative = part.split_once('\\')?.1;
    let mut count = 0;
    let mut len = 0;
    let family = w(family);
    GetPackagesByPackageFamily(
        family.as_ptr(),
        &mut count,
        null_mut(),
        &mut len,
        null_mut(),
    );
    if count == 0 || len == 0 {
        return None;
    }
    let mut names = vec![null_mut(); count as usize];
    let mut buf = vec![0u16; len as usize];
    if GetPackagesByPackageFamily(
        family.as_ptr(),
        &mut count,
        names.as_mut_ptr(),
        &mut len,
        buf.as_mut_ptr(),
    ) != 0
    {
        return None;
    }
    for name in names.into_iter().take(count as usize) {
        let mut base = vec![0u16; 32768];
        let mut n = base.len() as u32;
        if GetPackagePathByFullName(name, &mut n, base.as_mut_ptr()) == 0 && n > 1 {
            let path =
                PathBuf::from(String::from_utf16_lossy(&base[..n as usize - 1])).join(relative);
            if path.is_file() {
                return Some(path.to_string_lossy().into_owned());
            }
        }
    }
    None
}
unsafe fn icon(path: &str) -> HICON {
    let mut i = null_mut();
    if path.ends_with(".png") {
        if let Ok(b) = fs::read(path) {
            let png = CreateIconFromResourceEx(b.as_ptr(), b.len() as u32, 1, 0x30000, 256, 256, 0);
            if !png.is_null() {
                return png;
            }
        }
    }
    if path == "bin" {
        let mut inf: SHSTOCKICONINFO = zeroed();
        inf.cbSize = size_of::<SHSTOCKICONINFO>() as u32;
        SHGetStockIconInfo(SIID_RECYCLER, SHGSI_ICON, &mut inf);
        if !inf.hIcon.is_null() {
            let mut loc: SHSTOCKICONINFO = zeroed();
            loc.cbSize = size_of::<SHSTOCKICONINFO>() as u32;
            SHGetStockIconInfo(SIID_RECYCLER, SHGSI_ICONLOCATION, &mut loc);
            let file = loc.szPath;
            PrivateExtractIconsW(file.as_ptr(), loc.iIcon, 256, 256, &mut i, null_mut(), 1, 0);
            if !i.is_null() {
                DestroyIcon(inf.hIcon);
                return i;
            }
        }
        return inf.hIcon;
    }
    if path.starts_with("shell:AppsFolder\\") {
        let mut pidl = null_mut();
        if SHParseDisplayName(w(path).as_ptr(), null_mut(), &mut pidl, 0, null_mut()) >= 0
            && !pidl.is_null()
        {
            let mut info: SHFILEINFOW = zeroed();
            SHGetFileInfoW(
                pidl.cast(),
                0,
                &mut info,
                size_of::<SHFILEINFOW>() as u32,
                SHGFI_PIDL | SHGFI_ICON,
            );
            CoTaskMemFree(pidl.cast());
            return info.hIcon;
        }
        return null_mut();
    }
    if path.to_lowercase().ends_with(".exe") || path.to_lowercase().ends_with(".ico") {
        PrivateExtractIconsW(w(path).as_ptr(), 0, 256, 256, &mut i, null_mut(), 1, 0);
    }
    if i.is_null() {
        let mut f: SHFILEINFOW = zeroed();
        SHGetFileInfoW(
            w(path).as_ptr(),
            0,
            &mut f,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON,
        );
        i = f.hIcon;
    }
    i
}

fn usable(pixels: &[u32]) -> bool {
    if pixels.iter().filter(|p| **p >> 24 > 16).take(64).count() < 64 {
        return false;
    }
    static GENERIC: std::sync::OnceLock<Vec<Vec<u32>>> = std::sync::OnceLock::new();
    let defaults = GENERIC.get_or_init(|| unsafe {
        let mut icons = vec![];
        let stock = LoadIconW(null_mut(), IDI_APPLICATION);
        if !stock.is_null() {
            icons.push(Raster::from(stock).src);
        }
        let mut info: SHFILEINFOW = zeroed();
        SHGetFileInfoW(
            w("RustDock-placeholder.exe").as_ptr(),
            128,
            &mut info,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_USEFILEATTRIBUTES | SHGFI_ICON,
        );
        if !info.hIcon.is_null() {
            icons.push(Raster::from(info.hIcon).src);
            DestroyIcon(info.hIcon);
        }
        icons
    });
    !defaults.iter().any(|d| d.as_slice() == pixels)
}
unsafe fn candidate(h: HICON) -> Option<(HICON, Raster)> {
    if h.is_null() {
        return None;
    }
    let image = Raster::from(h);
    if usable(&image.src) {
        Some((h, image))
    } else {
        DestroyIcon(h);
        None
    }
}
// Borrowed window and class handles are owned by the other application.
unsafe fn window_image(window: HWND) -> Option<(HICON, Raster)> {
    if window.is_null() {
        return None;
    }
    for kind in [ICON_BIG, ICON_SMALL2, ICON_SMALL] {
        let mut handle = 0;
        if SendMessageTimeoutW(
            window,
            WM_GETICON,
            kind as usize,
            0,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            25,
            &mut handle,
        ) == 0
        {
            break;
        }
        if handle != 0 {
            if let Some(i) = candidate(CopyIcon(handle as HICON)) {
                return Some(i);
            }
        }
    }
    for slot in [GCLP_HICON, GCLP_HICONSM] {
        let handle = GetClassLongPtrW(window, slot);
        if handle != 0 {
            if let Some(i) = candidate(CopyIcon(handle as HICON)) {
                return Some(i);
            }
        }
    }
    None
}
unsafe fn app_link(hwnd: HWND) -> Option<String> {
    use windows_sys::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if process.is_null() {
        return None;
    }
    let mut buf = [0u16; 512];
    let mut n = 512;
    let result = GetApplicationUserModelId(process, &mut n, buf.as_mut_ptr());
    CloseHandle(process);
    if result != 0 || n < 2 || n > 512 {
        return None;
    }
    let id = String::from_utf16_lossy(&buf[..n as usize - 1]);
    id.contains('!').then(|| format!(r"shell:AppsFolder\{id}"))
}
fn companion(exe: &str) -> Option<String> {
    if !exe.to_lowercase().ends_with(".exe") {
        return None;
    }
    let path = Path::new(exe);
    for suffix in ["AppIcon.ico", ".ico"] {
        let file = path.with_file_name(format!("{}{suffix}", stem(exe)));
        if file.is_file() {
            return Some(file.to_string_lossy().into_owned());
        }
    }
    None
}
unsafe fn chat_mark(c: &Surface, x: i32, y: i32, size: i32, light: bool) -> bool {
    thread_local! {
        static MARKS:[Option<Raster>;2]=["ChatGPT-dark.png","ChatGPT-light.png"].map(|file|unsafe{
            let (handle,image)=candidate(icon(&root().join("Links").join(file).to_string_lossy()))?;
            DestroyIcon(handle);
            Some(image)
        });
    }
    MARKS.with(|marks| {
        marks[light as usize].as_ref().is_some_and(|mark| {
            let pad = (size / 32).max(1);
            mark.draw(c, x + pad, y + pad, size - 2 * pad);
            true
        })
    })
}
impl App {
    unsafe fn draw_icon(&self, c: &Surface, x: i32, y: i32, size: i32, light: bool) {
        if self.key == "chatgpt" {
            if chat_mark(c, x, y, size, light) {
                return;
            }
            c.fill(x, y, size, size, size / 4, 0xfff7f9fb);
            self.raster
                .draw(c, x + size / 12, y + size / 12, size - size / 6);
        } else {
            self.raster.draw(c, x, y, size);
        }
    }

    // A fixed number of slots avoids accumulating obsolete executables' icons.
    // Keep the full premultiplied image for DPI changes and magnification.
    unsafe fn pinned(slot: usize, t: &str, p: &str, k: &str, s: &str) -> Self {
        use std::io::{Read, Write};
        let path = root().join(format!("icon-{slot}.bgra"));
        let stamp = fs::metadata(s)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|v| v.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |v| v.as_nanos());
        let key = format!("v2|{stamp}|{s}|{p}\n");
        let mut pixels = vec![0u32; 256 * 256];
        let mut header = vec![0; key.len()];
        if let Ok(mut f) = fs::File::open(&path) {
            if f.read_exact(&mut header).is_ok()
                && header == key.as_bytes()
                && f.read_exact(std::slice::from_raw_parts_mut(
                    pixels.as_mut_ptr().cast(),
                    pixels.len() * 4,
                ))
                .is_ok()
                && usable(&pixels)
            {
                return Self::with_raster(
                    t,
                    p,
                    k,
                    s,
                    null_mut(),
                    Raster {
                        src: pixels,
                        cache: Default::default(),
                    },
                );
            }
        }
        let mut app = Self::new(t, p, k, s);
        // A transient failure during an update should not replace a valid cached icon.
        if app.retry_icon.is_some() {
            if let Ok(old) = fs::read(&path) {
                if let Some(end) = old.iter().position(|b| *b == 10) {
                    let header = String::from_utf8_lossy(&old[..end]);
                    if header.starts_with("v2|")
                        && header.rsplit('|').next() == Some(p)
                        && old.len() == end + 1 + 256 * 256 * 4
                    {
                        let src = old[end + 1..]
                            .chunks_exact(4)
                            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
                            .collect::<Vec<_>>();
                        if usable(&src) {
                            app.raster.src = src;
                            return app;
                        }
                    }
                }
            }
        }
        if !app.icon.is_null() && usable(&app.raster.src) {
            if let Ok(mut f) = fs::File::create(&path) {
                let bytes = std::slice::from_raw_parts(
                    app.raster.src.as_ptr().cast(),
                    app.raster.src.len() * 4,
                );
                let _ = f.write_all(key.as_bytes()).and_then(|_| f.write_all(bytes));
            }
        }
        app
    }
    unsafe fn new(t: &str, p: &str, k: &str, s: &str) -> Self {
        Self::resolve(t, p, k, s, null_mut())
    }
    unsafe fn resolve(t: &str, p: &str, k: &str, s: &str, h: HWND) -> Self {
        let mut source = s.to_owned();
        let mut found = candidate(icon(s));
        if found.is_none() {
            if let Some(file) = companion(s) {
                found = candidate(icon(&file));
                if found.is_some() {
                    source = file;
                }
            }
        }
        if found.is_none() {
            found = window_image(h);
        }
        if found.is_none() && p != s {
            found = candidate(icon(p));
        }
        if found.is_none() && !h.is_null() {
            if let Some(link) = app_link(h) {
                found = candidate(icon(&link));
            }
        }
        let (ic, image) = found.unwrap_or_else(|| {
            let stock = CopyIcon(LoadIconW(null_mut(), IDI_APPLICATION));
            (stock, Raster::from(stock))
        });
        Self::with_raster(t, p, k, &source, ic, image)
    }
    fn with_raster(t: &str, p: &str, k: &str, s: &str, ic: HICON, raster: Raster) -> Self {
        Self {
            title: t.into(),
            path: p.into(),
            key: k.to_lowercase(),
            source: s.into(),
            icon: ic,
            retry_icon: (!usable(&raster.src)).then(|| (Instant::now(), 0)),
            raster,
            wins: vec![],
            fx: None,
            amount: 1.,
            leaving: false,
            launching: None,
        }
    }
    unsafe fn from_path(p: &str) -> Self {
        let name = stem(p);
        Self::new(&name, p, &name, p)
    }
}
// QueryFullProcessImageNameW follows renames. The main module's loader
// entry normally retains the original filename even after an in-place update.
// Pass the actual module handle: NULL returns the renamed path on Windows 11.
unsafe fn launch_image(hwnd: HWND) -> Option<String> {
    use windows_sys::Win32::System::ProcessStatus::{
        K32EnumProcessModules, K32GetModuleFileNameExW,
    };
    let mut pid = 0;
    if GetWindowThreadProcessId(hwnd, &mut pid) == 0 {
        return None;
    }
    let process = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid);
    if process.is_null() {
        return None;
    }
    let mut module: HMODULE = null_mut();
    let mut needed = 0;
    let bytes = size_of::<HMODULE>() as u32;
    let mut buf = [0u16; 2048];
    let n = if K32EnumProcessModules(process, &mut module, bytes, &mut needed) != 0
        && needed >= bytes
        && !module.is_null()
    {
        K32GetModuleFileNameExW(process, module, buf.as_mut_ptr(), buf.len() as u32) as usize
    } else {
        0
    };
    CloseHandle(process);
    (n > 0 && n < buf.len()).then(|| String::from_utf16_lossy(&buf[..n]))
}
fn exe_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
}
fn resolve_pin<'a>(
    path: &str,
    pins: &'a [App],
    lookup: impl FnOnce() -> Option<String>,
) -> Option<&'a str> {
    let parent = Path::new(path).parent()?;
    let same_folder = |p: &str| {
        exe_path(p)
            && Path::new(p)
                .parent()
                .is_some_and(|dir| dir.as_os_str().eq_ignore_ascii_case(parent.as_os_str()))
    };
    let candidates = || {
        pins.iter()
            .flat_map(|a| [(&a.path, &a.key), (&a.source, &a.key)])
            .filter(|(p, _)| same_folder(p))
    };
    if let Some((_, k)) = candidates().find(|(p, _)| p.eq_ignore_ascii_case(path)) {
        return Some(k);
    }
    if candidates().next().is_none() {
        return None;
    }
    if let Some(original) = lookup() {
        if exe_path(&original) {
            return candidates()
                .find(|(p, _)| p.eq_ignore_ascii_case(&original))
                .map(|(_, k)| k.as_str());
        }
    }
    // If access was denied, accept only a backup marker after the entire
    // pinned filename. An intervening version label may contain several dots.
    let ext = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "old" | "bak" | "backup") && !ext.ends_with("-backup") {
        return None;
    }
    candidates()
        .find(|(p, _)| {
            path.as_bytes().get(p.len()) == Some(&b'.')
                && path
                    .get(..p.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(p))
        })
        .map(|(_, k)| k.as_str())
}
#[test]
fn backup_window_belongs_to_its_original_pin() {
    let original = r"C:\Apps\Voice.exe";
    let app = App::with_raster(
        "Voice",
        original,
        "voice",
        original,
        null_mut(),
        Raster {
            src: vec![],
            cache: Default::default(),
        },
    );
    let pins = [app];
    assert_eq!(
        resolve_pin(original, &pins, || panic!("no lookup for exact pin")),
        Some("voice")
    );
    assert_eq!(
        resolve_pin(r"C:\Apps\random-12.tmp", &pins, || Some(original.into())),
        Some("voice")
    );
    assert_eq!(
        resolve_pin(r"C:\Apps\Voice.exe.before55.bak", &pins, || Some(
            r"C:\Apps\Other.exe".into()
        )),
        None
    );
    assert_eq!(
        resolve_pin(r"C:\Apps\Voice.old.exe", &pins, || Some(original.into())),
        Some("voice")
    );
    for image in [
        r"C:\Apps\Voice.exe.voice-backup",
        r"c:\APPS\VOICE.EXE.BAK",
        r"C:\Apps\Voice.exe.old",
        r"C:\Apps\Voice.exe.before55.bak",
        r"C:\Apps\Voice.exe.v5.5.1.BAK",
    ] {
        assert_eq!(resolve_pin(image, &pins, || None), Some("voice"));
    }
    for image in [
        r"C:\Other\Voice.exe.voice-backup",
        r"C:\Apps\Voice.exe.other\copy.bak",
        r"C:\Apps\Voice.exe.helper.exe",
        r"C:\Apps\Voice.exe.tmp",
        r"C:\Apps\Voice.exe.backup.exe",
    ] {
        assert_eq!(resolve_pin(image, &pins, || None), None);
    }
}
unsafe extern "system" fn collect(h: HWND, l: LPARAM) -> BOOL {
    if IsWindowVisible(h) == 0
        || GetWindowTextLengthW(h) == 0
        || GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0
        || !GetWindow(h, GW_OWNER).is_null()
    {
        return 1;
    }
    let mut cloak = 0u32;
    DwmGetWindowAttribute(h, DWMWA_CLOAKED as u32, &mut cloak as *mut _ as _, 4);
    if cloak != 0 {
        return 1;
    }
    let mut pid = 0;
    GetWindowThreadProcessId(h, &mut pid);
    let pr = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if !pr.is_null() {
        let mut b = [0u16; 1024];
        let mut n = 1024;
        if QueryFullProcessImageNameW(pr, 0, b.as_mut_ptr(), &mut n) != 0 {
            let path = String::from_utf16_lossy(&b[..n as usize]);
            let key = stem(&path).to_lowercase();
            if !matches!(
                key.as_str(),
                "rustdock"
                    | "shellexperiencehost"
                    | "searchhost"
                    | "startmenuexperiencehost"
                    | "textinputhost"
                    | "lockapp"
            ) {
                (*(l as *mut Vec<(String, String, HWND)>)).push((key, path, h));
            }
        }
        CloseHandle(pr);
    }
    1
}
struct Surface {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    data: *mut u32,
    width: i32,
    height: i32,
}
impl Surface {
    unsafe fn new(width: i32, height: i32) -> Self {
        Self::try_new(width, height).expect("dock surface")
    }
    unsafe fn try_new(width: i32, height: i32) -> Option<Self> {
        let dc = CreateCompatibleDC(null_mut());
        let mut bi: BITMAPINFO = zeroed();
        bi.bmiHeader = BITMAPINFOHEADER {
            biSize: 40,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            ..zeroed()
        };
        let mut data = null_mut();
        let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut data, null_mut(), 0);
        if data.is_null() || bmp.is_null() {
            DeleteDC(dc);
            return None;
        }
        let old = SelectObject(dc, bmp);
        if old.is_null() {
            DeleteObject(bmp);
            DeleteDC(dc);
            return None;
        }
        Some(Self {
            dc,
            bmp,
            old,
            data: data as _,
            width,
            height,
        })
    }
    unsafe fn clear(&self) {
        GdiFlush();
        self.data
            .write_bytes(0, (self.width * self.height) as usize)
    }
    unsafe fn fill(&self, x: i32, y: i32, a: i32, b: i32, r: i32, c: u32) {
        let alpha = c >> 24;
        let col = (alpha << 24)
            | (((c & 0xff00ff) * alpha / 256) & 0xff00ff)
            | (((c & 0xff00) * alpha / 256) & 0xff00);
        for j in y.max(0)..(y + b).min(self.height) {
            let dy = (r - (j - y).min(y + b - j - 1)).max(0);
            let cut = r - (((r * r - dy * dy).max(0) as f32).sqrt().round() as i32);
            let start = (x + cut).max(0);
            let end = (x + a - cut).min(self.width);
            if end > start {
                std::slice::from_raw_parts_mut(
                    self.data.add((j * self.width + start) as usize),
                    (end - start) as usize,
                )
                .fill(col)
            }
        }
    }
    unsafe fn label(&self, x: i32, y: i32, title: &str, scale: f32, light: bool) {
        let text = w(title);
        let font = CreateFontW(
            -(14. * scale) as i32,
            0,
            0,
            0,
            600,
            0,
            0,
            0,
            1,
            0,
            0,
            4,
            0,
            w("Segoe UI").as_ptr(),
        );
        let prev = SelectObject(self.dc, font);
        SetBkMode(self.dc, TRANSPARENT as i32);
        SetTextColor(self.dc, 0xffffff);
        let mut sz: SIZE = zeroed();
        GetTextExtentPoint32W(self.dc, text.as_ptr(), text.len() as i32 - 1, &mut sz);
        let a = (sz.cx + (30. * scale) as i32).min(self.width - 6);
        let b = (30. * scale).round() as i32;
        let left = (x - a / 2).clamp(2, self.width - a - 2);
        let ui = control::Paint::new(self, 1., light);
        ui.rect(
            left as f32,
            y as f32,
            a as f32,
            b as f32,
            b as f32 * 0.5,
            if light { 0xf1f6ff } else { 0x1d2536 },
            0.965,
            0.,
        );
        ui.rect(
            left as f32,
            y as f32,
            a as f32,
            b as f32,
            b as f32 * 0.5,
            ui.sub,
            0.32,
            1.,
        );
        ui.label(
            left + 5,
            y,
            a - 10,
            b,
            (13.5 * scale).round().max(1.) as i32,
            600,
            true,
            title,
            ui.fg,
        );
        SelectObject(self.dc, prev);
        DeleteObject(font);
    }
    unsafe fn show(&self, h: HWND, x: i32, y: i32) {
        UpdateLayeredWindow(
            h,
            null_mut(),
            &POINT { x, y },
            &SIZE {
                cx: self.width,
                cy: self.height,
            },
            self.dc,
            &POINT { x: 0, y: 0 },
            0,
            &BLENDFUNCTION {
                BlendOp: 0,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: 1,
            },
            ULW_ALPHA,
        );
    }
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}

use windows_sys::Win32::{
    Globalization::*,
    System::{Power::*, SystemInformation::*},
};
// Explorer owns each monitor's reserved area. Ask it to release that space
// before hiding the native windows. The guard can restore after a crash.
unsafe fn shell_reservation(hidden: bool) {
    let marker = root().join("restore-taskbar-reservation");
    if !hidden && !marker.exists() {
        return;
    }
    let mut data: APPBARDATA = zeroed();
    data.cbSize = size_of::<APPBARDATA>() as u32;
    data.hWnd = FindWindowW(w("Shell_TrayWnd").as_ptr(), null());
    if data.hWnd.is_null() {
        return;
    }
    let state = SHAppBarMessage(ABM_GETSTATE, &mut data) as u32;
    if hidden {
        if state & ABS_AUTOHIDE != 0 {
            return;
        }
        if fs::write(&marker, b"1").is_err() {
            return;
        }
        data.lParam = (state | ABS_AUTOHIDE) as isize;
        SHAppBarMessage(ABM_SETSTATE, &mut data);
    } else {
        if state & ABS_AUTOHIDE != 0 {
            data.lParam = (state & !ABS_AUTOHIDE) as isize;
            SHAppBarMessage(ABM_SETSTATE, &mut data);
        }
        if SHAppBarMessage(ABM_GETSTATE, &mut data) as u32 & ABS_AUTOHIDE == 0 {
            let _ = fs::remove_file(marker);
        }
    }
}
unsafe fn taskbars(hidden: bool) {
    shell_reservation(hidden);
    for name in ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"] {
        let mut h = null_mut();
        loop {
            h = FindWindowExW(null_mut(), h, w(name).as_ptr(), null());
            if h.is_null() {
                break;
            }
            let mut pid = 0;
            GetWindowThreadProcessId(h, &mut pid);
            if pid == GetCurrentProcessId() {
                continue;
            }

            if (IsWindowVisible(h) != 0) == hidden {
                ShowWindowAsync(h, if hidden { SW_HIDE } else { SW_SHOWNOACTIVATE });
            }
        }
    }
}
unsafe fn guard(pid: u32) {
    let h = OpenProcess(0x100000, 0, pid);
    if !h.is_null() {
        WaitForSingleObject(h, INFINITE);
        CloseHandle(h);
    }
    taskbars(false);
}
unsafe fn key(code: u16, win: bool) {
    if win {
        keybd_event(VK_LWIN as u8, 0, 0, 0);
    }
    keybd_event(code as u8, 0, 0, 0);
    keybd_event(code as u8, 0, KEYEVENTF_KEYUP, 0);
    if win {
        keybd_event(VK_LWIN as u8, 0, KEYEVENTF_KEYUP, 0);
    }
}
#[derive(Default, PartialEq, Clone)]
struct Status {
    live: live::Live,
    time: String,
    date: String,
    bat: String,
    lang: String,
    ac: bool,
}
unsafe fn status(live: live::Live) -> Status {
    let mut t: SYSTEMTIME = zeroed();
    GetLocalTime(&mut t);
    let mut power: SYSTEM_POWER_STATUS = zeroed();
    let bat = if GetSystemPowerStatus(&mut power) != 0 && power.BatteryLifePercent <= 100 {
        format!("{}%", power.BatteryLifePercent)
    } else {
        "CA".into()
    };
    let mut name = [0u16; 16];
    let lang = GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), null_mut()))
        as u32
        & 65535;
    let n = GetLocaleInfoW(lang, LOCALE_SABBREVLANGNAME, name.as_mut_ptr(), 16);
    Status {
        live,
        time: format!("{:02}:{:02}", t.wHour, t.wMinute),
        date: format!("{:02}/{:02}/{:04}", t.wDay, t.wMonth, t.wYear),
        lang: if n > 1 {
            String::from_utf16_lossy(&name[..n as usize - 1])
        } else {
            "ABC".into()
        },
        bat,
        ac: power.ACLineStatus == 1,
    }
}
impl Surface {
    // Export the composed strip, including alpha, without the space reserved
    // for app labels and magnification.
    unsafe fn strip_snapshot(&self, name: &str, bar: i32) {
        GdiFlush();
        let pad = 6;
        let width = self.width;
        let mut out = format!(
            "P7\nWIDTH {width}\nHEIGHT {}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n",
            bar + pad * 2
        )
        .into_bytes();
        out.resize(out.len() + (width * pad * 4) as usize, 0);
        for &pixel in std::slice::from_raw_parts(
            self.data.add(((self.height - bar) * width) as usize),
            (width * bar) as usize,
        ) {
            let a = pixel >> 24;
            for shift in [16, 8, 0] {
                out.push(((((pixel >> shift) & 255) * 255 + a / 2) / a.max(1)).min(255) as u8);
            }
            out.push(a as u8);
        }
        out.resize(out.len() + (width * pad * 4) as usize, 0);
        fs::write(name, out).unwrap()
    }
    unsafe fn snapshot(&self, name: &str) {
        let c = self;
        GdiFlush();
        let mut out = format!("P6\n{} {}\n255\n", c.width, c.height).into_bytes();
        for &v in std::slice::from_raw_parts(c.data, (c.width * c.height) as usize) {
            let a = 255 - (v >> 24);
            for shift in [16, 8, 0] {
                out.push((((v >> shift) & 255) + a * 85 / 255).min(255) as u8);
            }
        }
        fs::write(name, out).unwrap();
    }
    unsafe fn text(
        &self,
        x: i32,
        y: i32,
        a: i32,
        b: i32,
        px: i32,
        text: &str,
        glyph: bool,
        color: u32,
    ) {
        self.write_text(x, y, a, b, px, text, glyph, color, false)
    }
    unsafe fn write_text(
        &self,
        x: i32,
        y: i32,
        a: i32,
        b: i32,
        px: i32,
        text: &str,
        glyph: bool,
        color: u32,
        left: bool,
    ) {
        let font = CreateFontW(
            -px,
            0,
            0,
            0,
            if glyph || left { 400 } else { 600 },
            0,
            0,
            0,
            1,
            0,
            0,
            4,
            0,
            w(if glyph {
                "Segoe Fluent Icons"
            } else {
                "Segoe UI"
            })
            .as_ptr(),
        );
        let old = SelectObject(self.dc, font);
        SetBkMode(self.dc, TRANSPARENT as i32);
        SetTextColor(self.dc, color);
        let mut r = RECT {
            left: x.max(0),
            top: y.max(0),
            right: (x + a).min(self.width),
            bottom: (y + b).min(self.height),
        };
        DrawTextW(
            self.dc,
            w(text).as_ptr(),
            -1,
            &mut r,
            (if left {
                DT_LEFT | DT_END_ELLIPSIS
            } else {
                DT_CENTER
            }) | DT_VCENTER
                | DT_SINGLELINE
                | DT_NOPREFIX,
        );
        GdiFlush();
        for yy in r.top..r.bottom {
            for xx in r.left..r.right {
                let v = &mut *self.data.add((yy * self.width + xx) as usize);
                if *v >> 24 == 0 && *v != 0 {
                    *v |= 0xff000000;
                }
            }
        }
        SelectObject(self.dc, old);
        DeleteObject(font);
    }
}
struct Panel {
    hw: HWND,
    open: bool,
    rect: RECT,
    hover: i32,
    clock: Status,
    last: Instant,
    tray: Option<Instant>,
    native: bool,
    motion: motion::Motion,
    mixer: Option<mixer::Mixer>,
    page: Option<Surface>,
    transition: Option<(Surface, Instant)>,
    animate: bool,
    finishing: bool,
    hover_mix: [f32; 13],
    hover_at: Instant,
    pressed: i32,
    sound_changed: Instant,
}
fn slider_percent(r: RECT, x: i32) -> u8 {
    let width = (r.right - r.left).max(1) as f64;
    let local = (x - r.left) as f64 * control::W as f64 / width;
    ((local - control::LEFT as f64) * 100. / (control::RIGHT - control::LEFT) as f64)
        .round()
        .clamp(0., 100.) as u8
}
#[test]
fn slider_maps_physical_pixels() {
    for width in [368, 460, 552, 736] {
        let r = RECT {
            left: -1920,
            right: -1920 + width,
            top: 0,
            bottom: control::H,
        };
        for (x, n) in [
            (0, 0),
            (82, 0),
            (143, 25),
            (204, 50),
            (264, 75),
            (325, 100),
            (370, 100),
        ] {
            assert_eq!(slider_percent(r, r.left + (x * width + 184) / 368), n);
        }
    }
}
impl Panel {
    unsafe fn slide(&mut self, d: &mut Dock, p: POINT) {
        if !self.open || self.pressed != 6 || GetCapture() != self.hw {
            return;
        }
        let next = slider_percent(self.rect, p.x);
        if self.clock.live.sound.is_some_and(|s| s.0 == next) {
            return;
        }
        if let Ok(sound) = live::set_volume(next) {
            self.sound_changed = Instant::now();
            self.clock.live.sound = Some(sound);
            d.status.live.sound = Some(sound);
            d.dirty = true;
            self.draw(d);
        }
    }
    unsafe fn init(hw: HWND) -> Self {
        Self {
            hw,
            open: false,
            rect: zeroed(),
            hover: -1,
            clock: status(Default::default()),
            last: Instant::now(),
            tray: None,
            native: read("windows.txt").trim() == "visible",
            motion: motion::Motion::new(),
            mixer: None,
            page: None,
            transition: None,
            animate: motion::enabled(),
            finishing: false,
            hover_mix: [0.; 13],
            hover_at: Instant::now(),
            pressed: -1,
            sound_changed: Instant::now(),
        }
    }
    fn hit(&self, p: POINT) -> i32 {
        if self.mixer.is_some() || p.x < self.rect.left || p.y < self.rect.top {
            return -1;
        }
        control::hit(
            (p.x - self.rect.left) * control::W / (self.rect.right - self.rect.left).max(1),
            (p.y - self.rect.top) * control::H / (self.rect.bottom - self.rect.top).max(1),
        )
    }
    unsafe fn draw(&mut self, d: &Dock) {
        let k = d
            .scale
            .clamp(0.85, 2.)
            .min((d.bottom - d.bar - d.area.top - 18).max(1) as f32 / control::H as f32)
            .max(0.55);
        let v = |n: i32| (n as f32 * k).round() as i32;
        let a = v(control::W);
        let b = v(self.mix_height());
        let x = (d.left + d.canvas.width - a - d.step() / 3)
            .clamp(d.area.left, (d.area.right - a).max(d.area.left));
        let y = d.bottom - d.bar - b - v(12);
        self.rect = RECT {
            left: x,
            top: y,
            right: x + a,
            bottom: y + b,
        };
        let c = Surface::new(a, b);
        c.clear();
        let paint = control::Paint::new(&c, k, d.light);
        paint.backdrop();
        if self.mixer.is_some() {
            self.mix_draw(&c, k * control::W as f32 / 336., d)
        } else {
            self.control(&paint);
        }
        if env::args().any(|x| x == "--check") {
            if !env::args().any(|x| x == "--check-position" || x == "--check-control") {
                if self.mixer.is_some() {
                    c.snapshot(if d.light {
                        "mixer-light.ppm"
                    } else {
                        "mixer.ppm"
                    });
                } else {
                    c.snapshot(if d.light {
                        "panel-light.ppm"
                    } else {
                        "panel.ppm"
                    });
                }
                return;
            }
        }
        self.page = Some(c);
        self.present();
    }
    unsafe fn present(&mut self) {
        let Some(c) = &self.page else { return };
        let (x, y) = (self.rect.left, self.rect.top);
        self.finishing = false;
        if self.motion.fraction() < 1. {
            self.finishing = true;
            motion::present_scaled(
                c,
                self.hw,
                x,
                y,
                self.motion.panel_value(),
                true,
                c.width - 44,
                18,
                true,
            );
        } else if let Some((old, start)) = &self.transition {
            let t = start.elapsed().as_secs_f32() / 0.175;
            if t < 1. && old.width == c.width {
                motion::change_page(old, c, self.hw, x, self.rect.bottom, t);
                self.finishing = true;
            } else {
                self.transition = None;
                c.show(self.hw, x, y);
            }
        } else {
            c.show(self.hw, x, y);
        }
        ShowWindow(self.hw, SW_SHOWNOACTIVATE);
    }
    fn switch_page(&mut self) {
        self.hover = -1;
        self.hover_mix.fill(0.);
        self.pressed = -1;
        if self.animate {
            self.transition = self.page.take().map(|p| (p, Instant::now()));
        }
    }
    unsafe fn close(&mut self) {
        if !self.open {
            return;
        }
        self.open = false;
        self.hover = -1;
        if GetCapture() == self.hw {
            ReleaseCapture();
        }
        self.pressed = -1;
        self.transition = None;
        self.motion.panel_change(false);
        self.finishing = true;
        if self.motion.fraction() >= 1. {
            self.finishing = false;
            self.mixer = None;
            self.page = None;
            ShowWindow(self.hw, SW_HIDE);
        }
    }
    unsafe fn show(&mut self, d: &Dock) {
        self.mixer = None;
        self.hover_mix.fill(0.);
        self.hover_at = Instant::now();
        self.open = true;
        self.animate = motion::enabled();
        self.transition = None;
        self.motion.panel_change(true);
        self.draw(d);
    }
    fn animating(&self) -> bool {
        self.finishing
            || self.transition.is_some()
            || self.motion.fraction() < 1.
            || self
                .hover_mix
                .iter()
                .enumerate()
                .any(|(i, v)| (*v - if self.hover == i as i32 { 1. } else { 0. }).abs() > 0.01)
    }
    unsafe fn frame(&mut self, d: &Dock) {
        let now = Instant::now();
        let t = if self.animate {
            1. - (-23. * (now - self.hover_at).as_secs_f32().min(0.033)).exp()
        } else {
            1.
        };
        let mut changed = false;
        self.hover_at = now;
        for (i, v) in self.hover_mix.iter_mut().enumerate() {
            let target = if self.open && self.hover == i as i32 {
                1.
            } else {
                0.
            };
            changed |= (*v - target).abs() > 0.001;
            *v += (target - *v) * t;
            if (*v - target).abs() < 0.01 {
                *v = target;
            }
        }
        if self.open || self.motion.fraction() < 1. {
            if (changed && self.open && self.mixer.is_none()) || self.page.is_none() {
                self.draw(d)
            } else if self.finishing || self.transition.is_some() {
                self.present()
            }
        } else {
            self.finishing = false;
            self.page = None;
            self.mixer = None;
            ShowWindow(self.hw, SW_HIDE);
        }
    }
    unsafe fn action(&mut self, id: i32) {
        if id < 0 {
            return;
        }
        if id != 5 {
            self.close();
        }
        match id {
            0 => key(78, true),
            1 => run("ms-settings:"),
            2 if self.clock.live.wired() => run("ms-settings:network-status"),
            2 => run("ms-availablenetworks:"),
            3 => run("ms-settings:bluetooth"),
            4 => run("ms-settings:powersleep"),
            5 => key(VK_VOLUME_MUTE, false),
            6 => run("ms-settings:sound"),

            9 => {
                let mut layouts = [null_mut(); 32];
                let n = GetKeyboardLayoutList(32, layouts.as_mut_ptr());
                let dest = GetForegroundWindow();
                let menu = CreatePopupMenu();
                for j in 0..n as usize {
                    let mut text = [0u16; 128];
                    let len = GetLocaleInfoW(
                        layouts[j] as u32 & 65535,
                        LOCALE_SLOCALIZEDDISPLAYNAME,
                        text.as_mut_ptr(),
                        128,
                    );
                    let label = if len > 1 {
                        String::from_utf16_lossy(&text[..len as usize - 1])
                    } else {
                        format!("Teclado {}", j + 1)
                    };
                    AppendMenuW(menu, MF_STRING, j + 1, w(&label).as_ptr());
                }
                AppendMenuW(menu, MF_STRING, 100, w("Configurar idiomas…").as_ptr());
                let res = TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD,
                    self.rect.left + 20,
                    self.rect.top + 120,
                    0,
                    self.hw,
                    null(),
                );
                DestroyMenu(menu);
                if res == 100 {
                    run("ms-settings:regionlanguage");
                } else if res > 0 && res <= n {
                    PostMessageW(
                        dest,
                        WM_INPUTLANGCHANGEREQUEST,
                        0,
                        layouts[res as usize - 1] as _,
                    );
                }
            }
            11 => key(VK_LWIN, false),
            12 => key(65, true),
            _ => {}
        }
    }
    unsafe fn update(&mut self, d: &mut Dock, p: POINT) {
        if self.last.elapsed().as_millis() > 800 {
            self.last = Instant::now();
            if self.open {
                if let Some(m) = &mut self.mixer {
                    m.refresh();
                    self.draw(d);
                }
            }
            let q = status(self.clock.live.clone());
            if self.clock != q {
                d.status = q.clone();
                self.clock = q;
                d.dirty = true;
                if self.open {
                    self.draw(d);
                }
            }
            if let Some(t) = self.tray {
                if t.elapsed().as_secs() >= 12 && p.y < d.area.bottom - 65 {
                    self.tray = None;
                }
            }
            if !self.native && self.tray.is_none() {
                taskbars(true);
            }
        }
        if self.open {
            d.away = Instant::now();
            let i = if self.mixer.is_some() {
                -1
            } else {
                self.hit(p)
            };
            if (!d.visible)
                || GetAsyncKeyState(VK_ESCAPE as i32) < 0
                || ((GetAsyncKeyState(1) < 0 || GetAsyncKeyState(2) < 0)
                    && !self.mixer.as_ref().is_some_and(|m| m.dragging())
                    && self.pressed != 6
                    && PtInRect(&self.rect, p) == 0
                    && !d.status_hit(p))
            {
                self.close();
            } else if i != self.hover {
                if !self.animating() {
                    self.hover_at = Instant::now();
                }
                self.hover = i;
            }
        }
    }
}

unsafe extern "system" fn proc(h: HWND, m: u32, a: WPARAM, b: LPARAM) -> LRESULT {
    match m {
        m if m == WM_APP + 98 => {
            PostMessageW(h, WM_APP + 99, a, b);
            0
        }
        WM_CLOSE => {
            PostQuitMessage(0);
            0
        }
        WM_MOUSEWHEEL => {
            PostMessageW(h, WM_APP + 2, a, b);
            0
        }
        WM_PAINT if GetWindowLongPtrW(h, GWLP_USERDATA) != 0 => {
            let mut ps: PAINTSTRUCT = zeroed();
            let dc = BeginPaint(h, &mut ps);
            let r = ps.rcPaint;
            BitBlt(
                dc,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                GetWindowLongPtrW(h, GWLP_USERDATA) as HDC,
                r.left,
                r.top,
                SRCCOPY,
            );
            EndPaint(h, &ps);
            0
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as _,
        WM_ERASEBKGND => 1,
        WM_DROPFILES | WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
            PostMessageW(
                h,
                WM_APP + 1,
                m as usize,
                if m == WM_DROPFILES { a as isize } else { 0 },
            );
            0
        }
        _ => DefWindowProcW(h, m, a, b),
    }
}
unsafe fn win(class: &[u16], ex: u32, owner: HWND) -> HWND {
    CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | ex,
        class.as_ptr(),
        w("RustDock").as_ptr(),
        WS_POPUP,
        0,
        0,
        0,
        0,
        owner,
        null_mut(),
        GetModuleHandleW(null()),
        null(),
    )
}
fn startup() -> PathBuf {
    PathBuf::from(env::var_os("APPDATA").unwrap())
        .join(r"Microsoft\Windows\Start Menu\Programs\Startup\RustDock.lnk")
}
// A short dwell in the middle, a more deliberate one under the outer icons.
// Use the existing idle tick. Sliding along the edge must not count as resting.
#[derive(Default)]
struct EdgeReveal {
    anchor: Option<(i32, Instant)>,
}
impl EdgeReveal {
    fn ready(
        &mut self,
        now: Instant,
        dx: i32,
        bottom_gap: i32,
        half_width: i32,
        blocked: bool,
    ) -> bool {
        if blocked || !(0..2).contains(&bottom_gap) || dx.abs() > half_width {
            self.anchor = None;
            return false;
        }
        let (start_x, start) = *self.anchor.get_or_insert((dx, now));
        if (dx - start_x).abs() > 12 {
            self.anchor = Some((dx, now));
            return false;
        }
        let delay = if start_x.abs() <= 120 { 180 } else { 380 };
        now.duration_since(start).as_millis() >= delay
    }
}
#[test]
fn bottom_edge_requires_intent() {
    let mut edge = EdgeReveal::default();
    let start = Instant::now();
    let mut sample = |ms, x, gap, blocked| {
        edge.ready(
            start + std::time::Duration::from_millis(ms),
            x,
            gap,
            350,
            blocked,
        )
    };
    assert!(!sample(0, 0, 28, false));
    assert!(!sample(800, 0, 28, false));
    assert!(!sample(900, 0, 0, false));
    assert!(!sample(1000, 0, 0, false));
    assert!(!sample(1100, 40, 0, false));
    assert!(sample(1300, 45, 1, false));
    assert!(!sample(1400, 45, 0, true));
    assert!(!sample(1500, 45, 0, false));
    assert!(!sample(1700, 45, 2, false));
    assert!(!sample(1800, 270, 0, false));
    assert!(!sample(2000, 270, 0, false));
    assert!(sample(2200, 270, 0, false));
    assert!(!sample(2700, 380, 0, false));
}
struct Dock {
    edge: EdgeReveal,
    fullscreen: bool,
    pins: Vec<rf_tray::trayhost::TrayIcon>,
    pin_hot: Option<usize>,
    flight: Option<flight::Flight>,
    prepared: Option<flight::Prepared>,
    origins: std::collections::HashMap<usize, std::rc::Rc<flight::Shot>>,
    status: Status,
    part: u8,
    status_hover: [f32; 6],
    native: bool,
    h: HWND,
    glass: HWND,
    preview: HWND,
    gallery: gallery::Gallery,
    motion: motion::Motion,
    apps: Vec<App>,
    n: usize,
    scale: f32,
    area: RECT,
    monitor: HMONITOR,
    size: i32,
    light: bool,
    zoom: bool,
    auto: bool,
    follow: bool,
    previews: bool,
    show: bool,
    canvas: Surface,
    left: i32,
    bottom: i32,
    bar: i32,
    hot: Option<usize>,

    close_hover: bool,
    over: Instant,
    z: Vec<f32>,
    focus: HWND,
    grab: Option<usize>,
    start: POINT,
    drag: bool,
    dirty: bool,
    away: Instant,
    visible: bool,
    quick: bool,
    reveal_until: Instant,
    launch_notice: Option<Instant>,
    zoom_at: Instant,
    checking: Instant,
    watching: bool,
    ready: bool,
    pending: bool,
}
impl Dock {
    unsafe fn store(&self) {
        save(
            "pins.txt",
            &self.apps[..self.n]
                .iter()
                .map(|a| format!("{}|{}|{}|{}", a.title, a.path, a.key, a.source))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        save(
            "options.txt",
            &format!(
                "{} {} {} {} {} {} {}",
                self.size, self.light, self.zoom, self.auto, self.follow, self.previews, self.show
            ),
        );
    }
    unsafe fn windows(&self) -> Vec<(String, String, HWND)> {
        let mut v: Vec<(String, String, HWND)> = vec![];
        EnumWindows(Some(collect), &mut v as *mut _ as _);
        for (key, path, hwnd) in &mut v {
            if webapp::classify(key, path, *hwnd) {
                continue;
            }
            if let Some(pin) = resolve_pin(path, &self.apps[..self.n], || launch_image(*hwnd)) {
                if key != pin {
                    key.clear();
                    key.push_str(pin);
                }
            }
        }
        v
    }
    unsafe fn refresh(&mut self) {
        let v = self.windows();
        self.origins.retain(|h, shot| {
            shot.fresh(*h as HWND)
                && IsIconic(*h as HWND) != 0
                && v.iter().any(|(_, _, handle)| *handle as usize == *h)
        });
        self.pending = false;
        let prev = self.apps.len();
        let handle = GetForegroundWindow();
        if handle != self.focus {
            self.focus = handle;
            self.dirty = true;
        }
        for a in &mut self.apps {
            let list = v
                .iter()
                .filter(|(k, _, _)| *k == a.key)
                .map(|(_, _, h)| *h)
                .collect::<Vec<_>>();
            if a.wins.is_empty() != list.is_empty() && self.ready {
                self.away = Instant::now();
            }
            if !list.is_empty() {
                if let Some(fx) = &mut a.launching {
                    fx.ready();
                }
            }
            if a.wins != list {
                if a.retry_icon.is_some() {
                    a.retry_icon = Some((Instant::now(), 0));
                }
                a.wins = list;
                self.dirty = true;
            }
        }
        let end = self.apps.len() - 1;
        for a in &mut self.apps[self.n..end] {
            let leaving = a.wins.is_empty() || !self.show;
            if a.leaving != leaving {
                a.leaving = leaving;
                let fx = a.fx.get_or_insert_with(motion::Motion::settled);
                fx.change(!leaving);
                self.dirty = true;
            }
        }
        if self.show {
            for (k, p, window) in v.iter().rev() {
                if self.apps.len() >= 19 || self.apps.iter().any(|a| a.key == *k) {
                    continue;
                }
                let name = stem(p);
                let mut a = App::resolve(&name, p, k, webapp::image(k, p), *window);
                if p.contains(r"\WindowsApps\") {
                    if let Some(link) = app_link(*window) {
                        if link
                            .rsplit('!')
                            .next()
                            .is_some_and(|id| id.eq_ignore_ascii_case(k))
                        {
                            a.path = link;
                        }
                    }
                }
                a.wins = v
                    .iter()
                    .filter(|(key, _, _)| key == k)
                    .map(|(_, _, h)| *h)
                    .collect();
                if self.ready {
                    let mut fx = motion::Motion::new();
                    fx.change(true);
                    a.amount = 0.;
                    a.fx = Some(fx);
                    self.away = Instant::now();
                }
                self.apps.insert(self.apps.len() - 1, a);
                self.dirty = true;
            }
        }
        if self.gallery.active() && !self.gallery.matches(&self.apps) {
            self.hide_preview();
            self.over = Instant::now();
        }
        if prev != self.apps.len() {
            self.layout();
        }
        self.checking = Instant::now();
        self.ready = true;
    }
    unsafe fn hide_preview(&mut self) {
        if self.gallery.active() {
            self.dirty = true;
        }
        self.gallery.clear(self.preview);
    }
    unsafe fn peek(&mut self, i: usize) {
        if !self.previews
            || self.flight.is_some()
            || self.apps[i].launching.is_some()
            || self.gallery.active()
            || self.drag
            || !self.visible
            || self.grab.is_some()
            || self.motion.fraction() < 1.
        {
            return;
        }
        self.choose(i, false);
    }
    unsafe fn choose(&mut self, i: usize, explicit: bool) {
        if self.apps[i].wins.is_empty() {
            return;
        }
        self.hot = Some(i);
        self.away = Instant::now();
        self.dirty = true;
        let anchor = self.left + self.center(i);
        self.gallery.begin(
            self.preview,
            i,
            &self.apps[i].wins,
            self.area,
            anchor,
            self.bottom - self.bar - (self.step() as f32 * 0.62).round() as i32 - 7,
            self.scale,
            self.light,
        );
        self.gallery.explicit = explicit;
    }
    fn step(&self) -> i32 {
        (self.size as f32 * self.scale).round() as i32
    }
    fn margin(&self) -> i32 {
        (self
            .apps
            .iter()
            .map(|a| 1. - a.amount.clamp(0., 1.))
            .sum::<f32>()
            * self.step() as f32
            * 0.5)
            .round() as i32
    }
    fn center(&self, i: usize) -> i32 {
        let s = self.step();
        let mut moved = self.apps[..i]
            .iter()
            .map(|a| 1. - a.amount.clamp(0., 1.))
            .sum::<f32>();
        moved += (1. - self.apps[i].amount.clamp(0., 1.)) * 0.5;
        self.margin() - (s as f32 * moved).round() as i32
            + s / 2
            + s * i as i32
            + s / 2
            + if i + 1 == self.apps.len() { s / 4 } else { 0 }
    }
    unsafe fn layout(&mut self) {
        let mut info: MONITORINFO = zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(self.monitor, &mut info) == 0 {
            self.monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
            GetMonitorInfoW(self.monitor, &mut info);
        }
        self.area = info.rcWork;
        if !self.native {
            self.area.bottom = info.rcMonitor.bottom;
        }
        let a = self.area;
        let mut dx = 96;
        let mut dy = 96;
        GetDpiForMonitor(self.monitor, 0, &mut dx, &mut dy);
        self.scale = (dx as f32 / 96.).clamp(0.8, 3.).min(
            (a.right - a.left - 12) as f32
                / ((self.apps.len() as f32 + 1.25) * self.size as f32
                    + strip::WIDTH as f32
                    + self.pins.len() as f32 * 30.),
        );
        let s = self.step();
        let width = s * self.apps.len() as i32
            + s
            + s / 4
            + self.tail()
            + self.pin_step() * self.pins.len() as i32;
        let height = s * 2 + 50;
        self.left = (a.right + a.left - width) / 2;
        self.bottom = a.bottom - (9. * self.scale) as i32;
        self.bar = s + ((10. * self.scale) as i32);
        if self.canvas.width != width
            || self.canvas.height != height
            || self.z.len() != self.apps.len()
        {
            self.canvas = Surface::new(width, height);
            self.z = vec![0.; self.apps.len()];
            self.hot = None;
            self.hide_preview();
        }
        self.dirty = true;
    }
    fn tail(&self) -> i32 {
        (strip::WIDTH as f32 * self.scale).round() as i32
    }
    fn status_part(&self, p: POINT) -> u8 {
        let x =
            (p.x - self.left - self.canvas.width + self.step() / 3 + self.margin() + self.tail())
                as f32
                / self.scale;
        if self.status_hit(p) {
            strip::zone(x)
        } else {
            0
        }
    }
    fn status_hit(&self, p: POINT) -> bool {
        let right = self.left + self.canvas.width - self.step() / 3 - self.margin();
        p.x >= right - self.tail()
            && p.x <= right
            && p.y >= self.bottom - self.bar
            && p.y <= self.bottom
    }
    unsafe fn paint_cross(&self, c: &Surface, b: RECT) {
        let side = b.right - b.left;
        let x = b.left - self.left;
        let y = b.top - self.bottom + c.height;
        let p = control::Paint::new(c, 1., self.light);
        let r = side as f32 * 0.5;
        p.rect(
            x as f32,
            y as f32,
            side as f32,
            side as f32,
            r,
            if self.close_hover {
                0xe3455c
            } else if self.light {
                0xf3f8ff
            } else {
                0x344159
            },
            1.,
            0.,
        );
        p.rect(
            x as f32,
            y as f32,
            side as f32,
            side as f32,
            r,
            p.sub,
            0.45,
            1.,
        );
        p.symbol(
            25,
            x as f32 + r,
            y as f32 + r,
            side as f32 * 0.75,
            if self.close_hover { 0xffffff } else { p.fg },
        );
    }
    fn close_bounds(&self, i: usize) -> RECT {
        let size = (18. * self.scale).round().max(14.) as i32;
        let x = self.left + self.center(i) + self.step() * 32 / 100;
        let y = self.bottom - self.bar - size / 2 + 1;
        RECT {
            left: x - size / 2,
            top: y - size / 2,
            right: x - size / 2 + size,
            bottom: y - size / 2 + size,
        }
    }
    fn close_target(&self, p: POINT) -> Option<HWND> {
        let i = self.hot?;
        if self.drag
            || self.grab.is_some()
            || !self.visible
            || self.apps.get(i)?.launching.is_some()
        {
            return None;
        }
        let r = self.close_bounds(i);
        if p.x < r.left || p.x >= r.right || p.y < r.top || p.y >= r.bottom {
            return None;
        }
        match self.apps.get(i)?.wins.as_slice() {
            [h] => Some(*h),
            _ => None,
        }
    }
    fn at(&self, p: POINT) -> Option<usize> {
        if self.close_target(p).is_some() {
            return self.hot;
        }
        if p.y
            < self.bottom
                - self.bar
                - if self.hot.is_some() {
                    self.step() / 2
                } else {
                    0
                }
            || p.y > self.bottom + 3
        {
            return None;
        }
        (0..self.apps.len()).find(|&i| {
            !self.apps[i].leaving
                && self.apps[i].amount > 0.55
                && (p.x - self.left - self.center(i)).abs() <= self.step() / 2
        })
    }
    unsafe fn paint(&self, p: POINT) {
        let c = &self.canvas;
        c.clear();
        let s = self.step();
        let pad = s / 3 + self.margin();
        let y = c.height - self.bar;
        let width = c.width - 2 * pad;
        let ui = control::Paint::new(c, 1., self.light);
        let k = self.scale;
        let radius = (self.bar as f32 * 0.405).min(31. * k);
        ui.glass(pad, y, width, self.bar, radius, true);
        let sep = self.center(self.apps.len() - 1) - s / 2 - s / 8;
        ui.rect(
            sep as f32,
            y as f32 + self.bar as f32 * 0.24,
            k.max(1.),
            self.bar as f32 * 0.52,
            k * 0.5,
            ui.fg,
            0.27,
            0.,
        );
        for (i, a) in self.apps.iter().enumerate() {
            let offset = if self.zoom && self.hot.is_some() {
                let dx = (self.center(i) - p.x + self.left) as f32 / s as f32;
                (dx * (-0.8 * dx * dx).exp()
                    * s as f32
                    * 0.22
                    * self.z.iter().copied().fold(0., f32::max)) as i32
            } else {
                0
            };
            let x = self.center(i) + offset;
            let z = self.z[i];
            let factor = a.amount;
            if factor < 0.12 {
                continue;
            }
            let d = (s as f32 * (0.72 + z * 0.32) * factor).round() as i32;
            let lift = if a.leaving {
                -(1. - factor) * 0.19
            } else {
                (factor.min(1.) * std::f32::consts::PI).sin() * 0.27 + (factor - 1.).min(0.) * 0.26
            };
            let bounce = a.launching.as_ref().map_or(0., motion::Launch::lift);
            let by = c.height
                - (self.bar - s) / 2
                - s / 7
                - (z * s as f32 * 0.1) as i32
                - ((lift + bounce) * s as f32).round() as i32;
            let running = !a.wins.is_empty();
            let active = running && a.wins.contains(&self.focus);
            let launching = a.launching.as_ref().is_some_and(motion::Launch::pending);
            let edge = s as f32 * 0.905;
            if (active || z > 0.) && factor >= 0.95 {
                ui.rect(
                    x as f32 - edge * 0.5,
                    y as f32 + (self.bar as f32 - edge) * 0.5 - 1.5 * k,
                    edge,
                    edge,
                    edge * 0.32,
                    if active { ui.accent } else { ui.fg },
                    if active { 0.13 + 0.05 * z } else { 0.075 * z },
                    0.,
                );
            }
            if running || launching {
                let thick = (3.5 * k).max(2.);
                let len = if launching {
                    (5. + 9. * bounce) * k
                } else if active {
                    14. * k
                } else {
                    thick
                };
                let color = if launching {
                    0xffb64c
                } else if active {
                    ui.accent
                } else {
                    ui.fg
                };
                ui.rect(
                    x as f32 - len * 0.5,
                    c.height as f32 - 5.6 * k - thick * 0.5,
                    len,
                    thick,
                    thick * 0.5,
                    color,
                    if active || launching { 1. } else { 0.76 },
                    0.,
                );
            }
            if self.drag && self.grab == Some(i) {
                continue;
            }
            let top = by - d;
            let l = x - d / 2;
            if a.key == "aqiv" {
                // An original landscape glyph for the Windows build that ships without an icon.
                c.fill(l, top, d, d, d / 4, 0xffeef5fc);
                let a = d * 4 / 5;
                let u = x - a / 2;
                let v = top + (d - a) / 2;
                c.fill(u, v, a, a, d / 6, 0xff5bb7f4);
                c.fill(u + a * 3 / 5, v + a / 8, a / 4, a / 4, a / 8, 0xffffdf79);
                for j in 0..a {
                    let t = (j - a / 3).abs() + a / 3;
                    let end = a - ((j - a / 2).abs() - a / 3).max(0);
                    if t < end {
                        c.fill(u + j, v + t, 1, end - t, 0, 0xff117d96);
                    }
                    let t = (j - a * 3 / 4).abs() * 2 / 3 + a / 2;
                    if t < end {
                        c.fill(u + j, v + t, 1, end - t, 0, 0xff183c78);
                    }
                }
            } else {
                a.draw_icon(c, l, top, d, self.light);
            }
            if factor > 0.8 && !a.leaving {
                strip::count_badge(c, self.light, k, l + d, top, a.wins.len());
            }
        }
        GdiFlush();
        if self.drag {
            if let Some(i) = self.grab {
                self.apps[i].draw_icon(
                    c,
                    p.x - self.left - s / 2,
                    p.y - self.bottom + c.height - s / 2,
                    s,
                    self.light,
                );
            }
        } else if let Some(i) = self.hot {
            if !self.gallery.active() && i < self.apps.len() && self.apps[i].launching.is_none() {
                if self.launch_notice.is_none() {
                    let app = &self.apps[i];
                    let label = if app.wins.len() > 1 {
                        format!("{} · {} ventanas", app.title, app.wins.len())
                    } else {
                        app.title.clone()
                    };
                    c.label(self.center(i), 5, &label, self.scale, self.light);
                }
                if self.apps[i].wins.len() == 1 {
                    let b = self.close_bounds(i);
                    self.paint_cross(c, b);
                }
            }
        }

        if self.launch_notice.is_some() {
            c.label(
                c.width / 2,
                5,
                "No se pudo abrir el acceso",
                self.scale,
                self.light,
            );
        }
        let u = c.width - pad - self.tail();
        let mid = y + self.bar / 2;
        self.paint_pins(c, u, mid);
        self.paint_status(c, u, mid);
        if self.motion.fraction() < 1. && !env::args().any(|x| x == "--check") {
            motion::present(
                c,
                self.h,
                self.left,
                self.bottom - c.height,
                self.motion.value(),
                false,
                c.width / 2,
                self.bar / 2 + 16,
            );
        } else {
            c.show(self.h, self.left, self.bottom - c.height);
        }
    }
    unsafe fn toggle(&mut self, show: bool) {
        self.motion.dock_change(show);
        self.visible = show;
        self.dirty = true;
        if show {
            ShowWindow(self.h, SW_SHOWNOACTIVATE);
            SetWindowPos(
                self.h,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        } else {
            self.hide_preview();
            self.hot = None;
            self.close_hover = false;
            if self.motion.fraction() >= 1. {
                ShowWindow(self.h, SW_HIDE);
            }
            ShowWindow(self.glass, SW_HIDE);
        }
    }
    unsafe fn animate_apps(&mut self) -> bool {
        let mut active = false;
        let mut finished = false;
        for a in &mut self.apps {
            if let Some(fx) = &mut a.launching {
                if fx.failed.load(std::sync::atomic::Ordering::Acquire) {
                    fx.ready();
                }
                if fx.done() {
                    a.launching = None;
                    self.dirty = true;
                } else {
                    active = true;
                    self.away = Instant::now();
                }
            }
            if let Some(fx) = &a.fx {
                a.amount = fx.value();
                self.dirty = true;
                if fx.fraction() >= 1. {
                    a.amount = if a.leaving { 0. } else { 1. };
                    if a.leaving {
                        finished = true;
                    } else {
                        a.fx = None;
                    }
                } else {
                    active = true;
                }
            }
        }
        if finished && self.grab.is_none() {
            self.apps.retain(|a| !a.leaving || a.amount > 0.);
            self.layout();
        }
        active
    }
    unsafe fn tick(&mut self, p: POINT) {
        if self.launch_notice.is_some_and(|t| Instant::now() >= t) {
            self.launch_notice = None;
            self.dirty = true;
        }
        let part = self.status_part(p);
        let hot = self.pin_cross(p).or_else(|| self.pin_at(p));
        if hot != self.pin_hot {
            self.pin_hot = hot;
            self.dirty = true;
        }
        if part != self.part {
            self.part = part;
            self.dirty = true;
        }
        let m = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
        if self.follow && m != self.monitor && self.grab.is_none() && self.flight.is_none() {
            self.monitor = m;
            self.edge.anchor = None;
            self.hide_preview();
            self.layout();
        }
        if self.flight.is_none()
            && (self.pending
                || self.checking.elapsed().as_millis() > (if self.watching { 5000 } else { 250 }))
            && self.grab.is_none()
        {
            self.refresh();
        }
        if !self.quick && self.flight.is_none() {
            for app in &mut self.apps {
                let Some((since, attempt)) = app.retry_icon else {
                    continue;
                };
                let Some(&hwnd) = app.wins.first() else {
                    continue;
                };
                if attempt >= 3 || since.elapsed().as_millis() < [350, 1500, 5000][attempt as usize]
                {
                    continue;
                }
                let live = window_image(hwnd)
                    .or_else(|| app_link(hwnd).and_then(|link| candidate(icon(&link))));
                if let Some((ic, image)) = live {
                    if !app.icon.is_null() {
                        DestroyIcon(app.icon);
                    }
                    app.icon = ic;
                    app.raster = image;
                    app.retry_icon = None;
                    self.dirty = true;
                } else {
                    app.retry_icon = Some((since, attempt + 1));
                }
                break;
            }
        }
        let app_animation = self.animate_apps();
        let near = p.x >= self.left
            && p.x <= self.left + self.canvas.width
            && p.y >= self.bottom - self.bar - 15
            && p.y <= self.area.bottom;
        let under = self.at(p);
        let bridge = p.y < self.bottom - self.bar && self.gallery.corridor(p);
        let outside_click = !self.gallery.inside(p)
            && GetCapture() != self.preview
            && (GetAsyncKeyState(1) < 0 || GetAsyncKeyState(2) < 0);
        if self.gallery.active() && (GetAsyncKeyState(VK_ESCAPE as i32) < 0 || outside_click) {
            self.hide_preview();
            self.over = Instant::now();
        }
        let keep = self.gallery.explicit
            || self
                .gallery
                .keep(p, bridge || (under.is_some() && under == self.hot));
        if self.visible && (keep || near || self.grab.is_some() || self.close_target(p).is_some()) {
            self.away = Instant::now();
        }
        let mut full = false;
        let fg = GetForegroundWindow();
        if !fg.is_null() && fg != self.h && fg != self.glass && IsZoomed(fg) == 0 {
            let mut rect: RECT = zeroed();
            let mut mon: MONITORINFO = zeroed();
            mon.cbSize = size_of::<MONITORINFO>() as u32;
            if GetWindowRect(fg, &mut rect) != 0
                && rect.top <= self.area.top
                && rect.bottom >= self.area.bottom
                && GetMonitorInfoW(self.monitor, &mut mon) != 0
            {
                let mut name = [0u16; 64];
                let len = GetClassNameW(fg, name.as_mut_ptr(), 64);
                let class = String::from_utf16_lossy(&name[..len as usize]);
                full = rect.left <= mon.rcMonitor.left
                    && rect.right >= mon.rcMonitor.right
                    && rect.top <= mon.rcMonitor.top
                    && rect.bottom >= mon.rcMonitor.bottom
                    && !matches!(
                        class.as_str(),
                        "Progman" | "WorkerW" | "Windows.UI.Core.CoreWindow"
                    );
            }
        }
        self.fullscreen = full;
        let now = Instant::now();
        let reveal = self.edge.ready(
            now,
            p.x - (self.area.left + self.area.right) / 2,
            self.area.bottom - 1 - p.y,
            self.canvas.width / 2,
            full || self.visible
                || !self.auto
                || self.grab.is_some()
                || GetAsyncKeyState(VK_LBUTTON as i32) < 0
                || GetAsyncKeyState(VK_RBUTTON as i32) < 0
                || GetAsyncKeyState(VK_MBUTTON as i32) < 0,
        );
        if reveal {
            self.away = now;
        }
        let pinned = self.visible && (self.flight.is_some() || near || keep || self.grab.is_some());
        let want = pinned
            || !full
                && (!self.auto
                    || Instant::now() < self.reveal_until
                    || reveal
                    || (self.visible && self.away.elapsed().as_millis() < 260));
        if want != self.visible {
            self.toggle(want);
        }
        let anim = self.motion.fraction() < 1.;
        if !self.visible {
            if anim {
                self.paint(p);
                self.quick = true;
                return;
            }
            if self.dirty {
                ShowWindow(self.h, SW_HIDE);
                self.dirty = false;
            }
            self.quick = false;
            return;
        }
        let hot = if self.gallery.explicit {
            self.gallery.source
        } else if keep
            && self.gallery.active()
            && (under.is_none() || bridge)
            && !self.status_hit(p)
        {
            self.hot
        } else {
            under
        };
        if hot != self.hot {
            self.hot = hot;
            self.over = Instant::now();
            self.hide_preview();
            self.dirty = true;
        }
        let close = self.close_target(p).is_some() || self.pin_cross(p).is_some();
        if close != self.close_hover {
            self.close_hover = close;
            self.dirty = true;
        }
        if let Some(i) = hot {
            if self.over.elapsed().as_millis()
                > if self.apps[i].wins.len() > 1 {
                    235
                } else {
                    425
                }
            {
                self.peek(i);
            }
        }
        let mut moving = false;
        let now = Instant::now();
        let magnify = self.zoom && motion::enabled();
        let factor = if !magnify { 1. } else { 1. - (-24. * (now - self.zoom_at).as_secs_f32().min(0.016)).exp() };
        self.zoom_at = now;
        for (i, amount) in self.status_hover.iter_mut().enumerate().skip(1) {
            let goal = if self.part as usize == i && !self.drag {
                1.
            } else {
                0.
            };
            if (*amount - goal).abs() > 0.007 && magnify {
                *amount += factor * (goal - *amount);
                moving = true;
            } else if *amount != goal {
                *amount = goal;
                self.dirty = true;
            }
        }
        for i in 0..self.apps.len() {
            let d = (p.x - self.left - self.center(i)) as f32 / self.step() as f32;
            let t = if magnify && hot.is_some() && !self.drag {
                (-1.75 * d * d).exp()
            } else {
                0.
            };
            let v = &mut self.z[i];
            if (*v - t).abs() > 0.006 {
                *v += factor * (t - *v);
                moving = true;
            } else if *v != t {
                *v = t;
                self.dirty = true;
            }
        }
        if app_animation || anim || self.quick || moving || self.dirty || self.drag {
            self.paint(p);
            self.dirty = false;
        }
        self.quick = app_animation || anim || moving || self.drag;
    }
    unsafe fn activate(&mut self, i: usize) {
        let fg = GetForegroundWindow();
        let current = self.windows();
        let wins = current
            .iter()
            .filter(|(key, _, _)| *key == self.apps[i].key)
            .map(|(_, _, h)| *h)
            .collect::<Vec<_>>();
        match wins.as_slice() {
            [] => self.launch(i),
            [h] => self.travel(*h, i, should_minimize(*h == fg, IsIconic(*h) != 0), false),
            _ => {
                self.apps[i].wins = wins;
                self.choose(i, true);
            }
        }
    }
    unsafe fn launch(&mut self, i: usize) {
        let path = self.apps[i].path.clone();
        if i < self.n && self.apps[i].wins.is_empty() && !Path::new(&path).is_dir() {
            let fx = motion::Launch::new();
            let failed = fx.failed.clone();
            self.apps[i].launching = Some(fx);
            self.away = Instant::now();
            self.dirty = true;
            self.paint(POINT {
                x: self.left + self.center(i),
                y: self.bottom - self.bar / 2,
            });
            // Shell extensions can block while starting an app. Keep animation on the UI loop.
            let handle = self.h as usize;
            let target = path.clone();
            if std::thread::Builder::new()
                .spawn(move || {
                    let hr = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
                    if !try_open(&target) {
                        failed.store(true, std::sync::atomic::Ordering::Release);
                        PostMessageW(handle as HWND, WM_APP + 22, 0, 0);
                    }
                    if hr >= 0 {
                        CoUninitialize();
                    }
                })
                .is_err()
            {
                run(&path);
            }
        } else {
            run(&path);
        }
        self.pending = true;
        PostMessageW(self.h, WM_TIMER, 1, 0);
    }
    unsafe fn menu(&mut self, p: POINT) {
        // The popup runs its own message loop. Never leave an overlay frozen behind it.
        self.flight.take();

        self.hide_preview();
        let idx = self.at(p);
        let mut rows = Vec::new();
        let mut add = |id: usize, name: &str, on: bool| rows.push((id, name.to_string(), on));
        if let Some(i) = idx {
            let a = &self.apps[i];
            add(1, &format!("Abrir · {}", a.title), false);
            for (j, &h) in a.wins.iter().take(12).enumerate() {
                let mut b = [0; 100];
                let n = GetWindowTextW(h, b.as_mut_ptr(), 100);
                add(100 + j, &String::from_utf16_lossy(&b[..n as usize]), false);
            }
            if i < self.n {
                add(2, "Desanclar del Dock", false);
            } else if i + 1 < self.apps.len() {
                add(3, "Anclar al Dock", false);
            }
            add(0, "", false);
        }
        if idx.is_none() {
            add(0, "", false);
        }
        add(4, "Tema claro", self.light);
        add(5, "Ampliar iconos", self.zoom);
        add(18, "RustFrame · Al abrir apps", rustframe::enabled());
        add(6, "Ocultar automáticamente", self.auto);
        add(7, "Seguir al puntero", self.follow);
        add(8, "Vista previa al pasar el mouse", self.previews);
        add(9, "Otras aplicaciones abiertas", self.show);
        add(0, "", false);
        add(16, "Mini", self.size == 40);
        add(10, "Compacto", self.size == 48);
        add(11, "Mediano", self.size == 60);
        add(12, "Grande", self.size == 72);
        add(0, "", false);
        add(15, "Barra de Windows", self.native);
        add(13, "Iniciar con Windows", session::enabled());
        let available = read("update-version.txt");
        let version = available.trim();
        let label = if version.starts_with('v')
            && version.len() < 20
            && version[1..].chars().all(|c| c.is_ascii_digit() || c == '.')
        {
            format!("Actualizar a {version}")
        } else {
            "Buscar actualizaciones".to_owned()
        };
        add(17, &label, false);
        add(14, "Salir de RustDock", false);
        let action = menu::popup(self, p, &rows);
        if action == 0 {
            return;
        }
        match action {
            1 => self.launch(idx.unwrap()),
            2 => {
                self.apps.remove(idx.unwrap());
                self.n -= 1;
            }
            3 => {
                if self.n < 16 {
                    let app = self.apps.remove(idx.unwrap());
                    self.apps.insert(self.n, app);
                    self.n += 1;
                }
            }
            4 => self.light = !self.light,
            5 => self.zoom = !self.zoom,
            18 => rustframe::toggle(),
            6 => self.auto = !self.auto,
            7 => self.follow = !self.follow,
            8 => self.previews = !self.previews,
            9 => self.show = !self.show,
            16 => self.size = 40,
            10..=12 => self.size = 48 + (action - 10) * 12,
            15 => {
                self.native = !self.native;
                save(
                    "windows.txt",
                    if self.native { "visible" } else { "hidden" },
                );
                taskbars(!self.native);
            }
            17 => {
                if !updates::launch(false) {
                    MessageBoxW(
                        self.h,
                        w("No se encontró el actualizador. Reinstala RustDock desde GitHub.")
                            .as_ptr(),
                        w("RustDock").as_ptr(),
                        MB_ICONWARNING,
                    );
                }
            }
            13 => {
                if let Err(e) = session::toggle() {
                    MessageBoxW(self.h, w(&format!("Windows no confirmó el cambio de inicio automático.\n{e}")).as_ptr(), w("RustDock").as_ptr(), MB_ICONWARNING);
                }
            }
            14 => PostQuitMessage(0),
            100..=111 => {
                let h = self.apps[idx.unwrap()].wins[(action - 100) as usize];
                self.travel(h, idx.unwrap(), false, false);
            }
            _ => {}
        }
        self.away = Instant::now();
        self.store();
        self.refresh();
        self.layout();
    }
    unsafe fn files(&mut self, h: HDROP) {
        for i in 0..DragQueryFileW(h, u32::MAX, null_mut(), 0).min(16) {
            let mut b = [0; 2048];
            let n = DragQueryFileW(h, i, b.as_mut_ptr(), 2048);
            let p = String::from_utf16_lossy(&b[..n as usize]);
            if self.n >= 16
                || !(p.to_lowercase().ends_with(".exe")
                    || p.to_lowercase().ends_with(".lnk")
                    || Path::new(&p).is_dir())
            {
                continue;
            }
            if self.apps[..self.n]
                .iter()
                .any(|a| a.path.eq_ignore_ascii_case(&p))
            {
                continue;
            }
            let a = App::from_path(&p);
            self.apps.insert(self.n, a);
            self.n += 1;
        }
        DragFinish(h);
        self.store();
        self.refresh();
        self.layout();
    }
}
#[test]
fn reject_transparent_and_placeholder_icons() {
    assert!(!usable(&vec![0; 65536]));
    unsafe {
        assert!(!usable(
            &Raster::from(LoadIconW(null_mut(), IDI_APPLICATION)).src
        ));
    }
    assert!(usable(&vec![0xff4455aa; 65536]));
}
fn should_minimize(active: bool, minimized: bool) -> bool {
    active && !minimized
}
#[test]
fn minimize_only_visible_foreground() {
    assert!(should_minimize(true, false));
    assert!(!should_minimize(false, false));
    assert!(!should_minimize(false, true));
    assert!(!should_minimize(true, true));
}
unsafe fn request_close(target: HWND, expected_pid: u32) -> bool {
    let mut pid = 0;
    GetWindowThreadProcessId(target, &mut pid);
    pid != 0 && pid == expected_pid && PostMessageW(target, WM_CLOSE, 0, 0) != 0
}
#[test]
fn close_only_the_intended_test_window() {
    unsafe {
        let test_window = CreateWindowExW(
            0,
            w("STATIC").as_ptr(),
            w("RustDock test").as_ptr(),
            WS_POPUP,
            0,
            0,
            10,
            10,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        assert!(!test_window.is_null());
        assert!(!request_close(test_window, 0));
        assert!(request_close(test_window, GetCurrentProcessId()));
        let mut msg: MSG = zeroed();
        assert_ne!(
            PeekMessageW(&mut msg, test_window, WM_CLOSE, WM_CLOSE, PM_REMOVE),
            0
        );
        DispatchMessageW(&msg);
        assert_eq!(IsWindow(test_window), 0);
    }
}
fn main() {
    if env::args().nth(1).as_deref() == Some("--close-window") {
        unsafe { tray::close_window() };
        return;
    }
    if env::args().nth(1).as_deref() == Some("--test-pin-window") {
        unsafe {
            let title = format!("RustDock test {}", GetCurrentProcessId());
            let h = CreateWindowExW(
                0,
                w("STATIC").as_ptr(),
                w(&title).as_ptr(),
                WS_POPUP,
                0,
                0,
                10,
                10,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            if !h.is_null() {
                std::thread::sleep(std::time::Duration::from_secs(8));
            }
            return;
        }
    }
    let started = Instant::now();
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        if let Some(pid) =
            env::args().find_map(|x| x.strip_prefix("--guard=").and_then(|p| p.parse().ok()))
        {
            guard(pid);
            return;
        }
        let class = w("RustDock.Glass.1");
        let previous = FindWindowW(class.as_ptr(), null());
        let test = env::args().any(|x| x == "--check");
        if env::args().any(|x| x == "--state") {
            let bar = FindWindowW(w("Shell_TrayWnd").as_ptr(), null());
            let _ = fs::write(
                root().join("state.txt"),
                format!(
                    "Dock: {} / Windows: {}",
                    !previous.is_null(),
                    IsWindowVisible(bar) != 0
                ),
            );
            return;
        }
        if env::args().any(|x| x == "--exit") {
            if !previous.is_null() {
                PostMessageW(previous, WM_CLOSE, 0, 0);
            }
            return;
        }
        if !test {
            if !previous.is_null() {
                if !session::automatic() {
                    PostMessageW(previous, WM_APP + 35, 0, 0);
                }
                return;
            }
            if !session::enter("RustDock") {
                return;
            }
        }
        let _ = fs::create_dir_all(root());
        if !test {
            session::record(root(), started, "iniciando");
        }
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        if !test {
            std::thread::spawn(move || {
                let init = CoInitializeEx(null(), COINIT_MULTITHREADED as u32);
                loop {
                    if tx.send((Instant::now(), live::Live::read())).is_err() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(850));
                }
                if init >= 0 {
                    CoUninitialize();
                }
            });
        }
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: GetModuleHandleW(null()),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: class.as_ptr(),
            ..zeroed()
        };
        RegisterClassW(&wc);
        let glass = win(&class, WS_EX_TRANSPARENT, null_mut());
        let h = win(&class, WS_EX_LAYERED | WS_EX_ACCEPTFILES, glass);
        let preview = win(&class, 0, h);
        assert!(!h.is_null() && !glass.is_null());
        DragAcceptFiles(h, 1);
        let mut panel = Panel::init(win(&class, WS_EX_LAYERED, h));
        let mut apps = Vec::new();
        let mut pins = read("pins.txt");
        if !root().join("pins.txt").exists() {
            pins = fs::read_to_string(env::current_exe().unwrap().with_file_name("initial.txt"))
                .unwrap_or_default();
        }
        for line in pins.lines().take(16) {
            let v = line
                .trim_start_matches('\u{feff}')
                .split('|')
                .collect::<Vec<_>>();
            if v.len() == 4 {
                let resolved = package_icon(v[1], v[3]);
                apps.push(App::pinned(
                    apps.len(),
                    v[0],
                    v[1],
                    v[2],
                    resolved.as_deref().unwrap_or(v[3]),
                ));
            }
        }
        if apps.is_empty() && !root().join("pins.txt").exists() {
            apps.push(App::from_path(r"C:\Windows\explorer.exe"));
        }
        let n = apps.len();
        apps.push(App::pinned(
            16,
            "Papelera de reciclaje",
            "shell:RecycleBinFolder",
            "!bin",
            "bin",
        ));
        let opt = read("options.txt");
        let args: Vec<_> = opt.split_whitespace().collect();
        let flag = |i: usize, d: bool| args.get(i).and_then(|s| s.parse().ok()).unwrap_or(d);
        let mut p: POINT = zeroed();
        GetCursorPos(&mut p);
        let mut d = Dock {
            edge: EdgeReveal::default(),
            fullscreen: false,
            pins: vec![],
            pin_hot: None,
            flight: None,
            prepared: None,
            origins: Default::default(),
            status: panel.clock.clone(),
            part: 0,
            status_hover: [0.; 6],
            native: panel.native,
            h,
            glass,
            preview,
            gallery: Default::default(),
            motion: motion::Motion::new(),
            apps,
            n,
            scale: 1.,
            area: zeroed(),
            monitor: MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST),
            size: args
                .first()
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(60)
                .clamp(40, 72),
            light: flag(1, false),
            zoom: flag(2, true),
            auto: flag(3, false),
            follow: flag(4, true),
            previews: flag(5, true),
            show: flag(6, true),
            canvas: Surface::new(1, 1),
            left: 0,
            bottom: 0,
            bar: 0,
            hot: None,
            close_hover: false,

            over: Instant::now(),
            z: vec![],
            focus: null_mut(),
            grab: None,
            start: p,
            drag: false,
            dirty: true,
            away: Instant::now(),
            visible: false,
            quick: false,
            reveal_until: Instant::now(),
            launch_notice: None,
            zoom_at: Instant::now(),
            checking: Instant::now(),
            watching: false,
            ready: false,
            pending: false,
        };
        d.layout();
        if test {
            d.refresh();
            let report = d
                .apps
                .iter()
                .map(|a| {
                    format!(
                        "{} {} windows={} {}",
                        a.key,
                        usable(&a.raster.src),
                        a.wins.len(),
                        a.source
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            let _ = fs::write("icon-report.txt", report);
            if env::args().any(|x| x == "--check-gallery") {
                let mut results = String::new();
                d.visible = true;
                d.motion = motion::Motion::settled();
                for i in 0..d.apps.len() {
                    if d.apps[i].wins.len() < 2 {
                        continue;
                    }
                    d.choose(i, true);
                    assert!(d.gallery.explicit && d.gallery.matches(&d.apps));
                    let (visible, registered) = d.gallery.verify(d.preview, d.light);
                    results.push_str(&format!(
                        "{}: {} targets, {} thumbnails\n",
                        d.apps[i].key, visible, registered
                    ));
                    d.hide_preview();
                }
                fs::write("gallery-test.txt", results).unwrap();
                return;
            }
            if env::args().any(|x| x == "--tray-check") {
                let mut tray = tray::Tray::new(h);
                tray.check(&mut d);
                return;
            }
            d.status = status(live::Live::read());
            panel.clock = d.status.clone();
            if env::args().any(|x| x == "--check-control") {
                let mut report = String::new();
                panel.show(&d);
                let settle = |p: &mut Panel| {
                    for _ in 0..180 {
                        if !p.animating() {
                            break;
                        }
                        p.frame(&d);
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    assert!(!p.animating());
                };
                settle(&mut panel);
                let mut mix = mixer::Mixer::default();
                mix.refresh();
                panel.switch_page();
                panel.mixer = Some(mix);
                panel.draw(&d);
                settle(&mut panel);
                let bottom = panel.rect.bottom;
                let mut back: MSG = zeroed();
                back.pt = POINT {
                    x: panel.rect.left + (panel.rect.right - panel.rect.left) * 31 / 336,
                    y: panel.rect.top + (panel.rect.right - panel.rect.left) * 31 / 336,
                };
                for click in [WM_LBUTTONDOWN, WM_LBUTTONUP] {
                    back.message = click;
                    panel.mixer_input(&d, &back);
                }
                settle(&mut panel);
                assert!(panel.mixer.is_none() && panel.rect.bottom == bottom);
                for (x, y, id) in [
                    (38, 93, 2),
                    (38, 168, 3),
                    (38, 230, 9),
                    (320, 103, 4),
                    (48, 335, 5),
                    (195, 335, 6),
                    (125, 400, 7),
                    (275, 397, 10),
                    (222, 214, 11),
                    (325, 209, 12),
                    (280, 42, 0),
                    (330, 40, 1),
                ] {
                    let hit = panel.hit(POINT {
                        x: panel.rect.left + x * (panel.rect.right - panel.rect.left) / control::W,
                        y: panel.rect.top + y * (panel.rect.bottom - panel.rect.top) / control::H,
                    });
                    assert_eq!(id, hit);
                    report.push_str(&format!("control {id} OK\n"));
                }
                panel.close();
                settle(&mut panel);
                assert!(IsWindowVisible(panel.hw) == 0);
                fs::write("controls.txt", report).unwrap();
                return;
            }
            if env::args().any(|x| x == "--check-position") {
                unsafe extern "system" fn each(
                    m: HMONITOR,
                    _: HDC,
                    _: *mut RECT,
                    l: LPARAM,
                ) -> BOOL {
                    (*(l as *mut Vec<HMONITOR>)).push(m);
                    1
                }
                let mut monitors: Vec<HMONITOR> = vec![];
                EnumDisplayMonitors(null_mut(), null(), Some(each), &mut monitors as *mut _ as _);
                panel.motion = motion::Motion::settled();
                panel.open = true;
                let mut results = String::new();
                for monitor in monitors {
                    d.monitor = monitor;
                    d.layout();
                    let origin = d.left + d.canvas.width - d.step() / 3 - d.margin() - d.tail();
                    for (offset, part) in [(18, strip::TRAY), (53, 1), (87, 2), (131, 4), (188, 5)]
                    {
                        let pt = POINT {
                            x: origin + (offset as f32 * d.scale).round() as i32,
                            y: d.bottom - d.bar / 2,
                        };
                        assert_eq!(d.status_part(pt), part);
                        assert!(d.at(pt).is_none() && d.pin_at(pt).is_none());
                    }
                    results.push_str(&format!(
                        "scale {} tray network audio battery clock OK\n",
                        d.scale
                    ));
                    for percent in [0, 50, 100] {
                        panel.clock.live.sound = Some((percent, false));
                        panel.draw(&d);
                        let mut actual: RECT = zeroed();
                        GetWindowRect(panel.hw, &mut actual);
                        let expected = panel.rect;
                        let click = POINT {
                            x: (actual.left + actual.right) / 2,
                            y: actual.top + (actual.bottom - actual.top) * 335 / control::H,
                        };
                        let ok = actual.left == expected.left
                            && actual.top == expected.top
                            && actual.right == expected.right
                            && actual.bottom == expected.bottom
                            && actual.bottom < d.bottom - d.bar
                            && actual.left >= d.area.left
                            && actual.right <= d.area.right
                            && panel.hit(click) == 6;
                        results.push_str(&format!(
                            "scale {} volume {} panel {},{}..{},{} dock top {} OK={}\n",
                            d.scale,
                            percent,
                            actual.left,
                            actual.top,
                            actual.right,
                            actual.bottom,
                            d.bottom - d.bar,
                            ok
                        ));
                    }
                    ShowWindow(panel.hw, SW_HIDE);
                }
                fs::write("placement.txt", results).unwrap();
                return;
            }
            let i = d.apps.iter().position(|a| !a.wins.is_empty()).unwrap_or(0);
            d.hot = Some(i);
            d.z[i] = 1.;
            p.x = d.left + d.center(i);
            d.paint(p);
            let c = &d.canvas;
            c.snapshot("dock.ppm");
            d.light = !d.light;
            d.paint(p);
            d.canvas.snapshot("alternate.ppm");
            d.hot = None;
            d.z.fill(0.);
            d.paint(POINT {
                x: -10000,
                y: -10000,
            });
            d.canvas.strip_snapshot(
                if d.light {
                    "bar-light.pam"
                } else {
                    "bar-dark.pam"
                },
                d.bar,
            );
            d.light = !d.light;
            d.paint(POINT {
                x: -10000,
                y: -10000,
            });
            d.canvas.strip_snapshot(
                if d.light {
                    "bar-light.pam"
                } else {
                    "bar-dark.pam"
                },
                d.bar,
            );
            panel.draw(&d);
            d.light = !d.light;
            panel.draw(&d);
            d.light = !d.light;
            let mut mix = mixer::Mixer::default();
            mix.refresh();
            panel.mixer = Some(mix);
            panel.draw(&d);
            d.light = !d.light;
            panel.draw(&d);
            d.light = !d.light;
            p.x = d.left + d.canvas.width - d.step();
            p.y = d.bottom - d.bar / 2;
            d.menu(p);
            d.light = !d.light;
            d.menu(p);
            fs::write("live.txt", format!("{:?}", d.status.live)).unwrap();
            return;
        }
        // Draw saved pins before scanning desktop windows or starting the guard.
        d.visible = true;
        d.motion = motion::Motion::settled();
        d.paint(p);
        ShowWindow(h, SW_SHOWNOACTIVATE);
        session::record(root(), started, "dock visible");
        d.reveal_until = Instant::now() + std::time::Duration::from_secs(4);
        if !root().join("pins.txt").exists() {
            d.store();
        }
        SetTimer(h, 1, 100, None);
        if std::process::Command::new(env::current_exe().unwrap())
            .arg(format!("--guard={}", std::process::id()))
            .spawn()
            .is_ok()
        {
            taskbars(!d.native);
        } else {
            d.native = true;
            panel.native = true;
            d.layout();
        }
        d.refresh();
        d.tick(p);
        let mut next_update = Instant::now() + std::time::Duration::from_secs(30);
        let mut island = island::Island::new(&class, h);
        let mut clock = clock::Clock::new(h);
        let mut tray = tray::Tray::new(h);
        let watch = events::Watch::start(h);
        d.watching = watch.available();
        // Logon tasks can precede Explorer. Start the reveal interval again
        // when its actual taskbar arrives, even if the first interval elapsed.
        let tray_class = w("Shell_TrayWnd");
        let mut waiting_for_shell =
            session::automatic() && FindWindowW(tray_class.as_ptr(), null()).is_null();
        let mut wheel = 0;
        let mut pin_press = None;
        let mut closing: Option<(HWND, u32)> = None;
        let mut msg: MSG = zeroed();
        loop {
            if island.animating()
                || d.quick
                || d.flight.is_some()
                || panel.animating()
                || tray.animating()
                || tray.tracking()
            {
                clock.request();
            }
            if GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 {
                break;
            }
            GetCursorPos(&mut p);
            // RustFrame clients can request the funnel before the OS hides their HWND.
            if msg.message == WM_APP + 92 || msg.message == WM_APP + 93 {
                let target = msg.lParam as HWND;
                let mut pid = 0;
                GetWindowThreadProcessId(target, &mut pid);
                if target == GetForegroundWindow() && pid != 0 && pid as usize == msg.wParam
                    && IsIconic(target) == 0 && d.flight.is_none()
                {
                    if let Some(i) = d.apps.iter().position(|a| a.wins.contains(&target)) {
                        if msg.message == WM_APP + 93 {
                            d.prepare_caption(target, p, true);
                        } else {
                            d.travel(target, i, true, false);
                        }
                    }
                }
                continue;
            }
            if msg.hwnd == island.hwnd && island.pointer(&d, &msg) {
                continue;
            }
            if msg.hwnd == island.hwnd && msg.message == WM_APP + 35 {
                PostMessageW(h, WM_APP + 35, 0, 0);
                continue;
            }
            if msg.hwnd == h {
                if msg.message == WM_LBUTTONDOWN && !tray.tracking() {
                    if let Some(i) = d.pin_cross(msg.pt) {
                        let item = &d.pins[i];
                        pin_press = Some((item.id, item.hwnd_handle(), item.owner_pid));
                        SetCapture(h);
                        continue;
                    }
                }
                if msg.message == WM_CAPTURECHANGED {
                    pin_press = None;
                }
                if msg.message == WM_LBUTTONUP {
                    if let Some(key) = pin_press.take() {
                        let held = GetCapture() == h;
                        ReleaseCapture();
                        if held {
                            if let Some(i) = d.pin_cross(msg.pt) {
                                let item = &d.pins[i];
                                if key == (item.id, item.hwnd_handle(), item.owner_pid) {
                                    tray.close_pin(&d, i);
                                    d.pending = true;
                                    SetTimer(h, 9, 20, None);
                                }
                            }
                        }
                        continue;
                    }
                }
            }
            if (msg.hwnd == tray.h || (msg.hwnd == h && tray.route(&d, &msg)))
                && matches!(
                    msg.message,
                    WM_MOUSEMOVE
                        | WM_MOUSEWHEEL
                        | WM_LBUTTONDOWN
                        | WM_LBUTTONUP
                        | WM_RBUTTONDOWN
                        | WM_RBUTTONUP
                        | WM_MBUTTONDOWN
                        | WM_MBUTTONUP
                )
            {
                tray.input(&mut d, &msg);
                continue;
            }
            if msg.message == clock::FRAME && msg.hwnd == h {
                clock.received();
                if d.flight.is_some() {
                    clock.request();
                    d.advance_flight();
                }
                if island.animating() {
                    island.frame(&d);
                }
                if tray.animating() {
                    tray.frame(&d);
                }
                if tray.tracking() {
                    tray.tick(&mut d, p);
                }
                if island.animating()
                    || d.quick
                    || d.flight.is_some()
                    || panel.animating()
                    || tray.animating()
                    || tray.tracking()
                {
                    clock.request();
                }
                if panel.animating() || (!panel.open && IsWindowVisible(panel.hw) != 0) {
                    panel.frame(&d);
                }
                if d.quick || (d.pending && d.flight.is_none()) {
                    d.tick(p);
                }
                continue;
            }
            if msg.message == WM_APP + 22 {
                let until = Instant::now() + std::time::Duration::from_secs(3);
                d.launch_notice = Some(until);
                d.reveal_until = d.reveal_until.max(until);
                d.dirty = true;
                d.tick(p);
                continue;
            }
            if msg.message == WM_APP + 35 {
                d.reveal_until = Instant::now() + std::time::Duration::from_secs(4);
                d.tick(p);
                continue;
            }
            if msg.hwnd == h && (msg.message == events::CHANGED || watch.shell_message(&msg)) {
                let target = msg.lParam as HWND;
                let known = d.apps.iter().any(|a| a.wins.contains(&target));
                if msg.message == events::CHANGED {
                    match msg.wParam as u32 {
                        EVENT_SYSTEM_CAPTURESTART => {
                            if known { d.prepare_caption(target, p, false); }
                            continue;
                        }
                        EVENT_OBJECT_HIDE | EVENT_OBJECT_DESTROY => {
                            d.caption_transition(target, true);
                            if !known { continue; }
                        }
                        EVENT_SYSTEM_MINIMIZESTART if known => {
                            if d.caption_transition(target, false) { continue; }
                            if let Some(i) = d.apps.iter().position(|a| a.wins.contains(&target)) {
                                d.travel(target, i, true, true);
                            }
                        }
                        EVENT_OBJECT_CLOAKED
                            if !known =>
                        {
                            continue
                        }
                        EVENT_OBJECT_NAMECHANGE if known || IsWindowVisible(target) == 0 => {
                            continue
                        }
                        _ => {}
                    }
                }
                d.pending = true;
                if d.grab.is_none() {
                    if d.checking.elapsed().as_millis() >= 16 {
                        d.tick(p);
                    } else {
                        SetTimer(h, 9, 16, None);
                    }
                }
                continue;
            }
            if msg.hwnd == d.preview
                && (matches!(
                    msg.message,
                    WM_MOUSEMOVE | WM_LBUTTONUP | WM_LBUTTONDOWN | WM_MOUSEWHEEL
                ) || msg.message == WM_APP + 2)
            {
                d.away = Instant::now();
                if let Some(t) = d.gallery.input(
                    d.preview,
                    msg.message,
                    msg.pt,
                    (msg.wParam >> 16) as i16 as i32,
                    d.light,
                ) {
                    d.hide_preview();
                    d.hot = None;
                    d.dirty = true;
                    d.over = Instant::now();
                    let mut pid = 0;
                    GetWindowThreadProcessId(t.hwnd, &mut pid);
                    if pid != 0 && pid == t.pid {
                        if t.close {
                            d.close_with_fade(t.hwnd, t.pid);
                        } else {
                            if let Some(i) = d.apps.iter().position(|a| a.wins.contains(&t.hwnd)) {
                                d.travel(t.hwnd, i, false, false);
                            }
                        }
                        d.pending = true;
                        SetTimer(h, 9, 20, None);
                    }
                }
                continue;
            }
            if msg.hwnd == panel.hw
                && panel.open
                && panel.mixer.is_some()
                && matches!(
                    msg.message,
                    WM_MOUSEMOVE
                        | WM_MOUSEWHEEL
                        | WM_LBUTTONDOWN
                        | WM_LBUTTONUP
                        | WM_RBUTTONUP
                        | WM_CAPTURECHANGED
                )
            {
                if panel.transition.is_some() && msg.message == WM_MOUSEMOVE {
                    continue;
                }
                if msg.message == WM_LBUTTONDOWN {
                    panel.transition = None;
                }
                panel.mixer_input(&d, &msg);
                continue;
            }
            if msg.message == WM_MOUSEWHEEL || msg.message == WM_APP + 2 {
                let pt = POINT {
                    x: msg.lParam as i16 as i32,
                    y: (msg.lParam >> 16) as i16 as i32,
                };
                if (msg.hwnd == h && d.status_part(pt) == 2)
                    || (msg.hwnd == panel.hw && panel.open && matches!(panel.hit(pt), 5 | 6))
                {
                    let n = live::steps(&mut wheel, (msg.wParam >> 16) as i16 as i32);
                    if n != 0 {
                        let _ = live::adjust(n);
                        panel.sound_changed = Instant::now();
                        panel.clock.live.sound = live::read_audio().ok();
                        d.status.live = panel.clock.live.clone();
                        d.dirty = true;
                        if panel.open {
                            panel.draw(&d);
                        }
                        panel.last = Instant::now() - std::time::Duration::from_secs(1);
                        panel.update(&mut d, p);
                        d.tick(p);
                    }
                } else {
                    wheel = 0;
                }
                continue;
            }
            if msg.hwnd == panel.hw {
                match msg.message {
                    WM_MOUSEMOVE => {
                        panel.slide(&mut d, msg.pt);
                        panel.update(&mut d, p);
                        continue;
                    }
                    WM_LBUTTONDOWN => {
                        panel.transition = None;
                        panel.pressed = panel.hit(msg.pt);
                        SetCapture(panel.hw);
                        if panel.pressed != 6 {
                            panel.draw(&d);
                        }
                        panel.slide(&mut d, msg.pt);
                        continue;
                    }
                    WM_LBUTTONUP => {
                        panel.slide(&mut d, msg.pt);
                        let sliding = panel.pressed == 6;
                        ReleaseCapture();
                        if sliding {
                            panel.pressed = -1;
                            panel.draw(&d);
                            continue;
                        }
                        let hit = panel.hit(p);
                        if hit >= 0 && hit == panel.pressed {
                            if hit == 7 {
                                let mut m = mixer::Mixer::default();
                                m.refresh();
                                panel.switch_page();
                                panel.mixer = Some(m);
                                panel.draw(&d);
                            } else if hit == 10 {
                                panel.close();
                                tray.toggle(&mut d);
                            } else {
                                panel.action(hit);
                            }
                        }
                        panel.pressed = -1;
                        if panel.open && panel.mixer.is_none() {
                            panel.draw(&d);
                        }
                        panel.last = Instant::now() - std::time::Duration::from_secs(1);
                        continue;
                    }
                    WM_CAPTURECHANGED if panel.pressed == 6 => {
                        panel.pressed = -1;
                        if panel.open {
                            panel.draw(&d);
                        }
                        continue;
                    }
                    WM_RBUTTONUP if panel.hit(msg.pt) == 6 => {
                        panel.action(6);
                        continue;
                    }
                    _ => {}
                }
            }
            if msg.hwnd == h {
                match msg.message {
                    WM_TIMER => {
                        if msg.wParam == 1 {
                            if d.prepared.as_ref().is_some_and(|item| item.expired()) { d.prepared=None; }
                            island.tick(&d, p, d.fullscreen);
                        }
                        updates::poll(&mut next_update);
                        tray.tick(&mut d, p);
                        if waiting_for_shell && !FindWindowW(tray_class.as_ptr(), null()).is_null()
                        {
                            waiting_for_shell = false;
                            d.layout();
                            d.pending = true;
                            d.reveal_until = Instant::now() + std::time::Duration::from_secs(4);
                            if !d.native && panel.tray.is_none() {
                                taskbars(true);
                            }
                        }
                        if let Ok((sampled, mut live)) = rx.try_recv() {
                            if sampled < panel.sound_changed || panel.pressed == 6 {
                                live.sound = panel.clock.live.sound;
                            }
                            if live != panel.clock.live {
                                panel.clock.live = live.clone();
                                d.status.live = live;
                                d.dirty = true;
                                if panel.open {
                                    panel.draw(&d);
                                }
                            }
                        }
                        if msg.wParam == 9 {
                            KillTimer(h, 9);
                            if !d.pending {
                                continue;
                            }
                        }
                        panel.update(&mut d, p);
                        if !d.quick {
                            d.tick(p);
                        }
                    }
                    WM_MOUSEMOVE => {
                        if d.grab.is_some()
                            && ((p.x - d.start.x).abs() > 6 || (p.y - d.start.y).abs() > 6)
                        {
                            d.drag = true;
                            d.hide_preview();
                        }
                        if !d.quick {
                            d.tick(p);
                        }
                    }
                    WM_LBUTTONDOWN => {
                        d.hide_preview();
                        d.over = Instant::now();
                        closing = None;
                        if let Some(target) = d.close_target(msg.pt) {
                            let mut pid = 0;
                            GetWindowThreadProcessId(target, &mut pid);
                            if pid != 0 {
                                closing = Some((target, pid));
                                SetCapture(h);
                            }
                            continue;
                        }
                        if d.status_hit(p) {
                            d.hide_preview();
                            if d.status_part(p) == strip::TRAY {
                                panel.close();
                                tray.toggle(&mut d);
                            } else if panel.open {
                                panel.close();
                            } else {
                                tray.close();
                                panel.show(&d);
                            }
                            continue;
                        }
                        panel.close();
                        d.start = p;
                        d.grab = d.at(p);
                        SetCapture(h);
                    }
                    WM_LBUTTONUP => {
                        if let Some((target, pid)) = closing.take() {
                            let confirmed =
                                GetCapture() == h && d.close_target(msg.pt) == Some(target);
                            ReleaseCapture();
                            if confirmed {
                                d.hide_preview();
                                d.close_with_fade(target, pid);
                                d.hot = None;
                                d.dirty = true;
                                d.pending = true;
                                SetTimer(h, 9, 20, None);
                            }
                            continue;
                        }
                        ReleaseCapture();
                        if let Some(i) = d.grab.take() {
                            if d.drag {
                                if let Some(j) = d.at(p) {
                                    if i < d.n && j < d.n {
                                        let a = d.apps.remove(i);
                                        d.apps.insert(j, a);
                                        d.store();
                                    }
                                }
                            } else if d.at(p) == Some(i) {
                                d.activate(i);
                            }
                        }
                        d.drag = false;
                        d.dirty = true;
                    }
                    WM_RBUTTONUP => {
                        panel.close();
                        d.menu(msg.pt);
                        panel.native = d.native;
                    }
                    WM_MBUTTONUP => {
                        if let Some(i) = d.at(p) {
                            d.launch(i);
                        }
                    }

                    m if m == WM_APP + 1 => {
                        if msg.wParam == WM_DROPFILES as usize {
                            d.files(msg.lParam as HDROP);
                        } else {
                            d.layout();
                        }
                    }
                    _ => {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            } else {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        d.flight.take();
        drop(watch);
        drop(tray);
        if !d.native {
            taskbars(false);
        }
        d.hide_preview();
        DestroyWindow(glass);
        CoUninitialize();
    }
}
