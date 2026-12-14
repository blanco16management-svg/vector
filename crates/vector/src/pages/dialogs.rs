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
        let close = act(cx, |me, cx| { me.dialog = None; cx.notify(); });
        let cancel = |label: &'static str| button("cancel", label).ghost().on(act(cx, |me, cx| { me.dialog = None; cx.notify(); }));
        let text = |t: String| div().text_color(SOFT).child(t);
        let (title, body, buttons): (SharedString, AnyElement, Vec<Button>) = match self.dialog.as_ref()? {
            Dialog::Undo => ("Undo everything?".into(), text("Every setting Vector changed goes back to how it was before. This takes about a minute, and you can optimize again whenever you want.".into()).into_any_element(),
                vec![cancel("Cancel"), button("yes", "Undo everything").danger().on(act(cx, |me, cx| { me.dialog = None; me.start_run(Job::Undo, cx) }))]),
            Dialog::Restart => ("Restart your PC now?".into(), text("Save your work first. Windows closes everything and starts again.".into()).into_any_element(),
                vec![cancel("Later"), button("yes", "Restart now").primary().on(act(cx, |me, cx| {
                    me.dialog = None;
                    me.load(cx, || shell::run("shutdown.exe", &["/r", "/t", "3"], std::time::Duration::from_secs(10)).map(|_| ()).map_err(|e| format!("{e:#}")), |me, r, cx| if let Err(e) = r { me.fail(e, cx) });
                }))]),
            Dialog::Remove(a) => {
                let a = a.clone();
                (format!("Remove {}?", a.name).into(), text("It's removed for you on this PC. You can install it again from the Microsoft Store.".into()).into_any_element(),
                    vec![cancel("Cancel"), button("yes", "Remove").danger().on(act(cx, move |me, cx| { me.dialog = None; me.remove_app(a.clone(), cx); cx.notify(); }))])
            }
            Dialog::PickApp(what, l) => {
                let what = *what;
                let have = if what == PickFor::NeverTouch { &self.s.never_touch } else { &self.s.close_list };
                let body = match l.get() {
                    None => div().py(r(30.)).row().justify_center().child(spinner(16.).text_color(SOFT)).into_any_element(),
                    Some(l) => {
                        let rows: Vec<_> = l.iter().filter(|a| !have.contains(&a.0)).map(|(exe, name)| {
                            let e = exe.clone();
                            item(SharedString::from(exe.clone()), 40.).px(r(10.)).hover(|s| s.bg(HOVER)).child(div().flex_1().min_w_0().truncate().child(name.clone())).child(div().small().text_color(FAINT).child(exe.clone()))
                                .on_click(cx.listener(move |me, _, _, cx| { let e = e.clone(); me.dialog = None; me.set(cx, move |s| { if what == PickFor::NeverTouch { s.never_touch.insert(e.clone()); } else { s.close_list.insert(e.clone()); } }) }))
                        }).collect();
                        if rows.is_empty() { text("Open the app first, then it shows up here.".into()).into_any_element() } else { div().id("apps").max_h(r(340.)).overflow_y_scroll().child(rows_box().children(rows)).into_any_element() }
                    }
                };
                (if what == PickFor::NeverTouch { "Which app should Vector leave alone?" } else { "Which app should close when you play?" }.into(), body, vec![cancel("Cancel")])
            }
            Dialog::Update => {
                let Updating::Found(rel) = &self.updating else { self.dialog = None; return None };
                let body = div().id("notes").max_h(r(300.)).overflow_y_scroll().text_color(SOFT).child(if rel.notes.trim().is_empty() { "Small fixes and improvements.".to_string() } else { rel.notes.replace("**", "").replace("## ", "").replace("# ", "") });
                (format!("Vector {}", rel.version).into(), body.into_any_element(), vec![cancel("Later"), button("yes", "Update now").primary().on(act(cx, |me, cx| me.install_update(cx)))])
            }
        };
        Some(div().id("shade").absolute().inset_0().occlude().bg(rgba(0x0000008c)).row().justify_center().on_click(move |_, w, cx| close(w, cx))
            .child(rise("dialog", div().id("dialog").role(Role::Dialog).aria_label(title.clone()).on_click(|_, _, cx| cx.stop_propagation()).w(r(460.)).max_w(relative(0.9)).col().p(r(20.)).rounded(r(CARD)).bg(rgb(0x131517)).border_1().border_color(LINE_STRONG)
                .shadow(vec![BoxShadow::new(px(0.), px(24.), hsla(0., 0., 0., 0.6)).blur_radius(px(70.))])
                .child(div().display(16.).mb(r(8.)).child(title)).child(body).child(div().row().justify_end().gap(r(8.)).mt(r(20.)).children(buttons)), 220))
            .into_any_element())
    }
}
