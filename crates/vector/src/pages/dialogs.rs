//! Questions that need an answer before anything happens.
use crate::{app::*, ui::*};
use gpui::{prelude::*, *};
use std::collections::BTreeMap;
use vector_core::engine::{names, procs, smooth};
use vector_core::system::shell;

/// Apps with a window, as (exe, name).
fn open_apps() -> Vec<(String, String)> {
    let windows = procs::windows_by_pid();
    let mut out = BTreeMap::new();
    for p in procs::Snapshotter::default().take() {
        if windows.contains_key(&p.pid) && !smooth::protected(&p.name) { out.entry(p.name.to_lowercase()).or_insert_with(|| names::of(p.pid, &p.name)); }
    }
    let mut v: Vec<_> = out.into_iter().collect();
    v.sort_by_key(|x| x.1.to_lowercase());
    v
}

impl Vector {
    pub fn pick_app(&mut self, what: PickFor, cx: &mut Context<Self>) {
        self.dialog = Some(Dialog::PickApp(what, Lazy::Loading));
        cx.notify();
        self.load(cx, open_apps, |me, l, _| if let Some(Dialog::PickApp(_, x)) = &mut me.dialog { *x = Lazy::Ready(l) });
    }

    pub fn dialog_layer(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let list = self.handle("dialog");
        // A long list gets shorter in a small window, so the buttons under it stay in view.
        let high = self.high;
        let most = move |m: f32| m.min(high - 190.).max(120.);
        let close = act(cx, |me, cx| { me.dialog = None; cx.notify(); });
        let cancel = |label: &'static str| button("cancel", label).ghost().on(act(cx, |me, cx| { me.dialog = None; cx.notify(); }));
        let text = |t: String| div().text_color(SOFT).child(t);
        let (title, body, buttons): (SharedString, AnyElement, Vec<Button>) = match self.dialog.as_ref()? {
            Dialog::Preview => {
                let ones: Vec<_> = self.missing_ones().collect();
                let rows = ones.iter().map(|t| div().col().py(r(9.)).border_b_1().border_color(LINE).child(div().row().gap(r(8.)).flex_wrap().child(div().medium().child(t.title)).children(super::improvements::tags(t))).child(div().text_color(SOFT).child(t.desc)));
                (format!("{} will be turned on", count(ones.len(), "improvement", "improvements")).into(), list_box("preview-list", &list, most(380.), rows_box().children(rows)).into_any_element(),
                    vec![button("pick", "Pick them myself").ghost().on(act(cx, |me, cx| { me.dialog = None; (me.area, me.only_off) = (None, true); me.open(Page::Improvements, cx); })), cancel("Cancel"), button("yes", "Optimize").primary().disabled(ones.is_empty()).on(act(cx, |me, cx| me.start_run(Job::Optimize, None, cx)))])
            }
            Dialog::Report => {
                let Some(Run { job, report: Some(rep), .. }) = &self.run else { self.dialog = None; return None };
                let line = |ic: &'static str, color: Rgba, title: &String, why: Option<&String>| div().row().items_start().gap(r(10.)).py(r(8.)).border_b_1().border_color(LINE).child(icon(ic, 15.).mt(r(2.5)).text_color(color))
                    .child(div().col().flex_1().min_w_0().child(title.clone()).children(why.map(|w| div().text_color(SOFT).child(w.clone()))));
                let rows = rep.errors.iter().map(|(t, e)| line("triangle-alert", WARN, t, Some(e))).chain(rep.done.iter().map(|t| line(if *job == Job::Optimize { "check" } else { "undo-2" }, LIVE, t, None)));
                (super::home::outcome(*job, rep).into(), list_box("report-list", &list, most(380.), rows_box().children(rows)).into_any_element(), vec![button("yes", "Close").primary().on(act(cx, |me, cx| { me.dialog = None; cx.notify(); }))])
            }
            Dialog::EmptyBin => ("Empty the Recycle Bin too?".into(), text(format!("The files in it ({}) can't be brought back after this. Everything else you picked is only leftovers.", bytes(self.sizes.get("recycle-bin").copied().unwrap_or(0)))).into_any_element(),
                vec![cancel("Cancel"), button("keep", "Keep the bin").on(act(cx, |me, cx| { me.picked.remove("recycle-bin"); me.empty_bin_and_clean(cx) })), button("yes", "Empty it too").danger().on(act(cx, |me, cx| me.empty_bin_and_clean(cx)))]),
            Dialog::Undo => ("Undo everything?".into(), text("Every setting Vector changed goes back to how it was before. This takes about a minute, and you can optimize again whenever you want.".into()).into_any_element(),
                vec![cancel("Cancel"), button("yes", "Undo everything").danger().on(act(cx, |me, cx| { me.start_run(Job::Undo, None, cx) }))]),
            Dialog::Restart => ("Restart your PC now?".into(), text("Save your work first. Windows closes everything and starts again.".into()).into_any_element(),
                vec![cancel("Later"), button("yes", "Restart now").primary().on(act(cx, |me, cx| {
                    me.dialog = None;
                    me.load(cx, || shell::run("shutdown.exe", &["/r", "/t", "3"], std::time::Duration::from_secs(10)).map(|_| ()).map_err(|e| vector_core::plain_error(&e)), |me, r, cx| if let Err(e) = r { me.fail(e, cx) });
                }))]),
            Dialog::Remove(l) => {
                let (l, names) = (l.clone(), l.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", "));
                let title = if l.len() == 1 { format!("Remove {names}?") } else { format!("Remove {} apps?", l.len()) };
                let many = if l.len() == 1 { "It's removed for you on this PC. You can install it again from the Microsoft Store.".into() } else { format!("{names}. They're removed for you on this PC, and you can install them again from the Microsoft Store.") };
                (title.into(), text(many).into_any_element(), vec![cancel("Cancel"), button("yes", "Remove").danger().on(act(cx, move |me, cx| { me.dialog = None; me.remove_apps(l.clone(), cx); }))])
            }
            Dialog::PickApp(what, l) => {
                let what = *what;
                let have = if what == PickFor::NeverTouch { &self.s.never_touch } else { &self.s.close_list };
                let body = match l.get() {
                    None => div().py(r(30.)).row().justify_center().child(spinner(16.).text_color(SOFT)).into_any_element(),
                    Some(l) => {
                        let rows: Vec<_> = l.iter().filter(|a| !have.contains(&a.0)).map(|(exe, name)| {
                            let e = exe.clone();
                            let id = SharedString::from(exe.clone());
                            choice(id, Role::Button, name.clone().into(), 39., |d| d.child(div().flex_1().min_w_0().truncate().child(name.clone())).child(div().small().text_color(FAINT).child(exe.clone()))
                                .on_click(cx.listener(move |me, _, _, cx| { let e = e.clone(); me.dialog = None; me.set(cx, move |s| { if what == PickFor::NeverTouch { s.never_touch.insert(e.clone()); } else { s.close_list.insert(e.clone()); } }) })))
                        }).collect();
                        if rows.is_empty() { text("Open the app first, then it shows up here.".into()).into_any_element() } else { list_box("apps", &list, most(340.), rows_box().children(rows)).into_any_element() }
                    }
                };
                (if what == PickFor::NeverTouch { "Which app should Vector leave alone?" } else { "Which app should close when you play?" }.into(), body, vec![cancel("Cancel")])
            }
            Dialog::Update => {
                let Updating::Found(rel) = &self.updating else { self.dialog = None; return None };
                let body = list_box("notes", &list, most(300.), div().text_color(SOFT).child(if rel.notes.trim().is_empty() { "Small fixes and improvements.".to_string() } else { rel.notes.replace("**", "").replace("## ", "").replace("# ", "") }));
                (format!("Vector {}", rel.version).into(), body.into_any_element(), vec![cancel("Later"), button("yes", "Update now").primary().on(act(cx, |me, cx| me.install_update(cx)))])
            }
        };
        // Enter takes the main button, unless it's one that can't be taken back: those need a real choice.
        let (go, focus) = (buttons.last().filter(|b| b.is(Kind::Primary)).and_then(Button::click), self.dialog_focus.clone());
        Some(div().id("shade").absolute().inset_0().occlude().bg(rgba(0x0000008c)).row().justify_center().on_click(move |_, w, cx| close(w, cx))
            .child(rise("dialog", div().id("dialog").role(Role::Dialog).aria_label(title.clone()).track_focus(&self.dialog_focus).on_click(|_, _, cx| cx.stop_propagation())
                .on_key_down(move |e, w, cx| if e.keystroke.key == "enter" && focus.is_focused(w) && let Some(go) = &go { cx.stop_propagation(); go(w, cx) })
                .w(r(480.)).max_w(relative(0.9)).col().p(r(20.)).rounded(r(CARD)).bg(rgb(0x131517)).border_1().border_color(LINE_STRONG)
                .shadow(vec![BoxShadow::new(px(0.), px(24.), hsla(0., 0., 0., 0.6)).blur_radius(px(70.))])
                .child(div().display(16.).mb(r(8.)).child(title)).child(body).child(div().row().justify_end().gap(r(8.)).mt(r(20.)).children(buttons)), 220))
            .into_any_element())
    }
}
