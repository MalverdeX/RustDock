use std::{
    env, fs,
    process::Command,
    time::{Duration, Instant},
};
fn dir() -> Option<std::path::PathBuf> {
    env::current_exe().ok()?.parent().map(|p| p.to_owned())
}

pub fn launch(auto: bool) -> bool {
    let Some(folder) = dir() else { return false };
    let mut cmd = Command::new(folder.join("Actualizador.exe"));
    if auto {
        cmd.arg("--auto");
    }
    cmd.current_dir(folder).spawn().is_ok()
}

// No resident updater or extra thread. The app timer only checks a deadline.
pub fn poll(deadline: &mut Instant) {
    if Instant::now() < *deadline {
        return;
    }
    *deadline = Instant::now() + Duration::from_secs(3600);
    let Some(folder) = dir() else { return };
    let fresh = fs::metadata(folder.join("update-version.txt"))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|m| m.elapsed().ok())
        .is_some_and(|age| age < Duration::from_secs(43200));
    if !fresh {
        launch(true);
    }
}
