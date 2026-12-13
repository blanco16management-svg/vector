//! Keeps the fast CPU cores free for the game. Hybrid Intel chips mix fast and slow cores, and AMD chips with two core
//! groups stutter when threads hop between them. Only background apps are moved: Vector never opens the game itself,
//! which keeps this safe with anti-cheat.
use anyhow::{Context, Result};
use std::{ffi::c_void, sync::OnceLock};
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::{
        SystemInformation::{CpuSetInformation, GetSystemCpuSetInformation, SYSTEM_CPU_SET_INFORMATION},
        Threading::{
            OpenProcess, ProcessPowerThrottling, SetProcessDefaultCpuSets, SetProcessInformation, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE, PROCESS_SET_INFORMATION, PROCESS_SET_LIMITED_INFORMATION,
        },
    },
};

#[derive(Clone, Copy, Debug)]
struct Core {
    id: u32,
    cache: u8,
    class: u8,
}

fn cores() -> Vec<Core> {
    let mut len = 0;
    unsafe {
        let _ = GetSystemCpuSetInformation(None, 0, &mut len, None, None);
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        if !GetSystemCpuSetInformation(Some(buf.as_mut_ptr() as _), len, &mut len, None, None).as_bool() {
            return vec![];
        }
        let (mut list, mut at) = (vec![], 0);
        while at + size_of::<SYSTEM_CPU_SET_INFORMATION>() <= len as usize {
            let info = &*(buf.as_ptr() as *const u8).add(at).cast::<SYSTEM_CPU_SET_INFORMATION>();
            if info.Size == 0 {
                break;
            }
            if info.Type == CpuSetInformation {
                let c = info.Anonymous.CpuSet;
                list.push(Core { id: c.Id, cache: c.LastLevelCacheIndex, class: c.EfficiencyClass });
            }
            at += info.Size as usize;
        }
        list
    }
}

/// Where background apps go: everything but the cores a game should have. Empty when all cores are equal.
fn slow(all: &[Core]) -> Vec<u32> {
    let pick = |f: &dyn Fn(&Core) -> bool| all.iter().filter(|c| f(c)).map(|c| c.id).collect();
    let (Some(min), Some(max)) = (all.iter().map(|c| c.class).min(), all.iter().map(|c| c.class).max()) else { return vec![] };
    if all.len() < 4 {
        return vec![];
    }
    if min != max {
        // With few fast cores the game needs the middle ones too, so only the slowest are used for the rest.
        let fast = all.iter().filter(|c| c.class == max).count();
        return if fast >= 6 { pick(&|c| c.class != max) } else { pick(&|c| c.class == min) };
    }
    let first = all.iter().map(|c| c.cache).min();
    if all.len() >= 12 { pick(&|c| Some(c.cache) != first) } else { vec![] }
}

fn slow_set() -> &'static [u32] {
    static C: OnceLock<Vec<u32>> = OnceLock::new();
    C.get_or_init(|| slow(&cores()))
}

/// Does this CPU have cores worth keeping free?
pub fn useful() -> bool {
    !slow_set().is_empty()
}

struct Process(HANDLE);
impl Process {
    fn open(pid: u32) -> Result<Self> {
        Ok(Self(unsafe { OpenProcess(PROCESS_SET_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid) }.context("Can't change this app")?))
    }
    fn throttle(&self, control: u32, state: u32) -> Result<()> {
        let s = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ControlMask: control, StateMask: state };
        Ok(unsafe { SetProcessInformation(self.0, ProcessPowerThrottling, &raw const s as *const c_void, size_of_val(&s) as u32) }?)
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Moves a background app to the slower cores and marks it as low-power work.
pub fn keep_off_fast(pid: u32) -> Result<()> {
    let p = Process::open(pid)?;
    if useful() {
        unsafe { SetProcessDefaultCpuSets(p.0, Some(slow_set())) }.ok()?;
    }
    p.throttle(PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_EXECUTION_SPEED)
}

/// Gives the app all cores and normal power back.
pub fn release(pid: u32) {
    if let Ok(p) = Process::open(pid) {
        let _ = unsafe { SetProcessDefaultCpuSets(p.0, None) };
        let _ = p.throttle(0, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cpu(groups: &[(usize, u8, u8)]) -> Vec<Core> {
        groups.iter().flat_map(|&(n, cache, class)| (0..n).map(move |_| (cache, class))).enumerate().map(|(i, (cache, class))| Core { id: i as u32, cache, class }).collect()
    }

    #[test]
    fn picks_the_slow_cores() {
        assert_eq!(slow(&cpu(&[(8, 0, 2), (8, 0, 1), (2, 1, 0)])).len(), 10); // Core Ultra: 4 fast cores with 2 threads
        assert_eq!(slow(&cpu(&[(4, 0, 2), (8, 0, 1), (2, 1, 0)])).len(), 2); // only two fast cores
        assert_eq!(slow(&cpu(&[(16, 0, 0), (16, 1, 0)])), (16..32).collect::<Vec<_>>()); // two core groups
        assert!(slow(&cpu(&[(16, 0, 0)])).is_empty());
        assert!(slow(&[]).is_empty());
    }
}
