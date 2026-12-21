use super::*;
use std::cell::Cell;
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
pub const CHANGED: u32 = WM_APP + 15;
thread_local! {static DEST:Cell<HWND>=const{Cell::new(null_mut())};}
// The out-of-context callback runs on the installing message loop. Never enumerate windows inline.
unsafe extern "system" fn notify(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    obj: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if hwnd.is_null() || obj != 0 || child != 0 {
        return;
    }
    if event != EVENT_OBJECT_DESTROY
        && (GetAncestor(hwnd, GA_ROOT) != hwnd
            || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0)
    {
        return;
    }
    DEST.with(|dst| {
        let h = dst.get();
        if !h.is_null() {
            PostMessageW(h, CHANGED, event as usize, hwnd as isize);
        }
    });
}
pub struct Watch {
    hooks: Vec<HWINEVENTHOOK>,
    window: HWND,
    shell: u32,
}
impl Watch {
    pub unsafe fn start(window: HWND) -> Self {
        DEST.with(|d| d.set(window));
        let mut hooks = vec![];
        for (lo, hi) in [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_CAPTURESTART, EVENT_SYSTEM_CAPTURESTART),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
            (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
        ] {
            let f = SetWinEventHook(
                lo,
                hi,
                null_mut(),
                Some(notify),
                0,
                0,
                WINEVENT_OUTOFCONTEXT
                    | if cfg!(test) {
                        0
                    } else {
                        WINEVENT_SKIPOWNPROCESS
                    },
            );
            if !f.is_null() {
                hooks.push(f);
            }
        }
        let shell = if RegisterShellHookWindow(window) != 0 {
            RegisterWindowMessageW(w("SHELLHOOK").as_ptr())
        } else {
            0
        };
        Self {
            hooks,
            window,
            shell,
        }
    }
    pub fn available(&self) -> bool {
        self.hooks.len() == 6
    }
    pub fn shell_message(&self, msg: &MSG) -> bool {
        self.shell != 0
            && msg.message == self.shell
            && matches!(msg.wParam, 1 | 2 | 4 | 0x8004 | 13 | 14)
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            DEST.with(|d| d.set(null_mut()));
            DeregisterShellHookWindow(self.window);
            for f in self.hooks.drain(..) {
                UnhookWinEvent(f);
            }
        }
    }
}
#[cfg(test)]
#[test]
fn receives_real_window_events() {
    unsafe {
        let name = w("STATIC");
        let create = || {
            CreateWindowExW(
                0,
                name.as_ptr(),
                w("RustDock event test").as_ptr(),
                WS_POPUP,
                -4000,
                -4000,
                120,
                80,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            )
        };
        let receiver = create();
        let watch = Watch::start(receiver);
        assert!(watch.available());
        let target = create();
        for event in [EVENT_OBJECT_SHOW, EVENT_OBJECT_HIDE, EVENT_OBJECT_DESTROY] {
            let start = Instant::now();
            match event {
                EVENT_OBJECT_SHOW => {
                    ShowWindow(target, SW_SHOWNOACTIVATE);
                }
                EVENT_OBJECT_HIDE => {
                    ShowWindow(target, SW_HIDE);
                }
                _ => {
                    DestroyWindow(target);
                }
            }
            let mut msg: MSG = zeroed();
            loop {
                if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    if msg.message == CHANGED
                        && msg.wParam as u32 == event
                        && msg.lParam == target as isize
                    {
                        break;
                    }
                    DispatchMessageW(&msg);
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                assert!(
                    start.elapsed().as_secs_f32() < 1.0,
                    "missing event {}",
                    event
                );
            }
            eprintln!("Event {} delivered in {:?}", event, start.elapsed());
        }
        drop(watch);
        DestroyWindow(receiver);
    }
}
