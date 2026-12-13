//! Windows services through the service manager.
use anyhow::{Context, Result};
use std::time::{Duration, Instant};
use windows::{
    core::HSTRING,
    Win32::System::Services::{
        CloseServiceHandle, ControlService, OpenSCManagerW, OpenServiceW, QueryServiceStatus, StartServiceW, SC_HANDLE, SC_MANAGER_CONNECT, SERVICE_CONTROL_STOP,
        SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START, SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE, SERVICE_STOP, SERVICE_STOPPED,
    },
};

struct Handle(SC_HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

fn open(name: &str, access: u32) -> windows::core::Result<Handle> {
    unsafe {
        let manager = Handle(OpenSCManagerW(None, None, SC_MANAGER_CONNECT)?);
        Ok(Handle(OpenServiceW(manager.0, &HSTRING::from(name), access)?))
    }
}

fn state(h: &Handle) -> Option<SERVICE_STATUS_CURRENT_STATE> {
    let mut s = SERVICE_STATUS::default();
    unsafe { QueryServiceStatus(h.0, &mut s) }.ok()?;
    Some(s.dwCurrentState)
}

/// None when the service doesn't exist or can't be asked.
pub fn running(name: &str) -> Option<bool> {
    state(&open(name, SERVICE_QUERY_STATUS).ok()?).map(|s| s == SERVICE_RUNNING)
}

/// Asks the service to stop and gives it up to `wait` to do so.
pub fn stop(name: &str, wait: Duration) -> Result<()> {
    let h = open(name, SERVICE_STOP | SERVICE_QUERY_STATUS).with_context(|| format!("Can't open the {name} service"))?;
    if state(&h) == Some(SERVICE_STOPPED) {
        return Ok(());
    }
    unsafe { ControlService(h.0, SERVICE_CONTROL_STOP, &mut SERVICE_STATUS::default()) }.with_context(|| format!("Can't stop the {name} service"))?;
    let until = Instant::now() + wait;
    while state(&h) != Some(SERVICE_STOPPED) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Doesn't wait for it to finish starting. Starting a running service is fine.
pub fn start(name: &str) -> Result<()> {
    let h = open(name, SERVICE_START | SERVICE_QUERY_STATUS).with_context(|| format!("Can't open the {name} service"))?;
    if state(&h) == Some(SERVICE_RUNNING) {
        return Ok(());
    }
    unsafe { StartServiceW(h.0, None) }.with_context(|| format!("Can't start the {name} service"))
}
