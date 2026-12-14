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
pub struct Facts { pub scanned: bool, pub missing: usize, pub on: usize, pub restart: bool, pub engine_wanted: bool, pub engine_runs: bool, pub calmed: usize, pub mem_full: bool, pub disk: Option<(u64, u64)>, pub held_back: bool, pub playing: Option<String> }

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
    if f.mem_full { return h(WARN, "Needs attention", "Memory is almost full", "Close something you don't need, and things get faster right away.".into(), None); }
    if f.held_back { return h(WARN, "Needs attention", "Your processor is being held back", "It's usually heat or the battery. Plug in the charger and give it some air.".into(), None); }
    let calm = match f.calmed { 0 => String::new(), n => format!(" {} kept calm right now.", count(n, "background app is", "background apps are")) };
    h(LIVE, "Everything is on", "Your PC is running smooth", format!("{} on.{calm}", count(f.on, "improvement is", "improvements are")), None)
}

pub fn ago(secs: i64) -> String {
    match secs { s if s < 60 => "Now".into(), s if s < 3600 => format!("{} min", s / 60), s if s < 86400 => format!("{} h", s / 3600), s if s < 86400 * 2 => "Yesterday".into(), s => format!("{} days", s / 86400) }
}

/// What an optimize or undo came to, in a few words.
pub fn outcome(job: Job, rep: &vector_core::system::optimize::Report) -> String {
    match (rep.changed, job) {
        (0, Job::Optimize) if rep.errors.is_empty() => "Everything was already on".into(),
        (0, _) if rep.errors.is_empty() => "Nothing to put back".into(),
        (n, Job::Optimize) => format!("Made {}", count(n, "improvement", "improvements")),
        (n, _) => format!("Put {} back", count(n, "setting", "settings")),
    }
}

impl Vector {
    pub fn facts(&self) -> Facts {
        use vector_core::system::tweaks;
        let scan = self.scan.get();
        Facts {
            scanned: scan.is_some(), missing: self.missing(), on: scan.map_or(0, |s| tweaks::all().iter().filter(|t| s.get(t.id).is_some_and(|x| x.available) && self.is_on(t.id)).count()),
            // Right after opening, the engine gets a moment to start before anyone worries about it.
            restart: self.s.restart_needed(), engine_wanted: self.s.engine != Engine::Off, engine_runs: self.engine.is_some() || self.engine_starting(), calmed: self.engine.as_ref().map_or(0, |e| e.calmed.len()),
            mem_full: self.mem_full.on, disk: self.info.as_ref().map(|i| (i.disk_free, i.disk_total)), held_back: self.held_back.on,
            playing: self.engine.as_ref().and_then(|e| e.playing.as_ref()).map(|p| p.name.clone()),
        }
    }

    fn act_button(&self, a: Act, label: &'static str, cx: &mut Context<Self>) -> Button {
        button("main", label).primary().big().on(act(cx, move |me, cx| match a {
            Act::Optimize => me.start_run(Job::Optimize, None, cx),
            Act::Cleaner => me.open(Page::Cleaner, cx),
            Act::Restart => { me.dialog = Some(Dialog::Restart); cx.notify(); }
            Act::Engine => { let e = me.s.engine; me.set_engine(e, cx); }
        }))
    }

    fn hero(&self, cx: &mut Context<Self>) -> Div {
        let frame = |color: Rgba, label: String| div().col().items_center().text_center().pt(r(30.)).pb(r(34.)).child(div().row().gap(r(10.)).text_color(SOFT).medium().child(dot(color)).child(label));
        let Some(run) = &self.run else {
            let h = health(&self.facts());
            let look = h.act.filter(|a| a.0 == Act::Optimize).map(|_| button("preview", "See what changes").big().ghost().on(act(cx, |me, cx| { me.dialog = Some(Dialog::Preview); cx.notify(); })));
            return frame(h.color, h.label).child(div().display(40.).mt(r(14.)).mb(r(6.)).child(h.headline)).child(div().text_color(SOFT).max_w(r(440.)).child(h.sub))
                .children(h.act.map(|(a, l)| div().row().gap(r(8.)).mt(r(22.)).child(self.act_button(a, l, cx)).children(look)));
        };
        match &run.report {
            None => frame(ACCENT_SOFT, if run.job == Job::Optimize { "Optimizing" } else { "Putting things back" }.into())
                .child(div().num().display(72.).mt(r(6.)).child(format!("{:.0}%", run.part * 100.)))
                .child(div().w(r(320.)).mt(r(14.)).child(bar("run", run.part, ACCENT_SOFT)))
                .child(div().mt(r(12.)).text_color(SOFT).max_w(r(420.)).truncate().child(run.now.clone()))
                .child(div().mt(r(2.)).h(r(20.)).text_color(FAINT).when(run.slow, |d| d.child("This one can take a minute."))),
            Some(rep) => {
                let (restart, many) = (rep.restart || self.s.restart_needed(), rep.done.len() + rep.errors.len());
                let sub = if restart { "Restart your PC to finish." } else if rep.sign_out { "Sign out and in again to finish." } else if run.job != Job::Optimize { "Windows is the way it was." } else { "You should notice it right away." };
                frame(if rep.errors.is_empty() { LIVE } else { WARN }, "Done".into()).child(div().display(40.).mt(r(14.)).mb(r(6.)).child(outcome(run.job, rep))).child(div().text_color(SOFT).child(sub))
                    .children(rep.restore_point_warning.clone().map(|w| div().text_color(FAINT).small().mt(r(6.)).max_w(r(440.)).child(w)))
                    .child(div().row().gap(r(8.)).mt(r(22.)).when(restart, |d| d.child(self.act_button(Act::Restart, "Restart now", cx)))
                        .child({ let b = button("done", if restart { "Later" } else { "Done" }).big().on(act(cx, |me, cx| { me.run = None; cx.notify(); })); if restart { b } else { b.primary() } })
                        .when(many > 0, |d| d.child(button("what", "See what changed").big().ghost().on(act(cx, |me, cx| { me.dialog = Some(Dialog::Report); cx.notify(); })))))
                    .when(!rep.errors.is_empty(), |d| d.child(div().mt(r(24.)).w_full().text_left().child(note(WARN, "triangle-alert", format!("{} didn't work. The rest is fine, and you can try again at any time.", count(rep.errors.len(), "setting", "settings"))))))
            }
        }
    }

    fn stat(&self, id: &'static str, label: &'static str, value: f32, about: String, page_key: &'static str, cx: &mut Context<Self>) -> Stop {
        stop(id, div().id(id).role(Role::Button).aria_label(format!("{label} {value:.0} percent")).focus_visible(|s| s.border_color(FOCUS)).flex_1().min_w_0().col().rounded(r(CARD)).border_1().border_color(LINE).bg(RAISED).hover(|s| s.border_color(LINE_STRONG))
            .on_click(cx.listener(|me, _, _, cx| me.open(Page::Monitor, cx)))
            .child(div().col().px(r(14.)).pt(r(12.))
                .child(div().row().justify_between().child(div().text_color(SOFT).medium().child(label)).child(div().small().text_color(FAINT).num().child(about)))
                .child(div().num().display(24.).mt(r(2.)).child(format!("{value:.0}%"))))
            .child(div().h(r(44.)).mt(r(8.)).mx(r(14.)).mb(r(14.)).children(self.hist.get(page_key).map(|h| chart(h, SLOTS, 100., ACCENT_SOFT)))))
    }

    pub fn home(&mut self, cx: &mut Context<Self>) -> Div {
        let s = &self.sample;
        let temp = |t: Option<f32>| t.map_or(String::new(), |t| format!("{t:.0}°"));
        let gpu = s.gpu().cloned();
        let now = vector_core::engine::now();
        let rows: Vec<AnyElement> = self.heavy.iter().map(|h| {
            let (e1, n1, e2, n2) = (h.exe.clone(), h.name.clone(), h.exe.clone(), h.name.clone());
            let uses = match (h.cpu >= 8., h.memory > 0) { (true, _) => format!("{:.0}% processor, {}", h.cpu, bytes(h.memory)), _ => bytes(h.memory) };
            let closing = self.closing.contains(&h.exe);
            item(SharedString::from(format!("heavy-{}", h.exe)), 48.).child(div().flex_1().min_w_0().truncate().medium().child(h.name.clone())).child(div().num().small().text_color(FAINT).child(uses))
                .child(div().row().gap(r(4.)).child(button(SharedString::from(format!("skip-{}", h.exe)), "Ignore").ghost().disabled(closing).on(act(cx, move |me, cx| me.ignore_heavy(e2.clone(), n2.clone(), cx))))
                    .child(button(SharedString::from(format!("close-{}", h.exe)), "Close").busy(closing).on(act(cx, move |me, cx| me.close_heavy(e1.clone(), n1.clone(), false, cx))))).into_any_element()
        }).collect();
        let log: Vec<AnyElement> = self.activity.iter().take(10).enumerate().map(|(i, a)| {
            let (ic, color) = match a.kind { What::Calm => ("wind", SOFT), What::Memory => ("memory-stick", SOFT), What::Game => ("gamepad-2", ACCENT_SOFT), What::Tweak => ("sliders-horizontal", SOFT), What::Clean => ("brush-cleaning", SOFT), What::Update => ("download", SOFT), What::Problem => ("triangle-alert", WARN) };
            let all: SharedString = a.detail.clone().into();
            item(("log", i), 44.).when(a.detail.chars().count() > 40, |d| d.tooltip(move |_, cx| cx.new(|_| Tip(all.clone())).into())).child(icon(ic, 16.).text_color(color)).child(div().flex_none().max_w(r(320.)).truncate().child(a.title.clone())).child(div().flex_1().min_w_0().truncate().text_color(FAINT).child(a.detail.clone()))
                .child(div().num().small().text_color(FAINT).flex_none().child(ago(now - a.t))).into_any_element()
        }).collect();
        let playing = self.engine.as_ref().and_then(|e| e.playing.clone());
        div().col().child(self.hero(cx))
            .children(playing.map(|p| section("This session").child(rows_box().children(p.notes.iter().cloned().chain(p.tune.clone()).enumerate().map(|(i, n)| item(("note", i), 44.).child(icon("check", 15.).text_color(LIVE)).child(n))))))
            .child(div().flex().flex_row().gap(r(12.)).mb(r(34.))
                .child(self.stat("s-cpu", "Processor", s.cpu, temp(s.cpu_temp), "cpu", cx))
                .child(self.stat("s-mem", "Memory", s.mem_pct(), format!("{} of {}", bytes(s.mem_used), bytes(s.mem_total)), "mem", cx))
                .children(gpu.map(|g| self.stat("s-gpu", "Graphics", g.load, temp(g.temp), "gpu", cx))))
            .when(!rows.is_empty(), |d| d.child(section("Using a lot right now").child(rows_box().id("heavy").on_hover(cx.listener(|me, on: &bool, _, _| me.heavy_held = *on)).children(rows))))
            .child(section("Recent activity").child(if log.is_empty() { div().text_color(FAINT).py(r(14.)).border_t_1().border_color(LINE).child("What Vector does for you shows up here.") } else { rows_box().children(log) }))
    }
}

#[cfg(test)]
mod tests {
    use super::{Act, Facts, ago, health};
    fn ok() -> Facts { Facts { scanned: true, on: 40, engine_wanted: true, engine_runs: true, ..Default::default() } }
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
