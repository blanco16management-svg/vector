//! The window: what it knows, the frame around the pages, and the background work pages ask for.
use crate::ui::*;
use futures::{StreamExt, channel::mpsc as stream};
use gpui::{prelude::*, *};
use std::{collections::{BTreeMap, VecDeque}, path::PathBuf, sync::mpsc, thread::JoinHandle};
use vector_core::engine::{activity, autostart, host, info::{self, Info}, live::{Sample, Sampler}, state::EngineState, update};
use vector_core::settings::{Engine, Level, Settings};
use vector_core::system::{apps, cleaner, games, net, optimize, startup, tweaks};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page { Home, Improvements, Games, Monitor, Network, Startup, Cleaner, Apps, Settings }
impl Page {
    pub const ALL: [(Page, &'static str, &'static str, &'static str); 9] = [
        (Page::Home, "home", "Home", "house"), (Page::Improvements, "improvements", "Improvements", "sliders-horizontal"), (Page::Games, "games", "Games", "gamepad-2"),
        (Page::Monitor, "monitor", "Monitor", "activity"), (Page::Network, "network", "Network", "globe"),
        (Page::Startup, "startup", "Startup apps", "power"), (Page::Cleaner, "cleaner", "Clean up", "brush-cleaning"), (Page::Apps, "apps", "Remove apps", "package"),
        (Page::Settings, "settings", "Settings", "settings"),
    ];
    pub fn from_key(k: &str) -> Self { Self::ALL.iter().find(|p| p.1 == k).map_or(Page::Home, |p| p.0) }
    fn info(self) -> &'static (Page, &'static str, &'static str, &'static str) { Self::ALL.iter().find(|p| p.0 == self).unwrap_or(&Self::ALL[0]) }
    pub fn title(self) -> &'static str { self.info().2 }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab { General, Engine, Playing, Overlay, Maintenance, Look, About }

/// Loaded once, when a page first needs it.
#[derive(Default)]
pub enum Lazy<T> { #[default] No, Loading, Ready(T) }
impl<T> Lazy<T> {
    pub fn get(&self) -> Option<&T> { if let Lazy::Ready(t) = self { Some(t) } else { None } }
    pub fn get_mut(&mut self) -> Option<&mut T> { if let Lazy::Ready(t) = self { Some(t) } else { None } }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Job { Optimize, Undo, Trim }
/// An optimize or undo that is running, or just finished.
pub struct Run { pub job: Job, pub now: String, pub index: usize, pub total: usize, pub report: Option<optimize::Report> }

pub enum Dialog { Undo, Restart, Remove(apps::StoreApp), PickApp(PickFor, Lazy<Vec<(String, String)>>), Update }
#[derive(Clone, Copy, PartialEq)]
pub enum PickFor { NeverTouch, CloseList }

pub struct Toast { id: usize, text: SharedString, bad: bool }
pub struct Ping { pub samples: Vec<Option<f64>>, pub result: Option<Result<net::Ping, String>> }
pub enum Updating { No, Checking, Latest, Found(update::Release), Downloading(update::Release, f32), Failed(String) }

type Change = Box<dyn FnOnce(&mut Settings) + Send>;

pub struct Vector {
    pub s: Settings,
    save: Option<mpsc::Sender<Change>>,
    saver: Option<JoinHandle<()>>,
    pub focus: FocusHandle,
    pub page: Page,
    pub tab: Tab,
    pub game: Option<String>,
    pub setup: Option<usize>,
    pub scroll: BTreeMap<&'static str, ScrollHandle>,

    pub sample: Sample,
    pub hist: BTreeMap<&'static str, VecDeque<f32>>,
    pub engine: Option<EngineState>,
    pub activity: Vec<activity::Entry>,
    activity_at: Option<std::time::SystemTime>,
    pub info: Option<Info>,
    pub autostart: Option<bool>,

    pub scan: Lazy<optimize::Scan>,
    pub run: Option<Run>,
    pub restart_needed: bool,
    pub close_after: bool,
    pub busy: std::collections::BTreeSet<String>, // ids of things being switched right now
    pub closing: std::collections::BTreeSet<String>,

    pub games: Lazy<Vec<games::Game>>,
    pub tuning: Option<crate::pages::Tuning>,
    pub startup: Lazy<Vec<startup::StartupApp>>,
    pub sizes: BTreeMap<&'static str, u64>,
    pub cleaning: bool,
    pub cleaned: Option<u64>,
    pub picked: std::collections::BTreeSet<&'static str>,
    pub store: Lazy<Vec<apps::StoreApp>>,
    pub adapters: Lazy<Vec<net::Adapter>>,
    pub ping: Option<Ping>,
    pub ping_stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub dns: Lazy<Vec<net::DnsResult>>,
    pub updating: Updating,

    pub dialog: Option<Dialog>,
    toasts: Vec<Toast>,
    toast_id: usize,
}

pub const SLOTS: usize = 60;

impl Vector {
    pub fn new(page: Option<Page>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let s = Settings::load();
        let (tx, rx) = mpsc::channel::<Change>();
        // One thread writes settings, in order, and several quick changes (a slider) become one write.
        let saver = std::thread::spawn(move || while let Ok(first) = rx.recv() {
            std::thread::sleep(ms(60));
            let all: Vec<Change> = std::iter::once(first).chain(rx.try_iter()).collect();
            if Settings::update(|s| for c in all { c(s) }).is_ok() { host::reload(); }
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut me = Self {
            page: page.unwrap_or_else(|| Page::from_key(&s.start_page)), setup: (!s.setup_done).then_some(0),
            s, save: Some(tx), saver: Some(saver), focus, tab: Tab::General, game: None, scroll: BTreeMap::new(),
            sample: Sample::default(), hist: BTreeMap::new(), engine: EngineState::load(), activity: activity::read(60), activity_at: activity::modified(), info: None, autostart: None,
            scan: Lazy::No, run: None, restart_needed: false, close_after: false, busy: Default::default(), closing: Default::default(),
            games: Lazy::No, tuning: None, startup: Lazy::No, sizes: BTreeMap::new(), cleaning: false, cleaned: None, picked: Default::default(), store: Lazy::No,
            adapters: Lazy::No, ping: None, ping_stop: Default::default(), dns: Lazy::No, updating: Updating::No,
            dialog: None, toasts: vec![], toast_id: 0,
        };
        me.look(window, cx);
        me.start_sampling(window, cx);
        me.rescan(cx);
        me.load(cx, || (info::read(), autostart::is_on()), |me, (i, a), _| { me.info = Some(i); me.autostart = Some(a); });
        if me.s.check_updates && me.s.setup_done { me.check_update(false, cx); }
        let page = me.page;
        me.open(page, cx);
        me
    }

    // ---------- helpers for pages ----------
    /// Changes a setting now in the window, and shortly after on disk and in the engine.
    pub fn set(&mut self, cx: &mut Context<Self>, change: impl Fn(&mut Settings) + Send + 'static) {
        change(&mut self.s);
        if let Some(t) = &self.save { let _ = t.send(Box::new(change)); }
        cx.notify();
    }
    /// Does slow work on another thread, then hands the result to the window.
    pub fn load<T: Send + 'static>(&self, cx: &mut Context<Self>, work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static) {
        let job = cx.background_executor().spawn(async move { work() });
        cx.spawn(async move |me, cx| { let r = job.await; let _ = me.update(cx, |me, cx| { done(me, r, cx); cx.notify(); }); }).detach();
    }
    pub fn toast(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) { self.show_toast(text.into(), false, cx) }
    pub fn fail(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) { self.show_toast(text.into(), true, cx) }
    fn show_toast(&mut self, text: SharedString, bad: bool, cx: &mut Context<Self>) {
        self.toast_id += 1;
        let id = self.toast_id;
        self.toasts.push(Toast { id, text, bad });
        if self.toasts.len() > 3 { self.toasts.remove(0); }
        cx.notify();
        cx.spawn(async move |me, cx| {
            cx.background_executor().timer(ms(if bad { 8000 } else { 4000 })).await;
            let _ = me.update(cx, |me, cx| { me.toasts.retain(|t| t.id != id); cx.notify(); });
        }).detach();
    }
    pub fn handle(&mut self, id: &'static str) -> ScrollHandle { self.scroll.entry(id).or_default().clone() }

    /// Applies the look settings to the window.
    pub fn look(&self, window: &mut Window, cx: &mut App) {
        window.set_rem_size(px(16. * self.s.text_size.clamp(80, 150) as f32 / 100.));
        cx.set_reduce_motion(!self.s.animations);
    }

    pub fn open(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        self.game = None;
        match page {
            Page::Games if matches!(self.games, Lazy::No) => self.load_games(cx),
            Page::Startup if matches!(self.startup, Lazy::No) => { self.startup = Lazy::Loading; self.load(cx, startup::list, |me, l, _| me.startup = Lazy::Ready(l)); }
            Page::Cleaner => self.measure(cx),
            Page::Apps if matches!(self.store, Lazy::No) => { self.store = Lazy::Loading; self.load(cx, apps::list, |me, l, _| me.store = Lazy::Ready(l)); }
            Page::Network if matches!(self.adapters, Lazy::No) => { self.adapters = Lazy::Loading; self.load(cx, net::adapters, |me, l, _| me.adapters = Lazy::Ready(l)); }
            _ => {}
        }
        cx.notify();
    }

    pub fn load_games(&mut self, cx: &mut Context<Self>) {
        if self.games.get().is_none() { self.games = Lazy::Loading; }
        let custom = self.s.custom_games.clone();
        self.load(cx, move || games::scan(&custom), |me, l, _| me.games = Lazy::Ready(l));
    }
    pub fn measure(&mut self, cx: &mut Context<Self>) {
        for c in cleaner::categories() {
            let id = c.id;
            if c.recommended && self.sizes.is_empty() { self.picked.insert(id); }
            self.load(cx, move || cleaner::size(id), move |me, n, _| { me.sizes.insert(id, n); });
        }
    }
    pub fn rescan(&mut self, cx: &mut Context<Self>) {
        if self.scan.get().is_none() { self.scan = Lazy::Loading; }
        self.load(cx, optimize::scan, |me, s, _| me.scan = Lazy::Ready(s));
    }

    fn start_sampling(&mut self, window: &Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |me, cx| {
            let mut sampler = cx.background_executor().spawn(async { Sampler::new() }).await;
            cx.background_executor().timer(ms(250)).await;
            loop {
                let (s, sample, engine, at) = cx.background_executor().spawn(async move { let x = sampler.sample(); (sampler, x, EngineState::load(), activity::modified()) }).await;
                sampler = s;
                let Ok(wait) = me.update_in(cx, |me, window, cx| {
                    let mut push = |k: &'static str, v: f32| { let q = me.hist.entry(k).or_default(); q.push_back(v); if q.len() > SLOTS { q.pop_front(); } };
                    push("cpu", sample.cpu); push("mem", sample.mem_pct()); push("gpu", sample.gpu().map_or(0., |g| g.load));
                    push("disk", (sample.disk_read + sample.disk_write) as f32); push("down", sample.net_down as f32); push("up", sample.net_up as f32);
                    me.sample = sample;
                    me.engine = engine;
                    if at != me.activity_at { me.activity_at = at; me.activity = activity::read(60); }
                    cx.notify();
                    // Nobody is looking: measure rarely, so the window costs almost nothing in the background.
                    if window.is_window_active() { 1000 } else { 4000 }
                }) else { return };
                cx.background_executor().timer(ms(wait)).await;
            }
        }).detach();
    }

    // ---------- bigger jobs ----------
    pub fn missing(&self) -> usize {
        let Some(scan) = self.scan.get() else { return 0 };
        tweaks::all().iter().filter(|t| t.in_level && t.level <= self.s.level && scan.get(t.id).is_some_and(|s| s.available && !s.on)).count()
    }
    /// Improvements that are on but belong to a higher level than the one chosen.
    pub fn above(&self) -> usize {
        let Some(scan) = self.scan.get() else { return 0 };
        tweaks::all().iter().filter(|t| t.level > self.s.level && scan.get(t.id).is_some_and(|s| s.on && s.ours)).count()
    }
    pub fn running(&self) -> bool { self.run.as_ref().is_some_and(|r| r.report.is_none()) }

    pub fn start_run(&mut self, job: Job, cx: &mut Context<Self>) {
        if self.running() { return; }
        self.run = Some(Run { job, now: "Getting ready".into(), index: 0, total: 0, report: None });
        self.page = Page::Home;
        cx.notify();
        let level = self.s.level;
        let (tx, mut rx) = stream::unbounded();
        std::thread::spawn(move || {
            let t = tx.clone();
            let mut on = move |s: optimize::Step| { let _ = t.unbounded_send(Ok(s)); };
            let report = match job { Job::Optimize => optimize::run(level, &mut on), Job::Undo => optimize::undo_all(&mut on), Job::Trim => optimize::undo_above(level, &mut on) };
            let _ = tx.unbounded_send(Err(report));
        });
        cx.spawn(async move |me, cx| while let Some(m) = rx.next().await {
            let _ = me.update(cx, |me, cx| {
                match m {
                    Ok(step) => if let Some(r) = &mut me.run { (r.now, r.index, r.total) = (step.title, step.index, step.total); },
                    Err(report) => {
                        me.restart_needed |= report.restart;
                        let n = report.changed;
                        if n > 0 { activity::log(activity::Kind::Tweak, if job == Job::Optimize { format!("Made {}", count(n, "improvement", "improvements")) } else { format!("Put {} back", count(n, "setting", "settings")) }, ""); }
                        if let Some(r) = &mut me.run { r.report = Some(report); }
                        if me.close_after { cx.quit(); }
                        me.rescan(cx);
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    pub fn set_tweak(&mut self, id: &'static str, on: bool, cx: &mut Context<Self>) {
        if !self.busy.insert(id.into()) { return; }
        cx.notify();
        self.load(cx, move || { let r = optimize::set(id, on).map_err(|e| format!("{e:#}")); (r, optimize::scan()) }, move |me, (r, scan), cx| {
            me.busy.remove(id);
            me.scan = Lazy::Ready(scan);
            let Some(t) = tweaks::get(id) else { return };
            match r {
                Err(e) => me.fail(format!("{} didn't work: {e}", t.title), cx),
                Ok(()) => {
                    if t.restart { me.restart_needed = true; }
                    activity::log(activity::Kind::Tweak, if on { "Turned on 1 improvement" } else { "Turned off 1 improvement" }, t.title);
                }
            }
        });
    }

    pub fn close_heavy(&mut self, exe: String, name: String, cx: &mut Context<Self>) {
        if !self.closing.insert(exe.clone()) { return; }
        cx.notify();
        let e = exe.clone();
        self.load(cx, move || vector_core::engine::procs::close_app(&e, 5000, false), move |me, ok, cx| {
            if ok { me.toast(format!("{name} closed"), cx); } else { me.closing.remove(&exe); me.fail(format!("{name} didn't want to close. It may be asking you to save something."), cx); }
        });
    }

    pub fn set_autostart(&mut self, on: bool, cx: &mut Context<Self>) {
        let before = self.autostart;
        self.autostart = Some(on);
        self.set(cx, move |s| s.autostart = on);
        self.load(cx, move || autostart::set(on).map_err(|e| format!("{e:#}")), move |me, r, cx| if let Err(e) = r { me.autostart = before; me.fail(format!("Windows didn't allow that: {e}"), cx); });
    }

    /// Starts or stops the background engine so it matches the setting.
    pub fn set_engine(&mut self, e: Engine, cx: &mut Context<Self>) {
        self.set(cx, move |s| s.engine = e);
        if e != Engine::Off { self.load(cx, || { std::thread::sleep(ms(200)); start_engine(); }, |_, _, _| {}); }
    }

    pub fn check_update(&mut self, by_hand: bool, cx: &mut Context<Self>) {
        if by_hand { self.updating = Updating::Checking; cx.notify(); }
        self.load(cx, || update::check().map_err(|e| format!("{e:#}")), move |me, r, cx| match r {
            Ok(Some(rel)) => { if !by_hand { me.toast(format!("Vector {} is ready. You'll find it under Settings, About.", rel.version), cx); } me.updating = Updating::Found(rel); }
            Ok(None) => if by_hand { me.updating = Updating::Latest },
            Err(e) => if by_hand { me.updating = Updating::Failed(e) },
        });
    }
    pub fn install_update(&mut self, cx: &mut Context<Self>) {
        let Updating::Found(rel) = std::mem::replace(&mut self.updating, Updating::No) else { return };
        self.updating = Updating::Downloading(rel.clone(), 0.);
        self.dialog = None;
        cx.notify();
        let (tx, mut rx) = stream::unbounded();
        std::thread::spawn(move || {
            let t = tx.clone();
            let r = update::download(&rel, &mut |p| { let _ = t.unbounded_send(Ok(p)); }).and_then(|f| update::install(&f));
            let _ = tx.unbounded_send(Err(r.map_err(|e| format!("{e:#}"))));
        });
        cx.spawn(async move |me, cx| while let Some(m) = rx.next().await {
            let _ = me.update(cx, |me, cx| {
                match m {
                    Ok(p) => if let Updating::Downloading(_, q) = &mut me.updating { *q = p },
                    Err(Ok(())) => cx.quit(), // the installer starts the new version when it's done
                    Err(Err(e)) => me.updating = Updating::Failed(e),
                }
                cx.notify();
            });
        }).detach();
    }

    pub fn finish_setup(&mut self, optimize: bool, cx: &mut Context<Self>) {
        self.setup = None;
        self.set(cx, |s| s.setup_done = true);
        let on = self.s.autostart;
        self.set_autostart(on, cx);
        let e = self.s.engine;
        self.set_engine(e, cx);
        self.open(Page::Home, cx);
        if optimize { self.start_run(Job::Optimize, cx); }
    }

    // ---------- the frame ----------
    fn nav(&self, p: &'static (Page, &'static str, &'static str, &'static str), cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (page, key, title, ic) = *p;
        let here = self.page == page;
        let badge = match page {
            Page::Improvements => Some(self.missing()).filter(|n| *n > 0 && !self.running()).map(|n| n.to_string()),
            _ => None,
        };
        div().id(key).role(Role::Link).aria_label(title).tab_index(0).row().gap(r(10.)).h(r(30.)).px(r(8.)).rounded(r(CONTROL)).medium()
            .border_1().border_color(fade(LINE, 0.)).focus_visible(|s| s.border_color(LINE_STRONG))
            .text_color(if here { TEXT } else { SOFT }).when(here, |d| d.bg(ACTIVE)).when(!here, |d| d.hover(|s| s.bg(HOVER)))
            .on_click(cx.listener(move |me, _, _, cx| me.open(page, cx)))
            .child(icon(ic, 16.).text_color(if here { TEXT } else { SOFT })).child(title)
            .when_some(badge, |d, b| d.child(div().ml_auto().num().small().text_color(FAINT).child(b)))
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let engine = match (&self.engine, self.s.engine) {
            (Some(e), _) if e.playing.is_some() => (LIVE, "Game mode is on"),
            (Some(_), _) => (LIVE, "Engine is running"),
            (None, Engine::Off) => (FAINT, "Engine is off"),
            (None, _) => (WARN, "Engine isn't running"),
        };
        let nav: Vec<_> = Page::ALL.iter().map(|p| self.nav(p, cx).into_any_element()).collect();
        let mut nav = nav.into_iter();
        div().col().w(r(212.)).flex_none().h_full().px(r(8.)).pb(r(8.)).gap(px(1.)).border_r_1().border_color(LINE)
            .child(div().row().gap(r(9.)).h(r(46.)).px(r(8.)).mb(r(6.)).window_control_area(WindowControlArea::Drag).child(logo(20.)).child(div().display(14.).child("Vector")))
            .children(nav.by_ref().take(5))
            .child(div().px(r(8.)).pt(r(16.)).pb(r(4.)).small().medium().text_color(FAINT).child("Tools"))
            .children(nav.by_ref().take(3))
            .child(div().flex_1())
            .children(nav)
            .child(div().row().gap(r(10.)).px(r(12.)).pt(r(10.)).pb(r(6.)).small().text_color(SOFT).child(dot(engine.0)).child(div().flex_1().min_w_0().truncate().child(engine.1)))
    }

    fn controls(&self, window: &Window) -> impl IntoElement + use<> {
        let b = |id: &'static str, area, ic: &'static str, size: f32, red: bool| div().id(id).group(id).window_control_area(area).occlude().w(r(46.)).h_full().row().justify_center().text_color(SOFT)
            .hover(move |s| if red { s.bg(rgb(0xc42b1c)) } else { s.bg(HOVER) }).child(icon(ic, size).text_color(SOFT).group_hover(id, |s| s.text_color(TEXT)));
        div().row().h_full().flex_none()
            .child(b("min", WindowControlArea::Min, "minus", 15., false))
            .child(b("max", WindowControlArea::Max, if window.is_maximized() { "copy" } else { "square" }, 12., false))
            .child(b("close", WindowControlArea::Close, "x", 16., true))
    }

    fn toasts(&self) -> impl IntoElement + use<> {
        div().absolute().right(r(20.)).bottom(r(20.)).col().items_end().gap(r(8.)).children(self.toasts.iter().map(|t| {
            rise(("toast", t.id), div().max_w(r(380.)).px(r(14.)).py(r(10.)).rounded(r(CONTROL)).bg(rgb(0x212427)).border_1().border_color(if t.bad { fade(BAD, 0.45) } else { LINE_STRONG })
                .shadow(vec![BoxShadow::new(px(0.), px(10.), hsla(0., 0., 0., 0.45)).blur_radius(px(30.))]).child(t.text.clone()), 260)
        }))
    }
}

impl Drop for Vector {
    /// Last changes reach the disk before the process ends.
    fn drop(&mut self) {
        self.ping_stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.save = None;
        if let Some(t) = self.saver.take() { let _ = t.join(); }
    }
}

pub fn start_engine() {
    let installed = autostart::installed_exe();
    let exe: PathBuf = if installed.exists() { installed } else { std::env::current_exe().unwrap_or(installed) };
    host::start(&exe);
}

impl Render for Vector {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div().id("root").track_focus(&self.focus).relative().size_full().bg(BG).text_color(TEXT).font_family("Vector Inter").text_size(r(13.)).line_height(r(20.))
            .on_key_down(cx.listener(|me, e: &KeyDownEvent, w, cx| match e.keystroke.key.as_str() {
                "escape" if me.dialog.is_some() => { me.dialog = None; cx.notify(); }
                "escape" if me.game.is_some() => { me.game = None; cx.notify(); }
                "tab" if e.keystroke.modifiers.shift => w.focus_prev(cx),
                "tab" => w.focus_next(cx),
                _ => {}
            }));
        if self.setup.is_some() {
            let controls = self.controls(window);
            return root.child(self.setup_page(cx)).child(div().absolute().top_0().right_0().h(r(40.)).child(controls)).child(self.toasts());
        }
        let key = (self.page.info().1, self.game.clone().unwrap_or_default());
        let body = match self.page {
            Page::Home => self.home(cx).into_any_element(),
            Page::Improvements => self.improvements(cx).into_any_element(),
            Page::Games => self.games_page(cx).into_any_element(),
            Page::Monitor => self.monitor(cx).into_any_element(),
            Page::Network => self.network(cx).into_any_element(),
            Page::Startup => self.startup_page(cx).into_any_element(),
            Page::Cleaner => self.cleaner_page(cx).into_any_element(),
            Page::Apps => self.apps_page(cx).into_any_element(),
            Page::Settings => self.settings(cx).into_any_element(),
        };
        let scroll = self.handle(key.0);
        let pad = match self.s.density { vector_core::settings::Density::Compact => 20., vector_core::settings::Density::Normal => 28., _ => 36. };
        let wide = matches!(self.page, Page::Games | Page::Monitor) && self.game.is_none();
        let title = self.page.title();
        let actions = self.bar_actions(cx);
        let content = div().w_full().max_w(r(if wide { 1080. } else { 760. })).mx_auto().px(r(28.)).pt(r(pad)).pb(r(56.))
            .child(rise(SharedString::from(format!("page-{}-{}", key.0, key.1)), div().w_full().child(body), 240));
        root.flex().flex_row()
            .child(self.sidebar(cx))
            // The page runs to the window's edges, so the only corners are the ones Windows draws.
            .child(div().col().flex_1().min_w_0().h_full().bg(PANEL)
                .child(div().row().h(r(46.)).flex_none().pl(r(20.)).border_b_1().border_color(LINE)
                    .child(div().row().gap(r(8.)).flex_1().h_full().min_w_0().window_control_area(WindowControlArea::Drag).children(self.back(cx)).child(div().display(15.).truncate().child(self.heading(title))))
                    .child(div().row().gap(r(8.)).mr(r(8.)).children(actions))
                    .child(self.controls(window)))
                .child(scroller(key.0, &scroll, content)))
            .children(self.dialog_layer(cx))
            .child(self.toasts())
    }
}

impl Vector {
    fn heading(&self, page: &'static str) -> SharedString {
        match (&self.game, self.games.get()) { (Some(id), Some(g)) => g.iter().find(|g| &g.id == id).map_or(page.into(), |g| g.name.clone().into()), _ => page.into() }
    }
    fn back(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.game.as_ref()?;
        let me = cx.entity();
        Some(div().ml(r(-8.)).child(icon_button("back", "chevron-left", "Back to games").on(move |_, cx| me.update(cx, |me, cx| { me.game = None; cx.notify(); }))).into_any_element())
    }
}

/// Makes a click handler that changes the window's state.
pub fn act(cx: &Context<Vector>, f: impl Fn(&mut Vector, &mut Context<Vector>) + 'static) -> impl Fn(&mut Window, &mut App) + 'static {
    let me = cx.entity();
    move |_, cx| me.update(cx, |me, cx| f(me, cx))
}
/// The same for controls that hand over a value.
pub fn pick<T: Copy + 'static>(cx: &Context<Vector>, f: impl Fn(&mut Vector, T, &mut Context<Vector>) + 'static) -> impl Fn(T, &mut Window, &mut App) + 'static {
    let me = cx.entity();
    move |v, _, cx| me.update(cx, |me, cx| f(me, v, cx))
}
pub fn level_name(l: Level) -> &'static str { match l { Level::Safe => "Safe", Level::Balanced => "Balanced", Level::Max => "Maximum" } }
