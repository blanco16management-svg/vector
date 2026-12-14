//! One clear sentence about this PC, one button, then what is going on right now.
use crate::{app::*, ui::*};
use gpui::{prelude::*, *};
use vector_core::engine::activity::Kind as What;
use vector_core::settings::Engine;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act { Optimize, Cleaner, Restart, Engine }
#[derive(Debug, PartialEq)]
pub struct Health { pub color: Rgba, pub label: String, pub headline: String, pub sub: String, pub act: Option<(Act, &'static str)> }

/// What the sentence is decided from.
#[derive(Default)]
pub struct Facts { pub scanned: bool, pub missing: usize, pub on: usize, pub restart: bool, pub engine_wanted: bool, pub engine_runs: bool, pub calmed: usize, pub mem: f32, pub disk: Option<(u64, u64)>, pub limit: f32, pub playing: Option<String> }

pub fn health(f: &Facts) -> Health {
    let h = |color, label: &str, headline: &str, sub: String, act| Health { color, label: label.into(), headline: headline.into(), sub, act };
    if let Some(g) = &f.playing { return h(LIVE, "Game mode is on", g, "Your PC is giving the game everything it can.".into(), None); }
    if !f.scanned { return h(FAINT, "One moment", "Checking your PC", "Looking at what can be better.".into(), None); }
    if let Some((free, total)) = f.disk && total > 0 && free < (total / 20).min(8 << 30) {
        return h(BAD, "Needs attention", "Your drive is almost full", format!("Only {} left. Windows gets slow without free space.", bytes(free)), Some((Act::Cleaner, "Free up space")));
    }
    if f.missing > 0 {
        let sub = if f.on == 0 { "Takes about a minute. You can undo everything at any time.".into() } else { format!("{} already on. You can undo everything at any time.", count(f.on, "is", "are")) };
        return h(ACCENT_SOFT, "Ready to optimize", &count(f.missing, "improvement is ready", "improvements are ready"), sub, Some((Act::Optimize, "Optimize")));
    }
    if f.restart { return h(WARN, "Almost done", "Restart to finish", "Some improvements start working after a restart.".into(), Some((Act::Restart, "Restart now"))); }
    if f.engine_wanted && !f.engine_runs { return h(WARN, "Needs attention", "The background engine has stopped", "It keeps background apps from slowing you down.".into(), Some((Act::Engine, "Start it"))); }
    if f.mem >= 93. { return h(WARN, "Needs attention", "Memory is almost full", "Close something you don't need, and things get faster right away.".into(), None); }
    if f.limit < 60. { return h(WARN, "Needs attention", "Your processor is being held back", "It's usually heat or the battery. Plug in the charger and give it some air.".into(), None); }
    let calm = match f.calmed { 0 => String::new(), n => format!(" {} kept calm right now.", count(n, "background app is", "background apps are")) };
    h(LIVE, "Everything is on", "Your PC is running smooth", format!("{} on.{calm}", count(f.on, "improvement is", "improvements are")), None)
}

pub fn ago(secs: i64) -> String {
    match secs { s if s < 60 => "Now".into(), s if s < 3600 => format!("{} min", s / 60), s if s < 86400 => format!("{} h", s / 3600), s if s < 86400 * 2 => "Yesterday".into(), s => format!("{} days", s / 86400) }
}

impl Vector {
    pub fn facts(&self) -> Facts {
        use vector_core::system::tweaks;
        let scan = self.scan.get();
        Facts {
            scanned: scan.is_some(), missing: self.missing(), on: scan.map_or(0, |s| tweaks::all().iter().filter(|t| s.get(t.id).is_some_and(|x| x.available && x.on)).count()),
            restart: self.restart_needed, engine_wanted: self.s.engine != Engine::Off, engine_runs: self.engine.is_some(), calmed: self.engine.as_ref().map_or(0, |e| e.calmed.len()),
            mem: self.sample.mem_pct(), disk: self.info.as_ref().map(|i| (i.disk_free, i.disk_total)), limit: if self.sample.cpu > 50. { self.sample.cpu_limit } else { 100. },
            playing: self.engine.as_ref().and_then(|e| e.playing.as_ref()).map(|p| p.name.clone()),
        }
    }

    fn act_button(&self, a: Act, label: &'static str, cx: &mut Context<Self>) -> Button {
        button("main", label).primary().big().on(act(cx, move |me, cx| match a {
            Act::Optimize => me.start_run(Job::Optimize, cx),
            Act::Cleaner => me.open(Page::Cleaner, cx),
            Act::Restart => { me.dialog = Some(Dialog::Restart); cx.notify(); }
            Act::Engine => { let e = me.s.engine; me.set_engine(e, cx); }
        }))
    }

    fn hero(&self, cx: &mut Context<Self>) -> Div {
        let frame = |color: Rgba, label: String| div().col().items_center().text_center().pt(r(30.)).pb(r(34.)).child(div().row().gap(r(10.)).text_color(SOFT).medium().child(dot(color)).child(label));
        let Some(run) = &self.run else {
            let h = health(&self.facts());
            return frame(h.color, h.label).child(div().display(40.).mt(r(14.)).mb(r(6.)).child(h.headline)).child(div().text_color(SOFT).max_w(r(440.)).child(h.sub))
                .children(h.act.map(|(a, l)| div().mt(r(22.)).child(self.act_button(a, l, cx))));
        };
        match &run.report {
            None => {
                let part = run.index as f32 / run.total.max(1) as f32;
                frame(ACCENT_SOFT, if run.job == Job::Optimize { "Optimizing" } else { "Putting things back" }.into())
                    .child(div().num().display(72.).mt(r(6.)).child(format!("{:.0}%", part * 100.)))
                    .child(div().w(r(320.)).mt(r(14.)).child(bar("run", part, ACCENT_SOFT)))
                    .child(div().mt(r(12.)).text_color(SOFT).max_w(r(420.)).truncate().child(run.now.clone()))
            }
            Some(rep) => {
                let back = run.job != Job::Optimize;
                let head = match rep.changed { 0 if rep.errors.is_empty() => if back { "Nothing to put back".into() } else { "Everything was already on".into() }, n => if back { format!("Put {} back", count(n, "setting", "settings")) } else { format!("Made {}", count(n, "improvement", "improvements")) } };
                let restart = rep.restart || self.restart_needed;
                let sub = if restart { "Restart your PC to finish." } else if rep.sign_out { "Sign out and in again to finish." } else if back { "Windows is the way it was." } else { "You should notice it right away." };
                frame(if rep.errors.is_empty() { LIVE } else { WARN }, "Done".into()).child(div().display(40.).mt(r(14.)).mb(r(6.)).child(head)).child(div().text_color(SOFT).child(sub))
                    .children(rep.restore_point_warning.clone().map(|w| div().text_color(FAINT).small().mt(r(6.)).max_w(r(440.)).child(w)))
                    .child(div().row().gap(r(8.)).mt(r(22.)).when(restart, |d| d.child(self.act_button(Act::Restart, "Restart now", cx)))
                        .child({ let b = button("done", if restart { "Later" } else { "Done" }).big().on(act(cx, |me, cx| { me.run = None; cx.notify(); })); if restart { b } else { b.primary() } }))
                    .when(!rep.errors.is_empty(), |d| d.child(div().mt(r(24.)).w_full().text_left().child(note(WARN, "triangle-alert", format!("{} didn't work: {}", count(rep.errors.len(), "setting", "settings"), rep.errors.iter().map(|e| e.0.as_str()).collect::<Vec<_>>().join(", "))))))
            }
        }
    }

    fn stat(&self, id: &'static str, label: &'static str, value: f32, about: String, page_key: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        div().id(id).role(Role::Button).aria_label(format!("{label} {value:.0} percent")).flex_1().min_w_0().col().rounded(r(CARD)).border_1().border_color(LINE).bg(RAISED).hover(|s| s.border_color(LINE_STRONG))
            .on_click(cx.listener(|me, _, _, cx| me.open(Page::Monitor, cx)))
            .child(div().col().px(r(14.)).pt(r(12.))
                .child(div().row().justify_between().child(div().text_color(SOFT).medium().child(label)).child(div().small().text_color(FAINT).num().child(about)))
                .child(div().num().display(24.).mt(r(2.)).child(format!("{value:.0}%"))))
            .child(div().h(r(44.)).mt(r(8.)).mx(r(14.)).mb(r(14.)).children(self.hist.get(page_key).map(|h| chart(h, SLOTS, 100., ACCENT_SOFT))))
    }

    pub fn home(&mut self, cx: &mut Context<Self>) -> Div {
        let s = &self.sample;
        let temp = |t: Option<f32>| t.map_or(String::new(), |t| format!("{t:.0}°"));
        let gpu = s.gpu().cloned();
        let heavy: Vec<_> = self.engine.iter().flat_map(|e| e.heavy.clone()).filter(|h| self.s.suggest_heavy && !self.s.ignored_heavy.contains(&h.exe.to_lowercase()) && !self.closing.contains(&h.exe)).take(4).collect();
        let now = vector_core::engine::now();
        let rows: Vec<AnyElement> = heavy.into_iter().map(|h| {
            let (e1, n1, e2) = (h.exe.clone(), h.name.clone(), h.exe.to_lowercase());
            let uses = match (h.cpu >= 8., h.memory > 0) { (true, _) => format!("{:.0}% processor, {}", h.cpu, bytes(h.memory)), _ => bytes(h.memory) };
            item(SharedString::from(format!("heavy-{}", h.exe)), 48.).child(div().flex_1().min_w_0().truncate().medium().child(h.name)).child(div().num().small().text_color(FAINT).child(uses))
                .child(div().row().gap(r(4.)).child(button(SharedString::from(format!("skip-{e2}")), "Ignore").ghost().on(act(cx, { let e = e2.clone(); move |me, cx| { let e = e.clone(); me.set(cx, move |s| { s.ignored_heavy.insert(e.clone()); }) } })))
                    .child(button(SharedString::from(format!("close-{e2}")), "Close").on(act(cx, move |me, cx| me.close_heavy(e1.clone(), n1.clone(), cx))))).into_any_element()
        }).collect();
        let log: Vec<AnyElement> = self.activity.iter().take(10).enumerate().map(|(i, a)| {
            let (ic, color) = match a.kind { What::Calm => ("wind", SOFT), What::Memory => ("memory-stick", SOFT), What::Game => ("gamepad-2", ACCENT_SOFT), What::Tweak => ("sliders-horizontal", SOFT), What::Clean => ("brush-cleaning", SOFT), What::Update => ("download", SOFT), What::Problem => ("triangle-alert", WARN) };
            item(("log", i), 44.).child(icon(ic, 16.).text_color(color)).child(div().flex_none().max_w(r(320.)).truncate().child(a.title.clone())).child(div().flex_1().min_w_0().truncate().text_color(FAINT).child(a.detail.clone()))
                .child(div().num().small().text_color(FAINT).flex_none().child(ago(now - a.t))).into_any_element()
        }).collect();
        let playing = self.engine.as_ref().and_then(|e| e.playing.clone());
        div().col().child(self.hero(cx))
            .children(playing.map(|p| section("This session").child(rows_box().children(p.notes.iter().cloned().chain(p.tune.clone()).enumerate().map(|(i, n)| item(("note", i), 44.).child(icon("check", 15.).text_color(LIVE)).child(n))))))
            .child(div().flex().flex_row().gap(r(12.)).mb(r(34.))
                .child(self.stat("s-cpu", "Processor", s.cpu, temp(s.cpu_temp), "cpu", cx))
                .child(self.stat("s-mem", "Memory", s.mem_pct(), format!("{} of {}", bytes(s.mem_used), bytes(s.mem_total)), "mem", cx))
                .children(gpu.map(|g| self.stat("s-gpu", "Graphics", g.load, temp(g.temp), "gpu", cx))))
            .when(!rows.is_empty(), |d| d.child(section("Using a lot right now").child(rows_box().children(rows))))
            .child(section("Recent activity").child(if log.is_empty() { div().text_color(FAINT).py(r(14.)).border_t_1().border_color(LINE).child("What Vector does for you shows up here.") } else { rows_box().children(log) }))
    }
}

#[cfg(test)]
mod tests {
    use super::{Act, Facts, ago, health};
    fn ok() -> Facts { Facts { scanned: true, on: 40, engine_wanted: true, engine_runs: true, limit: 100., ..Default::default() } }
    #[test]
    fn the_most_important_thing_comes_first() {
        assert_eq!(health(&ok()).headline, "Your PC is running smooth");
        assert_eq!(health(&Facts { missing: 1, ..ok() }).headline, "1 improvement is ready");
        assert_eq!(health(&Facts { missing: 3, disk: Some((1 << 30, 500 << 30)), ..ok() }).act, Some((Act::Cleaner, "Free up space")));
        assert_eq!(health(&Facts { playing: Some("Chess".into()), missing: 3, ..ok() }).headline, "Chess");
        assert_eq!(health(&Facts { engine_runs: false, ..ok() }).act.map(|a| a.0), Some(Act::Engine));
    }
    #[test]
    fn times() { assert_eq!([ago(5), ago(120), ago(7200), ago(90000), ago(300000)], ["Now", "2 min", "2 h", "Yesterday", "3 days"]); }
}
