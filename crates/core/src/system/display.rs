//! Screen modes and stretched resolutions, with any graphics card. The switch is a temporary display mode,
//! which Windows puts back by itself if Vector ever crashes.
use anyhow::{bail, ensure, Context, Result};
use windows::{
    core::{HSTRING, PCWSTR},
    Win32::{
        Foundation::HWND,
        Graphics::Gdi::*,
    },
};

use super::shell::from_wide;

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

#[cfg(test)]
mod tests {
    use super::*;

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
