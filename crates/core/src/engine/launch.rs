//! Starting the window: one at a time, with the rights it needs.
use super::wide;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::*};
use windows::core::{PCWSTR, w};

/// False when a window is already open. That one comes to the front instead.
pub fn first_window() -> bool {
    unsafe {
        // Kept until the process ends on purpose.
        let held = CreateMutexW(None, true, w!("Local\\VectorUi"));
        if held.is_ok() && GetLastError() != ERROR_ALREADY_EXISTS { return true; }
        // By its class too: an Explorer window for a folder called Vector has the same title.
        if let Ok(h) = FindWindowW(w!("Zed::Window"), w!("Vector")).or_else(|_| FindWindowW(None, w!("Vector"))) {
            if IsIconic(h).as_bool() { let _ = ShowWindow(h, SW_RESTORE); }
            let _ = SetForegroundWindow(h);
        }
        false
    }
}

/// Starts this program again as administrator. False when the person said no.
pub fn as_admin(args: &[String]) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let args = args.iter().map(|a| format!("\"{a}\"")).collect::<Vec<_>>().join(" ");
    unsafe { ShellExecuteW(None, w!("runas"), PCWSTR(wide(&exe.to_string_lossy()).as_ptr()), PCWSTR(wide(&args).as_ptr()), None, SW_SHOWNORMAL).0 as isize > 32 }
}

pub fn message(text: &str, detail: &str) {
    unsafe { MessageBoxW(None, PCWSTR(wide(&format!("{text}\n\n{detail}")).as_ptr()), w!("Vector"), MB_OK | MB_ICONERROR); }
}
