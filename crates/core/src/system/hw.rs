//! What this PC has: decides which tweaks make sense here. Cached, because hardware doesn't change while running.
use super::reg;
use std::{ffi::c_void, sync::OnceLock};
use windows::{
    core::{BSTR, HSTRING},
    Win32::{
        Foundation::{CloseHandle, LUID},
        Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE},
        Storage::FileSystem::{CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING},
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
            },
            Ioctl::{
                PropertyStandardQuery, StorageDeviceProperty, StorageDeviceSeekPenaltyProperty, DEVICE_SEEK_PENALTY_DESCRIPTOR, IOCTL_STORAGE_QUERY_PROPERTY,
                STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_ID, STORAGE_PROPERTY_QUERY,
            },
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
            Wmi::{IWbemLocator, WbemLocator, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY},
            IO::DeviceIoControl,
        },
    },
};

fn cached<T: Copy>(cell: &OnceLock<T>, f: impl FnOnce() -> T) -> T {
    *cell.get_or_init(f)
}

/// 19041 and up is Windows 10 2004, 22000 and up is Windows 11.
pub fn windows_build() -> u32 {
    static C: OnceLock<u32> = OnceLock::new();
    cached(&C, || reg::text(r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion", "CurrentBuild").and_then(|b| b.parse().ok()).unwrap_or(0))
}

pub fn windows_11() -> bool {
    windows_build() >= 22000
}

/// A 16 GB PC reports about 15.7 GB usable, so the line is a bit lower.
pub fn plenty_of_ram() -> bool {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { GlobalMemoryStatusEx(&mut m) }.is_ok() && m.ullTotalPhys >= 15 << 30
}

/// Is Windows on an SSD? Unknown counts as no.
pub fn system_ssd() -> bool {
    static C: OnceLock<bool> = OnceLock::new();
    cached(&C, || {
        const NVME: i32 = 17;
        let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        // No access rights are needed to ask for these properties, so this works without administrator.
        let Ok(h) = (unsafe {
            CreateFileW(&HSTRING::from(format!(r"\\.\{drive}")), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None)
        }) else {
            return false;
        };
        fn ask<T: Default>(h: windows::Win32::Foundation::HANDLE, id: STORAGE_PROPERTY_ID) -> Option<T> {
            let q = STORAGE_PROPERTY_QUERY { PropertyId: id, QueryType: PropertyStandardQuery, ..Default::default() };
            let mut out = T::default();
            let (inp, outp) = (Some(&raw const q as *const c_void), Some(&raw mut out as *mut c_void));
            unsafe { DeviceIoControl(h, IOCTL_STORAGE_QUERY_PROPERTY, inp, size_of_val(&q) as u32, outp, size_of::<T>() as u32, None, None) }.ok()?;
            Some(out)
        }
        let no_seek = ask::<DEVICE_SEEK_PENALTY_DESCRIPTOR>(h, StorageDeviceSeekPenaltyProperty).map(|d| !d.IncursSeekPenalty);
        let nvme = ask::<STORAGE_DEVICE_DESCRIPTOR>(h, StorageDeviceProperty).is_some_and(|d| d.BusType.0 == NVME);
        let _ = unsafe { CloseHandle(h) };
        no_seek.unwrap_or(nvme)
    })
}

/// The real graphics cards (no software or remote ones).
fn gpus() -> &'static [LUID] {
    static C: OnceLock<Vec<LUID>> = OnceLock::new();
    C.get_or_init(|| unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return vec![] };
        let mut seen: Vec<((u32, u32, u32), LUID)> = vec![];
        for d in (0..).map_while(|i| factory.EnumAdapters1(i).ok()).filter_map(|a| a.GetDesc1().ok()) {
            // Some drivers list the same card once per screen.
            let card = (d.VendorId, d.DeviceId, d.SubSysId);
            const MICROSOFT: u32 = 0x1414;
            if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0 && d.VendorId != MICROSOFT && !seen.iter().any(|s| s.0 == card) {
                seen.push((card, d.AdapterLuid));
            }
        }
        seen.into_iter().map(|s| s.1).collect()
    })
}

pub fn several_gpus() -> bool {
    gpus().len() > 1
}

/// Can any graphics card do hardware-accelerated scheduling? Asks the display kernel, the same way Windows Settings does.
pub fn gpu_scheduling_supported() -> bool {
    #[repr(C)]
    #[derive(Default)]
    struct Open {
        luid: LUID,
        adapter: u32,
    }
    #[repr(C)]
    struct Query {
        adapter: u32,
        kind: i32,
        data: *mut c_void,
        size: u32,
    }
    #[allow(clashing_extern_declarations)] // the engine reads temperatures with its own layout of the same structures
    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn D3DKMTOpenAdapterFromLuid(p: *mut Open) -> i32;
        fn D3DKMTQueryAdapterInfo(p: *mut Query) -> i32;
        fn D3DKMTCloseAdapter(p: *const u32) -> i32;
    }
    const WDDM_2_7_CAPS: i32 = 70;
    static C: OnceLock<bool> = OnceLock::new();
    cached(&C, || {
        gpus().iter().any(|luid| unsafe {
            let mut open = Open { luid: *luid, adapter: 0 };
            if D3DKMTOpenAdapterFromLuid(&mut open) != 0 {
                return false;
            }
            let mut caps = 0u32;
            let status = D3DKMTQueryAdapterInfo(&mut Query { adapter: open.adapter, kind: WDDM_2_7_CAPS, data: &raw mut caps as _, size: 4 });
            D3DKMTCloseAdapter(&open.adapter);
            status == 0 && caps & 1 == 1
        })
    })
}

/// Any real printer? The built-in PDF, XPS, OneNote and fax ones don't count.
pub fn has_printer() -> bool {
    const PRINTERS: &str = r"HKLM\SYSTEM\CurrentControlSet\Control\Print\Printers";
    if !reg::key_exists(PRINTERS) {
        return true; // can't tell: keep printing working
    }
    let built_in = |name: &String| {
        let port = reg::text(&format!(r"{PRINTERS}\{name}"), "Port").unwrap_or_default().to_uppercase();
        let name = name.to_uppercase();
        ["PDF", "XPS", "ONENOTE", "FAX"].iter().any(|k| name.contains(k)) || ["PORTPROMPT", "NUL", "SHRFAX"].iter().any(|k| port.starts_with(k))
    };
    reg::subkeys(PRINTERS).iter().any(|n| !built_in(n)) || !reg::subkeys(r"HKCU\Printers\Connections").is_empty()
}

/// One number from a WMI query, for the few settings Windows shows nowhere else.
pub(crate) fn wmi_number(namespace: &str, query: &str, property: &str) -> Option<u32> {
    unsafe {
        let init = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = (|| {
            let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
            let none = BSTR::new();
            let service = locator.ConnectServer(&BSTR::from(namespace), &none, &none, &none, 0, &none, None).ok()?;
            const NTLM: u32 = 10;
            CoSetProxyBlanket(&service, NTLM, 0, None, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE, None, EOAC_NONE).ok()?;
            let rows = service.ExecQuery(&BSTR::from("WQL"), &BSTR::from(query), WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY, None).ok()?;
            let (mut row, mut got) = ([None], 0);
            rows.Next(5000, &mut row, &mut got).ok().ok()?;
            let mut v = Default::default();
            row[0].take()?.Get(&HSTRING::from(property), 0, &mut v, None, None).ok()?;
            u32::try_from(&v).ok()
        })();
        if init {
            CoUninitialize();
        }
        result
    }
}
