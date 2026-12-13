//! Live numbers for the UI and the overlay. Counters are added by their English names, so any Windows language works.
use super::wide;
use std::{collections::HashMap, time::Instant};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::System::{Performance::*, Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS}, SystemInformation::*, Threading::GetSystemTimes};
use windows::core::PCWSTR;

#[derive(Clone, Debug, Default)]
pub struct Gpu { pub name: String, pub load: f32, pub temp: Option<f32>, pub fan: Option<u32>, pub vram_used: u64, pub vram_total: u64, luid: (u32, i32) }

#[derive(Clone, Debug, Default)]
pub struct Sample {
    pub cpu: f32,
    pub cpu_mhz: f32,
    pub cpu_temp: Option<f32>,
    /// Below 100 the CPU is being held back by heat or power.
    pub cpu_limit: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub gpus: Vec<Gpu>,
    pub disk_read: f64,
    pub disk_write: f64,
    pub disk_active: f32,
    pub net_down: f64,
    pub net_up: f64,
    pub battery: Option<u8>,
    pub on_battery: bool,
}
impl Sample {
    pub fn mem_pct(&self) -> f32 { if self.mem_total == 0 { 0.0 } else { self.mem_used as f32 / self.mem_total as f32 * 100.0 } }
    /// The GPU that is working hardest, which is the one a game uses.
    pub fn gpu(&self) -> Option<&Gpu> { self.gpus.iter().max_by(|a, b| a.load.total_cmp(&b.load).then(a.vram_total.cmp(&b.vram_total))) }
}

pub fn memory() -> (u64, u64) {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { let _ = GlobalMemoryStatusEx(&mut m); }
    (m.ullTotalPhys - m.ullAvailPhys, m.ullTotalPhys)
}

struct Query { q: PDH_HQUERY, perf: PDH_HCOUNTER, freq: PDH_HCOUNTER, limit: PDH_HCOUNTER, read: PDH_HCOUNTER, write: PDH_HCOUNTER, idle: PDH_HCOUNTER, heat: PDH_HCOUNTER, gpu: PDH_HCOUNTER, vram: PDH_HCOUNTER }
// SAFETY: PDH queries may be used from any thread as long as it's one at a time, which &mut self guarantees.
unsafe impl Send for Sampler {}

pub struct Sampler { q: Query, times: (u64, u64), net: (u64, u64), at: Instant, gpus: Vec<Gpu>, ticks: u32 }
impl Drop for Sampler { fn drop(&mut self) { unsafe { PdhCloseQuery(self.q.q); } } }

impl Default for Sampler { fn default() -> Self { Self::new() } }
impl Sampler {
    pub fn new() -> Self {
        let mut q = PDH_HQUERY::default();
        unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut q); }
        let add = |path: &str| { let mut c = PDH_HCOUNTER::default(); unsafe { PdhAddEnglishCounterW(q, PCWSTR(wide(path).as_ptr()), 0, &mut c); } c };
        let query = Query {
            q,
            perf: add(r"\Processor Information(_Total)\% Processor Performance"),
            freq: add(r"\Processor Information(_Total)\Processor Frequency"),
            limit: add(r"\Processor Information(_Total)\% Performance Limit"),
            read: add(r"\PhysicalDisk(_Total)\Disk Read Bytes/sec"),
            write: add(r"\PhysicalDisk(_Total)\Disk Write Bytes/sec"),
            idle: add(r"\PhysicalDisk(_Total)\% Idle Time"),
            heat: add(r"\Thermal Zone Information(*)\High Precision Temperature"),
            gpu: add(r"\GPU Engine(*engtype_3D)\Utilization Percentage"),
            vram: add(r"\GPU Adapter Memory(*)\Dedicated Usage"),
        };
        unsafe { PdhCollectQueryData(q); }
        Self { q: query, times: times(), net: net(), at: Instant::now(), gpus: adapters(), ticks: 0 }
    }

    pub fn sample(&mut self) -> Sample {
        unsafe { PdhCollectQueryData(self.q.q); }
        let (idle, total) = times();
        let (di, dt) = (idle.wrapping_sub(self.times.0), total.wrapping_sub(self.times.1));
        self.times = (idle, total);
        let secs = self.at.elapsed().as_secs_f64().max(0.05);
        self.at = Instant::now();
        let (rx, tx) = net();
        let (down, up) = (rx.saturating_sub(self.net.0) as f64 / secs, tx.saturating_sub(self.net.1) as f64 / secs);
        self.net = (rx, tx);

        let key = |s: &str| s.to_lowercase().find("luid_").and_then(|i| s.get(i + 5..i + 26)).map(str::to_lowercase);
        let mut load: HashMap<String, f64> = HashMap::new();
        for (n, v) in list(self.q.gpu) { if let Some(k) = key(&n) { *load.entry(k).or_default() += v; } }
        let mut vram: HashMap<String, f64> = HashMap::new();
        for (n, v) in list(self.q.vram) { if let Some(k) = key(&n) { *vram.entry(k).or_default() += v; } }
        let read_heat = self.ticks.is_multiple_of(2);
        self.ticks += 1;
        for g in &mut self.gpus {
            let k = format!("0x{:08x}_0x{:08x}", g.luid.1 as u32, g.luid.0);
            g.load = load.get(&k).copied().unwrap_or(0.0).clamp(0.0, 100.0) as f32;
            g.vram_used = vram.get(&k).copied().unwrap_or(0.0) as u64;
            if read_heat { (g.temp, g.fan) = sensors(g.luid); }
        }
        let heat = list(self.q.heat).into_iter().map(|(_, k)| k / 10.0 - 273.15).filter(|c| (15.0..115.0).contains(c)).fold(f64::NAN, f64::max);
        let mhz = value(self.q.perf) / 100.0 * value(self.q.freq);
        let (mem_used, mem_total) = memory();
        let mut p = SYSTEM_POWER_STATUS::default();
        unsafe { let _ = GetSystemPowerStatus(&mut p); }
        Sample {
            cpu: if dt == 0 { 0.0 } else { (100.0 * dt.saturating_sub(di) as f64 / dt as f64) as f32 },
            cpu_mhz: if (200.0..8000.0).contains(&mhz) { mhz as f32 } else { 0.0 },
            cpu_temp: (!heat.is_nan()).then_some(heat as f32),
            cpu_limit: match value(self.q.limit) { v if v > 0.0 => v as f32, _ => 100.0 },
            mem_used, mem_total,
            gpus: self.gpus.clone(),
            disk_read: value(self.q.read), disk_write: value(self.q.write), disk_active: (100.0 - value(self.q.idle)).clamp(0.0, 100.0) as f32,
            net_down: down, net_up: up,
            battery: (p.BatteryFlag & 128 == 0 && p.BatteryLifePercent <= 100).then_some(p.BatteryLifePercent),
            on_battery: p.ACLineStatus == 0,
        }
    }
}

fn value(c: PDH_HCOUNTER) -> f64 {
    let mut v = PDH_FMT_COUNTERVALUE::default();
    unsafe { if PdhGetFormattedCounterValue(c, PDH_FMT_DOUBLE, None, &mut v) == 0 && v.CStatus <= 1 { v.Anonymous.doubleValue } else { 0.0 } }
}

fn list(c: PDH_HCOUNTER) -> Vec<(String, f64)> {
    unsafe {
        let (mut bytes, mut n) = (0u32, 0u32);
        PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &mut bytes, &mut n, None);
        if bytes == 0 { return vec![]; }
        let mut buf = vec![0u64; bytes as usize / 8 + 1];
        let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        if PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &mut bytes, &mut n, Some(items)) != 0 { return vec![]; }
        std::slice::from_raw_parts(items, n as usize).iter().filter(|i| i.FmtValue.CStatus <= 1)
            .map(|i| (i.szName.to_string().unwrap_or_default(), i.FmtValue.Anonymous.doubleValue)).collect()
    }
}

fn times() -> (u64, u64) {
    let (mut i, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe { let _ = GetSystemTimes(Some(&mut i), Some(&mut k), Some(&mut u)); }
    let f = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
    (f(i), f(k) + f(u))
}

/// Bytes in and out over real network cards (filters and virtual switches would count the same bytes twice).
fn net() -> (u64, u64) {
    unsafe {
        let mut t: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if GetIfTable2(&mut t).is_err() || t.is_null() { return (0, 0); }
        let rows = std::slice::from_raw_parts((*t).Table.as_ptr(), (*t).NumEntries as usize);
        let sum = rows.iter().filter(|r| r.OperStatus == IfOperStatusUp && r.InterfaceAndOperStatusFlags._bitfield & 1 == 1)
            .fold((0, 0), |(a, b), r| (a + r.InOctets, b + r.OutOctets));
        FreeMibTable(t.cast());
        sum
    }
}

fn adapters() -> Vec<Gpu> {
    let mut out = vec![];
    unsafe {
        let Ok(f) = CreateDXGIFactory1::<IDXGIFactory1>() else { return out };
        for i in 0.. {
            let Ok(a) = f.EnumAdapters1(i) else { break };
            let Ok(d) = a.GetDesc1() else { continue };
            if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 { continue; }
            let end = d.Description.iter().position(|c| *c == 0).unwrap_or(d.Description.len());
            let luid = (d.AdapterLuid.LowPart, d.AdapterLuid.HighPart);
            if out.iter().any(|g: &Gpu| g.luid == luid) { continue; }
            out.push(Gpu { name: String::from_utf16_lossy(&d.Description[..end]), vram_total: d.DedicatedVideoMemory as u64, luid, ..Default::default() });
        }
    }
    out
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn D3DKMTOpenAdapterFromLuid(a: *mut [u32; 3]) -> i32;
    fn D3DKMTQueryAdapterInfo(q: *mut KmtQuery) -> i32;
    fn D3DKMTCloseAdapter(a: *const u32) -> i32;
}
#[repr(C)]
struct KmtQuery { adapter: u32, kind: i32, data: *mut u8, size: u32 }

/// Temperature and fan for any GPU brand, the same source Task Manager uses.
fn sensors((low, high): (u32, i32)) -> (Option<f32>, Option<u32>) {
    unsafe {
        let mut open = [low, high as u32, 0];
        if D3DKMTOpenAdapterFromLuid(&mut open) != 0 { return (None, None); }
        let mut buf = [0u64; 8];
        let mut q = KmtQuery { adapter: open[2], kind: 62, data: buf.as_mut_ptr().cast(), size: 64 };
        let ok = D3DKMTQueryAdapterInfo(&mut q) == 0;
        D3DKMTCloseAdapter(&open[2]);
        if !ok { return (None, None); }
        let (fan, temp) = (buf[6] as u32, buf[7] as u32);
        ((1..1500).contains(&temp).then_some(temp as f32 / 10.0), (fan > 0).then_some(fan))
    }
}
