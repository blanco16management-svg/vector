//! What PC this is.
use crate::system::reg;
use super::live;

#[derive(Clone, Debug, Default)]
pub struct Info { pub model: String, pub cpu: String, pub gpus: Vec<String>, pub memory_gb: u64, pub windows: String, pub disk_free: u64, pub disk_total: u64, pub laptop: bool }

pub fn read() -> Info {
    let text = |k: &str, v: &str| reg::text(k, v).unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
    const NT: &str = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    const BIOS: &str = r"HKLM\HARDWARE\DESCRIPTION\System\BIOS";
    let build: u32 = text(NT, "CurrentBuild").parse().unwrap_or(0);
    let (maker, product) = (text(BIOS, "SystemManufacturer"), text(BIOS, "SystemProductName"));
    let model = if product.to_lowercase().starts_with(&maker.to_lowercase()) || maker.is_empty() { product } else { format!("{maker} {product}") };
    let sampler = live::Sampler::new().sample();
    let (mut free, mut total) = (0, 0);
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()) + "\\";
    unsafe { let _ = windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(windows::core::PCWSTR(super::wide(&drive).as_ptr()), None, Some(&mut total), Some(&mut free)); }
    Info {
        model,
        cpu: text(r"HKLM\HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString").replace("(R)", "").replace("(TM)", ""),
        gpus: sampler.gpus.iter().map(|g| g.name.replace("(R)", "")).collect(),
        memory_gb: { let gb = sampler.mem_total.div_ceil(1 << 30); gb + gb % 2 },
        windows: format!("Windows {} {} (build {build})", if build >= 22000 { 11 } else { 10 }, text(NT, "DisplayVersion")),
        disk_free: free, disk_total: total, laptop: sampler.battery.is_some(),
    }
}
