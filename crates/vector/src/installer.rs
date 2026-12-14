//! The small window for installing and removing Vector.
use crate::ui::*;
use futures::{StreamExt, channel::mpsc as stream};
use gpui::{prelude::*, *};
use vector_core::engine::{autostart, install};

#[derive(Clone, Copy, PartialEq)]
pub enum Job { Install, Remove }
enum State { Ask, Work(f32, String), Done(String), Failed(String) }
enum News { Part(f32, String), End(Result<String, String>) }

pub struct Installer { task: Job, state: State, icon: bool, undo: bool }

/// Without a window, for updates and for tools that manage many PCs.
pub fn quiet(task: Job, restart: bool) {
    let r = match task { Job::Install => install::install(false), Job::Remove => install::uninstall(true, &mut |_| {}).map(|_| ()) };
    if task == Job::Install && restart { let _ = std::process::Command::new(autostart::installed_exe()).spawn(); }
    std::process::exit(r.is_err() as i32);
}

impl Installer {
    pub fn new(task: Job) -> Self { Self { task, state: State::Ask, icon: true, undo: true } }

    fn go(&mut self, cx: &mut Context<Self>) {
        self.state = State::Work(0., if self.task == Job::Install { "Installing" } else { "Removing" }.into());
        cx.notify();
        let (task, icon, undo) = (self.task, self.icon, self.undo);
        let (tx, mut rx) = stream::unbounded();
        std::thread::spawn(move || {
            let t = tx.clone();
            let r = match task {
                Job::Install => install::install(icon).map(|_| String::new()),
                Job::Remove => install::uninstall(undo, &mut |s| { let _ = t.unbounded_send(News::Part(s.index as f32 / s.total.max(1) as f32, s.title)); })
                    .map(|f| if f.is_empty() { String::new() } else { format!("These couldn't be put back: {}. Install Vector again to retry.", f.join(", ")) }),
            };
            let _ = tx.unbounded_send(News::End(r.map_err(|e| format!("{e:#}"))));
        });
        cx.spawn(async move |me, cx| while let Some(n) = rx.next().await {
            let _ = me.update(cx, |me, cx| {
                me.state = match n {
                    News::Part(p, t) => State::Work(p, t),
                    News::End(Ok(note)) if task == Job::Install => { let _ = std::process::Command::new(autostart::installed_exe()).spawn(); cx.quit(); State::Done(note) }
                    News::End(Ok(note)) => State::Done(note),
                    News::End(Err(e)) => State::Failed(e),
                };
                cx.notify();
            });
        }).detach();
    }
}

fn on(cx: &Context<Installer>, f: impl Fn(&mut Installer, &mut Context<Installer>) + 'static) -> impl Fn(&mut Window, &mut App) + 'static { let me = cx.entity(); move |_, cx| me.update(cx, |me, cx| f(me, cx)) }

impl Render for Installer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let add = self.task == Job::Install;
        let old = install::installed_version();
        let text = |t: String| div().text_color(SOFT).max_w(r(360.)).child(t);
        let me = cx.entity();
        let (title, body, buttons): (&str, AnyElement, Vec<Button>) = match &self.state {
            State::Ask if add => (if old.is_some() { "Update Vector" } else { "Install Vector" }, div().col().w_full().gap(r(18.)).items_center()
                .child(text(match old { Some(v) if v != vector_core::VERSION => format!("From version {v} to {}. Your settings stay.", vector_core::VERSION), Some(_) => "It's put in again, your settings stay.".into(), None => "Takes a second. You can remove it any time from Windows Settings.".into() }))
                .child(div().w_full().text_left().child(setting("Icon on the desktop", "", switch("icon", "Icon on the desktop", self.icon, move |v, _, cx| me.update(cx, |m, cx| { m.icon = v; cx.notify(); }))))).into_any_element(),
                vec![button("go", "Install").primary().big().on(on(cx, Self::go))]),
            State::Ask => ("Remove Vector", div().col().w_full().gap(r(18.)).items_center().child(text("Thanks for trying it.".into()))
                .child(div().w_full().text_left().child(setting("Put Windows back the way it was", "Undoes every change Vector made. Recommended.", switch("undo", "Put Windows back the way it was", self.undo, move |v, _, cx| me.update(cx, |m, cx| { m.undo = v; cx.notify(); }))))).into_any_element(),
                vec![button("no", "Cancel").big().ghost().on(|_, cx| cx.quit()), button("go", "Remove").big().danger().on(on(cx, Self::go))]),
            State::Work(p, t) => (if add { "Installing" } else { "Removing" }, div().col().w(r(280.)).items_center().gap(r(12.)).child(bar("p", if add { 0.7 } else { *p }, ACCENT_SOFT)).child(text(t.clone()).truncate()).into_any_element(), vec![]),
            State::Done(note) => ("Vector is gone", text(if note.is_empty() { "Everything is back to how it was.".into() } else { note.clone() }).into_any_element(), vec![button("ok", "Close").big().primary().on(|_, cx| cx.quit())]),
            State::Failed(e) => ("That didn't work", text(e.clone()).into_any_element(), vec![button("again", "Try again").big().primary().on(on(cx, Self::go))]),
        };
        div().relative().size_full().col().items_center().justify_center().text_center().p(r(34.)).bg(PANEL).text_color(TEXT).font_family("Vector Inter").text_size(r(13.)).line_height(r(20.))
            .child(div().absolute().top_0().left_0().right_0().h(r(40.)).row().justify_end().window_control_area(WindowControlArea::Drag)
                .child(div().id("close").group("close").window_control_area(WindowControlArea::Close).occlude().w(r(44.)).h_full().row().justify_center().hover(|s| s.bg(rgb(0xc42b1c))).child(icon("x", 16.).text_color(SOFT).group_hover("close", |s| s.text_color(TEXT)))))
            .child(logo(68.).mb(r(18.))).child(div().display(26.).mb(r(6.)).child(title.to_string())).child(body).child(div().row().gap(r(8.)).mt(r(22.)).children(buttons))
    }
}
