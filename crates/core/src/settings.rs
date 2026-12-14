//! User settings, saved as JSON in C:\ProgramData\Vector\config.json.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// C:\ProgramData\Vector: settings, undo data and history.
pub fn data_dir() -> PathBuf {
    let root = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| r"C:\ProgramData".into());
    std::env::var_os("VECTOR_DATA").map(PathBuf::from).unwrap_or_else(|| root.join("Vector"))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Level { Safe, #[default] Balanced, Max }

/// How hard the background engine works.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Engine { Off, Games, #[default] Always }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Strength { Gentle, #[default] Normal, Strong }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Corner { TopLeft, #[default] TopRight, BottomLeft, BottomRight }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Density { Compact, #[default] Normal, Roomy }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Schedule { Off, Daily, #[default] Weekly, Monthly }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameProfile {
    /// Cap frames in the graphics driver for even frame times.
    pub cap: bool,
    /// 0 = follow the screen's refresh rate (and what auto-tune measured).
    pub cap_fps: u32,
    pub tuned_fps: Option<u32>,
    /// "" = off, else "1440x1080".
    pub stretch: String,
    /// Keep background apps off the fast cores (hybrid CPUs).
    pub fast_cores: bool,
    /// None = automatic: hidden when the game ships with anti-cheat.
    pub overlay: Option<bool>,
}
impl Default for GameProfile {
    fn default() -> Self { Self { cap: true, cap_fps: 0, tuned_fps: None, stretch: String::new(), fast_cores: true, overlay: None } }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Overlay {
    pub on: bool,
    pub corner: Corner,
    pub scale: u32,   // percent
    pub opacity: u32, // background, percent
    pub low: bool,
    pub frametime: bool,
    pub cpu: bool,
    pub gpu: bool,
    pub temp: bool,
    pub memory: bool,
    pub clock: bool,
    pub margin: u32,
}
impl Default for Overlay {
    fn default() -> Self {
        Self { on: true, corner: Corner::TopRight, scale: 100, opacity: 72, low: true, frametime: false, cpu: false, gpu: false, temp: true, memory: false, clock: false, margin: 14 }
    }
}

/// Where the window was when it closed.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place { pub x: f32, pub y: f32, pub w: f32, pub h: f32, pub max: bool }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub setup_done: bool,
    pub level: Level,
    pub autostart: bool,

    // smoothness engine
    pub engine: Engine,
    pub strength: Strength,
    pub boost_foreground: bool,
    pub calm_background: bool,
    pub trim_memory: bool,
    /// Free memory when less than this many percent is left.
    pub memory_floor: u32,
    pub on_battery: bool,
    pub never_touch: BTreeSet<String>, // exe names, lower case
    pub suggest_heavy: bool,
    pub ignored_heavy: BTreeSet<String>,

    // while playing
    pub close_while_gaming: bool,
    pub close_list: BTreeSet<String>,
    pub reopen_after: bool,
    pub full_speed: bool,
    pub dnd: bool,
    pub pause_updates: bool,
    pub bandwidth_guard: bool,
    pub pause_wifi_scan: bool,
    pub precise_timer: bool,
    pub hold_battery_saver: bool,
    pub auto_tune: bool,

    pub overlay: Overlay,
    pub overlay_hotkey: bool,

    // maintenance
    pub schedule: Schedule,
    pub schedule_hour: u32,
    pub clean_ids: BTreeSet<String>,
    pub keep_tweaks: bool,
    pub last_maintenance: i64,

    // look
    pub text_size: u32, // percent: 90, 100, 110, 125
    pub density: Density,
    pub animations: bool,
    pub start_page: String,
    pub notify: bool,

    pub check_updates: bool,
    pub dns: String,
    pub favorites: BTreeSet<String>,
    pub custom_games: Vec<PathBuf>,
    pub profiles: BTreeMap<String, GameProfile>, // key = exe file name, lower case
    pub window: Option<Place>,
    /// When something was changed that needs a restart. Over once Windows has started after it.
    pub restart_since: i64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            setup_done: false, level: Level::Balanced, autostart: false,
            engine: Engine::Always, strength: Strength::Normal, boost_foreground: true, calm_background: true, trim_memory: true, memory_floor: 15,
            on_battery: true, never_touch: BTreeSet::new(), suggest_heavy: true, ignored_heavy: BTreeSet::new(),
            close_while_gaming: false, close_list: BTreeSet::new(), reopen_after: true, full_speed: true, dnd: true, pause_updates: true, bandwidth_guard: true,
            pause_wifi_scan: true, precise_timer: true, hold_battery_saver: true, auto_tune: true,
            overlay: Overlay::default(), overlay_hotkey: true,
            schedule: Schedule::Weekly, schedule_hour: 18, clean_ids: ["temp", "win-temp", "dumps"].iter().map(|s| s.to_string()).collect(), keep_tweaks: true, last_maintenance: 0,
            text_size: 100, density: Density::Normal, animations: true, start_page: "home".into(), notify: true,
            check_updates: true, dns: "auto".into(), favorites: BTreeSet::new(), custom_games: vec![], profiles: BTreeMap::new(),
            window: None, restart_since: 0,
        }
    }
}

fn file() -> PathBuf { data_dir().join("config.json") }

impl Settings {
    pub fn load() -> Self {
        for f in [file(), file().with_extension("json.bak")] {
            match std::fs::read(&f).map(|b| serde_json::from_slice::<Self>(&b)) {
                Ok(Ok(s)) => return s,
                Ok(Err(_)) => { let _ = std::fs::copy(&f, f.with_extension("corrupt")); }
                Err(_) => {}
            }
        }
        Self::from_old_version().unwrap_or_default()
    }

    /// Keeps the favorites, level and lists people had in the C# version.
    fn from_old_version() -> Option<Self> {
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(data_dir().join("settings.json")).ok()?).ok()?;
        let list = |k: &str| v[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect::<Vec<_>>()).unwrap_or_default();
        let mut s = Self { level: match v["BoostLevel"].as_i64() { Some(0) => Level::Safe, Some(2) => Level::Max, _ => Level::Balanced }, ..Self::default() };
        s.favorites.extend(list("Favorites"));
        s.custom_games = list("CustomGames").into_iter().map(PathBuf::from).collect();
        s.close_list = list("CloseDuringGames").into_iter().map(|x| x.to_lowercase()).collect();
        if let Some(d) = v["DnsProvider"].as_str() { s.dns = d.into(); }
        if let Some(p) = v["Profiles"].as_object() {
            for (k, g) in p {
                s.profiles.insert(k.clone(), GameProfile {
                    cap: g["FpsCap"].as_bool().unwrap_or(true),
                    cap_fps: g["FpsTarget"].as_u64().unwrap_or(0) as u32,
                    tuned_fps: g["TunedFps"].as_u64().map(|x| x as u32),
                    stretch: g["Stretch"].as_str().unwrap_or("").into(),
                    fast_cores: g["FastCores"].as_bool().unwrap_or(true),
                    overlay: None,
                });
            }
        }
        Some(s)
    }

    /// Changes the file on disk and returns the result. The window and the engine both write settings, so each change starts
    /// from what's saved now instead of an old copy.
    pub fn update(change: impl FnOnce(&mut Self)) -> anyhow::Result<Self> {
        let _lock = Lock::take("Local\\VectorSettings");
        let mut s = Self::load();
        change(&mut s);
        s.save()?;
        Ok(s)
    }

    /// Atomic: temp file, then replace. The previous file stays as .bak.
    pub fn save(&self) -> anyhow::Result<()> {
        write_atomic(&file(), &serde_json::to_vec_pretty(self)?)
    }

    /// A change is still waiting for a restart.
    pub fn restart_needed(&self) -> bool { self.restart_since > crate::engine::booted() }

    pub fn profile(&self, exe: &std::path::Path) -> GameProfile {
        self.profiles.get(&exe_key(exe)).cloned().unwrap_or_default()
    }
}

/// A lock shared by all Vector processes.
pub struct Lock(windows::Win32::Foundation::HANDLE);
impl Lock {
    pub fn take(name: &str) -> Option<Self> {
        use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
        let n: Vec<u16> = name.encode_utf16().chain([0]).collect();
        unsafe {
            let h = CreateMutexW(None, false, windows::core::PCWSTR(n.as_ptr())).ok()?;
            WaitForSingleObject(h, 5000);
            Some(Self(h))
        }
    }
}
impl Drop for Lock {
    fn drop(&mut self) { unsafe { let _ = windows::Win32::System::Threading::ReleaseMutex(self.0); let _ = windows::Win32::Foundation::CloseHandle(self.0); } }
}

pub fn exe_key(exe: &std::path::Path) -> String {
    exe.file_name().map(|f| f.to_string_lossy().to_lowercase()).unwrap_or_default()
}

pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(d) = path.parent() { std::fs::create_dir_all(d)?; }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    let mut bak = path.as_os_str().to_owned();
    bak.push(".bak");
    if path.exists() { let _ = std::fs::copy(path, &bak); }
    std::fs::rename(&tmp, path)?;
    Ok(())
}
