//! Starts the engine at sign-in through Task Scheduler, the only way to start with administrator rights without a prompt.
//! The task must never point at a file that normal programs can replace, so a portable copy is placed in Program Files first.
use crate::system::shell;
use std::path::{Path, PathBuf};

const TASK: &str = "Vector";
const T: std::time::Duration = std::time::Duration::from_secs(15);

fn program_files() -> PathBuf { std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| r"C:\Program Files".into()) }
pub fn home() -> PathBuf { program_files().join("Vector") }
pub fn installed_exe() -> PathBuf { home().join("Vector.exe") }
/// True when this is the installed copy, not a portable one.
pub fn is_installed() -> bool { std::env::current_exe().is_ok_and(|e| e == installed_exe()) }

pub fn is_on() -> bool {
    shell::run("schtasks.exe", &["/Query", "/TN", TASK, "/XML"], T).is_ok_and(|x| x.contains("--engine"))
}

pub fn set(on: bool) -> anyhow::Result<()> {
    if !on { let _ = shell::run("schtasks.exe", &["/Delete", "/TN", TASK, "/F"], T); return Ok(()); }
    let me = std::env::current_exe()?;
    let target = installed_exe();
    if me != target {
        std::fs::create_dir_all(home())?;
        // The engine may be running from there: a running file can be renamed, not overwritten.
        if target.exists() && std::fs::copy(&me, &target).is_err() {
            let old = target.with_extension("old");
            let _ = std::fs::remove_file(&old);
            std::fs::rename(&target, &old)?;
        }
        std::fs::copy(&me, &target)?;
    }
    let file = std::env::temp_dir().join(format!("vector-task-{}.xml", std::process::id()));
    let xml: Vec<u8> = [0xFF, 0xFE].into_iter().chain(xml(&target, &user()).encode_utf16().flat_map(u16::to_le_bytes)).collect();
    std::fs::write(&file, xml)?;
    let r = shell::run("schtasks.exe", &["/Create", "/TN", TASK, "/XML", &file.to_string_lossy(), "/F"], T);
    let _ = std::fs::remove_file(&file);
    r.map(|_| ())
}

fn user() -> String {
    let v = |k| std::env::var(k).unwrap_or_default();
    format!(r"{}\{}", v("USERDOMAIN"), v("USERNAME"))
}

fn xml(exe: &Path, user: &str) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let (exe, user) = (esc(&exe.to_string_lossy()), esc(user));
    format!(r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Keeps this PC smooth in the background.</Description></RegistrationInfo>
  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId><Delay>PT8S</Delay></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><Priority>7</Priority></Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command><Arguments>--engine</Arguments></Exec></Actions>
</Task>"#)
}

#[cfg(test)]
mod tests {
    #[test]
    fn escapes_odd_user_names() { assert!(super::xml(std::path::Path::new(r"C:\a&b.exe"), "PC\\a<b").contains(r"C:\a&amp;b.exe")); }
}
