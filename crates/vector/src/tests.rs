//! Drives the window with keys and clicks, without a real window and without changing anything on the PC.
use crate::{app::*, ui::*};
use gpui::{div, point, prelude::*, px, size, Context, Entity, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, TestAppContext, VisualTestContext, Window};
use std::{cell::RefCell, rc::Rc};
use vector_core::{engine::state::Heavy, settings::Settings, system::{apps::StoreApp, optimize::{self, Status}, tweaks}};

/// Presses and lets go of each key, like a hand does. Buttons only react when the key comes up again.
fn press(cx: &mut VisualTestContext, keys: &'static str) {
    for k in keys.split(' ') {
        let keystroke = Keystroke::parse(k).unwrap();
        cx.simulate_event(KeyDownEvent { keystroke: keystroke.clone(), is_held: false, prefer_character_input: false });
        cx.simulate_event(KeyUpEvent { keystroke });
        cx.run_until_parked();
    }
}

/// A window where nothing can be started: an endless run is going on, so Vector refuses to begin another.
fn open<'a>(cx: &'a mut TestAppContext, f: impl FnOnce(&mut Vector)) -> (Entity<Vector>, &'a mut VisualTestContext) {
    let (v, cx) = cx.add_window_view(|window, cx| {
        let mut me = Vector::blank(Settings { setup_done: true, engine: vector_core::settings::Engine::Off, ..Default::default() }, Some(Page::Monitor), None, None, cx);
        me.focus.focus(window, cx);
        me.listen(window, cx);
        me.scan = Lazy::Ready(tweaks::all().iter().map(|t| (t.id, Status { available: true, on: false, ours: false })).collect());
        me.games = Lazy::Ready(vec![]);
        me.run = Some(Run { job: Job::Optimize, now: "Test".into(), slow: false, part: 0.5, report: None });
        f(&mut me);
        me
    });
    cx.run_until_parked();
    (v, cx)
}

#[gpui::test]
fn pages_by_key_and_back(cx: &mut TestAppContext) {
    let (v, cx) = open(cx, |_| {});
    press(cx, "ctrl-2");
    assert_eq!(v.read_with(cx, |me, _| me.page), Page::Improvements);
    press(cx, "ctrl-,");
    v.update(cx, |me, cx| { me.tab = Tab::Overlay; cx.notify() });
    press(cx, "ctrl-4");
    assert_eq!(v.read_with(cx, |me, _| me.page), Page::Monitor);
    press(cx, "alt-left");
    assert_eq!(v.read_with(cx, |me, _| (me.page, me.tab)), (Page::Settings, Tab::Overlay), "back goes to the same tab");
    press(cx, "alt-left alt-left alt-left");
    assert_eq!(v.read_with(cx, |me, _| me.page), Page::Monitor, "and stops at the first page");
}

#[gpui::test]
fn back_leaves_a_game_first(cx: &mut TestAppContext) {
    let (v, cx) = open(cx, |_| {});
    press(cx, "ctrl-3");
    v.update(cx, |me, cx| { me.game = Some("x".into()); cx.notify() });
    cx.run_until_parked();
    press(cx, "escape");
    assert_eq!(v.read_with(cx, |me, _| (me.page, me.game.is_none())), (Page::Games, true));
}

#[gpui::test]
fn a_question_keeps_the_keyboard(cx: &mut TestAppContext) {
    let (v, cx) = open(cx, |_| {});
    let before = cx.update(|w, cx| w.focused(cx));
    v.update(cx, |me, cx| { me.dialog = Some(Dialog::Restart); cx.notify() });
    cx.run_until_parked();
    for keys in ["tab", "tab", "tab", "shift-tab", "shift-tab", "shift-tab", "shift-tab"] {
        press(cx, keys);
        let inside = cx.update(|w, cx| v.read(cx).dialog_focus.contains_focused(w, cx));
        assert!(inside, "Tab left the question");
    }
    press(cx, "ctrl-2");
    assert_eq!(v.read_with(cx, |me, _| me.page), Page::Monitor, "pages behind it stay put");
    press(cx, "escape");
    cx.run_until_parked();
    assert!(v.read_with(cx, |me, _| me.dialog.is_none()));
    assert_eq!(cx.update(|w, cx| w.focused(cx)), before, "the keyboard goes back to where it was");
}

#[gpui::test]
fn enter_takes_the_safe_button_only(cx: &mut TestAppContext) {
    let report = optimize::Report { changed: 1, done: vec!["Game Mode".into()], ..Default::default() };
    let (v, cx) = open(cx, |me| if let Some(r) = &mut me.run { r.report = Some(report) });
    v.update(cx, |me, cx| { me.dialog = Some(Dialog::Report); cx.notify() });
    cx.run_until_parked();
    press(cx, "enter");
    assert!(v.read_with(cx, |me, _| me.dialog.is_none()), "Enter closes a list");
    // Removing can't be answered by Enter alone. The app doesn't exist, so nothing could happen either way.
    v.update(cx, |me, cx| { me.dialog = Some(Dialog::Remove(vec![StoreApp { id: "none".into(), name: "None".into(), junk: true }])); cx.notify() });
    cx.run_until_parked();
    press(cx, "enter");
    assert!(v.read_with(cx, |me, _| me.dialog.is_some()), "Enter doesn't remove");
}

#[gpui::test]
fn closing_a_question_presses_nothing_behind_it(cx: &mut TestAppContext) {
    let (v, cx) = open(cx, |me| me.page = Page::Settings);
    press(cx, "tab tab");
    let (page, tab) = v.read_with(cx, |me, _| (me.page, me.tab));
    for key in ["enter", "space", "escape"] {
        v.update(cx, |me, cx| { me.dialog = Some(Dialog::Preview); cx.notify() });
        cx.run_until_parked();
        press(cx, key);
        if v.read_with(cx, |me, _| me.dialog.is_some()) { press(cx, "escape"); }
        assert_eq!(v.read_with(cx, |me, _| (me.dialog.is_none(), me.page, me.tab)), (true, page, tab), "{key}");
    }
}

#[gpui::test]
fn tab_scrolls_to_what_it_reaches(cx: &mut TestAppContext) {
    let (v, cx) = open(cx, |me| (me.page, me.tab) = (Page::Settings, Tab::Overlay));
    cx.simulate_resize(size(px(900.), px(560.)));
    cx.run_until_parked();
    let at = |cx: &mut VisualTestContext| v.update(cx, |me, _| me.handle("settings-overlay").offset().y);
    assert_eq!(at(cx), px(0.));
    // Around once, and look at the furthest it got: the last switch is far below the window.
    let mut lowest = px(0.);
    for _ in 0..40 { press(cx, "tab"); cx.run_until_parked(); lowest = lowest.min(at(cx)); }
    assert!(lowest < px(-200.), "only got to {lowest:?}");
}

#[gpui::test]
fn keys_scroll_and_stop_at_the_ends(cx: &mut TestAppContext) {
    let (v, cx) = open(cx, |me| (me.page, me.tab) = (Page::Settings, Tab::Overlay));
    cx.simulate_resize(size(px(900.), px(560.)));
    cx.run_until_parked();
    let at = |cx: &mut VisualTestContext| v.update(cx, |me, _| { let h = me.handle("settings-overlay"); (h.offset().y, h.max_offset().y) });
    press(cx, "up");
    assert_eq!(at(cx).0, px(0.));
    press(cx, "end down pagedown");
    let (y, max) = at(cx);
    assert!(max > px(0.) && y == -max);
    v.update(cx, |me, cx| { me.tab = Tab::Look; cx.notify() });
    assert_eq!(v.update(cx, |me, _| { let id = me.scroll_id(); me.handle(id).offset().y }), px(0.), "another tab starts at its own top");
}

#[gpui::test]
fn only_off_keeps_what_you_just_switched(cx: &mut TestAppContext) {
    let (v, cx) = open(cx, |me| { me.page = Page::Improvements; me.only_off = true; });
    v.update(cx, |me, cx| {
        let before = me.missing();
        me.wanted.insert("game-mode", true); // what a click does right away
        assert!(me.is_on("game-mode") && me.missing() == before - 1);
        me.kept.insert("game-mode");
        cx.notify();
    });
    cx.run_until_parked();
}

struct Picker { picked: usize, set: Rc<RefCell<Vec<usize>>> }
impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity();
        div().id("top").size_full().on_key_down(|e, w, cx| if e.keystroke.key == "tab" { w.focus_next(cx) })
            .child(div().flex().child(select("s", (0..24).map(|n| format!("{n:02}:00").into()).collect(), Some(self.picked), move |i, _, cx| me.update(cx, |me, cx| { me.picked = i; me.set.borrow_mut().push(i); cx.notify() }))))
    }
}

#[gpui::test]
fn menu_opens_and_closes(cx: &mut TestAppContext) {
    let set = Rc::new(RefCell::new(vec![]));
    let log = set.clone();
    let (v, cx) = cx.add_window_view(|_, _| Picker { picked: 18, set: log });
    cx.run_until_parked();
    let button = point(px(20.), px(15.));
    let click = |cx: &mut VisualTestContext, at| { cx.simulate_click(at, Modifiers::default()); cx.run_until_parked(); };
    // Open, close with the same button, then open it again and pick with the keyboard: only that last one counts.
    click(cx, button);
    click(cx, button);
    press(cx, "enter"); // closed, so this opens it
    press(cx, "down down up enter");
    assert_eq!(*set.borrow(), [19]);
    // Escape leaves everything as it was.
    press(cx, "down down escape");
    assert_eq!((set.borrow().len(), v.read_with(cx, |p, _| p.picked)), (1, 19));
}

#[gpui::test]
fn menu_hangs_under_its_button(cx: &mut TestAppContext) {
    let set = Rc::new(RefCell::new(vec![]));
    let log = set.clone();
    let (_, cx) = cx.add_window_view(|_, _| Picker { picked: 0, set: log });
    cx.run_until_parked();
    for (row, y) in [(0, 54.), (2, 114.)] {
        cx.simulate_click(point(px(20.), px(15.)), Modifiers::default());
        cx.run_until_parked();
        cx.simulate_click(point(px(40.), px(y)), Modifiers::default());
        cx.run_until_parked();
        assert_eq!(set.borrow().last(), Some(&row));
    }
}

#[test]
fn lists_hold_still() {
    let h = |exe: &str, cpu: f32| Heavy { exe: exe.into(), name: exe.into(), cpu, memory: 0 };
    let names = |l: &[Heavy]| l.iter().map(|h| h.exe.clone()).collect::<Vec<_>>();
    let mut shown = vec![h("a", 50.), h("b", 20.)];
    settle(&mut shown, vec![h("b", 70.), h("a", 10.)], false);
    assert_eq!((names(&shown), shown[1].cpu), (vec!["a".to_string(), "b".into()], 70.), "new numbers, same places");
    settle(&mut shown, vec![h("c", 90.), h("b", 5.)], true);
    assert_eq!(names(&shown), ["a", "b"], "nothing moves under the mouse");
    settle(&mut shown, vec![h("c", 90.), h("b", 5.)], false);
    assert_eq!(names(&shown), ["b", "c"]);
}

#[test]
fn headline_waits_before_it_changes_its_mind() {
    let mut s = Steady::default();
    for v in [95., 92., 95., 92., 95., 95., 95., 95.] { s.feed(v >= 93., v < 89.); }
    assert!(!s.on, "a number that jumps around changes nothing");
    s.feed(true, false);
    assert!(s.on);
    for _ in 0..20 { s.feed(false, false); }
    assert!(s.on, "just under the limit isn't better yet");
    for _ in 0..5 { s.feed(false, true); }
    assert!(!s.on);
}

#[test]
fn names_in_sentences() {
    assert_eq!(["Temporary files", "Windows Update leftovers", "Recycle Bin"].map(in_sentence), ["temporary files", "Windows Update leftovers", "Recycle Bin"]);
}
