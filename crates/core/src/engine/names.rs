//! "msedge.exe" to "Microsoft Edge": the description every program carries.
use super::{procs, wide};
use std::{collections::HashMap, ffi::c_void, path::Path, sync::Mutex};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::core::PCWSTR;

static CACHE: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

pub fn of(pid: u32, exe: &str) -> String {
    let key = exe.to_lowercase();
    if let Some(n) = CACHE.lock().ok().and_then(|c| c.as_ref()?.get(&key).cloned()) { return n; }
    let name = procs::path(pid).and_then(|p| of_file(&p)).unwrap_or_else(|| plain(exe));
    if let Ok(mut c) = CACHE.lock() { c.get_or_insert_default().insert(key, name.clone()); }
    name
}

pub fn plain(exe: &str) -> String {
    let stem = exe.strip_suffix(".exe").or_else(|| exe.strip_suffix(".EXE")).unwrap_or(exe);
    let mut c = stem.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

pub fn of_file(path: &Path) -> Option<String> {
    let p = wide(&path.to_string_lossy());
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(p.as_ptr()), None);
        if size == 0 { return None; }
        let mut buf = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(p.as_ptr()), None, size, buf.as_mut_ptr().cast()).ok()?;
        let get = |key: &str| {
            let (mut ptr, mut len, k) = (std::ptr::null_mut::<c_void>(), 0u32, wide(key));
            (VerQueryValueW(buf.as_ptr().cast(), PCWSTR(k.as_ptr()), &mut ptr, &mut len).as_bool() && !ptr.is_null() && len > 0).then_some((ptr, len as usize))
        };
        let (lang, n) = get(r"\VarFileInfo\Translation")?;
        if n < 4 { return None; }
        let ids = std::slice::from_raw_parts(lang as *const u16, 2);
        ["FileDescription", "ProductName"].iter().find_map(|f| {
            let (t, n) = get(&format!(r"\StringFileInfo\{:04x}{:04x}\{f}", ids[0], ids[1]))?;
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(t as *const u16, n));
            let s = s.trim_end_matches('\0').trim();
            (!s.is_empty() && s.chars().count() < 42).then(|| s.strip_suffix(".exe").unwrap_or(s).to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn names() {
        assert_eq!(super::plain("oneDrive.exe"), "OneDrive");
        assert!(super::of_file(std::path::Path::new(r"C:\Windows\explorer.exe")).is_some());
    }
}
