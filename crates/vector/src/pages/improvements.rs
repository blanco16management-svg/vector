//! Every improvement, in plain words, each with its own switch.
use crate::{app::*, ui::*};
use gpui::{prelude::*, *};
use vector_core::settings::Level;
use vector_core::system::tweaks::{self, Area, Tweak};

pub const LEVELS: [(Level, &str); 3] = [
    (Level::Safe, "Only changes nobody will ever notice as anything but faster."),
    (Level::Balanced, "The best mix of speed, battery life and comfort. Right for almost everyone."),
    (Level::Max, "Everything for speed. Uses more power, and turns off some things Windows likes to do."),
];

/// What to know before switching it on.
pub fn tags(t: &Tweak) -> impl Iterator<Item = Div> {
    [(t.security, "Less protection", WARN), (t.restart, "Restart", SOFT), (t.battery, "Uses more battery", SOFT)].into_iter().filter(|x| x.0).map(|(_, text, color)| tag(text, color))
}

impl Vector {
    /// The card at the top: the level, or how far it is, or what just happened.
    fn level_card(&self, cx: &mut Context<Self>) -> Div {
        let card = div().row().justify_between().gap(r(24.)).p(r(18.)).min_h(r(104.)).mb(r(20.)).rounded(r(CARD)).border_1().border_color(LINE).bg(RAISED);
        if let Some(run) = &self.run {
            return match &run.report {
                None => card.child(div().col().flex_1().min_w_0().gap(r(10.))
                    .child(div().row().justify_between().gap(r(16.)).child(div().medium().flex_1().min_w_0().truncate().child(run.now.clone())).child(div().num().text_color(SOFT).child(format!("{:.0}%", run.part * 100.))))
                    .child(bar("run-here", run.part, ACCENT_SOFT))
                    .child(div().text_color(FAINT).child(if run.slow { "This one can take a minute." } else { "You can keep using your PC." }))),
                Some(rep) => {
                    let bad = rep.errors.len();
                    let sub = if bad > 0 { format!("{} didn't work.", count(bad, "setting", "settings")) } else if rep.restart { "Some of it starts working after a restart.".into() } else { "It works right away.".into() };
                    card.child(icon(if bad > 0 { "triangle-alert" } else { "circle-check" }, 20.).text_color(if bad > 0 { WARN } else { LIVE }))
                        .child(div().col().flex_1().min_w_0().child(div().display(17.).child(super::home::outcome(run.job, rep))).child(div().text_color(SOFT).child(sub)))
                        .child(div().row().gap(r(8.)).when(rep.done.len() + bad > 0, |d| d.child(button("what", "See what changed").on(act(cx, |me, cx| { me.dialog = Some(Dialog::Report); cx.notify(); }))))
                            .child(button("done", "Done").primary().on(act(cx, |me, cx| { me.run = None; cx.notify(); }))))
                }
            };
        }
        let at = LEVELS.iter().position(|l| l.0 == self.s.level).unwrap_or(1);
        let (missing, above) = (self.missing(), self.above());
        card.child(div().col().flex_1().min_w_0().gap(r(10.)).items_start().child(segmented("level", &["Safe", "Balanced", "Maximum"], at, pick(cx, |me, i: usize, cx| { let l = LEVELS[i].0; me.set(cx, move |s| s.level = l) }))).child(div().text_color(SOFT).child(LEVELS[at].1)))
            .child(div().row().gap(r(8.)).when(above > 0, |d| d.child(button("trim", format!("Turn off {above} extra")).tip("These are on, but belong to a higher level.").on(act(cx, |me, cx| me.start_run(Job::Trim, None, cx)))))
                .child(button("optimize", if missing == 0 { "All on".into() } else { format!("Turn on {missing}") }).primary().disabled(missing == 0).on(act(cx, |me, cx| me.start_run(Job::Optimize, None, cx)))))
    }

    /// One improvement with its switch.
    fn tweak_row(&self, t: &'static Tweak, cx: &mut Context<Self>) -> Div {
        let (id, on) = (t.id, self.is_on(t.id));
        let outside = if on { None } else if !t.in_level { Some("Your choice") } else if t.level > self.s.level { Some(level_name(t.level)) } else { None };
        div().row().gap(r(20.)).min_h(r(58.)).py(r(11.)).border_t_1().border_color(LINE)
            .child(div().col().flex_1().min_w_0()
                .child(div().row().gap(r(8.)).flex_wrap().child(div().medium().child(t.title)).children(tags(t)).children(outside.map(|o| tag(o, ACCENT_SOFT))))
                .child(div().text_color(SOFT).child(t.desc)))
            .when(self.busy.contains(id), |d| d.child(spinner(15.).text_color(SOFT)))
            .child(switch(id, t.title, on, pick(cx, move |me, on, cx| me.set_tweak(id, on, cx))))
    }

    pub fn improvements(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(scan) = self.scan.get() else { return loading("Checking your PC") };
        let fits = |t: &&'static Tweak| scan.get(t.id).is_some_and(|s| s.available);
        let seen = |t: &&'static Tweak| !self.only_off || !self.is_on(t.id) || self.kept.contains(t.id);
        let off_in = |a: Option<Area>| self.missing_ones().filter(|t| a.is_none_or(|a| t.area == a)).count();
        let mut page = div().col().child(self.level_card(cx));

        // Where to look: one kind at a time, and only what's still off.
        let areas = std::iter::once(None).chain(Area::ALL.into_iter().filter(|a| tweaks::all().iter().any(|t| t.area == *a && fits(&t))).map(Some));
        page = page.child(div().row().flex_wrap().gap(r(2.)).ml(r(-10.)).mb(r(6.)).children(areas.map(|a| {
            let n = off_in(a);
            tab(SharedString::from(format!("area-{}", a.map_or("All", Area::name))), a.map_or("All", Area::name), (n > 0).then_some(n), self.area == a, act(cx, move |me, cx| { me.area = a; me.kept.clear(); cx.notify(); })).into_any_element()
        })));
        page = page.child(div().row().justify_between().min_h(r(34.)).mb(r(18.)).child(div().text_color(FAINT).small().child("The numbers show what's still off."))
            .child(div().row().gap(r(10.)).text_color(SOFT).child("Only show what's off").child(switch("only-off", "Only show what's off", self.only_off, pick(cx, |me, on: bool, cx| { me.only_off = on; me.kept.clear(); cx.notify(); })))));

        let mut shown = 0;
        for area in Area::ALL.into_iter().filter(|a| self.area.is_none_or(|b| b == *a)) {
            let here: Vec<_> = tweaks::all().iter().filter(|t| t.area == area).filter(fits).collect();
            let (on, total) = (here.iter().filter(|t| self.is_on(t.id)).count(), here.len());
            let rows: Vec<_> = here.into_iter().filter(seen).map(|t| self.tweak_row(t, cx)).collect();
            if rows.is_empty() { continue; }
            shown += rows.len();
            let off: Vec<_> = self.missing_ones().filter(|t| t.area == area).map(|t| t.id).collect();
            let right = div().row().gap(r(8.)).child(div().num().small().text_color(FAINT).child(format!("{on} of {total} on")))
                .when(!off.is_empty() && !self.running(), |d| d.child(button(SharedString::from(format!("on-{}", area.name())), format!("Turn on {}", off.len())).on(act(cx, move |me, cx| me.start_run(Job::Optimize, Some(off.clone()), cx)))));
            page = page.child(section_with(area.name(), right).children(rows)
                .when(area == Area::Browsers, |d| d.child(div().pt(r(10.)).small().text_color(FAINT).child("While any of these is on, your browser's menu says it's managed by your organization. That's Vector, and it goes away when you turn them off."))));
        }
        if shown == 0 { page = page.child(empty("circle-check", "Everything here is on", "Turn off the filter above to see all of it.")); }

        let hidden: Vec<_> = tweaks::all().iter().filter(|t| !fits(t) && self.area.is_none_or(|a| a == t.area)).collect();
        if !hidden.is_empty() && !self.only_off {
            let open = self.show_hidden;
            page = page.child(div().col().items_start().child(fold("hidden", format!("{} this PC doesn't need", count(hidden.len(), "improvement", "improvements")), open, act(cx, |me, cx| { me.show_hidden = !me.show_hidden; cx.notify(); })))
                .when(open, |d| d.child(div().col().w_full().mt(r(6.)).children(hidden.into_iter().map(|t| div().row().justify_between().gap(r(20.)).min_h(r(40.)).border_t_1().border_color(LINE).text_color(FAINT).child(t.title).child(div().small().text_right().child(t.unavailable_reason())))))));
        }
        page
    }

    /// Buttons in the top bar.
    pub fn bar_actions(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        match self.page {
            Page::Improvements => vec![button("undo-all", "Undo all").ghost().icon("undo-2").disabled(self.running()).on(act(cx, |me, cx| { me.dialog = Some(Dialog::Undo); cx.notify(); })).into_any_element()],
            Page::Apps if !self.store_picked.is_empty() => {
                let n = self.store_picked.len();
                vec![button("unpick", "Clear").ghost().on(act(cx, |me, cx| { me.store_picked.clear(); cx.notify(); })).into_any_element(), button("remove-apps", format!("Remove {}", count(n, "app", "apps"))).danger().on(act(cx, Self::ask_remove)).into_any_element()]
            }
            Page::Games if self.game.is_none() => vec![
                icon_button("rescan", "refresh-cw", "Look for new games").busy(self.looking).on(act(cx, |me, cx| me.load_games(true, cx))).into_any_element(),
                button("add-game", "Add game").icon("plus").on(act(cx, |me, cx| me.add_game(cx))).into_any_element()],
            _ => vec![],
        }
    }
}
