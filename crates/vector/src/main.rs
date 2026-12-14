#![windows_subsystem = "windows"]
//! Vector. Without arguments this is the window; with --engine it's the small background process.
mod app;
mod installer;
mod pages;
#[cfg(feature = "shots")]
mod shots;
#[cfg(test)]
mod tests;
mod ui;

use gpui::*;
use std::borrow::Cow;
use installer::Job;
use vector_core::{engine::{host, install, launch}, settings::{Place, Settings, data_dir}};

/// Fonts, icons and the logo are inside the program.
struct Assets;
macro_rules! icons { ($($n:literal)*) => { const ICONS: &[(&str, &[u8])] = &[$((concat!("icons/", $n, ".svg"), include_bytes!(concat!("../assets/icons/", $n, ".svg")))),*]; } }
icons!("house" "sliders-horizontal" "gamepad-2" "activity" "globe" "power" "brush-cleaning" "package" "settings" "check" "x" "chevron-right" "chevron-down" "chevron-left" "play" "star" "plus" "minus"
    "loader-circle" "triangle-alert" "info" "undo-2" "memory-stick" "refresh-cw" "external-link" "folder-open" "download" "wind" "circle-check" "square" "copy" "wifi" "cable" "pause");
impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(match path {
            "logo-64.png" => Some(Cow::Borrowed(include_bytes!("../assets/logo-64.png"))),
            "logo-256.png" => Some(Cow::Borrowed(include_bytes!("../assets/logo-256.png"))),
            p => ICONS.iter().find(|i| i.0 == p).map(|i| Cow::Borrowed(i.1)),
        })
    }
    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> { Ok(vec![]) }
}

pub fn options(cx: &App, visible: bool) -> WindowOptions {
    let room = cx.primary_display().map(|d| d.bounds().size).unwrap_or(size(px(1280.), px(800.)));
    let size = size(px(1120.).min(room.width - px(60.)), px(760.).min(room.height - px(90.)));
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size, cx))),
        titlebar: Some(TitlebarOptions { title: Some("Vector".into()), appears_transparent: true, traffic_light_position: None }),
        window_min_size: Some(gpui::size(px(860.), px(560.))), show: visible, focus: visible, app_id: Some("Vector".into()), ..Default::default()
    }
}

/// The window where it was last time, if that screen is still there.
fn at_last_place(cx: &App, at: Option<Place>) -> WindowOptions {
    let standard = options(cx, true);
    let Some(at) = at.filter(|p| p.w >= 400. && p.h >= 300.) else { return standard };
    let b = Bounds::new(point(px(at.x), px(at.y)), size(px(at.w), px(at.h)));
    let Some(screen) = cx.displays().into_iter().find(|d| d.bounds().contains(&b.center())) else { return standard };
    let v = screen.visible_bounds();
    // A screen can have become smaller: the title bar has to stay within reach.
    let fits = size(b.size.width.min(v.size.width), b.size.height.min(v.size.height));
    let origin = point(b.left().min(v.right() - fits.width).max(v.left()), b.top().min(v.bottom() - fits.height).max(v.top()));
    let b = Bounds::new(origin, fits);
    WindowOptions { window_bounds: Some(if at.max { WindowBounds::Maximized(b) } else { WindowBounds::Windowed(b) }), display_id: Some(screen.id()), ..standard }
}

fn small(cx: &App) -> WindowOptions {
    WindowOptions { window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(460.), px(430.)), cx))), is_resizable: false, window_min_size: None, ..options(cx, true) }
}

pub fn start(cx: &mut App) {
    let fonts = [&include_bytes!("../assets/fonts/Regular.ttf")[..], include_bytes!("../assets/fonts/Medium.ttf"), include_bytes!("../assets/fonts/SemiBold.ttf"), include_bytes!("../assets/fonts/Display.ttf")];
    let _ = cx.text_system().add_fonts(fonts.map(Cow::Borrowed).to_vec());
}

/// No graphics at all (a broken driver): say so instead of doing nothing.
fn quit_if_failed<T: 'static>(w: gpui::Task<Result<T>>, cx: &mut App) {
    cx.spawn(async move |cx| if let Err(e) = w.await {
        launch::message("Vector couldn't open its window. Updating the graphics driver usually fixes this.", &format!("{e:#}"));
        cx.update(|cx| cx.quit());
    }).detach();
}

fn main() {
    std::panic::set_hook(Box::new(|i| { let _ = std::fs::write(data_dir().join("crash.txt"), format!("Vector {}\n{i}\n{}", vector_core::VERSION, std::backtrace::Backtrace::force_capture())); }));
    let args: Vec<String> = std::env::args().skip(1).collect();
    let after = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    match args.first().map(String::as_str) {
        Some("--engine") => return host::run(),
        #[cfg(feature = "shots")]
        Some("--shot") => return shots::run(&after("--shot").unwrap_or_default(), &args[2..]),
        _ => {}
    }
    let has = |a: &str| args.iter().any(|x| x.eq_ignore_ascii_case(a));
    let task = if has("--uninstall") { Some(Job::Remove) } else if install::is_setup() || has("--install") { Some(Job::Install) } else { None };
    if let Some(t) = task {
        if !host::elevated() && std::env::var_os("VECTOR_NO_ADMIN").is_none() { launch::as_admin(&args); return; }
        if has("/S") { return installer::quiet(t, has("/RESTART")); }
        return gpui_platform::application().with_assets(Assets).run(move |cx| {
            start(cx);
            let w = cx.open_window(small(cx), move |w, cx| cx.new(|cx| installer::Installer::new(t, w, cx)));
            quit_if_failed(w, cx);
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            cx.activate(true);
        });
    }
    if !host::elevated() && std::env::var_os("VECTOR_NO_ADMIN").is_none() {
        // A running engine already has the rights, so it can open the window without asking.
        if !(args.is_empty() && host::ask_to_open()) { launch::as_admin(&args); }
        return;
    }
    if !launch::first_window() { return; }
    let page = after("--page").map(|p| app::Page::from_key(&p));
    gpui_platform::application().with_assets(Assets).run(move |cx| {
        start(cx);
        let opened = cx.open_window(at_last_place(cx, Settings::load().window), move |w, cx| {
            let view = cx.new(|cx| app::Vector::new(page, w, cx));
            let v = view.clone();
            // Halfway through an optimize is a bad moment to leave.
            w.on_window_should_close(cx, move |w, cx| v.update(cx, |me, cx| { me.remember_window(w, cx); if me.running() { me.toast("Almost done. Vector closes when this is finished.", cx); me.close_after = true; } !me.running() }));
            view
        });
        quit_if_failed(opened, cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
        // The engine starts with the window, in case it isn't running yet.
        let s = Settings::load();
        if s.setup_done && s.engine != vector_core::settings::Engine::Off { std::thread::spawn(|| { install::tidy(); app::start_engine() }); }
    });
}
