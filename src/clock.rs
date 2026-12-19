use super::*;
use std::time::Duration;

// A single outstanding pulse. Sleep indefinitely between animations without
// changing the system timer resolution or blocking the window message pump.
pub const FRAME: u32 = WM_APP + 34;
type Wait = unsafe extern "system" fn(u32, *const HANDLE, u32) -> u32;

pub struct Clock {
    worker: std::thread::Thread,
    requested: Option<Instant>,
}
impl Clock {
    pub fn new(hwnd: HWND) -> Self {
        let window = hwnd as usize;
        let worker = std::thread::spawn(move || unsafe {
            let dll = LoadLibraryExW(
                w("dcomp.dll").as_ptr(),
                null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            let wait = if dll.is_null() {
                None
            } else {
                GetProcAddress(dll, c"DCompositionWaitForCompositorClock".as_ptr().cast())
                    .map(|p| std::mem::transmute::<_, Wait>(p))
            };
            loop {
                std::thread::park();
                let start = Instant::now();
                if wait.is_none_or(|v| v(0, null(), 50) == WAIT_FAILED) {
                    DwmFlush();
                }
                if start.elapsed() < Duration::from_micros(250) {
                    // A disabled/suspended compositor must never produce a busy loop.
                    std::thread::sleep(Duration::from_millis(2));
                }
                if PostMessageW(window as HWND, FRAME, 0, 0) == 0 {
                    break;
                }
            }
        })
        .thread()
        .clone();
        Self {
            worker,
            requested: None,
        }
    }
    pub fn request(&mut self) {
        // Recover a pulse consumed by a nested shell/menu message loop.
        if self
            .requested
            .is_none_or(|t| t.elapsed() > Duration::from_millis(100))
        {
            self.requested = Some(Instant::now());
            self.worker.unpark();
        }
    }
    pub fn received(&mut self) {
        self.requested = None;
    }
}
