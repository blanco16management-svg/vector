//! The window: what it knows, the frame around the pages, and the background work pages ask for.
use crate::ui::*;
use futures::{StreamExt, channel::mpsc as stream};
use gpui::{prelude::*, *};
use std::{collections::{BTreeMap, BTreeSet, VecDeque}, path::PathBuf, rc::Rc, sync::mpsc, thread::JoinHandle, time::{Duration, Instant}};
use vector_core::engine::{activity, autostart, host, info::{self, Info}, live::{Sample, Sampler}, now, state::{EngineState, Heavy}, update};
use vector_core::plain_error;
use vector_core::settings::{Engine, Level, Place, Settings};
use vector_core::system::{apps, cleaner, games, net, optimize, startup, tweaks::{self, Area, Tweak}};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
/// An optimize or undo that is running, or just finished. `part` goes from 0 to 1.
pub struct Run { pub job: Job, pub now: String, pub slow: bool, pub part: f32, pub report: Option<optimize::Report> }

pub enum Dialog { Undo, Restart, Preview, Report, EmptyBin, Remove(Vec<apps::StoreApp>), PickApp(PickFor, Lazy<Vec<(String, String)>>), Update }
#[derive(Clone, Copy, PartialEq)]
pub enum PickFor { NeverTouch, CloseList }

type Do = Rc<dyn Fn(&mut Vector, &mut Context<Vector>)>;
/// A short message in the corner, with at most one thing to do about it.
pub struct Toast { id: usize, pub text: SharedString, bad: bool, pub action: Option<(&'static str, Do)> }
pub struct Ping { pub samples: Vec<Option<f64>>, pub result: Option<Result<net::Ping, String>> }
pub enum Updating { No, Checking, Latest, Found(update::Release), Downloading(update::Release, f32), Failed(String) }

/// Yes or no from a number that jumps around: it only changes its mind after the same answer five times in a row.
#[derive(Default)]
pub struct Steady { pub on: bool, times: u8 }
impl Steady {
    /// `high` turns it on, `low` turns it off. In between, it stays what it was.
    pub fn feed(&mut self, high: bool, low: bool) {
        self.times = if if self.on { low } else { high } { self.times + 1 } else { 0 };
        if self.times >= 5 { (self.on, self.times) = (!self.on, 0); }
    }
}

/// Puts new numbers in a list without moving anything: apps keep their place, new ones go last. While the mouse is on the list
/// nothing is added or taken away either, so a click never lands on the wrong app.
pub fn settle(shown: &mut Vec<Heavy>, new: Vec<Heavy>, held: bool) {
    if !held { shown.retain(|s| new.iter().any(|n| n.exe == s.exe)); }
    for n in new {
        match shown.iter_mut().find(|s| s.exe == n.exe) { Some(s) => *s = n, None if !held => shown.push(n), None => {} }
    }
}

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
    past: Vec<(Page, Tab)>,
    /// Width of the window in design pixels.
    pub room: f32,
    /// And how high.
    pub high: f32,
    looked: Instant, // when Windows' own settings were last checked

    pub sample: Sample,
    pub hist: BTreeMap<&'static str, VecDeque<f32>>,
    pub engine: Option<EngineState>,
    engine_asked: Option<Instant>,
    pub activity: Vec<activity::Entry>,
    activity_at: Option<std::time::SystemTime>,
    pub info: Option<Info>,
    pub autostart: Option<bool>,
    pub mem_full: Steady,
    pub held_back: Steady,

    pub heavy: Vec<Heavy>,
    pub heavy_held: bool,
    pub closing: BTreeSet<String>,
    closed: BTreeMap<String, Instant>,

    pub scan: Lazy<optimize::Scan>,
    pub wanted: BTreeMap<&'static str, bool>, // switched by you, and Windows is still working on it
    changes: usize, // goes up with every change, so an older check never overwrites a newer one
    pub area: Option<Area>,
    pub only_off: bool,
    pub kept: BTreeSet<&'static str>, // switched on while only looking at what's off: these stay in view
    pub show_hidden: bool,
    pub run: Option<Run>,
    pub close_after: bool,
    pub busy: BTreeSet<String>, // ids of things being worked on right now

    pub games: Lazy<Vec<games::Game>>,
    pub looking: bool,
    pub tuning: Option<crate::pages::Tuning>,
    pub startup: Lazy<Vec<startup::StartupApp>>,
    pub sizes: BTreeMap<&'static str, u64>,
    pub cleaning: Option<&'static str>,
    pub cleaned: Option<u64>,
    pub picked: BTreeSet<&'static str>,
    pub store: Lazy<Vec<apps::StoreApp>>,
    pub store_picked: BTreeSet<String>,
    pub adapters: Lazy<Vec<net::Adapter>>,
    pub ping: Option<Ping>,
    pub ping_stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub dns: Lazy<Vec<net::DnsResult>>,
    pub updating: Updating,

    pub dialog: Option<Dialog>,
    pub dialog_focus: FocusHandle,
    dialog_open: bool,
    before_dialog: Option<FocusHandle>,
    pub toasts: Vec<Toast>,
    toast_id: usize,
    toast_held: bool,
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
        let me = Self::blank(s, page, Some(tx), Some(saver), cx);
        me.focus.focus(window, cx);
        me.begin(window, cx)
    }

    /// Everything empty, before anything was looked up.
    pub fn blank(s: Settings, page: Option<Page>, save: Option<mpsc::Sender<Change>>, saver: Option<JoinHandle<()>>, cx: &mut Context<Self>) -> Self {
        Self {
            page: page.unwrap_or_else(|| Page::from_key(&s.start_page)), setup: (!s.setup_done).then_some(0), engine_asked: (s.engine != Engine::Off).then(Instant::now),
            s, save, saver, focus: cx.focus_handle(), tab: Tab::General, game: None, scroll: BTreeMap::new(), past: vec![], room: 1120., high: 740., looked: Instant::now(),
            sample: Sample::default(), hist: BTreeMap::new(), engine: None, activity: vec![], activity_at: None, info: None, autostart: None, mem_full: Steady::default(), held_back: Steady::default(),
            heavy: vec![], heavy_held: false, closing: BTreeSet::new(), closed: BTreeMap::new(),
            scan: Lazy::No, wanted: BTreeMap::new(), changes: 0, area: None, only_off: false, kept: BTreeSet::new(), show_hidden: false, run: None, close_after: false, busy: BTreeSet::new(),
            games: Lazy::No, looking: false, tuning: None, startup: Lazy::No, sizes: BTreeMap::new(), cleaning: None, cleaned: None, picked: BTreeSet::new(), store: Lazy::No, store_picked: BTreeSet::new(),
            adapters: Lazy::No, ping: None, ping_stop: Default::default(), dns: Lazy::No, updating: Updating::No,
            dialog: None, dialog_focus: cx.focus_handle(), dialog_open: false, before_dialog: None, toasts: vec![], toast_id: 0, toast_held: false,
        }
    }

    fn begin(mut self, window: &mut Window, cx: &mut Context<Self>) -> Self {
        (self.engine, self.activity, self.activity_at) = (EngineState::load(), activity::read(60), activity::modified());
        self.look(window, cx);
        self.listen(window, cx);
        self.start_sampling(window, cx);
        self.rescan(cx);
        self.load(cx, || (info::read(), autostart::is_on()), |me, (i, a), _| { me.info = Some(i); me.autostart = Some(a); });
        if self.s.check_updates && self.s.setup_done { self.check_update(false, cx); }
        self.fetch(cx);
        self
    }

    /// Follows the window: the keyboard never gets lost, and coming back to it checks what changed in the meantime.
    pub fn listen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.on_focus_lost(window, |me, window, cx| if me.dialog.is_some() { me.dialog_focus.focus(window, cx) } else { me.focus.focus(window, cx) }).detach();
        cx.observe_window_activation(window, |me, window, cx| if window.is_window_active() && me.looked.elapsed() > Duration::from_secs(20) && !me.running() { me.refresh(cx); }).detach();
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
    pub fn toast(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) { self.show_toast(text.into(), false, None, cx) }
    pub fn fail(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) { self.show_toast(text.into(), true, None, cx) }
    /// A message with a button, such as Undo.
    pub fn offer(&mut self, text: impl Into<SharedString>, label: &'static str, f: impl Fn(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>) { self.show_toast(text.into(), false, Some((label, Rc::new(f))), cx) }
    pub fn fail_offer(&mut self, text: impl Into<SharedString>, label: &'static str, f: impl Fn(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>) { self.show_toast(text.into(), true, Some((label, Rc::new(f))), cx) }
    fn show_toast(&mut self, text: SharedString, bad: bool, action: Option<(&'static str, Do)>, cx: &mut Context<Self>) {
        self.toast_id += 1;
        let id = self.toast_id;
        let time = if bad || action.is_some() { 9000 } else { 4000 };
        self.toasts.retain(|t| t.text != text);
        self.toasts.push(Toast { id, text, bad, action });
        if self.toasts.len() > 3 { self.toasts.remove(0); }
        cx.notify();
        cx.spawn(async move |me, cx| {
            cx.background_executor().timer(ms(time)).await;
            // It stays for as long as the mouse is on it.
            while me.update(cx, |me, _| me.toast_held && me.toasts.iter().any(|t| t.id == id)).unwrap_or(false) { cx.background_executor().timer(ms(800)).await; }
            let _ = me.update(cx, |me, cx| me.drop_toast(id, cx));
        }).detach();
    }
    fn drop_toast(&mut self, id: usize, cx: &mut Context<Self>) {
        self.toasts.retain(|t| t.id != id);
        if self.toasts.is_empty() { self.toast_held = false; }
        cx.notify();
    }
    pub fn handle(&mut self, id: &'static str) -> ScrollHandle { self.scroll.entry(id).or_default().clone() }

    /// Applies the look settings to the window.
    pub fn look(&self, window: &mut Window, cx: &mut App) {
        window.set_rem_size(px(16. * self.s.text_size.clamp(80, 150) as f32 / 100.));
        cx.set_reduce_motion(!self.s.animations);
    }

    pub fn open(&mut self, page: Page, cx: &mut Context<Self>) {
        if page != self.page {
            self.past.push((self.page, self.tab));
            if self.past.len() > 30 { self.past.remove(0); }
            (self.cleaned, self.kept) = (None, BTreeSet::new());
        }
        self.page = page;
        self.game = None;
        self.fetch(cx);
        cx.notify();
    }
    pub fn open_settings(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.open(Page::Settings, cx);
        self.tab = tab;
    }
    /// One step back: out of a game, or to the page before this one.
    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        if self.game.take().is_none() && let Some((page, tab)) = self.past.pop() { (self.page, self.tab, self.cleaned) = (page, tab, None); self.fetch(cx); }
        cx.notify();
    }

    /// Looks up what this page shows. What's already there stays on screen until the new answer is in.
    fn fetch(&mut self, cx: &mut Context<Self>) {
        match self.page {
            Page::Games if self.games.get().is_none() => self.load_games(false, cx),
            Page::Startup => {
                if self.startup.get().is_none() { self.startup = Lazy::Loading; }
                let at = self.changes;
                self.load(cx, startup::list, move |me, l, _| if me.changes == at || me.startup.get().is_none() { me.startup = Lazy::Ready(l) });
            }
            Page::Cleaner => self.measure(cx),
            Page::Apps if self.busy.is_empty() || self.store.get().is_none() => {
                if self.store.get().is_none() { self.store = Lazy::Loading; }
                self.load(cx, apps::list, |me, l, _| { me.store_picked.retain(|p| l.iter().any(|a| &a.id == p)); me.store = Lazy::Ready(l); });
            }
            Page::Network => {
                if self.adapters.get().is_none() { self.adapters = Lazy::Loading; }
                self.load(cx, net::adapters, |me, l, _| me.adapters = Lazy::Ready(l));
            }
            _ => {}
        }
    }
    /// Checks everything on screen again.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.looked = Instant::now();
        self.rescan(cx);
        self.load(cx, info::read, |me, i, _| me.info = Some(i));
        if self.page == Page::Games { self.load_games(false, cx); } else { self.fetch(cx); }
    }

    pub fn load_games(&mut self, by_hand: bool, cx: &mut Context<Self>) {
        if self.games.get().is_none() { self.games = Lazy::Loading; }
        self.looking |= by_hand;
        let custom = self.s.custom_games.clone();
        self.load(cx, move || { if by_hand { std::thread::sleep(ms(300)); } games::scan(&custom) }, move |me, l, cx| {
            if by_hand {
                me.looking = false;
                let new = l.iter().filter(|g| me.games.get().is_some_and(|old| !old.iter().any(|o| o.id == g.id))).count();
                me.toast(if new > 0 { format!("Found {}", count(new, "new game", "new games")) } else { "No new games".into() }, cx);
            }
            me.games = Lazy::Ready(l);
        });
    }
    pub fn measure(&mut self, cx: &mut Context<Self>) {
        if self.sizes.is_empty() && self.picked.is_empty() { self.picked.extend(cleaner::categories().iter().filter(|c| c.recommended).map(|c| c.id)); }
        for c in cleaner::categories() {
            let id = c.id;
            self.load(cx, move || cleaner::size(id), move |me, n, _| { me.sizes.insert(id, n); });
        }
    }
    pub fn rescan(&mut self, cx: &mut Context<Self>) {
        if self.scan.get().is_none() { self.scan = Lazy::Loading; }
        let at = self.changes;
        self.load(cx, optimize::scan, move |me, s, cx| if me.changes == at { me.scan = Lazy::Ready(s) } else { me.rescan(cx) });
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
                    let (mem, held) = (sample.mem_pct(), sample.cpu > 50. && sample.cpu_limit < 60.);
                    me.mem_full.feed(mem >= 93., mem < 89.);
                    me.held_back.feed(held, !held);
                    me.sample = sample;
                    me.engine = engine;
                    if me.engine.is_some() { me.engine_asked = None; }
                    me.settle_heavy();
                    if at != me.activity_at { me.activity_at = at; me.activity = activity::read(60); }
                    cx.notify();
                    // Nobody is looking: measure rarely, so the window costs almost nothing in the background.
                    if window.is_window_active() { 1000 } else { 4000 }
                }) else { return };
                cx.background_executor().timer(ms(wait)).await;
            }
        }).detach();
    }

    fn settle_heavy(&mut self) {
        self.closed.retain(|_, t| t.elapsed() < Duration::from_secs(30)); // the engine needs a moment to notice
        let ask = self.s.suggest_heavy;
        let new = self.engine.iter().flat_map(|e| e.heavy.clone()).filter(|h| ask && !self.s.ignored_heavy.contains(&h.exe.to_lowercase()) && !self.closed.contains_key(&h.exe)).take(4).collect();
        // The list can go away under the mouse, and then nothing says the mouse has left it.
        self.heavy_held &= self.page == Page::Home && !self.heavy.is_empty();
        settle(&mut self.heavy, new, self.heavy_held);
    }

    // ---------- bigger jobs ----------
    /// On or off the way you want it, also while Windows is still changing it.
    pub fn is_on(&self, id: &str) -> bool { self.wanted.get(id).copied().unwrap_or_else(|| self.scan.get().and_then(|s| s.get(id)).is_some_and(|s| s.on)) }
    /// What Optimize would turn on.
    pub fn missing_ones(&self) -> impl Iterator<Item = &'static Tweak> + '_ {
        tweaks::all().iter().filter(|t| t.in_level && t.level <= self.s.level && self.scan.get().and_then(|s| s.get(t.id)).is_some_and(|s| s.available) && !self.is_on(t.id))
    }
    pub fn missing(&self) -> usize { self.missing_ones().count() }
    /// Improvements that are on but belong to a higher level than the one chosen.
    pub fn above(&self) -> usize {
        let Some(scan) = self.scan.get() else { return 0 };
        tweaks::all().iter().filter(|t| t.level > self.s.level && scan.get(t.id).is_some_and(|s| s.on && s.ours)).count()
    }
    pub fn running(&self) -> bool { self.run.as_ref().is_some_and(|r| r.report.is_none()) }
    /// Something was changed, so checks that are still running don't count any more.
    pub fn flip(&mut self) { self.changes += 1; }
    fn needs_restart(&mut self, cx: &mut Context<Self>) { let t = now(); self.set(cx, move |s| s.restart_since = t); }
    /// The engine was asked to start and hasn't said anything yet.
    pub fn engine_starting(&self) -> bool { self.engine.is_none() && self.engine_asked.is_some_and(|t| t.elapsed() < Duration::from_secs(15)) }

    /// With `only`, just those improvements. You stay on the Improvements page when it starts there.
    pub fn start_run(&mut self, job: Job, only: Option<Vec<&'static str>>, cx: &mut Context<Self>) {
        if self.running() { return; }
        self.run = Some(Run { job, now: "Getting ready".into(), slow: false, part: 0., report: None });
        self.dialog = None;
        if self.page != Page::Improvements { self.open(Page::Home, cx); }
        if self.only_off { let ids: Vec<_> = self.missing_ones().map(|t| t.id).collect(); self.kept.extend(ids); }
        self.changes += 1;
        cx.notify();
        let level = self.s.level;
        let (tx, mut rx) = stream::unbounded();
        std::thread::spawn(move || {
            let t = tx.clone();
            let mut on = move |s: optimize::Step| { let _ = t.unbounded_send(Ok(s)); };
            let report = match (job, only) {
                (Job::Optimize, Some(ids)) => optimize::run_some(&ids, &mut on), (Job::Optimize, None) => optimize::run(level, &mut on),
                (Job::Undo, _) => optimize::undo_all(&mut on), (Job::Trim, _) => optimize::undo_above(level, &mut on),
            };
            let _ = tx.unbounded_send(Err(report));
        });
        cx.spawn(async move |me, cx| while let Some(m) = rx.next().await {
            let _ = me.update(cx, |me, cx| {
                match m {
                    Ok(step) => if let Some(r) = &mut me.run {
                        let going = step.state == optimize::StepState::Running;
                        r.part = (step.index - going as usize) as f32 / step.total.max(1) as f32;
                        if going { (r.now, r.slow) = (step.title, step.id == "restore-point"); }
                    },
                    Err(report) => me.finish_run(job, report, cx),
                }
                cx.notify();
            });
        }).detach();
    }

    pub fn finish_run(&mut self, job: Job, report: optimize::Report, cx: &mut Context<Self>) {
        if report.restart { self.needs_restart(cx); }
        let n = report.changed;
        if n > 0 { activity::log(activity::Kind::Tweak, if job == Job::Optimize { format!("Made {}", count(n, "improvement", "improvements")) } else { format!("Put {} back", count(n, "setting", "settings")) }, report.done.join(", ")); }
        if let Some(r) = &mut self.run { r.report = Some(report); }
        if self.close_after { cx.quit(); }
        self.changes += 1;
        self.rescan(cx);
        if !matches!(self.page, Page::Home | Page::Improvements) {
            self.offer(if job == Job::Optimize { "Your PC is optimized" } else { "Everything is put back" }, "See what changed", |me, cx| { me.dialog = Some(Dialog::Report); cx.notify(); }, cx);
        }
    }

    pub fn set_tweak(&mut self, id: &'static str, on: bool, cx: &mut Context<Self>) {
        if self.running() { return self.toast("One moment, Vector is still working on the rest.", cx); }
        if !self.busy.insert(id.into()) { return; }
        self.wanted.insert(id, on);
        self.changes += 1;
        if self.only_off { self.kept.insert(id); }
        cx.notify();
        self.load(cx, move || (optimize::set(id, on).map_err(|e| plain_error(&e)), optimize::check(id)), move |me, (r, now), cx| me.tweak_set(id, on, r, now, cx));
    }

    fn tweak_set(&mut self, id: &'static str, on: bool, r: Result<(), String>, now: Option<optimize::Status>, cx: &mut Context<Self>) {
        self.busy.remove(id);
        self.wanted.remove(id);
        self.changes += 1;
        if let (Some(scan), Some(now)) = (self.scan.get_mut(), now) { scan.insert(id, now); }
        if self.wanted.is_empty() { self.rescan(cx); }
        let Some(t) = tweaks::get(id) else { return };
        match r {
            Err(e) => self.fail(format!("{} didn't work: {e}", t.title), cx),
            Ok(()) => {
                activity::log(activity::Kind::Tweak, if on { "Turned on 1 improvement" } else { "Turned off 1 improvement" }, t.title);
                if t.restart {
                    if !self.s.restart_needed() { self.offer(format!("{} changes after a restart.", t.title), "Restart", |me, cx| { me.dialog = Some(Dialog::Restart); cx.notify(); }, cx); }
                    self.needs_restart(cx);
                } else if t.sign_out && on { self.toast(format!("{} is on. You'll see all of it after signing out and in.", t.title), cx); }
            }
        }
    }

    /// Asks the app to close. With `force` it's ended, whatever it's doing.
    pub fn close_heavy(&mut self, exe: String, name: String, force: bool, cx: &mut Context<Self>) {
        if !self.closing.insert(exe.clone()) { return; }
        cx.notify();
        let e = exe.clone();
        self.load(cx, move || vector_core::engine::procs::close_app(&e, if force { 500 } else { 5000 }, force), move |me, ok, cx| {
            me.closing.remove(&exe);
            if ok {
                me.heavy.retain(|h| h.exe != exe);
                me.closed.insert(exe, Instant::now());
                return me.toast(format!("{name} closed"), cx);
            }
            if force { return me.fail(format!("Windows didn't let Vector close {name}."), cx); }
            let n = name.clone();
            me.fail_offer(format!("{name} is still open. It may be asking you to save something."), "Close anyway", move |me, cx| me.close_heavy(exe.clone(), n.clone(), true, cx), cx);
        });
    }
    pub fn ignore_heavy(&mut self, exe: String, name: String, cx: &mut Context<Self>) {
        let key = exe.to_lowercase();
        self.heavy.retain(|h| h.exe != exe);
        self.set(cx, { let k = key.clone(); move |s| { s.ignored_heavy.insert(k.clone()); } });
        self.offer(format!("{name} won't show up here any more."), "Undo", move |me, cx| { let k = key.clone(); me.set(cx, move |s| { s.ignored_heavy.remove(&k); }) }, cx);
    }

    pub fn set_autostart(&mut self, on: bool, cx: &mut Context<Self>) {
        let before = self.autostart;
        self.autostart = Some(on);
        self.set(cx, move |s| s.autostart = on);
        self.load(cx, move || autostart::set(on).map_err(|e| plain_error(&e)), move |me, r, cx| if let Err(e) = r { me.autostart = before; me.fail(format!("Windows didn't allow that: {e}"), cx); });
    }

    /// Starts or stops the background engine so it matches the setting.
    pub fn set_engine(&mut self, e: Engine, cx: &mut Context<Self>) {
        self.set(cx, move |s| s.engine = e);
        self.engine_asked = (e != Engine::Off).then(Instant::now);
        if e != Engine::Off { self.load(cx, || { std::thread::sleep(ms(200)); start_engine(); }, |_, _, _| {}); }
    }

    pub fn check_update(&mut self, by_hand: bool, cx: &mut Context<Self>) {
        if by_hand { self.updating = Updating::Checking; cx.notify(); }
        self.load(cx, || update::check().map_err(|e| plain_error(&e)), move |me, r, cx| match r {
            Ok(Some(rel)) => {
                if !by_hand { me.offer(format!("Vector {} is ready.", rel.version), "See what's new", |me, cx| { me.dialog = Some(Dialog::Update); cx.notify(); }, cx); }
                me.updating = Updating::Found(rel);
            }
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
            let _ = tx.unbounded_send(Err(r.map_err(|e| plain_error(&e))));
        });
        cx.spawn(async move |me, cx| while let Some(m) = rx.next().await {
            let _ = me.update(cx, |me, cx| {
                match m {
                    Ok(p) => if let Updating::Downloading(_, q) = &mut me.updating { *q = p },
                    Err(Ok(())) => cx.quit(), // the installer starts the new version when it's done
                    Err(Err(e)) => { me.fail_offer(format!("The update didn't work: {e}"), "Try again", |me, cx| me.check_update(true, cx), cx); me.updating = Updating::Failed(e) }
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
        if optimize { self.start_run(Job::Optimize, None, cx); }
    }

    /// Where the window is, for the next time. Called when it closes.
    pub fn remember_window(&mut self, window: &Window, cx: &mut Context<Self>) {
        let w = window.window_bounds();
        let b = w.get_bounds();
        let at = Place { x: b.left().as_f32(), y: b.top().as_f32(), w: b.size.width.as_f32(), h: b.size.height.as_f32(), max: matches!(w, WindowBounds::Maximized(_)) };
        self.set(cx, move |s| s.window = Some(at));
    }

    // ---------- the frame ----------
    fn nav(&self, n: usize, p: &'static (Page, &'static str, &'static str, &'static str), cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (page, key, title, ic) = *p;
        let here = self.page == page;
        let badge = match page {
            Page::Improvements => Some(self.missing()).filter(|n| *n > 0 && !self.running()).map(|n| n.to_string()),
            _ => None,
        };
        stop(key, div().id(key).role(Role::Link).aria_label(title).aria_keyshortcuts(format!("Control+{}", n + 1)).row().gap(r(10.)).h(r(30.)).px(r(8.)).rounded(r(CONTROL)).medium()
            .border_1().border_color(fade(LINE, 0.)).focus_visible(|s| s.border_color(FOCUS))
            .text_color(if here { TEXT } else { SOFT }).when(here, |d| d.bg(ACTIVE)).when(!here, |d| d.hover(|s| s.bg(HOVER)))
            .on_click(cx.listener(move |me, _, _, cx| me.open(page, cx)))
            .child(icon(ic, 16.).text_color(if here { TEXT } else { SOFT })).child(title)
            .when_some(badge, |d, b| d.child(div().ml_auto().num().small().text_color(FAINT).child(b))))
    }

    /// Lines at the bottom of the sidebar for things that matter on every page. Each one takes you to what it's about.
    fn status(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let line = |id: &'static str, mark: AnyElement, text: String, f: fn(&mut Self, &mut Context<Self>)| stop(id, div().id(id).role(Role::Button).aria_label(text.clone()).row().gap(r(10.)).h(r(30.)).px(r(8.)).rounded(r(CONTROL)).small().medium().text_color(SOFT)
            .border_1().border_color(fade(LINE, 0.)).focus_visible(|s| s.border_color(FOCUS)).hover(|s| s.bg(HOVER).text_color(TEXT)).on_click(cx.listener(move |me, _, _, cx| f(me, cx)))
            .child(div().w(r(16.)).flex_none().row().justify_center().child(mark)).child(div().flex_1().min_w_0().num().truncate().child(text))).into_any_element();
        let mut v = vec![];
        if let Some(run) = self.run.as_ref().filter(|r| r.report.is_none()) {
            v.push(line("st-run", spinner(14.).text_color(ACCENT_SOFT).into_any_element(), format!("{} {:.0}%", if run.job == Job::Optimize { "Optimizing" } else { "Putting back" }, run.part * 100.), |me, cx| if me.page != Page::Improvements { me.open(Page::Home, cx) }));
        }
        match &self.updating {
            Updating::Found(rel) => v.push(line("st-update", icon("download", 14.).text_color(ACCENT_SOFT).into_any_element(), format!("Version {} is ready", rel.version), |me, cx| { me.dialog = Some(Dialog::Update); cx.notify(); })),
            Updating::Downloading(_, p) => v.push(line("st-update", spinner(14.).text_color(ACCENT_SOFT).into_any_element(), format!("Updating {:.0}%", p * 100.), |me, cx| me.open_settings(Tab::About, cx))),
            _ => {}
        }
        if self.s.restart_needed() && !self.running() { v.push(line("st-restart", icon("refresh-cw", 14.).text_color(WARN).into_any_element(), "Restart to finish".into(), |me, cx| { me.dialog = Some(Dialog::Restart); cx.notify(); })); }
        let to_engine: fn(&mut Self, &mut Context<Self>) = |me, cx| me.open_settings(Tab::Engine, cx);
        let (color, text, f): (Rgba, String, fn(&mut Self, &mut Context<Self>)) = match (&self.engine, self.s.engine) {
            (Some(e), _) if e.playing.is_some() => (LIVE, "Game mode is on".into(), |me, cx| me.open(Page::Home, cx)),
            (Some(e), _) if e.paused_until > now() => (WARN, format!("Engine paused, {} min left", (e.paused_until - now() + 59) / 60), to_engine),
            (Some(_), _) => (LIVE, "Engine is running".into(), to_engine),
            (None, Engine::Off) => (FAINT, "Engine is off".into(), to_engine),
            (None, _) if self.engine_starting() => (FAINT, "Engine is starting".into(), to_engine),
            (None, _) => (WARN, "Start the engine again".into(), |me, cx| { let e = me.s.engine; me.set_engine(e, cx); }),
        };
        v.push(line("st-engine", dot(color).into_any_element(), text, f));
        v
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let nav: Vec<_> = Page::ALL.iter().enumerate().map(|(n, p)| self.nav(n, p, cx).into_any_element()).collect();
        let mut nav = nav.into_iter();
        let status = self.status(cx);
        div().col().w(r(212.)).flex_none().h_full().px(r(8.)).pb(r(8.)).gap(px(1.)).border_r_1().border_color(LINE)
            .child(div().row().gap(r(9.)).h(r(46.)).px(r(8.)).mb(r(6.)).window_control_area(WindowControlArea::Drag).child(logo(20.)).child(div().display(14.).child("Vector")))
            .children(nav.by_ref().take(5))
            .child(div().px(r(8.)).pt(r(16.)).pb(r(4.)).small().medium().text_color(FAINT).child("Tools"))
            .children(nav.by_ref().take(3))
            .child(div().flex_1())
            .children(nav)
            .child(div().col().gap(px(1.)).mt(r(8.)).pt(r(8.)).border_t_1().border_color(LINE).children(status))
    }

    fn controls(&self, window: &Window) -> impl IntoElement + use<> {
        let b = |id: &'static str, area, ic: &'static str, size: f32, red: bool| div().id(id).group(id).window_control_area(area).occlude().w(r(46.)).h_full().row().justify_center().text_color(SOFT)
            .hover(move |s| if red { s.bg(rgb(0xc42b1c)) } else { s.bg(HOVER) }).child(icon(ic, size).text_color(SOFT).group_hover(id, |s| s.text_color(TEXT)));
        div().row().h_full().flex_none()
            .child(b("min", WindowControlArea::Min, "minus", 15., false))
            .child(b("max", WindowControlArea::Max, if window.is_maximized() { "copy" } else { "square" }, 12., false))
            .child(b("close", WindowControlArea::Close, "x", 16., true))
    }

    fn toast_layer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div().id("toasts").absolute().right(r(20.)).bottom(r(20.)).col().items_end().gap(r(8.)).on_hover(cx.listener(|me, on: &bool, _, _| me.toast_held = *on)).children(self.toasts.iter().map(|t| {
            let id = t.id;
            rise(("toast", id), div().occlude().w(r(380.)).row().items_start().gap(r(10.)).pl(r(14.)).pr(r(8.)).py(r(8.)).rounded(r(CONTROL)).bg(rgb(0x212427)).border_1().border_color(if t.bad { fade(BAD, 0.45) } else { LINE_STRONG })
                .shadow(vec![BoxShadow::new(px(0.), px(10.), hsla(0., 0., 0., 0.45)).blur_radius(px(30.))])
                .child(icon(if t.bad { "triangle-alert" } else { "circle-check" }, 15.).mt(r(6.5)).text_color(if t.bad { BAD } else { LIVE }))
                .child(div().flex_1().min_w_0().py(r(4.)).child(t.text.clone()))
                .children(t.action.clone().map(|(label, f)| button(("do", id), label).on(act(cx, move |me, cx| { me.drop_toast(id, cx); f(me, cx) }))))
                .child(icon_button(("hide", id), "x", "Close").on(act(cx, move |me, cx| me.drop_toast(id, cx)))), 260)
        }))
    }

    /// Keys that work everywhere. Whatever has the focus gets them first.
    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (k, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        if k == "tab" && !m.control && !m.alt {
            // With a question open, Tab stays inside it.
            for _ in 0..500 {
                if m.shift { window.focus_prev(cx) } else { window.focus_next(cx) }
                if self.dialog.is_none() || self.dialog_focus.contains_focused(window, cx) { break; }
            }
            return;
        }
        if self.dialog.is_some() {
            if k == "escape" { self.dialog = None; cx.notify(); }
            return;
        }
        if let Some(step) = self.setup {
            // Enter goes on, but the last step changes the PC, so that one takes a real choice.
            if k == "enter" && self.focus.is_focused(window) && step + 1 < crate::pages::STEPS { self.setup = Some(step + 1); cx.notify(); }
            if k == "escape" && step > 0 { self.setup = Some(step - 1); cx.notify(); }
            return;
        }
        let page = self.scroll_id();
        let h = self.handle(page);
        let view = h.bounds().size.height;
        match k {
            "escape" if self.game.is_some() => self.go_back(cx),
            "left" if m.alt => self.go_back(cx),
            "," if m.control => self.open(Page::Settings, cx),
            "f5" => self.refresh(cx),
            "r" if m.control => self.refresh(cx),
            _ if m.control && !m.alt && let Some(p) = k.parse::<usize>().ok().and_then(|n| Page::ALL.get(n.wrapping_sub(1))) => self.open(p.0, cx),
            _ if m.modified() => {}
            "pagedown" => scroll_by(&h, view * 0.85), "pageup" => scroll_by(&h, -view * 0.85),
            "down" => scroll_by(&h, px(60.)), "up" => scroll_by(&h, px(-60.)),
            "end" => scroll_by(&h, h.max_offset().y), "home" => scroll_by(&h, -h.max_offset().y),
            _ => return,
        }
        cx.notify();
    }

    /// Every page, every settings tab and a single game keep their own place.
    pub fn scroll_id(&self) -> &'static str {
        match (self.page, self.tab) {
            (Page::Games, _) if self.game.is_some() => "one-game",
            (Page::Settings, Tab::General) => "settings", (Page::Settings, Tab::Engine) => "settings-engine", (Page::Settings, Tab::Playing) => "settings-playing", (Page::Settings, Tab::Overlay) => "settings-overlay",
            (Page::Settings, Tab::Maintenance) => "settings-maintenance", (Page::Settings, Tab::Look) => "settings-look", (Page::Settings, Tab::About) => "settings-about",
            (p, _) => p.info().1,
        }
    }

    /// A question gets the keyboard when it opens, and gives it back when it closes.
    fn follow_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() == self.dialog_open { return; }
        self.dialog_open = !self.dialog_open;
        let to = if self.dialog_open { self.scroll.remove("dialog"); self.before_dialog = window.focused(cx); Some(self.dialog_focus.clone()) } else { self.before_dialog.take() };
        if let Some(f) = to { window.defer(cx, move |w, cx| f.focus(w, cx)); }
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
        new_frame();
        self.follow_dialog(window, cx);
        self.room = window.viewport_size().width / window.rem_size() * 16.;
        self.high = window.viewport_size().height / window.rem_size() * 16.;
        let root = div().id("root").track_focus(&self.focus).relative().size_full().bg(BG).text_color(TEXT).font_family("Vector Inter").text_size(r(13.)).line_height(r(20.))
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Back), cx.listener(|me, _, _, cx| if me.dialog.is_none() && me.setup.is_none() { me.go_back(cx) }));
        if self.setup.is_some() {
            let controls = self.controls(window);
            return root.child(self.setup_page(cx)).child(div().absolute().top_0().right_0().h(r(40.)).child(controls)).child(self.toast_layer(cx));
        }
        let key = (self.page.info().1, self.game.clone().unwrap_or_default());
        let place = self.scroll_id();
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
        let scroll = self.handle(place);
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
                .child(scroller(place, &scroll, content)))
            .children(self.dialog_layer(cx))
            .child(self.toast_layer(cx))
    }
}

impl Vector {
    fn heading(&self, page: &'static str) -> SharedString {
        match (&self.game, self.games.get()) { (Some(id), Some(g)) => g.iter().find(|g| &g.id == id).map_or(page.into(), |g| g.name.clone().into()), _ => page.into() }
    }
    fn back(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.game.as_ref()?;
        Some(div().ml(r(-8.)).child(icon_button("back", "chevron-left", "Back to games").on(act(cx, Self::go_back))).into_any_element())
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
