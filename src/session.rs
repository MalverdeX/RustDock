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

use windows::core::{Result as WinResult, BSTR, VARIANT};
use windows::Win32::System::{
    Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
    TaskScheduler::*,
};

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
fn account() -> String {
    format!(
        r"{}\{}",
        env::var("USERDOMAIN").unwrap_or_default(),
        env::var("USERNAME").unwrap_or_default()
    )
}
fn name() -> BSTR {
    BSTR::from(format!(
        "RustDock - Inicio {}",
        env::var("USERNAME").unwrap_or_default()
    ))
}
fn image() -> PathBuf {
    let installed = root().join("RustDock.exe");
    if installed.is_file() {
        installed
    } else {
        env::current_exe().unwrap_or(installed)
    }
}
unsafe fn folder() -> WinResult<ITaskFolder> {
    let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
    let v = VARIANT::default();
    service.Connect(&v, &v, &v, &v)?;
    service.GetFolder(&BSTR::from("\\"))
}
fn task_xml() -> String {
    let user = escape(&account());
    let path = image();
    let exe = escape(&path.to_string_lossy());
    let dir = escape(&path.parent().unwrap().to_string_lossy());
    format!(
        r#"<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
<RegistrationInfo><Description>RustDock al iniciar sesión, sin demora.</Description></RegistrationInfo>
<Triggers><LogonTrigger><UserId>{user}</UserId></LogonTrigger></Triggers>
<Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
<Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><StartWhenAvailable>true</StartWhenAvailable><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><RestartOnFailure><Interval>PT1M</Interval><Count>3</Count></RestartOnFailure></Settings>
<Actions Context="Author"><Exec><Command>{exe}</Command><Arguments>--startup</Arguments><WorkingDirectory>{dir}</WorkingDirectory></Exec></Actions></Task>"#
    )
}
fn matches_start(xml: &str) -> bool {
    let path = image();
    path.is_file()
        && xml.contains("<LogonTrigger")
        && !xml.contains("<Enabled>false</Enabled>")
        && (!xml.contains("<Delay>") || xml.contains("<Delay>PT0S</Delay>"))
        && xml.contains(&format!(
            "<Command>{}</Command>",
            escape(&path.to_string_lossy())
        ))
        && xml.contains("<Arguments>--startup</Arguments>")
}
unsafe fn active(task: &IRegisteredTask) -> WinResult<bool> {
    Ok(task.Enabled()?.as_bool() && matches_start(&task.Xml()?.to_string()))
}
pub unsafe fn enabled() -> bool {
    folder()
        .and_then(|f| f.GetTask(&name()))
        .and_then(|t| active(&t))
        .unwrap_or(false)
}
unsafe fn register(f: &ITaskFolder, id: &BSTR) -> WinResult<()> {
    let v = VARIANT::default();
    let task = f.RegisterTask(
        id,
        &BSTR::from(task_xml()),
        TASK_CREATE_OR_UPDATE.0,
        &VARIANT::from(BSTR::from(account())),
        &v,
        TASK_LOGON_INTERACTIVE_TOKEN,
        &v,
    )?;
    if !active(&task)? {
        return Err(windows::Win32::Foundation::E_FAIL.into());
    }
    Ok(())
}
pub unsafe fn toggle() -> WinResult<()> {
    let f = folder()?;
    let id = name();
    let on = match f.GetTask(&id) {
        Ok(t) => active(&t)?,
        Err(e) if e.code().0 as u32 == 0x80070002 => false,
        Err(e) => return Err(e),
    };
    if on {
        f.DeleteTask(&id, 0)?;
    } else {
        register(&f, &id)?;
    }
    let old = startup();
    if old.exists() {
        fs::remove_file(old)
            .map_err(|_| windows::core::Error::from(windows::Win32::Foundation::E_ACCESSDENIED))?;
    }
    Ok(())
}
#[test]
fn startup_status_checks_action_trigger_and_delay() {
    let xml = task_xml();
    assert!(matches_start(&xml));
    assert!(!matches_start(&xml.replace("--startup", "--exit")));
    assert!(!matches_start(
        &xml.replace("<LogonTrigger>", "<LogonTrigger><Delay>PT5S</Delay>")
    ));
    assert!(!matches_start(&xml.replace(
        "<LogonTrigger>",
        "<LogonTrigger><Enabled>false</Enabled>"
    )));
}

#[test]
#[ignore = "Creates and removes a temporary per-user task in Task Scheduler"]
fn verify_startup_registration() {
    unsafe {
        let init = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        let f = folder().unwrap();
        let id = BSTR::from(format!("RustDock-Test-{}", std::process::id()));
        assert!(f.GetTask(&id).is_err());
        let result = register(&f, &id);
        let checked = f.GetTask(&id).and_then(|t| active(&t));
        if f.GetTask(&id).is_ok() {
            f.DeleteTask(&id, 0).unwrap();
        }
        result.unwrap();
        assert!(checked.unwrap());
        assert_eq!(f.GetTask(&id).err().unwrap().code().0 as u32, 0x80070002);
        assert!(enabled());
        drop(f);
        if init >= 0 {
            CoUninitialize();
        }
    }
}
