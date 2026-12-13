//! Real FPS and frame times from Windows' own event tracing, the same events PresentMon reads.
//! Nothing touches the game, so it's safe with anti-cheat. Needs administrator rights.
use super::wide;
use std::{collections::HashMap, ffi::c_void, sync::{Arc, Mutex}, thread::JoinHandle};
use windows::Win32::System::Diagnostics::Etw::*;
use windows::core::{GUID, PCWSTR, PWSTR};

const DXGI: GUID = GUID::from_u128(0xCA11C036_0102_4A2D_A6AD_F03CFED5D3C9);
const D3D9: GUID = GUID::from_u128(0x783ACA0A_790E_4D7F_8451_AA850511C6B9);
const NAME: &str = "Vector-Frames";
const RING: usize = 16384;
const SECOND: i64 = 10_000_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats { pub fps: f32, pub low1: f32, pub low5: f32, pub frame_ms: f32, pub frames: usize }

struct Ring { t: Box<[i64]>, n: usize }
impl Ring {
    fn new() -> Self { Self { t: vec![0; RING].into_boxed_slice(), n: 0 } }
    fn push(&mut self, v: i64) { self.t[self.n % RING] = v; self.n += 1; }
    fn last(&self) -> i64 { if self.n == 0 { 0 } else { self.t[(self.n - 1) % RING] } }
    fn since(&self, start: i64) -> Vec<i64> {
        let mut v: Vec<i64> = (0..self.n.min(RING)).map(|i| self.t[(self.n - 1 - i) % RING]).take_while(|t| *t >= start).collect();
        v.reverse();
        v
    }
}
type Tracks = Mutex<HashMap<u32, Ring>>;

pub struct Monitor { tracks: Arc<Tracks>, trace: PROCESSTRACE_HANDLE, thread: Option<JoinHandle<()>> }

#[repr(C)]
struct Props { p: EVENT_TRACE_PROPERTIES, name: [u16; 64] }
fn props() -> Props {
    let mut x = Props { p: EVENT_TRACE_PROPERTIES::default(), name: [0; 64] };
    x.p.Wnode.BufferSize = size_of::<Props>() as u32;
    x.p.Wnode.ClientContext = 1; // timestamps from the high-resolution clock
    x.p.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
    x.p.BufferSize = 64;
    x.p.MinimumBuffers = 4;
    x.p.MaximumBuffers = 16;
    x.p.LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
    x.p.FlushTimer = 1;
    x.p.LoggerNameOffset = std::mem::offset_of!(Props, name) as u32;
    x
}
fn stop_session() {
    let (mut p, name) = (props(), wide(NAME));
    unsafe { let _ = ControlTraceW(CONTROLTRACE_HANDLE::default(), PCWSTR(name.as_ptr()), &mut p.p, EVENT_TRACE_CONTROL_STOP); }
}

impl Monitor {
    pub fn start() -> anyhow::Result<Self> {
        stop_session(); // a crash can leave the old one running
        let name = wide(NAME);
        let mut session = CONTROLTRACE_HANDLE::default();
        let mut p = props();
        unsafe {
            StartTraceW(&mut session, PCWSTR(name.as_ptr()), &mut p.p).ok()?;
            for g in [DXGI, D3D9] {
                let _ = EnableTraceEx2(session, &g, EVENT_CONTROL_CODE_ENABLE_PROVIDER.0, TRACE_LEVEL_INFORMATION as u8, u64::MAX, 0, 0, None);
            }
        }
        let tracks: Arc<Tracks> = Arc::default();
        let ctx = Arc::into_raw(tracks.clone()) as usize;
        let mut log = EVENT_TRACE_LOGFILEW { LoggerName: PWSTR(name.as_ptr() as *mut _), ..Default::default() };
        log.Anonymous1.ProcessTraceMode = PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
        log.Anonymous2.EventRecordCallback = Some(on_event);
        log.Context = ctx as *mut c_void;
        let trace = unsafe { OpenTraceW(&mut log) };
        if trace.Value == u64::MAX {
            // SAFETY: gives back the reference handed to the callback above; the trace never opened.
            unsafe { drop(Arc::from_raw(ctx as *const Tracks)); }
            stop_session();
            anyhow::bail!("Windows didn't open the frame trace");
        }
        let thread = std::thread::Builder::new().name("frames".into()).spawn(move || unsafe {
            let _ = ProcessTrace(&[trace], None, None);
            drop(Arc::from_raw(ctx as *const Tracks)); // no more callbacks once ProcessTrace has returned
        })?;
        Ok(Self { tracks, trace, thread: Some(thread) })
    }

    pub fn reset(&self) { if let Ok(mut t) = self.tracks.lock() { t.clear(); } }

    /// The busiest of these processes. None when nothing was drawn for two seconds (paused or in the background).
    pub fn stats(&self, pids: &[u32], window_secs: i64) -> Option<Stats> {
        let t = self.tracks.lock().ok()?;
        let ring = pids.iter().filter_map(|p| t.get(p)).max_by_key(|r| r.n)?;
        let last = ring.last();
        if file_time() - last > 2 * SECOND { return None; }
        let times = ring.since(last - window_secs * SECOND);
        drop(t);
        stats_of(&times)
    }
}

fn stats_of(times: &[i64]) -> Option<Stats> {
    if times.len() < 3 { return None; }
    let last = times[times.len() - 1];
    let mut ms: Vec<f32> = times.windows(2).map(|w| (w[1] - w[0]) as f32 / 10_000.0).collect();
    let avg = ms.iter().sum::<f32>() / ms.len() as f32;
    ms.sort_by(f32::total_cmp);
    let at = |q: f32| ms[((ms.len() as f32 * q).ceil() as usize).clamp(1, ms.len()) - 1].max(0.01);
    let in_last_second = times.iter().filter(|x| last - **x < SECOND).count() as f32;
    Some(Stats { fps: if in_last_second > 1.0 { in_last_second } else { 1000.0 / avg }, low1: 1000.0 / at(0.99), low5: 1000.0 / at(0.95), frame_ms: avg, frames: ms.len() })
}

impl Drop for Monitor {
    fn drop(&mut self) {
        stop_session();
        unsafe { let _ = CloseTrace(self.trace); }
        if let Some(t) = self.thread.take() { let _ = t.join(); }
    }
}

fn file_time() -> i64 {
    let f = unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() };
    (f.dwHighDateTime as i64) << 32 | f.dwLowDateTime as i64
}

unsafe extern "system" fn on_event(rec: *mut EVENT_RECORD) {
    // SAFETY: Windows passes a valid record; UserContext is the Arc kept alive by the trace thread.
    unsafe {
        let h = &(*rec).EventHeader;
        let id = h.EventDescriptor.Id;
        if !(h.ProviderId == DXGI && (id == 42 || id == 55) || h.ProviderId == D3D9 && id == 1) { return; }
        let tracks = &*((*rec).UserContext as *const Tracks);
        let Ok(mut t) = tracks.lock() else { return };
        if t.len() >= 48 && !t.contains_key(&h.ProcessId) {
            let newest = t.values().map(Ring::last).max().unwrap_or(0);
            t.retain(|_, r| newest - r.last() < 10 * SECOND);
        }
        t.entry(h.ProcessId).or_insert_with(Ring::new).push(h.TimeStamp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn steady_frames() {
        let t: Vec<i64> = (0..601).map(|i| i * SECOND / 60).collect();
        let s = stats_of(&t).unwrap();
        assert!((s.fps - 60.0).abs() <= 1.0 && (s.low1 - 60.0).abs() < 0.5 && s.frames == 600);
    }
    #[test]
    fn stutter_shows_in_the_low() {
        let (mut t, mut at) = (vec![0], 0);
        for i in 0..1000 { at += if i % 50 == 0 { SECOND / 20 } else { SECOND / 100 }; t.push(at); }
        let s = stats_of(&t).unwrap();
        assert!(s.fps > 80.0 && s.low1 < 21.0);
    }
    #[test]
    fn ring_wraps() {
        let mut r = Ring::new();
        for i in 0..(RING as i64 + 10) { r.push(i); }
        assert_eq!((r.last(), r.since(RING as i64 + 5).len()), (RING as i64 + 9, 5));
    }
}
