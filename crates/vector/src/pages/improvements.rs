//! Every improvement, in plain words, each with its own switch.
use crate::{app::*, ui::*};
use gpui::{prelude::*, *};
use vector_core::settings::Level;
use vector_core::system::tweaks::{self, Area};

pub const LEVELS: [(Level, &str); 3] = [
    (Level::Safe, "Only changes nobody will ever notice as anything but faster."),
    (Level::Balanced, "The best mix of speed, battery life and comfort. Right for almost everyone."),
    (Level::Max, "Everything for speed. Uses more power, and turns off some things Windows likes to do."),
];

impl Vector {
    pub fn improvements(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(scan) = self.scan.get() else { return loading("Checking your PC") };
        let at = LEVELS.iter().position(|l| l.0 == self.s.level).unwrap_or(1);
        let (missing, above) = (self.missing(), self.above());
        let mut page = div().col().child(
            div().row().justify_between().gap(r(24.)).p(r(18.)).mb(r(30.)).rounded(r(CARD)).border_1().border_color(LINE).bg(RAISED)
                .child(div().col().flex_1().min_w_0().gap(r(10.)).items_start().child(segmented("level", &["Safe", "Balanced", "Maximum"], at, pick(cx, |me, i: usize, cx| { let l = LEVELS[i].0; me.set(cx, move |s| s.level = l) }))).child(div().text_color(SOFT).child(LEVELS[at].1)))
                .when(above > 0, |d| d.child(button("trim", format!("Turn off {above} extra")).disabled(self.running()).on(act(cx, |me, cx| me.start_run(Job::Trim, cx)))))
                .child(button("optimize", if missing == 0 { "All on".into() } else { format!("Turn on {missing}") }).primary().disabled(missing == 0 || self.running()).busy(self.running()).on(act(cx, |me, cx| me.start_run(Job::Optimize, cx)))));
        if self.restart_needed { page = page.child(div().mb(r(24.)).child(note(WARN, "refresh-cw", "Some changes start working after a restart."))); }
        let mut hidden = vec![];
        for area in Area::ALL {
            let all: Vec<_> = tweaks::all().iter().filter(|t| t.area == area).collect();
            let (here, not): (Vec<_>, Vec<_>) = all.into_iter().partition(|t| scan.get(t.id).is_some_and(|s| s.available));
            hidden.extend(not);
            if here.is_empty() { continue; }
            let on = here.iter().filter(|t| scan.get(t.id).is_some_and(|s| s.on)).count();
            let rows: Vec<_> = here.into_iter().map(|t| {
                let (id, is_on, busy) = (t.id, scan.get(t.id).is_some_and(|s| s.on), self.busy.contains(t.id));
                div().row().gap(r(20.)).min_h(r(58.)).py(r(11.)).border_t_1().border_color(LINE)
                    .child(div().col().flex_1().min_w_0()
                        .child(div().row().gap(r(8.)).flex_wrap().child(div().medium().child(t.title))
                            .when(t.security, |d| d.child(tag("Less protection", WARN))).when(t.restart, |d| d.child(tag("Restart", SOFT))).when(t.battery, |d| d.child(tag("Uses more battery", SOFT))))
                        .child(div().text_color(SOFT).child(t.desc)))
                    .when(busy, |d| d.child(spinner(15.).text_color(SOFT)))
                    .child(switch(id, t.title, is_on, pick(cx, move |me, on, cx| me.set_tweak(id, on, cx))))
            }).collect();
            let total = rows.len();
            page = page.child(section_with(area.name(), div().num().small().text_color(FAINT).child(format!("{on} of {total} on"))).children(rows)
                .when(area == Area::Browsers, |d| d.child(div().pt(r(10.)).small().text_color(FAINT).child("While any of these is on, your browser's menu says it's managed by your organization. That's Vector, and it goes away when you turn them off."))));
        }
        if !hidden.is_empty() {
            page = page.child(section("Not needed on this PC").children(hidden.into_iter().map(|t| div().row().justify_between().gap(r(20.)).min_h(r(40.)).border_t_1().border_color(LINE).text_color(FAINT).child(t.title).child(div().small().text_right().child(t.unavailable_reason())))));
        }
        page
    }

    /// Buttons in the top bar.
    pub fn bar_actions(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        match self.page {
            Page::Improvements => vec![button("undo-all", "Undo all").ghost().icon("undo-2").disabled(self.running()).on(act(cx, |me, cx| { me.dialog = Some(Dialog::Undo); cx.notify(); })).into_any_element()],
            Page::Games if self.game.is_none() => vec![
                icon_button("rescan", "refresh-cw", "Look for new games").on(act(cx, |me, cx| me.load_games(cx))).into_any_element(),
                button("add-game", "Add game").icon("plus").on(act(cx, |me, cx| me.add_game(cx))).into_any_element()],
            _ => vec![],
        }
    }
}
