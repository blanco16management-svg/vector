//! Draws pages into image files in a window with test data. Only in builds made for checking the design.
use crate::{Assets, app::{Dialog, Job, Lazy, Page, Ping, Run, Tab, Vector}, options, start};
use gpui::*;
use std::{path::PathBuf, time::Duration};
use vector_core::system::{apps::StoreApp, net, optimize};

/// Each name is a page, "settings:2" for a tab, "setup:1" for a step, "games:0" for the first game. After that, what to show:
/// "end" scrolled down, "big" large text, "small" the smallest window, "tab" a few steps with the keyboard, "hover=600,300" or "click=600,300" with the mouse,
/// or one of the states in `pose`.
pub fn run(dir: &str, names: &[String]) {
    let (dir, names) = (PathBuf::from(dir), names.to_vec());
    gpui_platform::application().with_assets(Assets).run(move |cx| {
        start(cx);
        // Never shown and never in front, so it can run while you're doing something else.
        let win = cx.open_window(options(cx, false), |w, cx| cx.new(|cx| Vector::new(Some(Page::Home), w, cx)));
        cx.spawn(async move |cx| {
            let Ok(win) = win.await else { return };
            cx.background_executor().timer(Duration::from_secs(14)).await;
            let _ = win.update(cx, |_, w, cx| { let _ = std::fs::write(dir.join("size.txt"), format!("{:?}\n{:?}\n{:?} {}", cx.primary_display().map(|d| d.bounds()), w.bounds(), w.viewport_size(), w.scale_factor())); });
            for n in names {
                let part: Vec<&str> = n.split(':').collect();
                let num = part.get(1).and_then(|x| x.parse::<usize>().ok());
                let _ = win.update(cx, |me, _, cx| {
                    me.setup = (part[0] == "setup").then_some(num.unwrap_or(0));
                    if me.setup.is_none() { me.open(Page::from_key(part[0]), cx); }
                    if part[0] == "settings" { me.tab = [Tab::General, Tab::Engine, Tab::Playing, Tab::Overlay, Tab::Maintenance, Tab::Look, Tab::About][num.unwrap_or(0).min(6)]; }
                    if part[0] == "games" && let (Some(i), Some(g)) = (num, me.games.get()) && let Some(g) = g.get(i).cloned() { me.open_game(&g, cx); }
                });
                if part[0] == "install" || part[0] == "remove" {
                    let task = if part[0] == "install" { crate::installer::Job::Install } else { crate::installer::Job::Remove };
                    let w = cx.update(|cx| cx.open_window(WindowOptions { show: false, focus: false, ..crate::small(cx) }, move |w, cx| cx.new(|cx| crate::installer::Installer::new(task, w, cx))));
                    let Ok(w) = w.await else { continue };
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if let Ok(Ok(img)) = cx.update_window(w.into(), |_, w, cx| { w.draw(cx).clear(cx); w.render_to_image() }) { let _ = img.save(dir.join(format!("{}.png", part[0]))); }
                    continue;
                }
                // What the page looks up itself comes first, and the sample data after it.
                cx.background_executor().timer(Duration::from_millis(900)).await;
                let _ = win.update(cx, |me, w, cx| {
                    (me.dialog, me.run, me.only_off, me.cleaning, me.cleaned, me.s.text_size) = (None, None, false, None, None, if part.contains(&"big") { 125 } else { 100 });
                    me.toasts.clear();
                    me.store_picked.clear();
                    for p in &part[1..] { pose(me, p, cx); }
                    let id = me.scroll_id();
                    me.handle(id).set_offset(Point::default());
                    me.look(w, cx);
                    quiet_size(if part.contains(&"small") { (860., 560.) } else { (1120., 740.) }, w.scale_factor());
                });
                let _ = cx.update_window(win.into(), |_, w, cx| { w.bounds_changed(cx); point_at(w, point(px(-50.), px(-50.)), cx); });
                for i in 0..40 {
                    cx.background_executor().timer(Duration::from_millis(if i < 30 { 40 } else { 60 })).await;
                    let _ = win.update(cx, |me, w, cx| { if part.contains(&"end") { let id = me.scroll_id(); me.handle(id).scroll_to_bottom(); } cx.notify(); w.refresh(); });
                    let _ = cx.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx));
                }
                if part.contains(&"tab") {
                    for _ in 0..3 { let _ = cx.update_window(win.into(), |_, w, cx| { key(w, "tab", cx); w.refresh(); w.draw(cx).clear(cx); }); }
                }
                for p in &part {
                    let Some((what, at)) = p.split_once('=').and_then(|(w, xy)| xy.split_once(',').map(|(x, y)| (w, point(px(x.parse().unwrap_or(0.)), px(y.parse().unwrap_or(0.)))))) else { continue };
                    let _ = cx.update_window(win.into(), |_, w, cx| {
                        point_at(w, at, cx);
                        if what == "click" {
                            w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: at, modifiers: Modifiers::default(), click_count: 1, first_mouse: false }), cx);
                            w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: at, modifiers: Modifiers::default(), click_count: 1 }), cx);
                        }
                    });
                    for _ in 0..12 {
                        cx.background_executor().timer(Duration::from_millis(60)).await;
                        let _ = cx.update_window(win.into(), |_, w, cx| { w.refresh(); w.draw(cx).clear(cx); });
                    }
                }
                if part.contains(&"close") {
                    // Points at the close button, to see its highlight in the window's corner.
                    let _ = cx.update_window(win.into(), |_, w, cx| { point_at(w, point(w.viewport_size().width - px(10.), px(8.)), cx); w.refresh(); w.draw(cx).clear(cx); });
                }
                let shot = cx.update_window(win.into(), |_, w, _| w.render_to_image());
                match shot { Ok(Ok(img)) => { let _ = img.save(dir.join(format!("{}.png", n.replace(':', "-")))); } other => { let _ = std::fs::write(dir.join("error.txt"), format!("{n}: {:?}", other.map(|r| r.map(|_| ())))); } }
            }
            cx.update(|cx| cx.quit());
        }).detach();
    });
}

/// Sizes the hidden window. GPUI's own `resize` may also bring it to the front, and that must never happen here.
fn quiet_size((w, h): (f32, f32), scale: f32) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumThreadWindows(thread: u32, f: extern "system" fn(isize, isize) -> i32, p: isize) -> i32;
        fn GetClassNameW(hwnd: isize, text: *mut u16, max: i32) -> i32;
        fn SetWindowPos(hwnd: isize, after: isize, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" { fn GetCurrentThreadId() -> u32; }
    extern "system" fn each(hwnd: isize, size: isize) -> i32 {
        let mut name = [0u16; 32];
        let n = unsafe { GetClassNameW(hwnd, name.as_mut_ptr(), 32) } as usize;
        const NO_MOVE: u32 = 2; const NO_ORDER: u32 = 4; const NO_ACTIVATE: u32 = 0x10;
        if String::from_utf16_lossy(&name[..n]) == "Zed::Window" { unsafe { SetWindowPos(hwnd, 0, 0, 0, (size >> 16) as i32, (size & 0xffff) as i32, NO_MOVE | NO_ORDER | NO_ACTIVATE); } }
        1
    }
    unsafe { EnumThreadWindows(GetCurrentThreadId(), each, ((w * scale) as isize) << 16 | (h * scale) as isize); }
}

fn point_at(w: &mut Window, position: Point<Pixels>, cx: &mut App) {
    w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers: Modifiers::default() }), cx);
}
fn key(w: &mut Window, name: &'static str, cx: &mut App) {
    let keystroke = Keystroke::parse(name).expect("a key");
    w.dispatch_event(PlatformInput::KeyDown(KeyDownEvent { keystroke: keystroke.clone(), is_held: false, prefer_character_input: false }), cx);
    w.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
}

/// Something that only shows while or after Vector does something. Nothing is done for real.
fn pose(me: &mut Vector, what: &str, cx: &mut Context<Vector>) {
    let report = optimize::Report { changed: 5, done: ["Game Mode", "Full speed for games", "No tracking in the background", "Faster menus", "Close frozen apps sooner"].map(String::from).to_vec(), errors: vec![("No lag spikes".into(), "Access is denied.".into())], restart: true, ..Default::default() };
    match what {
        "running" => me.run = Some(Run { job: Job::Optimize, now: "Making a restore point".into(), slow: true, part: 0.35, report: None }),
        "done" => me.run = Some(Run { job: Job::Optimize, now: String::new(), slow: false, part: 1., report: Some(report) }),
        "report" => { me.run = Some(Run { job: Job::Optimize, now: String::new(), slow: false, part: 1., report: Some(report) }); me.dialog = Some(Dialog::Report); }
        "preview" => me.dialog = Some(Dialog::Preview),
        "restart" => me.dialog = Some(Dialog::Restart),
        "undo" => me.dialog = Some(Dialog::Undo),
        "empty" => me.dialog = Some(Dialog::EmptyBin),
        "off" => me.only_off = true,
        "full" => me.sizes = [("temp", 840 << 20), ("win-temp", 212 << 20), ("dumps", 96 << 20), ("update-cache", 2300 << 20), ("delivery-cache", 0), ("recycle-bin", 410 << 20), ("thumbnails", 61 << 20), ("shader-cache", 1200 << 20)].into(),
        "tested" => {
            let ms = [11., 12., 11., 13., 12., 34., 12., 11.].into_iter().cycle().take(40).collect::<Vec<f64>>();
            me.ping = Some(Ping { samples: ms.iter().map(|v| Some(*v)).collect(), result: Some(Ok(net::Ping { avg: 14.5, min: 11., max: 34., jitter: 5.6, sent: 40, lost: 0, samples: ms })) });
            let one = |name: &str, ip: &str, ms, current| net::DnsResult { name: name.into(), ip: ip.into(), ms, current };
            me.dns = Lazy::Ready(vec![one("Cloudflare", "1.1.1.1", Some(9.), false), one("Google", "8.8.8.8", Some(14.), false), one("Your own", "192.168.1.1", Some(22.), true), one("Quad9", "9.9.9.9", None, false)]);
        }
        "cleaning" => me.cleaning = Some("update-cache"),
        "cleaned" => me.cleaned = Some(3448 << 20),
        "store" | "picked" | "ask" => {
            let app = |name: &str, junk| StoreApp { id: name.into(), name: name.into(), junk };
            let all = vec![app("Clipchamp", true), app("Microsoft News", true), app("Solitaire Collection", true), app("Weather", true), app("Calculator", false), app("Camera", false), app("Clock", false), app("Photos", false), app("Sound Recorder", false)];
            me.store = Lazy::Ready(all.clone());
            if what == "store" { return; }
            let some: Vec<_> = all.into_iter().filter(|a| a.junk).take(3).collect();
            me.store_picked = some.iter().map(|a| a.id.clone()).collect();
            if what == "ask" { me.dialog = Some(Dialog::Remove(some)); }
        }
        "toast" => { me.offer("Discord won't be suggested again", "Undo", |_, _| {}, cx); me.fail("Couldn't turn that on. Access is denied.", cx); }
        _ => {}
    }
}
