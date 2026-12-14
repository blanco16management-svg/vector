//! Screen modes and stretched resolutions, with any graphics card. The switch is a temporary display mode,
//! which Windows puts back by itself if Vector ever crashes.
use super::{backup, shell::from_wide};
use anyhow::{bail, ensure, Context, Result};
use windows::{
    core::{HSTRING, PCWSTR},
    Win32::{
        Devices::Display::*,
        Foundation::HWND,
        Graphics::Gdi::*,
        System::RemoteDesktop::{WTSSendMessageW, WTS_CURRENT_SESSION},
        UI::WindowsAndMessaging::{IDYES, MB_ICONQUESTION, MB_SETFOREGROUND, MB_YESNO, MESSAGEBOX_RESULT},
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
}

impl Mode {
    /// 4:3 and 5:4, the classic stretched shapes.
    fn classic(self) -> bool {
        let r = self.width as f64 / self.height as f64;
        [4.0 / 3.0, 5.0 / 4.0].iter().any(|k| (k - r).abs() < 0.02)
    }
}

fn name(device: Option<&str>) -> Option<HSTRING> {
    device.filter(|d| !d.is_empty()).map(HSTRING::from)
}

fn pcw(name: &Option<HSTRING>) -> PCWSTR {
    name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()))
}

fn settings(device: Option<&str>, mode: ENUM_DISPLAY_SETTINGS_MODE) -> Option<DEVMODEW> {
    let mut dm = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    let n = name(device);
    unsafe { EnumDisplaySettingsW(pcw(&n), mode, &mut dm) }.as_bool().then_some(dm)
}

fn all(device: Option<&str>) -> impl Iterator<Item = DEVMODEW> + '_ {
    (0..).map_while(move |i| settings(device, ENUM_DISPLAY_SETTINGS_MODE(i))).filter(|d| matches!(d.dmBitsPerPel, 0 | 32))
}

fn size(d: &DEVMODEW) -> Mode {
    Mode { width: d.dmPelsWidth, height: d.dmPelsHeight }
}

/// Refresh rate of a screen (the main one for None). 60 when Windows doesn't know.
pub fn refresh_rate(device: Option<&str>) -> u32 {
    settings(device, ENUM_CURRENT_SETTINGS).map(|d| d.dmDisplayFrequency).filter(|hz| (24..=1000).contains(hz)).unwrap_or(60)
}

/// Sizes worth stretching on the main screen: smaller than the desktop, classic 4:3 and 5:4 first, then biggest first.
pub fn stretch_modes() -> Vec<Mode> {
    let Some(desktop) = settings(None, ENUM_REGISTRY_SETTINGS).or_else(|| settings(None, ENUM_CURRENT_SETTINGS)).map(|d| size(&d)) else { return vec![] };
    let mut list: Vec<Mode> = vec![];
    for m in all(None).map(|d| size(&d)) {
        if m.width >= 800 && m.height >= 600 && m.width <= desktop.width && m.height <= desktop.height && m != desktop && !list.contains(&m) {
            list.push(m);
        }
    }
    list.sort_by_key(|m| (!m.classic(), std::cmp::Reverse(m.width * m.height)));
    list.truncate(14);
    list
}

fn parse(key: &str) -> Option<Mode> {
    let (w, h) = key.split_once(['x', 'X', '×'])?;
    let m = Mode { width: w.trim().parse().ok()?, height: h.trim().parse().ok()? };
    (m.width >= 320 && m.height >= 240).then_some(m)
}

/// Switches a screen to a size like "1440x1080", stretched by the graphics card to fill it, until `restore` or Vector stops.
pub fn stretch(key: &str, device: Option<&str>) -> Result<()> {
    let want = parse(key).context("Not a valid size")?;
    let hz = refresh_rate(device);
    let best = all(device).filter(|d| size(d) == want).map(|d| d.dmDisplayFrequency).min_by_key(|f| f.abs_diff(hz));
    let Some(best) = best else {
        bail!("Your graphics driver doesn't offer {} × {}. Add it as a custom resolution in the graphics card's control panel first.", want.width, want.height)
    };
    let mut dm = settings(device, ENUM_CURRENT_SETTINGS).context("Windows doesn't know this screen")?;
    dm.dmPelsWidth = want.width;
    dm.dmPelsHeight = want.height;
    dm.dmDisplayFrequency = best;
    dm.Anonymous1.Anonymous2.dmDisplayFixedOutput = DMDFO_STRETCH;
    dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL | DM_DISPLAYFREQUENCY | DM_DISPLAYFIXEDOUTPUT;
    let n = name(device);
    let mut change = |fields| {
        dm.dmFields = fields;
        unsafe { ChangeDisplaySettingsExW(pcw(&n), Some(&dm), None, CDS_FULLSCREEN, None) }
    };
    let fields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL | DM_DISPLAYFREQUENCY;
    let mut r = change(fields | DM_DISPLAYFIXEDOUTPUT);
    if r != DISP_CHANGE_SUCCESSFUL {
        r = change(fields); // some drivers refuse the stretch flag: their own scaling setting decides then
    }
    ensure!(r == DISP_CHANGE_SUCCESSFUL, "Windows refused the change (code {})", r.0);
    Ok(())
}

/// Back to the normal desktop size.
pub fn restore(device: Option<&str>) {
    let n = name(device);
    unsafe { ChangeDisplaySettingsExW(pcw(&n), None, None, CDS_TYPE(0), None) };
}

/// The screen a window is on, like `\\.\DISPLAY1`. The main screen for 0.
pub fn device_for(hwnd: isize) -> Option<String> {
    let nearest = if hwnd == 0 { MONITOR_DEFAULTTOPRIMARY } else { MONITOR_DEFAULTTONEAREST };
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    unsafe { GetMonitorInfoW(MonitorFromWindow(HWND(hwnd as _), nearest), &mut info.monitorInfo) }.as_bool().then(|| from_wide(&info.szDevice))
}

// ---------- Highest refresh rate ----------

#[derive(Clone, Debug, PartialEq)]
struct Screen {
    device: String,
    now: u32,
    /// What it can do at the size it has now.
    lowest: u32,
    best: u32,
}

impl Screen {
    /// 59 and 60, or 143 and 144, are the same rate written in two ways.
    fn slow(&self) -> bool {
        self.now + 1 < self.best
    }
    fn has_choice(&self) -> bool {
        self.lowest + 1 < self.best
    }
}

/// Every screen that shows the desktop, except those where Windows picks the rate itself from moment to moment.
fn screens() -> Vec<Screen> {
    let dynamic = dynamic_screens();
    let device = |i| {
        let mut d = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        unsafe { EnumDisplayDevicesW(PCWSTR::null(), i, &mut d, 0) }.as_bool().then_some(d)
    };
    let shown = (0..).map_while(device).filter(|d| d.StateFlags.contains(DISPLAY_DEVICE_ATTACHED_TO_DESKTOP) && !d.StateFlags.contains(DISPLAY_DEVICE_MIRRORING_DRIVER));
    shown.map(|d| from_wide(&d.DeviceName)).filter(|d| !dynamic.contains(d)).filter_map(|device| {
        let current = settings(Some(&device), ENUM_CURRENT_SETTINGS)?;
        let interlaced = |d: &DEVMODEW| unsafe { d.Anonymous2.dmDisplayFlags } & 2 != 0; // DM_INTERLACED
        let rates: Vec<u32> = all(Some(&device)).filter(|d| size(d) == size(&current) && !interlaced(d)).map(|d| d.dmDisplayFrequency).filter(|hz| (24..=1000).contains(hz)).collect();
        Some(Screen { now: current.dmDisplayFrequency, lowest: *rates.iter().min()?, best: *rates.iter().max()?, device })
    }).collect()
}

/// Screens with Windows 11's "Dynamic" refresh rate.
fn dynamic_screens() -> Vec<String> {
    const VIRTUAL_REFRESH_RATE_AWARE: u32 = 0x40; // refused by Windows 10, which doesn't have it
    const BOOSTED: u32 = 0x10;
    let flags = QUERY_DISPLAY_CONFIG_FLAGS(QDC_ONLY_ACTIVE_PATHS.0 | VIRTUAL_REFRESH_RATE_AWARE);
    let (mut paths, mut modes) = (0, 0);
    if unsafe { GetDisplayConfigBufferSizes(flags, &mut paths, &mut modes) }.is_err() {
        return vec![];
    }
    let mut path = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
    let mut mode = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
    if unsafe { QueryDisplayConfig(flags, &mut paths, path.as_mut_ptr(), &mut modes, mode.as_mut_ptr(), None) }.is_err() {
        return vec![];
    }
    path.iter().take(paths as usize).filter(|p| p.flags & BOOSTED != 0).filter_map(|p| {
        let header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
            adapterId: p.sourceInfo.adapterId,
            id: p.sourceInfo.id,
        };
        let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME { header, ..Default::default() };
        (unsafe { DisplayConfigGetDeviceInfo(&mut name.header) } == 0).then(|| from_wide(&name.viewGdiDeviceName))
    }).collect()
}

/// `save` keeps it after a restart. Without it, a restart alone brings the old picture back.
fn set_rate(device: &str, hz: u32, save: bool) -> Result<()> {
    change_rate(device, hz, CDS_TEST)?;
    change_rate(device, hz, if save { CDS_UPDATEREGISTRY } else { CDS_TYPE(0) })
}

fn change_rate(device: &str, hz: u32, how: CDS_TYPE) -> Result<()> {
    let mut dm = settings(Some(device), ENUM_CURRENT_SETTINGS).context("Windows doesn't know this screen")?;
    dm.dmDisplayFrequency = hz;
    dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL | DM_DISPLAYFREQUENCY;
    let r = unsafe { ChangeDisplaySettingsExW(&HSTRING::from(device), Some(&dm), None, how, None) };
    ensure!(r == DISP_CHANGE_SUCCESSFUL, "Windows refused {hz} Hz (code {})", r.0);
    Ok(())
}

/// Windows' own question box. No answer within 15 seconds means no, because the screen may be black.
fn looks_right(hz: u32) -> bool {
    let title = "Vector";
    let text = format!("Your screen now runs at {hz} Hz. Does the picture look right?\n\nWithout an answer, the old setting comes back in 15 seconds.");
    let bytes = |s: &str| s.encode_utf16().count() as u32 * 2;
    let mut answer = MESSAGEBOX_RESULT::default();
    let style = MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND;
    unsafe { WTSSendMessageW(None, WTS_CURRENT_SESSION, &HSTRING::from(title), bytes(title), &HSTRING::from(&text), bytes(&text), style, 15, &mut answer, true) }.is_ok() && answer == IDYES
}

pub fn has_rate_choice() -> bool {
    screens().iter().any(Screen::has_choice)
}

pub fn at_best_rate() -> bool {
    !screens().iter().any(Screen::slow)
}

/// Extra in the undo data, followed by the screen's name: the refresh rate it had.
pub const RATE: &str = "hz.";

pub fn best_rate() -> Result<()> {
    let slow: Vec<Screen> = screens().into_iter().filter(Screen::slow).collect();
    let back = || slow.iter().for_each(|s| drop(set_rate(&s.device, s.now, false)));
    if let Err(e) = slow.iter().try_for_each(|s| set_rate(&s.device, s.best, false)) {
        back();
        return Err(e);
    }
    let Some(hz) = slow.iter().map(|s| s.best).max() else { return Ok(()) };
    if !looks_right(hz) {
        back();
        bail!("You didn't confirm the picture, so the old refresh rate is back");
    }
    backup::update(|d| {
        slow.iter().for_each(|s| d.set_once(&format!("{RATE}{}", s.device), &s.now.to_string()));
        Ok(())
    })?;
    slow.iter().try_for_each(|s| set_rate(&s.device, s.best, true))
}

pub fn revert_rate() -> Result<()> {
    let data = backup::view();
    let now = screens();
    for (key, hz) in data.extras(RATE) {
        // A screen that isn't connected any more has nothing to put back.
        if let (Some(s), Ok(hz)) = (now.iter().find(|s| key[RATE.len()..] == s.device), hz.parse()) && s.now != hz {
            set_rate(&s.device, hz, true)?;
        }
    }
    backup::update(|d| {
        d.extra.retain(|k, _| !k.starts_with(RATE));
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_rates() {
        let s = |now, lowest, best| Screen { device: String::new(), now, lowest, best };
        assert!(s(60, 60, 144).slow() && s(60, 60, 144).has_choice());
        assert!(!s(143, 60, 144).slow() && !s(144, 60, 144).slow());
        assert!(!s(59, 59, 60).slow() && !s(59, 59, 60).has_choice());
        // The real screens here: Windows is only asked whether it would work, nothing changes.
        for s in screens() {
            assert!(s.lowest <= s.best && s.device.starts_with(r"\\.\"), "{s:?}");
            println!("{s:?}");
            for hz in [s.lowest, s.best] {
                change_rate(&s.device, hz, CDS_TEST).unwrap();
            }
            assert!(change_rate(&s.device, 999, CDS_TEST).is_err());
        }
    }

    #[test]
    fn sizes() {
        let m = Mode { width: 1440, height: 1080 };
        assert_eq!(parse("1440x1080"), Some(m));
        assert_eq!(parse("1440 × 1080"), Some(m));
        assert_eq!(parse("100x80"), None);
        assert_eq!(parse("wide"), None);
        assert!(m.classic() && Mode { width: 1280, height: 1024 }.classic() && !Mode { width: 1920, height: 1080 }.classic());
    }
}
