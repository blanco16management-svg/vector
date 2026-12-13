//! Which apps are playing or recording sound right now, so music and calls are never slowed down.
use super::procs::Proc;
use std::{collections::HashSet, sync::Mutex, time::{Duration, Instant}};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::core::Interface;

static CACHE: Mutex<Option<(Instant, HashSet<u32>)>> = Mutex::new(None);

/// True if this process, or another one of the same app, has active sound.
pub fn playing(pid: u32, name: &str, all: &[Proc]) -> bool {
    let Ok(mut c) = CACHE.lock() else { return true };
    if c.as_ref().is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(3)) { *c = Some((Instant::now(), active().unwrap_or_default())); }
    let Some((_, pids)) = c.as_ref() else { return true };
    pids.contains(&pid) || all.iter().any(|p| pids.contains(&p.pid) && p.name.eq_ignore_ascii_case(name))
}

fn active() -> windows::core::Result<HashSet<u32>> {
    let mut out = HashSet::new();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let list = devices.EnumAudioEndpoints(eAll, DEVICE_STATE_ACTIVE)?;
        for i in 0..list.GetCount()? {
            let Ok(m) = list.Item(i)?.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
            let sessions = m.GetSessionEnumerator()?;
            for j in 0..sessions.GetCount()? {
                let s = sessions.GetSession(j)?;
                if s.GetState()? == AudioSessionStateActive && let Ok(id) = s.cast::<IAudioSessionControl2>()?.GetProcessId() { out.insert(id); }
            }
        }
    }
    Ok(out)
}
