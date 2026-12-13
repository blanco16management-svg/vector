//! NVIDIA driver settings through the driver's own API, the same switches NVIDIA Control Panel changes.
//! Setting ids come from NVIDIA's public NvApiDriverSettings.h.
use super::{backup, power};
use anyhow::{Context, Result, bail};
use std::{
    ffi::c_void,
    mem::transmute,
    ptr::null_mut,
    sync::{Mutex, MutexGuard, OnceLock, PoisonError},
};
use windows::{
    Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    core::{s, w},
};

const PRERENDER_LIMIT: u32 = 0x007B_A09E;
const PREFERRED_PSTATE: u32 = 0x1057_EB71;
const SHADER_CACHE: u32 = 0x0019_8FFF;
const SHADER_CACHE_SIZE: u32 = 0x00AC_8497;
const TEXTURE_QUALITY: u32 = 0x00CE_2691;
const ANISO_SELECTOR: u32 = 0x10D2_BB16;
const ANISO_LEVEL: u32 = 0x101E_61A9;
const FPS_LIMIT: u32 = 0x1083_5002;

/// Low latency on, full clocks, an unlimited shader cache, and 16x anisotropic filtering at normal quality.
const TARGETS: [(u32, u32); 7] = [
    (PRERENDER_LIMIT, 1),
    (PREFERRED_PSTATE, 1),
    (SHADER_CACHE, 1),
    (SHADER_CACHE_SIZE, u32::MAX),
    (TEXTURE_QUALITY, 0),
    (ANISO_SELECTOR, 1),
    (ANISO_LEVEL, 16),
];

/// What the old version could set per game besides the FPS cap (DLSS override and image scaling). Only ever cleared now.
const OLD_GAME_SETTINGS: [u32; 6] = [0x10E4_1E01, 0x10E4_1DF3, 0x10AF_B768, 0x10E4_1E03, 0x10E4_1DF1, 0x1044_4444];

/// A laptop would keep its graphics card at full clocks on the desktop too, which costs battery and heat.
fn targets() -> impl Iterator<Item = (u32, u32)> {
    let laptop = power::has_battery();
    TARGETS.into_iter().filter(move |t| !laptop || t.0 != PREFERRED_PSTATE)
}

// ---------- The driver API ----------

type Handle = *mut c_void;
type Query = unsafe extern "C" fn(u32) -> Handle;

const OK: i32 = 0;
const WRONG_VERSION: i32 = -9;
const TEXT: usize = 2048; // characters in every NVAPI string

/// `F` must be the signature that belongs to `id`.
unsafe fn function<F: Copy>(id: u32) -> Result<F> {
    const { assert!(size_of::<F>() == size_of::<Handle>()) };
    let p = unsafe { query().context("No NVIDIA driver")?(id) };
    if p.is_null() {
        bail!("This NVIDIA driver doesn't have function {id:X}");
    }
    Ok(unsafe { std::mem::transmute_copy(&p) })
}

fn query() -> Option<Query> {
    static QUERY: OnceLock<Option<Query>> = OnceLock::new();
    *QUERY.get_or_init(|| unsafe {
        let dll = LoadLibraryExW(w!("nvapi64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let query = transmute::<unsafe extern "system" fn() -> isize, Query>(GetProcAddress(dll, s!("nvapi_QueryInterface"))?);
        let start = query(0x0150_E828);
        (!start.is_null() && transmute::<Handle, unsafe extern "C" fn() -> i32>(start)() == OK).then_some(query)
    })
}

/// Is there an NVIDIA card with a working driver?
pub fn present() -> bool {
    query().is_some()
}

fn check(status: i32, what: &str) -> Result<()> {
    if status == OK { Ok(()) } else { bail!("The NVIDIA driver refused to {what} ({status})") }
}

/// NVDRS_SETTING_V1, 0x3020 bytes.
#[repr(C)]
struct Setting {
    version: u32,
    name: [u16; TEXT],
    id: u32,
    kind: u32,
    /// 0 = set in this profile, otherwise inherited.
    location: u32,
    flags: [u32; 2],
    predefined: [u32; 1025],
    current: u32,
    rest: [u32; 1024],
}

impl Setting {
    fn new(id: u32, value: u32) -> Box<Setting> {
        const { assert!(size_of::<Setting>() == 0x3020 && std::mem::offset_of!(Setting, current) == 8220) };
        Box::new(Setting { version: 0x3020 | 1 << 16, name: [0; TEXT], id, kind: 0, location: 0, flags: [0; 2], predefined: [0; 1025], current: value, rest: [0; 1024] })
    }
}

fn text(s: &str) -> Box<[u16; TEXT]> {
    let mut t = Box::new([0; TEXT]);
    t[..TEXT - 1].iter_mut().zip(s.encode_utf16()).for_each(|(to, from)| *to = from);
    t
}

/// Application records: (size, version) as newer and older drivers want them.
const APP_VERSIONS: [(usize, u32); 2] = [(0x400C, 3), (0x3008, 1)];

fn app_record((size, version): (usize, u32), exe: &str) -> Vec<u32> {
    let mut r = vec![0u32; size / 4];
    r[0] = size as u32 | version << 16;
    // The name comes after the version and one flag.
    for (i, c) in exe.encode_utf16().take(TEXT - 1).enumerate() {
        r[2 + i / 2] |= (c as u32) << (16 * (i % 2));
    }
    r
}

struct Session {
    handle: Handle,
    /// The driver keeps one set of profiles for the whole process.
    _one_at_a_time: MutexGuard<'static, ()>,
}

impl Session {
    fn open() -> Result<Session> {
        static BUSY: Mutex<()> = Mutex::new(());
        let guard = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
        let mut handle = null_mut();
        unsafe {
            check(function::<unsafe extern "C" fn(*mut Handle) -> i32>(0x0694_D52E)?(&mut handle), "open its settings")?;
            let s = Session { handle, _one_at_a_time: guard };
            check(function::<unsafe extern "C" fn(Handle) -> i32>(0x375D_BD6B)?(handle), "load its settings")?;
            Ok(s)
        }
    }

    fn save(&self) -> Result<()> {
        check(unsafe { function::<unsafe extern "C" fn(Handle) -> i32>(0xFCBC_7E14)?(self.handle) }, "save its settings")
    }

    fn base_profile(&self) -> Result<Handle> {
        let mut p = null_mut();
        check(unsafe { function::<unsafe extern "C" fn(Handle, *mut Handle) -> i32>(0xDA84_66A0)?(self.handle, &mut p) }, "open the main profile")?;
        Ok(p)
    }

    /// (value in effect, is it set in this very profile). None = the driver's default.
    fn get(&self, profile: Handle, id: u32) -> Option<(u32, bool)> {
        let mut s = Setting::new(0, 0);
        let status = unsafe { function::<unsafe extern "C" fn(Handle, Handle, u32, *mut Setting) -> i32>(0x73BF_8338).ok()?(self.handle, profile, id, &mut *s) };
        (status == OK).then_some((s.current, s.location == 0))
    }

    fn set(&self, profile: Handle, id: u32, value: u32) -> Result<()> {
        let mut s = Setting::new(id, value);
        check(unsafe { function::<unsafe extern "C" fn(Handle, Handle, *mut Setting) -> i32>(0x577D_D202)?(self.handle, profile, &mut *s) }, "change a setting")
    }

    /// Back to the driver's default. Nothing to do when the profile doesn't set it.
    fn reset(&self, profile: Handle, id: u32) -> Result<()> {
        if !self.get(profile, id).is_some_and(|v| v.1) {
            return Ok(());
        }
        check(unsafe { function::<unsafe extern "C" fn(Handle, Handle, u32) -> i32>(0x53F0_381E)?(self.handle, profile, id) }, "reset a setting")
    }

    /// The profile the driver uses for a program.
    fn profile_of(&self, exe: &str) -> Result<Option<Handle>> {
        let find = unsafe { function::<unsafe extern "C" fn(Handle, *const u16, *mut Handle, *mut u32) -> i32>(0xEEE5_66B2)? };
        let name = text(exe);
        for v in APP_VERSIONS {
            let mut p = null_mut();
            match unsafe { find(self.handle, name.as_ptr(), &mut p, app_record(v, "").as_mut_ptr()) } {
                OK => return Ok(Some(p)),
                WRONG_VERSION => continue,
                _ => break,
            }
        }
        Ok(None)
    }

    /// A new profile with just this program in it.
    fn create_profile(&self, exe: &str) -> Result<Handle> {
        const INFO: usize = 0x1014;
        let name = text(&format!("RoWet - {exe}"));
        let mut info = vec![0u32; INFO / 4];
        info[0] = INFO as u32 | 1 << 16;
        name.iter().enumerate().for_each(|(i, c)| info[1 + i / 2] |= (*c as u32) << (16 * (i % 2)));
        let mut p = null_mut();
        unsafe {
            if function::<unsafe extern "C" fn(Handle, *mut u32, *mut Handle) -> i32>(0xCC17_6068)?(self.handle, info.as_mut_ptr(), &mut p) != OK {
                let find = function::<unsafe extern "C" fn(Handle, *const u16, *mut Handle) -> i32>(0x7E4A_9A0B)?;
                check(find(self.handle, name.as_ptr(), &mut p), "make a profile for the game")?;
            }
            let add = function::<unsafe extern "C" fn(Handle, Handle, *mut u32) -> i32>(0x4347_A9DE)?;
            let mut status = WRONG_VERSION;
            for v in APP_VERSIONS {
                if status == WRONG_VERSION {
                    status = add(self.handle, p, app_record(v, exe).as_mut_ptr());
                }
            }
            check(status, "add the game to its profile")?;
        }
        Ok(p)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            if let Ok(close) = function::<unsafe extern "C" fn(Handle) -> i32>(0xDAD9_CFF8) {
                close(self.handle);
            }
        }
    }
}

// ---------- Settings for everything ----------

/// Extra in the undo data: the old value, or "default".
fn global_key(id: u32) -> String {
    format!("nv.{id:08X}")
}

pub fn profile_on() -> bool {
    let check = || -> Result<bool> {
        let s = Session::open()?;
        let base = s.base_profile()?;
        Ok(targets().all(|(id, value)| s.get(base, id).is_some_and(|v| v.0 == value)))
    };
    present() && check().unwrap_or(false)
}

pub fn apply_profile() -> Result<()> {
    let s = Session::open()?;
    let base = s.base_profile()?;
    backup::update(|d| {
        for (id, _) in targets() {
            let old = match s.get(base, id) {
                Some((value, true)) => value.to_string(),
                _ => "default".into(),
            };
            d.set_once(&global_key(id), &old);
        }
        Ok(())
    })?;
    for (id, value) in targets() {
        s.set(base, id, value)?;
    }
    s.save()
}

/// Also puts back settings that an older version changed, and the driver's defaults when nothing was recorded.
pub fn revert_profile() -> Result<()> {
    let s = Session::open()?;
    let base = s.base_profile()?;
    let data = backup::view();
    let mut old: Vec<(u32, &str)> = data.extras("nv.").filter_map(|(k, v)| Some((u32::from_str_radix(&k["nv.".len()..], 16).ok()?, v))).collect();
    if old.is_empty() {
        old = targets().map(|(id, _)| (id, "default")).collect();
    }
    for (id, value) in &old {
        match value.parse() {
            Ok(v) => s.set(base, *id, v)?,
            Err(_) => s.reset(base, *id)?,
        }
    }
    s.save()?;
    backup::update(|d| {
        old.iter().for_each(|(id, _)| drop(d.extra.shift_remove(&global_key(*id))));
        Ok(())
    })
}

// ---------- Per game ----------

/// Extra in the undo data: "Nvidia|<the cap you had, 0 = none>", or just "Nvidia" from the old version.
fn game_key(exe: &str) -> String {
    format!("drv.{exe}")
}

/// The frame-rate cap the driver uses for this program. 0 = none.
pub fn fps_cap(exe_name: &str) -> u32 {
    let read = || -> Result<u32> {
        let s = Session::open()?;
        let Some(p) = s.profile_of(&exe_name.to_lowercase())? else { return Ok(0) };
        Ok(s.get(p, FPS_LIMIT).map_or(0, |v| v.0))
    };
    if present() { read().unwrap_or(0) } else { 0 }
}

/// Caps one game, from its next start. 0 takes Vector's cap away again and leaves a cap you set yourself alone.
/// True when something changed.
pub fn set_fps_cap(exe_name: &str, fps: u32) -> Result<bool> {
    let exe = exe_name.to_lowercase();
    let key = game_key(&exe);
    let record = backup::extra(&key).filter(|r| r.starts_with("Nvidia"));
    if fps == 0 {
        let Some(record) = record else { return Ok(false) };
        let changed = put_cap_back(&Session::open()?, &exe, &record)?;
        // The old version's record also stands for its DLSS settings, which "undo all" still has to clear.
        if record.contains('|') {
            backup::remove_extra(&key)?;
        }
        return Ok(changed);
    }
    let s = Session::open()?;
    let p = match s.profile_of(&exe)? {
        Some(p) => p,
        None => s.create_profile(&exe)?,
    };
    let own = s.get(p, FPS_LIMIT).filter(|v| v.1).map_or(0, |v| v.0);
    if own == fps {
        return Ok(false);
    }
    if record.is_none() {
        backup::set_extra(&key, &format!("Nvidia|{own}"))?;
    }
    s.set(p, FPS_LIMIT, fps)?;
    s.save()?;
    Ok(true)
}

fn put_cap_back(s: &Session, exe: &str, record: &str) -> Result<bool> {
    let Some(p) = s.profile_of(exe)? else { return Ok(false) };
    let own = s.get(p, FPS_LIMIT).filter(|v| v.1).map_or(0, |v| v.0);
    let old = record.split_once('|').and_then(|(_, fps)| fps.parse().ok()).unwrap_or(0);
    if own == old {
        return Ok(false);
    }
    if old > 0 { s.set(p, FPS_LIMIT, old)? } else { s.reset(p, FPS_LIMIT)? }
    s.save()?;
    Ok(true)
}

/// Undoes every per-game driver change, also what the old version set.
pub fn clear_game_profiles() -> Result<()> {
    let data = backup::view();
    let games: Vec<_> = data.extras("drv.").filter(|(_, v)| v.starts_with("Nvidia")).collect();
    if games.is_empty() || !present() {
        return Ok(());
    }
    let s = Session::open()?;
    let mut old_settings = OLD_GAME_SETTINGS.to_vec();
    if games.iter().any(|(_, record)| !record.contains('|')) {
        old_settings.extend(smooth_motion());
    }
    for (key, record) in games {
        let exe = &key["drv.".len()..];
        put_cap_back(&s, exe, record)?;
        if !record.contains('|')
            && let Some(p) = s.profile_of(exe)?
        {
            old_settings.iter().try_for_each(|id| s.reset(p, *id))?;
            s.save()?;
        }
        backup::remove_extra(key)?;
    }
    Ok(())
}

/// The driver's "Smooth Motion" switch, which the old version could turn on. It isn't in NVIDIA's public list, so it is found by name.
fn smooth_motion() -> Option<u32> {
    let mut ids = vec![0u32; 8192];
    let mut count = ids.len() as u32;
    let names = unsafe {
        check(function::<unsafe extern "C" fn(*mut u32, *mut u32) -> i32>(0xF020_614A).ok()?(ids.as_mut_ptr(), &mut count), "list its settings").ok()?;
        function::<unsafe extern "C" fn(u32, *mut u16) -> i32>(0xD61C_BE6E).ok()?
    };
    ids.truncate(count as usize);
    ids.into_iter().find(|id| {
        let mut name = text("");
        let known = unsafe { names(*id, name.as_mut_ptr()) } == OK;
        let name = String::from_utf16_lossy(&*name).to_lowercase();
        known && name.contains("smooth motion") && !name.contains("api")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_match_the_driver_layout() {
        assert_eq!(Setting::new(1, 2).version, 0x13020);
        let app = app_record(APP_VERSIONS[0], "abc");
        assert_eq!((app.len(), app[0], app[1], app[2], app[3]), (0x1003, 0x3400C, 0, 0x0062_0061, 0x63));
        assert_eq!(text("hi")[..3], [104, 105, 0]);
    }
}
