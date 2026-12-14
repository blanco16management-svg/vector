//! The first start: four short steps, then the first optimize.
use super::improvements::LEVELS;
use crate::{app::*, ui::*};
use gpui::{prelude::*, *};
use vector_core::settings::{Engine, Level};

pub const STEPS: usize = 4;

/// A big choice with a title and one line of text.
fn card(id: &'static str, n: usize, title: &'static str, about: &'static str, on: bool, best: bool, set: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    stop((id, n), div().id((id, n)).role(Role::RadioButton).aria_label(title).row().gap(r(14.)).px(r(16.)).py(r(13.)).rounded(r(CARD)).border_1().border_color(if on { fade(ACCENT_SOFT, 0.7) } else { LINE }).bg(if on { fade(ACCENT, 0.12) } else { fade(RAISED, 1.) })
        .when(!on, |d| d.hover(|s| s.border_color(LINE_STRONG))).focus_visible(|s| s.border_color(TEXT)).on_click(move |_, w, cx| set(w, cx))
        .child(div().size(r(16.)).flex_none().rounded_full().border_1().border_color(if on { ACCENT_SOFT } else { LINE_STRONG }).row().justify_center().when(on, |d| d.child(div().size(r(8.)).rounded_full().bg(ACCENT_SOFT))))
        .child(div().col().flex_1().min_w_0().child(div().row().gap(r(8.)).child(div().medium().child(title)).when(best, |d| d.child(tag("Recommended", ACCENT_SOFT)))).child(div().text_color(SOFT).child(about))))
}

impl Vector {
    pub fn setup_page(&mut self, cx: &mut Context<Self>) -> Div {
        let step = self.setup.unwrap_or(0);
        let head = |t: &'static str, sub: &'static str| div().col().mb(r(26.)).child(div().display(30.).mb(r(8.)).child(t)).child(div().text_size(r(15.)).line_height(r(23.)).text_color(SOFT).child(sub));
        let body = match step {
            0 => div().col().items_center().text_center().child(logo(92.).mb(r(28.))).child(div().display(40.).mb(r(12.)).child("A smoother PC, all the time"))
                .child(div().text_size(r(15.)).line_height(r(23.)).text_color(SOFT).max_w(r(430.)).child("Vector finds what slows your PC down, fixes it, and keeps it that way. Everything can be undone."))
                .children(self.info.as_ref().map(|i| div().mt(r(26.)).text_color(FAINT).child(format!("{}, {} GB memory", i.cpu, i.memory_gb)))),
            1 => div().col().child(head("How much should Vector change?", "You can change your mind later, and turn single things on or off.")).child(div().col().gap(r(8.)).children(LEVELS.iter().enumerate().map(|(n, (l, about))| {
                let l = *l;
                card("level", n, level_name(l), about, self.s.level == l, l == Level::Balanced, act(cx, move |me, cx| me.set(cx, move |s| s.level = l)))
            }))),
            2 => div().col().child(head("When should it keep things smooth?", "A tiny engine keeps background apps from getting in your way. It uses almost nothing itself.")).child(div().col().gap(r(8.)).children([
                (Engine::Always, "Always", "The app you're using goes first, and the rest stays calm."), (Engine::Games, "Only while I play", "Wakes up when a game starts, and rests when it closes."), (Engine::Off, "Never", "Vector only does something when you open it."),
            ].into_iter().enumerate().map(|(n, (e, t, about))| card("engine", n, t, about, self.s.engine == e, e == Engine::Always, act(cx, move |me, cx| me.set(cx, move |s| s.engine = e)))))),
            _ => div().col().child(head("Last thing", "Pick what fits you. Both are easy to change in Settings."))
                .child(setting("Start with Windows", "The engine starts when you sign in. No window opens.", switch("auto", "Start with Windows", self.s.autostart, pick(cx, |me, on, cx| me.set(cx, move |s| s.autostart = on)))))
                .child(setting("Show frame rate in games", "A small pill in the corner. It stays hidden in games with anti-cheat unless you turn it on.", switch("ov", "Show frame rate in games", self.s.overlay.on, pick(cx, |me, on, cx| me.set(cx, move |s| s.overlay.on = on))))),
        };
        let go = |n: usize| act(cx, move |me, cx| { me.setup = Some(n); cx.notify(); });
        let last = step + 1 == STEPS;
        div().size_full().col().child(div().h(r(46.)).flex_none().window_control_area(WindowControlArea::Drag))
            .child(div().flex_1().min_h_0().col().items_center().justify_center().px(r(40.)).child(rise(("step", step), div().w_full().max_w(r(520.)).child(body), 320)))
            .child(div().flex_none().row().px(r(40.)).pb(r(28.)).pt(r(18.))
                .child(div().flex_1().row().when(step > 0, |d| d.child(button("back", "Back").ghost().on(go(step.saturating_sub(1))))))
                .child(div().row().gap(r(6.)).children((0..STEPS).map(|i| div().w(r(22.)).h(r(3.)).rounded_full().bg(if i <= step { TEXT } else { LINE_STRONG }))))
                .child(div().flex_1().row().justify_end().gap(r(8.))
                    .when(last, |d| d.child(button("skip", "Just look around").big().ghost().on(act(cx, |me, cx| me.finish_setup(false, cx)))).child(button("go", "Optimize my PC").big().primary().on(act(cx, |me, cx| me.finish_setup(true, cx)))))
                    .when(!last, |d| d.child(button("next", if step == 0 { "Get started" } else { "Continue" }).big().primary().on(go(step + 1))))))
    }
}
