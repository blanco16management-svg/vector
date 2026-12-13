//! One cheap system call that lists every process with CPU time, memory and I/O, plus the few things we do to processes.
use std::{collections::HashMap, ffi::c_void, path::PathBuf, time::Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::{ProcessStatus::EmptyWorkingSet, Threading::*};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PWSTR};

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: i32, buf: *mut c_void, len: u32, needed: *mut u32) -> i32;
    fn NtSetSystemInformation(class: i32, buf: *const c_void, len: u32) -> i32;
}

#[derive(Clone, Debug)]
pub struct Proc {
    pub pid: u32,
    pub session: u32,
    pub name: String,
    /// Share of the whole CPU since the last snapshot, 0 to 100.
    pub cpu: f32,
    pub memory: u64,
    /// Bytes per second read and written.
    pub io: f64,
}

#[derive(Default)]
pub struct Snapshotter { prev: HashMap<(u32, i64), (i64, u64)>, at: Option<Instant>, buf: Vec<u64> }

impl Snapshotter {
    pub fn take(&mut self) -> Vec<Proc> {
        if self.buf.is_empty() { self.buf = vec![0; 64 * 1024]; }
        loop {
            let mut need = 0;
            let len = (self.buf.len() * 8) as u32;
            // SAFETY: the buffer is 8-byte aligned and len is its real size.
            let r = unsafe { NtQuerySystemInformation(5, self.buf.as_mut_ptr().cast(), len, &mut need) };
            if r == 0 { break; }
            if r != 0xC000_0004u32 as i32 { return vec![]; }
            self.buf = vec![0; need as usize / 8 + 8192];
        }
        let secs = self.at.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0);
        self.at = Some(Instant::now());
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
        let mut next = HashMap::with_capacity(self.prev.len() + 16);
        let mut out = Vec::with_capacity(self.prev.len() + 16);
        let base = self.buf.as_ptr().cast::<u8>();
        let mut at = 0usize;
        loop {
            // SAFETY: the kernel wrote a chain of SYSTEM_PROCESS_INFORMATION records into buf; offsets are the x64 layout.
            unsafe {
                let p = base.add(at);
                let rd = |o: usize| p.add(o).cast::<i64>().read_unaligned();
                let rd32 = |o: usize| p.add(o).cast::<u32>().read_unaligned();
                let (pid, created, busy) = (rd(80) as u32, rd(32), rd(40) + rd(48));
                let io = (rd(232) + rd(240)) as u64;
                let (len, ptr) = (p.add(56).cast::<u16>().read_unaligned() as usize / 2, rd(64) as *const u16);
                if pid != 0 {
                    let name = if ptr.is_null() { String::new() } else { String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len)) };
                    let (cpu, rate) = match self.prev.get(&(pid, created)) {
                        Some((b, i)) if secs > 0.05 => (((busy - b) as f64 / 1e7 / secs / cores * 100.0).clamp(0.0, 100.0), io.saturating_sub(*i) as f64 / secs),
                        _ => (0.0, 0.0),
                    };
                    next.insert((pid, created), (busy, io));
                    out.push(Proc { pid, session: rd32(100), name, cpu: cpu as f32, memory: rd(144) as u64, io: rate });
                }
                match rd32(0) { 0 => break, n => at += n as usize }
            }
        }
        self.prev = next;
        out
    }
}

struct Handle(HANDLE);
impl Drop for Handle { fn drop(&mut self) { unsafe { let _ = CloseHandle(self.0); } } }
fn open(pid: u32, rights: PROCESS_ACCESS_RIGHTS) -> Option<Handle> { unsafe { OpenProcess(rights, false, pid).ok().map(Handle) } }

pub fn path(pid: u32) -> Option<PathBuf> {
    let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    unsafe { QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).ok()? };
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
}

pub fn priority(pid: u32) -> Option<u32> {
    let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    match unsafe { GetPriorityClass(h.0) } { 0 => None, p => Some(p) }
}

pub fn set_priority(pid: u32, class: PROCESS_CREATION_FLAGS) -> bool {
    open(pid, PROCESS_SET_INFORMATION).is_some_and(|h| unsafe { SetPriorityClass(h.0, class).is_ok() })
}

/// Windows Efficiency mode: the process runs on efficient cores at a lower clock.
pub fn set_eco(pid: u32, on: bool) -> bool {
    let Some(h) = open(pid, PROCESS_SET_INFORMATION) else { return false };
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: if on { PROCESS_POWER_THROTTLING_EXECUTION_SPEED } else { 0 },
        StateMask: if on { PROCESS_POWER_THROTTLING_EXECUTION_SPEED } else { 0 },
    };
    unsafe { SetProcessInformation(h.0, ProcessPowerThrottling, (&raw const state).cast(), size_of_val(&state) as u32).is_ok() }
}

/// Hands memory an idle app isn't using back to Windows. The app keeps working; pages come back when it needs them.
pub fn trim(pid: u32) -> bool {
    open(pid, PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION).is_some_and(|h| unsafe { EmptyWorkingSet(h.0).is_ok() })
}

/// Empties the standby list, so a game that is starting doesn't have to wait for Windows to recycle old cache.
pub fn purge_standby() -> bool {
    crate::engine::host::enable_privilege("SeProfileSingleProcessPrivilege");
    let cmd: i32 = 4; // MemoryPurgeStandbyList
    unsafe { NtSetSystemInformation(80, (&raw const cmd).cast(), 4) == 0 }
}

pub fn foreground() -> Option<(HWND, u32)> {
    unsafe {
        let h = GetForegroundWindow();
        if h.is_invalid() { return None; }
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        (pid != 0).then_some((h, pid))
    }
}

/// Every visible top-level window, by process.
pub fn windows_by_pid() -> HashMap<u32, Vec<isize>> {
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        // SAFETY: l is the map owned by the caller for the duration of EnumWindows.
        unsafe {
            if IsWindowVisible(h).as_bool() && GetWindow(h, GW_OWNER).is_err() && GetWindowTextLengthW(h) > 0 {
                let mut pid = 0;
                GetWindowThreadProcessId(h, Some(&mut pid));
                (*(l.0 as *mut HashMap<u32, Vec<isize>>)).entry(pid).or_default().push(h.0 as isize);
            }
        }
        true.into()
    }
    let mut map = HashMap::new();
    unsafe { let _ = EnumWindows(Some(each), LPARAM(&raw mut map as isize)); }
    map
}

/// Asks nicely first (like pressing X), then ends what's left after `wait_ms`. Returns false if something stayed open.
pub fn close_app(exe_name: &str, wait_ms: u64, force: bool) -> bool {
    let pids = || Snapshotter::default().take().into_iter().filter(|p| p.name.eq_ignore_ascii_case(exe_name)).map(|p| p.pid).collect::<Vec<_>>();
    let first = pids();
    let windows = windows_by_pid();
    for h in first.iter().filter_map(|p| windows.get(p)).flatten() {
        unsafe { let _ = PostMessageW(Some(HWND(*h as *mut c_void)), WM_CLOSE, WPARAM(0), LPARAM(0)); }
    }
    let end = Instant::now() + std::time::Duration::from_millis(wait_ms);
    while Instant::now() < end && !pids().is_empty() { std::thread::sleep(std::time::Duration::from_millis(150)); }
    if force { for pid in pids() { kill(pid); } std::thread::sleep(std::time::Duration::from_millis(100)); }
    pids().is_empty()
}

pub fn kill(pid: u32) -> bool { open(pid, PROCESS_TERMINATE).is_some_and(|h| unsafe { TerminateProcess(h.0, 1).is_ok() }) }
