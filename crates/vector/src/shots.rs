//! Draws pages into image files in a window with test data. Only in builds made for checking the design.
use crate::{Assets, app::{Page, Tab, Vector}, options, start};
use gpui::*;
use std::{path::PathBuf, time::Duration};

/// Each name is a page, "settings:2" for a tab, "setup:1" for a step, "games:0" for the first game, with ":end" to scroll down.
pub fn run(dir: &str, names: &[String]) {
    let (dir, names) = (PathBuf::from(dir), names.to_vec());
    gpui_platform::application().with_assets(Assets).run(move |cx| {
        start(cx);
        let win = cx.open_window(options(cx, true), |w, cx| cx.new(|cx| Vector::new(Some(Page::Home), w, cx)));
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
                if part[0] == "undo" { let _ = win.update(cx, |me, _, cx| { me.dialog = Some(crate::app::Dialog::Undo); cx.notify(); }); }
                if part[0] == "install" || part[0] == "remove" {
                    let task = if part[0] == "install" { crate::installer::Job::Install } else { crate::installer::Job::Remove };
                    let w = cx.update(|cx| cx.open_window(crate::small(cx), move |_, cx| cx.new(|_| crate::installer::Installer::new(task))));
                    let Ok(w) = w.await else { continue };
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if let Ok(Ok(img)) = cx.update_window(w.into(), |_, w, cx| { w.draw(cx).clear(cx); w.render_to_image() }) { let _ = img.save(dir.join(format!("{}.png", part[0]))); }
                    continue;
                }
                for i in 0..40 {
                    cx.background_executor().timer(Duration::from_millis(if i < 30 { 40 } else { 60 })).await;
                    let _ = win.update(cx, |me, w, cx| { if part.contains(&"end") { let h = me.handle(Box::leak(part[0].to_string().into_boxed_str())); h.scroll_to_bottom(); } cx.notify(); w.refresh(); });
                    let _ = cx.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx));
                }
                if part.contains(&"close") {
                    // Points at the close button, to see its highlight in the window's corner.
                    let _ = cx.update_window(win.into(), |_, w, cx| { let at = point(w.viewport_size().width - px(10.), px(8.)); w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position: at, pressed_button: None, modifiers: Modifiers::default() }), cx); w.refresh(); w.draw(cx).clear(cx); });
                }
                let shot = cx.update_window(win.into(), |_, w, _| w.render_to_image());
                match shot { Ok(Ok(img)) => { let _ = img.save(dir.join(format!("{}.png", n.replace(':', "-")))); } other => { let _ = std::fs::write(dir.join("error.txt"), format!("{n}: {:?}", other.map(|r| r.map(|_| ())))); } }
            }
            cx.update(|cx| cx.quit());
        }).detach();
    });
}
