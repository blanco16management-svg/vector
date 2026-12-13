//! Keeps the app you're using responsive: lowers background apps that hog the CPU, hands back idle memory when it runs low,
//! and notices apps that are heavy for a long time. Every change is to a running process only, so nothing can stick.
use super::{activity::{self, Kind}, audio, live, names, procs::{self, Proc}, state::Heavy};
use crate::settings::{Settings, Strength};
use std::{collections::{HashMap, HashSet}, time::{Duration, Instant}};
use windows::Win32::System::Threading::{ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS};

/// Windows itself, security, sound, capture and input tools. Slowing these makes a PC feel worse, not better.
const PROTECTED: &[&str] = &[
    "system", "registry", "memory compression", "secure system", "smss.exe", "csrss.exe", "wininit.exe", "winlogon.exe", "services.exe", "lsass.exe", "svchost.exe",
    "dwm.exe", "explorer.exe", "fontdrvhost.exe", "audiodg.exe", "ctfmon.exe", "sihost.exe", "taskhostw.exe", "runtimebroker.exe", "shellexperiencehost.exe",
    "startmenuexperiencehost.exe", "searchhost.exe", "textinputhost.exe", "lockapp.exe", "logonui.exe", "applicationframehost.exe", "conhost.exe", "taskmgr.exe",
    "msmpeng.exe", "nissrv.exe", "securityhealthservice.exe", "mpdefendercoreservice.exe", "easyanticheat.exe", "easyanticheat_eos.exe", "beservice.exe", "vgc.exe", "vgtray.exe",
    "obs64.exe", "obs32.exe", "nvcontainer.exe", "nvdisplay.container.exe", "voicemeeter.exe", "narrator.exe", "magnify.exe", "osk.exe", "tabtip.exe", "vector.exe",
];
pub fn protected(name: &str) -> bool { PROTECTED.contains(&name.to_lowercase().as_str()) }

#[derive(Default)]
struct Track { hot: f32, quiet: f32, calmed: bool, eco: bool }
#[derive(Default)]
struct App { cpu: f32, memory: u64, since: Option<Instant>, seen: bool }

pub struct Smoother {
    tracks: HashMap<u32, Track>,
    apps: HashMap<String, App>,
    logged: HashMap<String, Instant>,
    raised: Option<u32>,
    trimmed: Option<Instant>,
    last: Instant,
    pub calm_total: u32,
    pub freed_total: u64,
    pub heavy: Vec<Heavy>,
}

impl Default for Smoother {
    fn default() -> Self {
        Self { tracks: HashMap::new(), apps: HashMap::new(), logged: HashMap::new(), raised: None, trimmed: None, last: Instant::now(), calm_total: 0, freed_total: 0, heavy: vec![] }
    }
}

/// (share of the whole CPU, seconds in a row, also use Efficiency mode)
fn limits(s: &Settings, gaming: bool, battery: bool) -> (f32, f32, bool) {
    let (cpu, secs) = match s.strength { Strength::Gentle => (20.0, 15.0), Strength::Normal => (10.0, 9.0), Strength::Strong => (5.0, 6.0) };
    // Efficiency mode really slows long work like rendering, so it's kept for games, battery and Strong.
    if gaming { (cpu * 0.5, secs * 0.5, s.strength != Strength::Gentle) } else { (cpu, secs, s.strength == Strength::Strong || battery) }
}

impl Smoother {
    pub fn calmed(&self, all: &[Proc]) -> Vec<String> {
        let mut v: Vec<String> = all.iter().filter(|p| self.tracks.get(&p.pid).is_some_and(|t| t.calmed)).map(|p| names::of(p.pid, &p.name)).collect();
        v.sort();
        v.dedup();
        v
    }

    pub fn tick(&mut self, s: &Settings, all: &[Proc], games: &HashSet<u32>, battery: bool) {
        let dt = self.last.elapsed().as_secs_f32().min(15.0);
        self.last = Instant::now();
        let fg = procs::foreground().map(|(_, pid)| pid);
        let fg_name = fg.and_then(|f| all.iter().find(|p| p.pid == f)).map(|p| p.name.to_lowercase()).unwrap_or_default();
        let (cpu_limit, secs, eco) = limits(s, !games.is_empty(), battery);
        self.raise(s, all, fg, games);

        for a in self.apps.values_mut() { a.seen = false; a.memory = 0; }
        let alive: HashSet<u32> = all.iter().map(|p| p.pid).collect();
        self.tracks.retain(|pid, _| alive.contains(pid));
        let mut app_cpu: HashMap<String, f32> = HashMap::new();
        let may_touch = |p: &Proc, name: &str| p.session != 0 && !games.contains(&p.pid) && !PROTECTED.contains(&name) && !s.never_touch.contains(name);

        for p in all {
            let name = p.name.to_lowercase();
            if !may_touch(p, &name) {
                if let Some(t) = self.tracks.get_mut(&p.pid).filter(|t| t.calmed) { release(p.pid, t); }
                continue;
            }
            *app_cpu.entry(name.clone()).or_default() += p.cpu;
            let a = self.apps.entry(name.clone()).or_default();
            a.seen = true;
            a.memory += p.memory;

            let t = self.tracks.entry(p.pid).or_default();
            if name == fg_name || !s.calm_background {
                if t.calmed { release(p.pid, t); }
                (t.hot, t.quiet) = (0.0, 0.0);
            } else if t.calmed {
                t.quiet = if p.cpu < cpu_limit * 0.25 { t.quiet + dt } else { 0.0 };
                if t.quiet > 60.0 { release(p.pid, t); }
            } else {
                t.hot = if p.cpu > cpu_limit { t.hot + dt } else { 0.0f32.min(t.hot + dt) };
                if t.hot < secs || procs::priority(p.pid) != Some(NORMAL_PRIORITY_CLASS.0) || audio::playing(p.pid, &name, all) { continue; }
                if !procs::set_priority(p.pid, BELOW_NORMAL_PRIORITY_CLASS) { t.hot = -120.0; continue; } // not allowed: try again in two minutes
                t.eco = eco && procs::set_eco(p.pid, true);
                (t.calmed, t.quiet) = (true, 0.0);
                self.calm_total += 1;
                if self.logged.get(&name).is_none_or(|l| l.elapsed() > Duration::from_secs(1800)) {
                    activity::log(Kind::Calm, format!("Calmed {}", names::of(p.pid, &p.name)), format!("Was using {:.0}% CPU in the background", p.cpu));
                    self.logged.insert(name, Instant::now());
                }
            }
        }
        self.apps.retain(|_, a| a.seen);
        self.watch_heavy(s, &app_cpu, &fg_name, all, dt);
        if s.trim_memory { self.memory(s, all, &fg_name, &may_touch); }
    }

    /// The app in front gets the CPU a little earlier than the rest. Games are left alone.
    fn raise(&mut self, s: &Settings, all: &[Proc], fg: Option<u32>, games: &HashSet<u32>) {
        let want = fg.filter(|f| s.boost_foreground && !games.contains(f) && all.iter().any(|p| p.pid == *f && p.session != 0 && !protected(&p.name)));
        if self.raised == want { return; }
        if let Some(old) = self.raised.take() { lower(old); }
        if let Some(pid) = want && procs::priority(pid) == Some(NORMAL_PRIORITY_CLASS.0) && procs::set_priority(pid, ABOVE_NORMAL_PRIORITY_CLASS) { self.raised = Some(pid); }
    }

    fn watch_heavy(&mut self, s: &Settings, cpu: &HashMap<String, f32>, fg: &str, all: &[Proc], dt: f32) {
        let total = live::memory().1;
        let big = (total * 15 / 100).max(2 << 30);
        let k = (dt / 60.0).min(1.0); // a one-minute average
        self.heavy.clear();
        for (name, a) in &mut self.apps {
            a.cpu += (cpu.get(name).copied().unwrap_or(0.0) - a.cpu) * k;
            if (a.cpu < 12.0 && a.memory < big) || name == fg { a.since = None; continue; }
            let since = *a.since.get_or_insert_with(Instant::now);
            if !s.suggest_heavy || s.ignored_heavy.contains(name) || since.elapsed() < Duration::from_secs(90) { continue; }
            let Some(p) = all.iter().filter(|p| p.name.eq_ignore_ascii_case(name)).max_by_key(|p| p.memory) else { continue };
            self.heavy.push(Heavy { exe: p.name.clone(), name: names::of(p.pid, &p.name), cpu: a.cpu.round(), memory: a.memory >> 24 << 24 });
        }
        let weight = |h: &Heavy| h.cpu + h.memory as f32 / total as f32 * 100.0;
        self.heavy.sort_by(|a, b| weight(b).total_cmp(&weight(a)));
        self.heavy.truncate(3);
    }

    fn memory(&mut self, s: &Settings, all: &[Proc], fg: &str, may_touch: &dyn Fn(&Proc, &str) -> bool) {
        let (used, total) = live::memory();
        if (total - used) * 100 > total * s.memory_floor as u64 || self.trimmed.is_some_and(|t| t.elapsed() < Duration::from_secs(300)) { return; }
        self.trimmed = Some(Instant::now());
        let n = all.iter().filter(|p| {
            let name = p.name.to_lowercase();
            name != fg && p.memory > 80 << 20 && p.cpu < 0.5 && may_touch(p, &name) && procs::trim(p.pid)
        }).count();
        std::thread::sleep(Duration::from_millis(400));
        let gained = used.saturating_sub(live::memory().0);
        self.freed_total += gained;
        if n > 0 && gained > 200 << 20 {
            activity::log(Kind::Memory, format!("Freed {:.1} GB of memory", gained as f64 / 1_073_741_824.0), format!("From {n} idle processes"));
        }
    }

    /// Puts every process back to how it was.
    pub fn release_all(&mut self) {
        for (pid, t) in &mut self.tracks { if t.calmed { release(*pid, t); } }
        if let Some(p) = self.raised.take() { lower(p); }
        self.heavy.clear();
    }
}

fn release(pid: u32, t: &mut Track) {
    if procs::priority(pid) == Some(BELOW_NORMAL_PRIORITY_CLASS.0) { procs::set_priority(pid, NORMAL_PRIORITY_CLASS); }
    if t.eco { procs::set_eco(pid, false); }
    *t = Track::default();
}
fn lower(pid: u32) { if procs::priority(pid) == Some(ABOVE_NORMAL_PRIORITY_CLASS.0) { procs::set_priority(pid, NORMAL_PRIORITY_CLASS); } }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stricter_in_games() {
        let s = Settings::default();
        let (idle, play) = (limits(&s, false, false), limits(&s, true, false));
        assert!(play.0 < idle.0 && play.1 < idle.1 && play.2 && !idle.2);
    }
    #[test]
    fn windows_is_protected() { assert!(protected("DWM.exe") && protected("Explorer.EXE") && !protected("chrome.exe")); }
}
