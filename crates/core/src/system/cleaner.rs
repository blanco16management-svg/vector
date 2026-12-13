//! Frees disk space. Only fixed folders with leftovers, never downloads, documents or browser data.
use super::{shell::windows_dir, svc};
use anyhow::{Context, Result, bail};
use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use windows::{
    Win32::UI::Shell::{SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW, SHQUERYRBINFO, SHQueryRecycleBinW},
    core::PCWSTR,
};

#[derive(Clone, Copy, Debug)]
pub struct Category {
    pub id: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
    /// Ticked from the start: nobody misses these.
    pub recommended: bool,
}

pub fn categories() -> &'static [Category] {
    &[
        Category { id: "temp", name: "Temporary files", desc: "Leftovers from apps, older than a day.", recommended: true },
        Category { id: "win-temp", name: "Windows temporary files", desc: "Leftovers from Windows and installers, older than a day.", recommended: true },
        Category { id: "dumps", name: "Crash reports", desc: "Data saved when an app or game crashed.", recommended: true },
        Category { id: "update-cache", name: "Windows Update leftovers", desc: "Downloaded updates that are already installed.", recommended: true },
        Category { id: "delivery-cache", name: "Shared update files", desc: "Pieces of updates kept to send to other PCs.", recommended: true },
        Category { id: "recycle-bin", name: "Recycle Bin", desc: "Files you deleted. They can't be brought back after this.", recommended: false },
        Category { id: "thumbnails", name: "Thumbnails", desc: "Small previews of pictures and videos. Windows makes them again when needed.", recommended: false },
        Category { id: "shader-cache", name: "Shader cache", desc: "Can fix stutter in games. They rebuild it, so the first start takes longer.", recommended: false },
    ]
}

struct Target {
    dirs: Vec<PathBuf>,
    /// Newer files may still be in use.
    min_age: Duration,
    /// Only files whose name starts with one of these, without looking in subfolders. Empty = everything.
    only: &'static [&'static str],
}

fn target(id: &str) -> Option<Target> {
    const DAY: Duration = Duration::from_secs(24 * 3600);
    let env = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let under = |root: Option<PathBuf>, list: &[&str]| -> Vec<PathBuf> { root.map(|r| list.iter().map(|l| r.join(l)).collect()).unwrap_or_default() };
    let (local, windows, shared) = (env("LOCALAPPDATA"), windows_dir(), env("ProgramData"));
    let everything = |dirs| Target { dirs, min_age: Duration::ZERO, only: &[] };
    Some(match id {
        "temp" => {
            let mut dirs = under(local, &["Temp"]);
            // Someone can point TEMP at any folder: only trust it when it is clearly a temporary one.
            let is_temp = |p: &PathBuf| p.file_name().is_some_and(|n| ["temp", "tmp"].iter().any(|t| n.eq_ignore_ascii_case(t)));
            if let Some(t) = env("TEMP").filter(is_temp).filter(|t| !dirs.iter().any(|d| d.as_os_str().eq_ignore_ascii_case(t))) {
                dirs.push(t);
            }
            Target { min_age: DAY, ..everything(dirs) }
        }
        "win-temp" => Target { min_age: DAY, ..everything(vec![windows.join("Temp")]) },
        "dumps" => {
            let mut dirs = under(local, &["CrashDumps", r"Microsoft\Windows\WER\ReportArchive", r"Microsoft\Windows\WER\ReportQueue"]);
            dirs.extend(under(shared, &[r"Microsoft\Windows\WER\ReportArchive", r"Microsoft\Windows\WER\ReportQueue"]));
            dirs.push(windows.join("Minidump"));
            everything(dirs)
        }
        "update-cache" => everything(vec![windows.join(r"SoftwareDistribution\Download")]),
        "delivery-cache" => everything(vec![windows.join(r"ServiceProfiles\NetworkService\AppData\Local\Microsoft\Windows\DeliveryOptimization\Cache")]),
        "thumbnails" => Target { only: &["thumbcache_", "iconcache_"], ..everything(under(local, &[r"Microsoft\Windows\Explorer"])) },
        "shader-cache" => {
            let low = env("USERPROFILE").map(|p| p.join(r"AppData\LocalLow"));
            let mut dirs = under(local, &[
                "D3DSCache", r"NVIDIA\DXCache", r"NVIDIA\GLCache", r"NVIDIA Corporation\NV_Cache", r"Intel\ShaderCache", r"AMD\DxCache", r"AMD\DxcCache", r"AMD\GLCache", r"AMD\VkCache",
            ]);
            dirs.extend(under(shared, &[r"NVIDIA Corporation\NV_Cache"]));
            dirs.extend(under(low, &[r"Intel\ShaderCache", r"NVIDIA\PerDriverVersion\DXCache"]));
            everything(dirs)
        }
        _ => return None,
    })
}

/// Bytes that `clean` would free.
pub fn size(id: &str) -> u64 {
    if id == "recycle-bin" {
        return recycle_bin();
    }
    target(id).map_or(0, |t| t.dirs.iter().map(|d| walk(d, &t, &mut |_, _| true)).sum())
}

/// Deletes a category and returns the bytes freed. Files in use are skipped.
pub fn clean(id: &str) -> Result<u64> {
    if id == "recycle-bin" {
        let before = recycle_bin();
        if before > 0 {
            let quiet = SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND;
            unsafe { SHEmptyRecycleBinW(None, PCWSTR::null(), quiet) }.context("Windows couldn't empty the Recycle Bin")?;
        }
        return Ok(before.saturating_sub(recycle_bin()));
    }
    let t = target(id).context("Unknown category")?;
    if id == "update-cache" && svc::running("wuauserv") != Some(false) {
        bail!("Windows Update is working right now. Try again later");
    }
    Ok(t.dirs.iter().map(|d| walk(d, &t, &mut remove)).sum())
}

fn remove(path: &Path, is_dir: bool) -> bool {
    if is_dir {
        return fs::remove_dir(path).is_ok(); // only works when it is empty
    }
    fs::remove_file(path).is_ok()
}

/// Calls `visit(path, is_dir)` for everything that may go, folders after their contents. Returns the size of the files it accepted.
fn walk(dir: &Path, t: &Target, visit: &mut dyn FnMut(&Path, bool) -> bool) -> u64 {
    const LINK: u32 = 0x400; // a link can point anywhere, so it is never followed
    let now = SystemTime::now();
    let is_link = |m: &fs::Metadata| m.file_attributes() & LINK != 0;
    if fs::symlink_metadata(dir).map_or(true, |m| is_link(&m)) {
        return 0;
    }
    let mut freed = 0;
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(m) = e.metadata() else { continue };
        let path = e.path();
        let old = t.min_age.is_zero() || [m.modified(), m.created()].into_iter().flatten().all(|at| now.duration_since(at).is_ok_and(|age| age >= t.min_age));
        if is_link(&m) {
            continue;
        }
        if m.is_dir() {
            if t.only.is_empty() {
                freed += walk(&path, t, visit);
                if old {
                    visit(&path, true);
                }
            }
        } else if old {
            let name = e.file_name().to_string_lossy().to_lowercase();
            if (t.only.is_empty() || t.only.iter().any(|o| name.starts_with(o))) && visit(&path, false) {
                freed += m.len();
            }
        }
    }
    freed
}

fn recycle_bin() -> u64 {
    let mut info = SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
    if unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info) }.is_ok() { info.i64Size.max(0) as u64 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::{super::testing, *};

    fn tree(name: &str) -> PathBuf {
        let dir = testing::data_dir().join(name);
        fs::create_dir_all(dir.join(r"a\b")).unwrap();
        fs::write(dir.join("one.db"), [0; 10]).unwrap();
        fs::write(dir.join(r"a\b\two.txt"), [0; 5]).unwrap();
        dir
    }

    #[test]
    fn walks_and_removes() {
        let dir = tree("clean-all");
        let mut t = Target { dirs: vec![], min_age: Duration::ZERO, only: &[] };
        assert_eq!(walk(&dir, &t, &mut |_, _| true), 15);
        t.min_age = Duration::from_secs(60);
        assert_eq!(walk(&dir, &t, &mut remove), 0); // everything is brand new
        t.min_age = Duration::ZERO;
        assert_eq!(walk(&dir, &t, &mut remove), 15);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    }

    #[test]
    fn name_filter_stays_in_the_folder() {
        let dir = tree("clean-some");
        let t = Target { dirs: vec![], min_age: Duration::ZERO, only: &["one", "two"] };
        assert_eq!(walk(&dir, &t, &mut remove), 10);
        assert!(dir.join(r"a\b\two.txt").exists());
    }

    #[test]
    fn never_follows_links() {
        let dir = tree("clean-link");
        let outside = tree("clean-outside");
        let link = dir.join("link");
        let made = super::super::shell::run("cmd", &["/c", "mklink", "/J", &link.to_string_lossy(), &outside.to_string_lossy()], Duration::from_secs(10));
        assert!(made.is_ok());
        let t = Target { dirs: vec![], min_age: Duration::ZERO, only: &[] };
        assert_eq!(walk(&dir, &t, &mut remove), 15);
        assert_eq!(walk(&link, &t, &mut remove), 0);
        assert!(outside.join("one.db").exists());
    }

    #[test]
    fn every_category_has_safe_folders() {
        for c in categories().iter().filter(|c| c.id != "recycle-bin") {
            for d in target(c.id).unwrap().dirs {
                let s = d.to_string_lossy().to_lowercase();
                assert!(d.is_absolute() && d.components().count() >= 4, "{s}"); // at least C:\\Windows\\Temp
                assert!(!["downloads", "documents", "chrome", "edge", "firefox"].iter().any(|w| s.contains(w)), "{s}");
            }
        }
        assert!(target("nope").is_none() && clean("nope").is_err());
    }
}
