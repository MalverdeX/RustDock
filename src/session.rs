use super::*;
use windows_sys::Win32::System::{Registry::*, Threading::CreateMutexW};

pub fn automatic() -> bool {
    env::args().any(|a| matches!(a.as_str(), "--startup" | "--early"))
}

pub unsafe fn enter(name: &str) -> bool {
    if env::args().any(|a| a == "--early") {
        let link = format!("{name}.lnk");
        let Some(appdata) = env::var_os("APPDATA") else {
            return false;
        };
        if !PathBuf::from(appdata)
            .join(r"Microsoft\Windows\Start Menu\Programs\Startup")
            .join(&link)
            .is_file()
        {
            return false;
        }
        for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            let mut flag = [0u8; 32];
            let mut size = flag.len() as u32;
            if RegGetValueW(hive,w(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder").as_ptr(),w(&link).as_ptr(),RRF_RT_REG_BINARY,null_mut(),flag.as_mut_ptr().cast(),&mut size)==0 && size>0 && flag[0]&1!=0 {return false;}
        }
    }
    // Process lifetime, local to this interactive session. No ownership/wait needed.
    let handle = CreateMutexW(null(), 0, w(&format!(r"Local\{name}.Session.1")).as_ptr());
    !handle.is_null() && GetLastError() != ERROR_ALREADY_EXISTS
}
pub fn record(dir: PathBuf, started: Instant, state: &str) {
    let origin = if env::args().any(|a| a == "--early") {
        "tarea"
    } else if automatic() {
        "inicio"
    } else {
        "manual"
    };
    let mut time: SYSTEMTIME = unsafe { zeroed() };
    unsafe {
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut time);
    }
    let _ = fs::write(
        dir.join("startup.log"),
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} | {origin} | {state} | {} ms\n",
            time.wYear,
            time.wMonth,
            time.wDay,
            time.wHour,
            time.wMinute,
            time.wSecond,
            time.wMilliseconds,
            started.elapsed().as_millis()
        ),
    );
}
