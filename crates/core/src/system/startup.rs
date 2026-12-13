//! Apps that start with Windows. Uses the same switches as Task Manager, so both always agree.
use super::{
    reg::{self, Value},
    shell::from_wide,
};
use anyhow::{Context, Result};
use std::{
    ffi::c_void,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use windows::{
    Win32::{
        Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW},
        System::{
            Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ},
            Environment::ExpandEnvironmentStringsW,
        },
        UI::Shell::{FOLDERID_CommonStartup, FOLDERID_Startup, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellLink},
    },
    core::{GUID, HSTRING, Interface},
};

#[derive(Clone, Debug, PartialEq)]
pub struct StartupApp {
    pub id: String,
    pub name: String,
    pub command: String,
    pub publisher: Option<String>,
    pub exe: Option<PathBuf>,
    pub enabled: bool,
}

const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";
/// Security, sound and touchpad parts that should keep starting, and Vector itself.
const HIDDEN: [&str; 9] = ["SecurityHealth", "RtkAudUService", "Windows Defender", "igfx", "IAStorIcon", "Synaptics", "ETDCtrl", "Vector", "RoWet"];

pub fn list() -> Vec<StartupApp> {
    let mut list = vec![];
    for (hive, key, approved) in [
        ("HKCU", r"Software\Microsoft\Windows\CurrentVersion\Run", "Run"),
        ("HKLM", r"Software\Microsoft\Windows\CurrentVersion\Run", "Run"),
        ("HKLM", r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run", "Run32"),
    ] {
        let path = format!(r"{hive}\{key}");
        for name in reg::value_names(&path).into_iter().filter(|n| !n.is_empty()) {
            let command = reg::text(&path, &name).unwrap_or_default();
            let exe = program(&command);
            list.push(app(format!(r"{hive}\{APPROVED}\{approved}|{name}"), name, command, exe));
        }
    }
    for (hive, folder) in [("HKCU", &FOLDERID_Startup), ("HKLM", &FOLDERID_CommonStartup)] {
        for file in known_folder(folder).and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten().map(|e| e.path()) {
            let full = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
            if full.eq_ignore_ascii_case("desktop.ini") {
                continue;
            }
            let name = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let is_link = file.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
            let exe = if is_link { link_target(&file) } else { Some(file.clone()) };
            list.push(app(format!(r"{hive}\{APPROVED}\StartupFolder|{full}"), name, file.to_string_lossy().into_owned(), exe));
        }
    }
    list.retain(|a| !HIDDEN.iter().any(|h| a.name.get(..h.len()).is_some_and(|start| start.eq_ignore_ascii_case(h))));
    list.sort_by_key(|a| a.name.to_lowercase());
    list
}

fn app(id: String, name: String, command: String, exe: Option<PathBuf>) -> StartupApp {
    let enabled = id.split_once('|').is_none_or(|(key, value)| match reg::get(key, value) {
        Some(Value::Binary(b)) => b.first().is_none_or(|b| b & 1 == 0),
        _ => true,
    });
    StartupApp { publisher: exe.as_deref().and_then(publisher), id, name, command, exe, enabled }
}

/// Turns one app from `list` on or off. The app's own entry stays where it is.
pub fn set_enabled(id: &str, on: bool) -> Result<()> {
    let app = list().into_iter().find(|a| a.id == id).context("This app doesn't start with Windows any more")?;
    let (key, name) = app.id.split_once('|').context("Unknown startup app")?;
    reg::set(key, name, &Value::Binary(switch(on)))
}

/// Task Manager's format: on or off, and since when it is off.
fn switch(on: bool) -> Vec<u8> {
    let mut data = vec![if on { 2 } else { 3 }, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    if !on {
        const FROM_1601_TO_1970: u128 = 116_444_736_000_000_000;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() / 100 + FROM_1601_TO_1970;
        data[4..].copy_from_slice(&(now as u64).to_le_bytes());
    }
    data
}

/// The program in a command line such as `"C:\a b\c.exe" --quiet`.
fn program(command: &str) -> Option<PathBuf> {
    let command = expand(command.trim());
    let path = match command.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => match command.to_ascii_lowercase().find(".exe") {
            Some(end) => &command[..end + 4],
            None => command.split(' ').next()?,
        },
    };
    Some(PathBuf::from(path)).filter(|p| p.is_file())
}

fn expand(s: &str) -> String {
    let mut buf = vec![0u16; 4096];
    let n = unsafe { ExpandEnvironmentStringsW(&HSTRING::from(s), Some(&mut buf)) } as usize;
    if n == 0 || n > buf.len() { s.into() } else { from_wide(&buf) }
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        path.map(PathBuf::from)
    }
}

fn link_target(link: &Path) -> Option<PathBuf> {
    unsafe {
        let started = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let target = (|| {
            let shortcut: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
            shortcut.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(link), STGM_READ).ok()?;
            let mut buf = [0u16; 1024];
            shortcut.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
            Some(PathBuf::from(from_wide(&buf))).filter(|p| p.is_file())
        })();
        if started {
            CoUninitialize();
        }
        target
    }
}

/// The company name in a program's version information.
fn publisher(exe: &Path) -> Option<String> {
    let file = HSTRING::from(exe);
    unsafe {
        let mut info = vec![0u8; GetFileVersionInfoSizeW(&file, None) as usize];
        if info.is_empty() {
            return None;
        }
        GetFileVersionInfoW(&file, None, info.len() as u32, info.as_mut_ptr() as _).ok()?;
        let find = |what: &str| {
            let (mut p, mut len): (*mut c_void, u32) = (std::ptr::null_mut(), 0);
            (VerQueryValueW(info.as_ptr() as _, &HSTRING::from(what), &mut p, &mut len).as_bool() && !p.is_null() && len > 0).then_some((p as *const u16, len as usize))
        };
        let (language, _) = find(r"\VarFileInfo\Translation").filter(|t| t.1 >= 4)?;
        let (p, len) = find(&format!(r"\StringFileInfo\{:04x}{:04x}\CompanyName", *language, *language.add(1)))?;
        Some(from_wide(std::slice::from_raw_parts(p, len)).trim().to_owned()).filter(|s| !s.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands() {
        let exe = PathBuf::from(expand(r"%SystemRoot%\explorer.exe"));
        assert!(exe.is_file());
        for c in [r#""%SystemRoot%\explorer.exe" /x "y""#, r"%SystemRoot%\explorer.exe -a b"] {
            assert_eq!(program(c).as_ref(), Some(&exe));
        }
        assert_eq!(program("nothing here"), None);
        assert_eq!(publisher(&exe).as_deref(), Some("Microsoft Corporation"));
    }

    #[test]
    fn task_manager_format() {
        assert_eq!(switch(true), [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let off = switch(false);
        assert_eq!((off.len(), off[0]), (12, 3));
        assert!(u64::from_le_bytes(off[4..].try_into().unwrap()) > 134_000_000_000_000_000);
    }
}
