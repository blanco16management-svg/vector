//! The stats pill over a game: its own click-through window, nothing is injected. It has no idle cost, it only draws when a number changes.
use super::{fps::Stats, live::Sample, wide};
use crate::settings::{Corner, Overlay as Look};
use std::{sync::{Arc, Mutex, mpsc}, thread::JoinHandle};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::{Direct2D::{Common::*, *}, DirectWrite::*, Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, Gdi::*};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;
use windows_numerics::Vector2;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tone { Value, Label, Warn, Gap }
pub type Line = Vec<(String, Tone)>;

/// What the pill says. Also used by the preview in Settings.
pub fn line(o: &Look, st: Option<&Stats>, s: &Sample) -> Line {
    let mut l: Line = vec![];
    let mut group = |parts: &[(String, Tone)]| { if !l.is_empty() { l.push((String::new(), Tone::Gap)); } l.extend_from_slice(parts); };
    let v = |x: String| (x, Tone::Value);
    let d = |x: &str| (x.to_string(), Tone::Label);
    let heat = |t: f32, limit: f32| (format!("{t:.0}°"), if t >= limit { Tone::Warn } else { Tone::Label });
    group(&[v(st.map_or("–".into(), |s| format!("{:.0}", s.fps))), d("fps")]);
    if o.low { group(&[d("1%"), v(st.map_or("–".into(), |s| format!("{:.0}", s.low1)))]); }
    if o.frametime { group(&[v(st.map_or("–".into(), |s| format!("{:.1}", s.frame_ms))), d("ms")]); }
    let gpu = s.gpu();
    if o.gpu || (o.temp && gpu.is_some_and(|g| g.temp.is_some())) {
        let mut p = vec![d("GPU")];
        if o.gpu { p.push(v(format!("{:.0}%", gpu.map_or(0.0, |g| g.load)))); }
        if o.temp { p.extend(gpu.and_then(|g| g.temp).map(|t| heat(t, 84.0))); }
        group(&p);
    }
    if o.cpu || (o.temp && s.cpu_temp.is_some()) {
        let mut p = vec![d("CPU")];
        if o.cpu { p.push(v(format!("{:.0}%", s.cpu))); }
        if o.temp { p.extend(s.cpu_temp.map(|t| heat(t, 93.0))); }
        group(&p);
    }
    if o.memory { group(&[d("RAM"), v(format!("{:.0}%", s.mem_pct()))]); }
    if o.clock { let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() }; group(&[v(format!("{:02}:{:02}", t.wHour, t.wMinute))]); }
    l
}

#[derive(Clone, Default, PartialEq)]
struct Frame { line: Line, look: Look, game: isize }

pub struct Pill { next: Arc<Mutex<Frame>>, hwnd: isize, thread: Option<JoinHandle<()>> }
const REDRAW: u32 = WM_APP + 1;

impl Pill {
    pub fn start() -> Option<Self> {
        let next = Arc::new(Mutex::new(Frame::default()));
        let (tx, rx) = mpsc::channel();
        let shared = next.clone();
        let thread = std::thread::Builder::new().name("overlay".into()).spawn(move || unsafe { run(shared, tx) }).ok()?;
        let hwnd = rx.recv().ok()?;
        Some(Self { next, hwnd, thread: Some(thread) })
    }
    pub fn set(&self, line: Line, look: &Look, game: isize) {
        let f = Frame { line, look: look.clone(), game };
        let Ok(mut n) = self.next.lock() else { return };
        if *n == f { return; }
        *n = f;
        unsafe { let _ = PostMessageW(Some(HWND(self.hwnd as _)), REDRAW, WPARAM(0), LPARAM(0)); }
    }
    /// An empty line hides the pill (game in the background, or switched off with the hotkey).
    pub fn hide(&self) { self.set(vec![], &Look::default(), 0); }
}
impl Drop for Pill {
    fn drop(&mut self) {
        unsafe { let _ = PostMessageW(Some(HWND(self.hwnd as _)), WM_CLOSE, WPARAM(0), LPARAM(0)); }
        if let Some(t) = self.thread.take() { let _ = t.join(); }
    }
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_DESTROY => { unsafe { PostQuitMessage(0); } LRESULT(0) }
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => unsafe { DefWindowProcW(h, m, w, l) },
    }
}

unsafe fn run(next: Arc<Mutex<Frame>>, tx: mpsc::Sender<isize>) {
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let Ok(module) = GetModuleHandleW(None) else { return };
        let class = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: module.into(), lpszClassName: w!("VectorOverlay"), ..Default::default() };
        RegisterClassW(&class);
        let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let Ok(hwnd) = CreateWindowExW(style, w!("VectorOverlay"), w!(""), WS_POPUP, 0, 0, 1, 1, None, None, Some(module.into()), None) else { return };
        if tx.send(hwnd.0 as isize).is_err() { return; }
        let Ok(mut painter) = Painter::new() else { return };
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == REDRAW {
                let f = next.lock().map(|f| f.clone()).unwrap_or_default();
                if f.line.is_empty() { let _ = ShowWindow(hwnd, SW_HIDE); continue; }
                if painter.paint(hwnd, &f).is_ok() {
                    let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
                }
                continue;
            }
            DispatchMessageW(&msg);
        }
    }
}

struct Painter { d2d: ID2D1Factory, write: IDWriteFactory }

impl Painter {
    fn new() -> windows::core::Result<Self> {
        unsafe { Ok(Self { d2d: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?, write: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? }) }
    }

    fn paint(&mut self, hwnd: HWND, f: &Frame) -> windows::core::Result<()> {
        unsafe {
            let monitor = MonitorFromWindow(HWND(f.game as _), MONITOR_DEFAULTTOPRIMARY);
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(monitor, &mut mi);
            let (mut dpi, mut dy) = (96, 96);
            let _ = windows::Win32::UI::HiDpi::GetDpiForMonitor(monitor, windows::Win32::UI::HiDpi::MDT_EFFECTIVE_DPI, &mut dpi, &mut dy);
            let k = dpi as f32 / 96.0 * f.look.scale as f32 / 100.0;

            let format = |size: f32, weight| -> windows::core::Result<IDWriteTextFormat> {
                let t = self.write.CreateTextFormat(w!("Segoe UI Variable Text"), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size * k, w!("en-us"))?;
                t.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                t.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                Ok(t)
            };
            let (strong, dim) = (format(13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?, format(11.5, DWRITE_FONT_WEIGHT_MEDIUM)?);
            let (height, pad, space, gap) = ((28.0 * k).round(), 11.0 * k, 4.0 * k, 12.0 * k);
            let mut parts = vec![];
            let mut x = pad;
            for (i, (text, tone)) in f.line.iter().enumerate() {
                if *tone == Tone::Gap { x += gap - space; continue; }
                let t = wide(text);
                let fmt = if *tone == Tone::Value { &strong } else { &dim };
                let layout = self.write.CreateTextLayout(&t[..t.len() - 1], fmt, 10_000.0, height)?;
                let mut m = DWRITE_TEXT_METRICS::default();
                layout.GetMetrics(&mut m)?;
                // Numbers keep the width of their widest digits, so the pill doesn't wobble.
                let width = if *tone == Tone::Value { self.widest(text, fmt, height)?.max(m.widthIncludingTrailingWhitespace) } else { m.widthIncludingTrailingWhitespace };
                parts.push((layout, x, *tone));
                x += width + if i + 1 < f.line.len() { space } else { 0.0 };
            }
            let width = (x + pad).ceil();

            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            let info = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: width as i32, biHeight: -(height as i32), biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let old = SelectObject(dc, bmp.into());
            let result = (|| {
                let rt = self.d2d.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, ..Default::default()
                })?;
                rt.BindDC(dc, &RECT { left: 0, top: 0, right: width as i32, bottom: height as i32 })?;
                let brush = |r: f32, g: f32, b: f32, a: f32| rt.CreateSolidColorBrush(&D2D1_COLOR_F { r, g, b, a }, None);
                let (value, label, warn) = (brush(0.965, 0.97, 0.98, 1.0)?, brush(0.965, 0.97, 0.98, 0.62)?, brush(0.95, 0.71, 0.36, 1.0)?);
                rt.BeginDraw();
                rt.Clear(Some(&D2D1_COLOR_F::default()));
                rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE); // ClearType needs an opaque background
                let pill = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: 0.5, top: 0.5, right: width - 0.5, bottom: height - 0.5 }, radiusX: 8.0 * k, radiusY: 8.0 * k };
                rt.FillRoundedRectangle(&pill, &brush(0.04, 0.043, 0.05, f.look.opacity as f32 / 100.0)?);
                rt.DrawRoundedRectangle(&pill, &brush(1.0, 1.0, 1.0, 0.1)?, 1.0, None);
                for (layout, x, tone) in &parts {
                    rt.DrawTextLayout(Vector2 { X: *x, Y: 0.0 }, layout, match tone { Tone::Value => &value, Tone::Warn => &warn, _ => &label }, D2D1_DRAW_TEXT_OPTIONS_NONE);
                }
                rt.EndDraw(None, None)?;
                let m = (f.look.margin as f32 * dpi as f32 / 96.0) as i32;
                let r = mi.rcMonitor;
                let at = POINT {
                    x: if matches!(f.look.corner, Corner::TopLeft | Corner::BottomLeft) { r.left + m } else { r.right - width as i32 - m },
                    y: if matches!(f.look.corner, Corner::TopLeft | Corner::TopRight) { r.top + m } else { r.bottom - height as i32 - m },
                };
                let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
                UpdateLayeredWindow(hwnd, Some(screen), Some(&at), Some(&SIZE { cx: width as i32, cy: height as i32 }), Some(dc), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA)
            })();
            SelectObject(dc, old);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen);
            result
        }
    }

    fn widest(&self, text: &str, fmt: &IDWriteTextFormat, height: f32) -> windows::core::Result<f32> {
        let t = wide(&text.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect::<String>());
        unsafe {
            let mut m = DWRITE_TEXT_METRICS::default();
            self.write.CreateTextLayout(&t[..t.len() - 1], fmt, 10_000.0, height)?.GetMetrics(&mut m)?;
            Ok(m.widthIncludingTrailingWhitespace)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn text(l: &Line) -> String { l.iter().map(|(t, tone)| if *tone == Tone::Gap { "|".into() } else { t.clone() }).collect::<Vec<_>>().join(" ") }
    #[test]
    fn default_line_is_short() {
        let st = Stats { fps: 143.6, low1: 118.2, low5: 130.0, frame_ms: 6.9, frames: 900 };
        assert_eq!(text(&line(&Look::default(), Some(&st), &Sample::default())), "144 fps | 1% 118");
    }
    #[test]
    fn works_without_frames() { assert!(text(&line(&Look::default(), None, &Sample::default())).starts_with("– fps")); }
}
