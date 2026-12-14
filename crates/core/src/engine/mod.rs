//! The background process: keeps the PC smooth, handles games, draws the overlay. No UI framework is loaded here.
pub mod activity;
pub mod audio;
pub mod autostart;
pub mod fps;
pub mod host;
pub mod info;
pub mod install;
pub mod launch;
pub mod live;
pub mod maintenance;
pub mod names;
pub mod overlay;
pub mod procs;
pub mod session;
pub mod smooth;
pub mod state;
pub mod update;

/// Wide, zero-terminated copy for Win32 calls.
pub(crate) fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }
/// When Windows started, in the same seconds as `now`. A shutdown with fast startup doesn't count, because drivers and the kernel live on.
pub fn booted() -> i64 { now() - unsafe { windows::Win32::System::SystemInformation::GetTickCount64() } as i64 / 1000 }
pub fn now() -> i64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0) }
