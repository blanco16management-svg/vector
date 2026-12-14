//! The background process itself: tray icon, hotkey, and one worker thread that does everything else.
use super::{fps, live, maintenance, now, overlay, procs, session, smooth::Smoother, state::EngineState, wide};
use crate::settings::{Engine, Settings};
use crate::system::optimize;
use std::{path::Path, sync::{OnceLock, mpsc}, time::{Duration, Instant}};
use windows::Win32::Foundation::*;
use windows::Win32::Security::*;
use windows::Win32::System::{LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW}, SystemInformation::GetLocalTime, Threading::*};
use windows::Win32::UI::{Accessibility::{HWINEVENTHOOK, SetWinEventHook}, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*};
use windows::core::{PCSTR, PCWSTR, w};

const CLASS: PCWSTR = w!("VectorEngine");
const TRAY: u32 = WM_APP + 10;
const RELOAD: u32 = WM_APP + 11;
const QUIT: u32 = WM_APP + 12;
const OPEN: u32 = WM_APP + 13;
const HOTKEY_ON: u32 = WM_APP + 14;
const HOTKEY_OFF: u32 = WM_APP + 15;
const NOTIFY: u32 = WM_APP + 16;
const RESUME: u32 = WM_APP + 17;
const TIP: u32 = WM_APP + 18;

enum Cmd { Wake, Reload, ToggleOverlay, Pause(Option<Instant>), Quit }
static TX: OnceLock<mpsc::Sender<Cmd>> = OnceLock::new();
static PAUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn send(c: Cmd) { if let Some(t) = TX.get() { let _ = t.send(c); } }

// ---------- for the window process ----------
fn find() -> Option<HWND> { unsafe { FindWindowW(CLASS, PCWSTR::null()).ok() } }
fn post(m: u32) -> bool { find().is_some_and(|h| unsafe { PostMessageW(Some(h), m, WPARAM(0), LPARAM(0)).is_ok() }) }
pub fn running() -> bool { find().is_some() }
/// Settings changed: the engine reads them again.
pub fn reload() { post(RELOAD); }
/// Asks a running engine to open the window. It's already elevated, so there's no permission prompt.
pub fn ask_to_open() -> bool { post(OPEN) }
/// Ends a pause that was started from the tray.
pub fn resume() { post(RESUME); }
pub fn start(exe: &Path) { if !running() { let _ = std::process::Command::new(exe).arg("--engine").spawn(); } }
/// Waits until the engine has put everything back and left.
pub fn stop() -> bool {
    if !post(QUIT) { return true; }
    let end = Instant::now() + Duration::from_secs(20);
    while running() && Instant::now() < end { std::thread::sleep(Duration::from_millis(100)); }
    !running()
}

pub fn enable_privilege(name: &str) -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token).is_err() { return false; }
        let mut tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, ..Default::default() };
        tp.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
        let n = wide(name);
        let ok = LookupPrivilegeValueW(PCWSTR::null(), PCWSTR(n.as_ptr()), &mut tp.Privileges[0].Luid).is_ok() && AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None).is_ok();
        let _ = CloseHandle(token);
        ok
    }
}

pub fn elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() { return false; }
        let (mut e, mut n) = (TOKEN_ELEVATION::default(), 0);
        let ok = GetTokenInformation(token, TokenElevation, Some((&raw mut e).cast()), size_of::<TOKEN_ELEVATION>() as u32, &mut n).is_ok();
        let _ = CloseHandle(token);
        ok && e.TokenIsElevated != 0
    }
}

/// A fullscreen app or presentation is up, so nothing may pop up now.
fn busy() -> bool { unsafe { SHQueryUserNotificationState().is_ok_and(|s| matches!(s, QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE)) } }

// ---------- the engine process ----------
pub fn run() {
    unsafe {
        let Ok(_mutex) = CreateMutexW(None, true, w!("Local\\VectorEngine")) else { return };
        if GetLastError() == ERROR_ALREADY_EXISTS { return; }
        session::recover();
        procs::set_eco(GetCurrentProcessId(), true);
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        dark_menus();
        let Ok(module) = GetModuleHandleW(None) else { return };
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: module.into(), lpszClassName: CLASS, ..Default::default() });
        // A normal (not message-only) window, so it hears about sign-out and Explorer restarts.
        let Ok(hwnd) = CreateWindowExW(WS_EX_TOOLWINDOW, CLASS, w!(""), WS_POPUP, 0, 0, 0, 0, None, None, Some(module.into()), None) else { return };
        let _ = ChangeWindowMessageFilterEx(hwnd, OPEN, MSGFLT_ALLOW, None);
        tray(hwnd, NIM_ADD, None);
        let (tx, rx) = mpsc::channel();
        let _ = TX.set(tx);
        let h = hwnd.0 as isize;
        let worker = std::thread::Builder::new().name("engine".into()).spawn(move || { work(rx, h); let _ = PostMessageW(Some(HWND(h as _)), WM_CLOSE, WPARAM(0), LPARAM(0)); });
        let _hook = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(on_foreground), 0, 0, WINEVENT_OUTOFCONTEXT);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() { DispatchMessageW(&msg); }
        send(Cmd::Quit);
        if let Ok(w) = worker { let _ = w.join(); }
    }
}

unsafe extern "system" fn on_foreground(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) { send(Cmd::Wake); }

unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    static TASKBAR: OnceLock<u32> = OnceLock::new();
    unsafe {
        match m {
            RELOAD => send(Cmd::Reload),
            QUIT => send(Cmd::Quit),
            RESUME => send(Cmd::Pause(None)),
            TIP => tray(h, NIM_MODIFY, None),
            OPEN => open_window(),
            HOTKEY_ON => { if RegisterHotKey(Some(h), 1, MOD_ALT | MOD_NOREPEAT, 0x46).is_err() { let _ = RegisterHotKey(Some(h), 1, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 0x46); } }
            HOTKEY_OFF => { let _ = UnregisterHotKey(Some(h), 1); }
            WM_HOTKEY => send(Cmd::ToggleOverlay),
            NOTIFY => { let t = Box::from_raw(lp.0 as *mut (String, String)); tray(h, NIM_MODIFY, Some(&t)); }
            TRAY => match lp.0 as u32 { WM_LBUTTONUP | NIN_BALLOONUSERCLICK => open_window(), WM_RBUTTONUP | WM_CONTEXTMENU => menu(h), _ => {} },
            // Windows is shutting down: put game settings back while there's still time.
            WM_ENDSESSION if wp.0 != 0 => { send(Cmd::Quit); std::thread::sleep(Duration::from_secs(3)); }
            WM_DESTROY => { tray(h, NIM_DELETE, None); PostQuitMessage(0); }
            _ => {
                if m == *TASKBAR.get_or_init(|| RegisterWindowMessageW(w!("TaskbarCreated"))) { tray(h, NIM_ADD, None); }
                return DefWindowProcW(h, m, wp, lp);
            }
        }
        LRESULT(0)
    }
}

fn open_window() { if let Ok(e) = std::env::current_exe() { let _ = std::process::Command::new(e).spawn(); } }

fn put(dst: &mut [u16], s: &str) { for (d, c) in dst.iter_mut().zip(s.encode_utf16().take(120).chain([0])) { *d = c; } }

/// What the icon says when you point at it.
static STATUS: std::sync::Mutex<&'static str> = std::sync::Mutex::new("Vector");

unsafe fn tray(h: HWND, what: NOTIFY_ICON_MESSAGE, note: Option<&(String, String)>) {
    unsafe {
        let mut d = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: h, uID: 1, uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP, uCallbackMessage: TRAY, ..Default::default() };
        let size = GetSystemMetrics(SM_CXSMICON);
        let module = GetModuleHandleW(None).unwrap_or_default();
        d.hIcon = LoadImageW(Some(module.into()), PCWSTR(1 as _), IMAGE_ICON, size, size, LR_SHARED).map(|i| HICON(i.0)).unwrap_or_default();
        put(&mut d.szTip, STATUS.lock().map_or("Vector", |s| *s));
        if let Some((title, text)) = note {
            d.uFlags |= NIF_INFO;
            d.dwInfoFlags = NIIF_USER | NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME;
            put(&mut d.szInfoTitle, title);
            put(&mut d.szInfo, text);
        }
        let _ = Shell_NotifyIconW(what, &d);
    }
}

unsafe fn menu(h: HWND) {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let paused = PAUSED.load(std::sync::atomic::Ordering::Relaxed);
        let _ = AppendMenuW(m, MF_STRING, 1, w!("Open Vector"));
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(m, MF_STRING, 2, if paused { w!("Resume") } else { w!("Pause for 1 hour") });
        let _ = AppendMenuW(m, MF_STRING, 3, w!("Quit"));
        let _ = SetMenuDefaultItem(m, 1, 0);
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(h); // otherwise the menu stays open when you click elsewhere
        let pick = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, None, h, None);
        let _ = DestroyMenu(m);
        match pick.0 {
            1 => open_window(),
            2 => send(Cmd::Pause((!paused).then(|| Instant::now() + Duration::from_secs(3600)))),
            3 => send(Cmd::Quit),
            _ => {}
        }
    }
}

/// Dark tray menu, the way Explorer does it. Missing on some builds, then the menu is simply light.
unsafe fn dark_menus() {
    unsafe {
        let Ok(ux) = LoadLibraryW(w!("uxtheme.dll")) else { return };
        if let Some(f) = GetProcAddress(ux, PCSTR(135 as _)) { let f: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f); f(2); }
    }
}

fn notify(h: isize, title: String, text: String) {
    let b = Box::into_raw(Box::new((title, text)));
    unsafe { if PostMessageW(Some(HWND(h as _)), NOTIFY, WPARAM(0), LPARAM(b as isize)).is_err() { drop(Box::from_raw(b)); } }
}

fn work(rx: mpsc::Receiver<Cmd>, hwnd: isize) {
    let mut s = Settings::load();
    let (mut snap, mut smooth, mut watcher) = (procs::Snapshotter::default(), Smoother::default(), session::Watcher::default());
    let (mut frames, mut pill, mut sampler): (Option<fps::Monitor>, Option<overlay::Pill>, Option<live::Sampler>) = (None, None, None);
    let (mut show, mut paused, mut paused_until, started) = (true, None::<Instant>, 0, now());
    let (mut last_state, mut last_saved) = (EngineState::default(), Instant::now() - Duration::from_secs(60));
    let (mut next_chore, mut next_repair) = (Instant::now() + Duration::from_secs(120), Instant::now() + Duration::from_secs(45));
    let mut last_tick = Instant::now() - Duration::from_secs(60);

    let mut held = None;
    loop {
        let playing = watcher.session.is_some();
        let wait = if pill.is_some() { 1000 } else { 3000 };
        match held.take().map_or_else(|| rx.recv_timeout(Duration::from_millis(wait)), Ok) {
            Ok(Cmd::Quit) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(Cmd::Reload) => { s = Settings::load(); watcher.rescan(); if s.engine == Engine::Off && watcher.session.is_none() { break; }
                if let Some(x) = &mut watcher.session { x.overlay = s.overlay.on && session::overlay_allowed(&s.profile(Path::new(&x.playing.exe)), &x.exe); } }
            Ok(Cmd::ToggleOverlay) => show = !show,
            Ok(Cmd::Pause(p)) => { paused = p; paused_until = p.map_or(0, |p| now() + p.saturating_duration_since(Instant::now()).as_secs() as i64); last_tick = Instant::now() - Duration::from_secs(1); PAUSED.store(p.is_some(), std::sync::atomic::Ordering::Relaxed); if p.is_some() { smooth.release_all(); } }
            // A burst of window switches counts as one. Anything else waits for the next round.
            Ok(Cmd::Wake) => while let Ok(c) = rx.try_recv() { if !matches!(c, Cmd::Wake) { held = Some(c); break; } },
            Err(_) => {}
        }
        if paused.is_some_and(|p| p <= Instant::now()) { (paused, paused_until) = (None, 0); PAUSED.store(false, std::sync::atomic::Ordering::Relaxed); }
        if last_tick.elapsed() < Duration::from_millis(400) { continue; }
        last_tick = Instant::now();

        let all = snap.take();
        let battery = crate::system::power::on_battery();
        if watcher.tick(&s, &all) {
            let on = watcher.session.is_some();
            let hot = on && s.overlay_hotkey && watcher.session.as_ref().is_some_and(|x| x.overlay);
            unsafe { let _ = PostMessageW(Some(HWND(hwnd as _)), if hot { HOTKEY_ON } else { HOTKEY_OFF }, WPARAM(0), LPARAM(0)); }
            if !on { (frames, pill, sampler, show) = (None, None, None, true); }
        }
        let games = watcher.pids();
        let smoothing = paused.is_none() && (s.on_battery || !battery) && match s.engine { Engine::Always => true, Engine::Games => !games.is_empty(), Engine::Off => false };
        if smoothing { smooth.tick(&s, &all, &games, battery); } else { smooth.release_all(); }

        let mut tuned = None;
        if let Some(x) = &mut watcher.session {
            if x.wants_frames() { if frames.is_none() { frames = fps::Monitor::start().ok(); } } else { frames = None; }
            let st = frames.as_ref().and_then(|f| f.stats(&x.pids, 10));
            (x.playing.fps, x.playing.low) = (st.map(|s| s.fps.round()), st.map(|s| s.low1.round()));
            if let Some(f) = &frames { tuned = x.tune(f).map(|cap| (x.playing.exe.clone(), cap)); }
            if x.overlay {
                if pill.is_none() { pill = overlay::Pill::start(); }
                let front = procs::foreground().filter(|(_, p)| x.pids.contains(p));
                match (&pill, front.filter(|_| show)) {
                    (Some(p), Some((h, _))) => p.set(overlay::line(&s.overlay, st.as_ref(), &sampler.get_or_insert_default().sample()), &s.overlay, h.0 as isize),
                    (Some(p), None) => p.hide(),
                    _ => {}
                }
            } else { (pill, sampler) = (None, None); }
        }
        if let Some((exe, cap)) = tuned && let Ok(new) = Settings::update(|s| s.profiles.entry(exe).or_default().tuned_fps = Some(cap)) { s = new; }

        if !playing && games.is_empty() && !busy() {
            if Instant::now() >= next_repair {
                next_repair = Instant::now() + Duration::from_secs(6 * 3600);
                if s.keep_tweaks && s.setup_done {
                    let r = optimize::repair(s.level);
                    maintenance::log_repaired(&r);
                }
            }
            if Instant::now() >= next_chore {
                next_chore = Instant::now() + Duration::from_secs(600);
                if maintenance::due(&s, now(), unsafe { GetLocalTime().wHour } as u32) {
                    let o = maintenance::run(&s);
                    s = Settings::load();
                    if s.notify && o.freed > 50 << 20 { notify(hwnd, "Maintenance done".into(), format!("Cleaned up {}.", maintenance::bytes(o.freed))); }
                }
            }
        }

        let status = if watcher.session.is_some() { "Vector: game mode is on" } else if paused.is_some() { "Vector: paused" } else { "Vector" };
        if let Ok(mut now) = STATUS.lock() && *now != status { *now = status; unsafe { let _ = PostMessageW(Some(HWND(hwnd as _)), TIP, WPARAM(0), LPARAM(0)); } }

        let mut st = EngineState {
            paused_until,
            pid: std::process::id(), since: started, beat: 0, calmed: smooth.calmed(&all), calm_total: smooth.calm_total, freed_total: smooth.freed_total,
            heavy: smooth.heavy.clone(), playing: watcher.session.as_ref().map(|x| x.playing.clone()),
        };
        // Written when something changed, or every 20 seconds as a sign of life.
        if st != last_state || last_saved.elapsed() > Duration::from_secs(20) {
            last_state = st.clone();
            st.beat = now();
            st.save();
            last_saved = Instant::now();
        }
    }
    finish(&mut watcher, &mut smooth);
}

fn finish(w: &mut session::Watcher, s: &mut Smoother) {
    if let Some(x) = w.session.take() { x.end(); }
    s.release_all();
    EngineState::clear();
}
