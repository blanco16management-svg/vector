//! Installing and removing. The installer is this same program under the name Vector-Setup.exe, so there's only one thing to build and sign.
use super::{activity, autostart, host, procs, wide};
use crate::settings::{self, Settings};
use crate::system::{optimize, reg::{self, Value}, shell};
use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};
use windows::Win32::Storage::FileSystem::{MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW};
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{Interface, PCWSTR};

const KEY: &str = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Vector";

/// This copy was downloaded as the installer.
pub fn is_setup() -> bool { std::env::current_exe().ok().and_then(|e| e.file_stem().map(|s| s.to_string_lossy().to_lowercase().contains("setup"))).unwrap_or(false) }
pub fn installed_version() -> Option<String> { reg::text(KEY, "DisplayVersion").filter(|_| autostart::installed_exe().exists()) }

fn start_menu() -> PathBuf { std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| r"C:\ProgramData".into()).join(r"Microsoft\Windows\Start Menu\Programs\Vector.lnk") }
fn desktop() -> PathBuf { std::env::var_os("PUBLIC").map(PathBuf::from).unwrap_or_else(|| r"C:\Users\Public".into()).join(r"Desktop\Vector.lnk") }

fn shortcut(at: &Path, target: &Path) -> Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(PCWSTR(wide(&target.to_string_lossy()).as_ptr()))?;
        link.SetDescription(PCWSTR(wide("Keeps your PC smooth").as_ptr()))?;
        if let Some(d) = target.parent() { link.SetWorkingDirectory(PCWSTR(wide(&d.to_string_lossy()).as_ptr()))?; }
        link.cast::<IPersistFile>()?.Save(PCWSTR(wide(&at.to_string_lossy()).as_ptr()), true)?;
    }
    Ok(())
}

/// Ends every other Vector process: the engine, open windows, and the older version of the app.
fn close_others() {
    host::stop();
    let me = std::process::id();
    let others = || procs::Snapshotter::default().take().into_iter().filter(|p| p.pid != me && p.name.eq_ignore_ascii_case("Vector.exe")).map(|p| p.pid).collect::<Vec<_>>();
    for _ in 0..30 { if others().is_empty() { return; } std::thread::sleep(std::time::Duration::from_millis(100)); }
    for p in others() { procs::kill(p); }
    std::thread::sleep(std::time::Duration::from_millis(200));
}

/// `progress` gets how far it is (0 to 1) and what happens now.
pub fn install(desktop_icon: bool, progress: &mut dyn FnMut(f32, &str)) -> Result<()> {
    let (me, exe) = (std::env::current_exe()?, autostart::installed_exe());
    ensure!(me != exe, "This copy is already installed");
    progress(0.05, "Closing the running Vector");
    close_others();
    progress(0.4, "Copying Vector");
    std::fs::create_dir_all(autostart::home()).context("Couldn't make the Vector folder")?;
    if exe.exists() && std::fs::remove_file(&exe).is_err() {
        let old = exe.with_extension("old");
        let _ = std::fs::remove_file(&old);
        std::fs::rename(&exe, &old).context("The old version is still in use")?;
    }
    std::fs::copy(&me, &exe).context("Couldn't copy Vector")?;
    progress(0.7, "Adding it to the Start menu");
    shortcut(&start_menu(), &exe)?;
    if desktop_icon { let _ = shortcut(&desktop(), &exe); }
    let e = exe.to_string_lossy();
    let size = std::fs::metadata(&exe).map(|m| m.len() / 1024).unwrap_or(0) as u32;
    for (name, value) in [("DisplayName", "Vector".to_string()), ("DisplayVersion", crate::VERSION.into()), ("Publisher", "blanco16".into()), ("DisplayIcon", e.to_string()), ("InstallLocation", autostart::home().to_string_lossy().into()),
        ("UninstallString", format!("\"{e}\" --uninstall")), ("QuietUninstallString", format!("\"{e}\" --uninstall /S")), ("URLInfoAbout", format!("https://github.com/{}", crate::REPO))] { reg::set(KEY, name, &Value::Str(value))?; }
    for (name, value) in [("EstimatedSize", size), ("NoModify", 1), ("NoRepair", 1)] { reg::set(KEY, name, &Value::Dword(value))?; }
    progress(0.85, "Finishing up");
    // The task from an older version points somewhere else, or starts the old app.
    if Settings::load().autostart { let _ = autostart::set(true); }
    activity::log(activity::Kind::Update, format!("Vector {} installed", crate::VERSION), "");
    progress(1.0, "Done");
    Ok(())
}

/// Removes Vector. With `undo`, Windows is first put back to how it was. Returns what couldn't be undone.
pub fn uninstall(undo: bool, progress: &mut dyn FnMut(optimize::Step)) -> Result<Vec<String>> {
    close_others();
    let failed: Vec<String> = if undo { optimize::undo_all(progress).errors.into_iter().map(|e| e.0).collect() } else { vec![] };
    let _ = autostart::set(false);
    for f in [start_menu(), desktop()] { let _ = std::fs::remove_file(f); }
    let _ = shell::run("reg.exe", &["delete", r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Vector", "/f", "/reg:64"], std::time::Duration::from_secs(10));
    // Undo data is kept for as long as something still needs it.
    if undo && failed.is_empty() { let _ = std::fs::remove_dir_all(settings::data_dir()); }
    let home = autostart::home();
    if let Ok(me) = std::env::current_exe() && me.starts_with(&home) {
        // A running program can't delete itself, but it can be moved out of the way. Windows removes it at the next restart.
        let away = std::env::temp_dir().join(format!("vector-{}.tmp", std::process::id()));
        if std::fs::rename(&me, &away).is_ok() { unsafe { let _ = MoveFileExW(PCWSTR(wide(&away.to_string_lossy()).as_ptr()), PCWSTR::null(), MOVEFILE_DELAY_UNTIL_REBOOT); } }
    }
    let _ = std::fs::remove_dir_all(&home);
    Ok(failed)
}

/// Leftovers from an update. Called when the window starts.
pub fn tidy() {
    let _ = std::fs::remove_dir_all(autostart::home().join("update"));
    let _ = std::fs::remove_file(autostart::installed_exe().with_extension("old"));
}
