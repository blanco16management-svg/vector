//! Everything that is only switched on while a game runs, and put back when it closes (or after a crash).
use super::{activity::{self, Kind}, fps, names, now, procs::{self, Proc}, state::Playing};
use crate::settings::{GameProfile, Settings, data_dir, exe_key, write_atomic};
use crate::system::{cores, display, games, net, nvidia, power, shell};
use serde::{Deserialize, Serialize};
use std::{collections::{HashMap, HashSet}, path::{Path, PathBuf}, time::{Duration, Instant}};
use windows::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS};

/// Launchers, chat and browsers that commonly run next to a game.
const BACKGROUND: &[&str] = &[
    "discord.exe", "steamwebhelper.exe", "steam.exe", "epicgameslauncher.exe", "epicwebhelper.exe", "chrome.exe", "msedge.exe", "firefox.exe", "opera.exe", "brave.exe",
    "spotify.exe", "onedrive.exe", "ms-teams.exe", "steelseriesgg.exe",
];
const STEPS: &[u32] = &[30, 40, 45, 48, 50, 60, 72, 75, 90, 100, 120, 144, 165, 180, 200, 240, 280, 360];

/// On disk while a game runs, so a crash or power cut can still be undone.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Undo { power: Option<String>, saver: Option<u32>, dnd: Option<i32>, services: Vec<String>, guard: bool, wifi: bool, stretched: Option<String>, closed: Vec<PathBuf> }

fn undo_file() -> PathBuf { data_dir().join("session.json") }

impl Undo {
    fn save(&self) { if let Ok(b) = serde_json::to_vec(self) { let _ = write_atomic(&undo_file(), &b); } }
    fn run(self) {
        if let Some(d) = &self.stretched { display::restore(Some(d.as_str()).filter(|d| !d.is_empty())); }
        if !self.services.is_empty() { net::resume_services(&self.services); }
        if self.guard { let _ = net::guard_off(); }
        if self.wifi { net::wifi_scan_paused(false); }
        if let Some(v) = self.saver { let _ = power::restore_battery_saver(v); }
        if let Some(v) = self.dnd { power::dnd_restore(v); }
        if let Some(v) = &self.power { let _ = power::full_speed_restore(v); }
        power::precise_timer(false);
        for p in self.closed.iter().filter(|p| p.exists()) { let _ = shell::start_unelevated(p); }
        let _ = std::fs::remove_file(undo_file());
    }
}

/// Puts back what a crashed session left behind.
pub fn recover() {
    if let Some(u) = std::fs::read(undo_file()).ok().and_then(|b| serde_json::from_slice::<Undo>(&b).ok()) { u.run(); }
}

enum Tune { Wait(Instant), Measure(Instant), Done }

pub struct Session {
    pub playing: Playing,
    pub exe: PathBuf,
    pub pids: Vec<u32>,
    pub overlay: bool,
    id: String,
    undo: Undo,
    lowered: Vec<u32>,
    pushed: Vec<u32>,
    tune: Tune,
    refresh: u32,
}

#[derive(Default)]
pub struct Watcher {
    games: Vec<games::Game>,
    roots: Vec<PathBuf>,
    scanned: Option<Instant>,
    known: HashMap<u32, Option<PathBuf>>,
    pub session: Option<Session>,
}

impl Watcher {
    pub fn pids(&self) -> HashSet<u32> { self.session.iter().flat_map(|s| s.pids.iter().copied()).collect() }
    pub fn rescan(&mut self) { self.scanned = None; }

    /// Looks for games starting and closing. Returns true when one did.
    pub fn tick(&mut self, s: &Settings, all: &[Proc]) -> bool {
        if self.session.is_none() && self.scanned.is_none_or(|t| t.elapsed() > Duration::from_secs(900)) {
            self.games = games::scan(&s.custom_games);
            self.roots = games::roots(&self.games);
            self.scanned = Some(Instant::now());
            self.known.clear();
        }
        let alive: HashSet<u32> = all.iter().map(|p| p.pid).collect();
        self.known.retain(|p, _| alive.contains(p));
        for p in all.iter().filter(|p| p.session != 0) {
            self.known.entry(p.pid).or_insert_with(|| procs::path(p.pid).filter(|x| games::is_game(x, &self.roots, &s.custom_games)));
        }
        let mut found: Vec<(u32, &PathBuf)> = self.known.iter().filter_map(|(p, x)| x.as_ref().map(|x| (*p, x))).collect();
        if let Some(mut cur) = self.session.take() {
            cur.pids = found.iter().map(|f| f.0).collect();
            if cur.pids.is_empty() { cur.end(); return true; }
            self.session = Some(cur);
            return false;
        }
        if found.is_empty() { return false; }
        // Only a process with a window is a game being played; Roblox and others also sit in the tray.
        let windows = procs::windows_by_pid();
        found.retain(|(p, _)| windows.contains_key(p));
        let Some((pid, exe)) = found.first().map(|(p, x)| (*p, (*x).clone())) else { return false };
        let game = self.games.iter().find(|g| g.exe.as_ref() == Some(&exe)).or_else(|| self.games.iter().filter(|g| exe.starts_with(&g.dir)).max_by_key(|g| g.dir.as_os_str().len()));
        let (name, id) = game.map(|g| (g.name.clone(), g.id.clone())).unwrap_or_else(|| (names::of(pid, &exe_key(&exe)), format!("custom:{}", exe.display())));
        let hwnd = windows.get(&pid).and_then(|w| w.first().copied());
        self.session = Some(Session::begin(s, name, id, &exe, pid, hwnd, all));
        true
    }
}

/// The cap a game runs at: its own number, or the refresh rate lowered to what auto-tune saw the PC hold.
pub fn effective_cap(p: &GameProfile, refresh: u32) -> u32 {
    if !p.cap { 0 } else if p.cap_fps > 0 { p.cap_fps } else { p.tuned_fps.unwrap_or(refresh).min(refresh) }
}

/// Nothing is drawn over games that ship with anti-cheat unless the user decides otherwise.
pub fn overlay_allowed(p: &GameProfile, exe: &Path) -> bool { p.overlay.unwrap_or_else(|| games::anti_cheat_of(exe).is_none()) }

impl Session {
    fn begin(s: &Settings, name: String, id: String, exe: &Path, pid: u32, hwnd: Option<isize>, all: &[Proc]) -> Self {
        let prof = s.profile(exe);
        let device = hwnd.and_then(display::device_for);
        let (mut undo, mut notes) = (Undo::default(), Vec::<String>::new());
        if procs::purge_standby() { notes.push("Memory cache cleared".into()); }
        if s.full_speed && !power::on_battery() && let Ok(v) = power::full_speed_on() { undo.power = Some(v); undo.save(); notes.push("Processor at full speed".into()); }
        if s.hold_battery_saver { undo.saver = power::hold_battery_saver(); }
        if s.dnd { undo.dnd = Some(power::dnd_on()); notes.push("Notifications off".into()); }
        undo.save();
        if s.precise_timer { power::precise_timer(true); }
        if s.pause_updates {
            undo.services = net::pause_services();
            undo.save();
            if !undo.services.is_empty() { notes.push("Windows updates paused".into()); }
        }
        if s.pause_wifi_scan { undo.wifi = net::wifi_scan_paused(true); if undo.wifi { notes.push("Wi-Fi scanning paused".into()); } }
        if s.bandwidth_guard { undo.guard = net::guard_on().is_ok(); if undo.guard { notes.push("Uploads from other apps limited".into()); } }
        undo.save();

        if s.close_while_gaming {
            for app in &s.close_list {
                let Some(p) = all.iter().find(|p| p.name.eq_ignore_ascii_case(app) && p.pid != pid) else { continue };
                let (path, label) = (procs::path(p.pid), names::of(p.pid, &p.name));
                if procs::close_app(app, 2500, true) {
                    notes.push(format!("{label} closed"));
                    if s.reopen_after { undo.closed.extend(path); undo.save(); }
                }
            }
        }
        if !prof.stretch.is_empty() && display::stretch(&prof.stretch, device.as_deref()).is_ok() {
            undo.stretched = Some(device.clone().unwrap_or_default());
            undo.save();
            notes.push(format!("Screen at {}", prof.stretch.replace('x', " × ")));
        }
        let near: Vec<u32> = all.iter().filter(|p| { let n = p.name.to_lowercase(); BACKGROUND.contains(&n.as_str()) && !s.never_touch.contains(&n) }).map(|p| p.pid).collect();
        let lowered: Vec<u32> = near.iter().copied().filter(|p| s.calm_background && procs::priority(*p) == Some(NORMAL_PRIORITY_CLASS.0) && procs::set_priority(*p, BELOW_NORMAL_PRIORITY_CLASS)).collect();
        let pushed: Vec<u32> = if prof.fast_cores && cores::useful() { near.into_iter().filter(|p| cores::keep_off_fast(*p).is_ok()).collect() } else { vec![] };
        if !pushed.is_empty() { notes.push("Fast cores kept free".into()); } else if !lowered.is_empty() { notes.push("Background apps lowered".into()); }

        let refresh = display::refresh_rate(device.as_deref());
        let cap = effective_cap(&prof, refresh);
        let nvidia = nvidia::present();
        if nvidia { let _ = nvidia::set_fps_cap(&exe_key(exe), cap); }
        activity::log(Kind::Game, format!("{name} started"), notes.join(", "));
        Self {
            playing: Playing { name, exe: exe_key(exe), since: now(), notes, cap: if nvidia { cap } else { 0 }, ..Default::default() },
            overlay: s.overlay.on && overlay_allowed(&prof, exe),
            tune: if s.auto_tune && prof.cap && prof.cap_fps == 0 && nvidia { Tune::Wait(Instant::now()) } else { Tune::Done },
            exe: exe.into(), pids: vec![pid], id, undo, lowered, pushed, refresh,
        }
    }

    /// The overlay and auto-tune are the only things that need the frame counter.
    pub fn wants_frames(&self) -> bool { self.overlay || !matches!(self.tune, Tune::Done) }

    /// Waits for the game to settle, measures a minute, then moves the cap one step towards what the PC holds steady.
    pub fn tune(&mut self, frames: &fps::Monitor) -> Option<u32> {
        match self.tune {
            Tune::Wait(t) if t.elapsed().as_secs() >= 60 => {
                frames.reset();
                self.tune = Tune::Measure(Instant::now());
                self.playing.tune = Some("Measuring frame times".into());
                None
            }
            Tune::Measure(t) if t.elapsed().as_secs() >= 60 => {
                self.tune = Tune::Done;
                self.playing.tune = None;
                let st = frames.stats(&self.pids, 45).filter(|st| st.frames > 300)?;
                let cap = if self.playing.cap > 0 { self.playing.cap } else { self.refresh };
                let new = next_cap(cap, self.refresh, st.low1, st.low5);
                self.playing.tune = Some(match new.cmp(&cap) {
                    std::cmp::Ordering::Equal => format!("Holds a steady {cap} FPS"),
                    std::cmp::Ordering::Less => format!("{cap} FPS was uneven. Next launch runs at {new}"),
                    std::cmp::Ordering::Greater => format!("Held {cap} FPS easily. Next launch tries {new}"),
                });
                (new != cap).then_some(new)
            }
            _ => None,
        }
    }

    pub fn end(self) {
        for p in &self.lowered { if procs::priority(*p) == Some(BELOW_NORMAL_PRIORITY_CLASS.0) { procs::set_priority(*p, NORMAL_PRIORITY_CLASS); } }
        for p in &self.pushed { cores::release(*p); }
        self.undo.run();
        let mins = ((now() - self.playing.since) / 60).max(0) as u32;
        games::record_play(&self.id, self.playing.since, mins);
        let time = match mins { 0 => "Less than a minute".into(), 1..60 => format!("{mins} min"), _ => format!("{} h {} min", mins / 60, mins % 60) };
        activity::log(Kind::Game, format!("{} closed", self.playing.name), format!("Played {}, everything is back to normal", time.to_lowercase()));
    }
}

fn next_cap(cap: u32, refresh: u32, low1: f32, low5: f32) -> u32 {
    if low5 >= cap as f32 * 0.95 {
        let up = STEPS.iter().copied().find(|x| *x > cap && *x <= refresh);
        return up.filter(|_| low1 >= cap as f32 * 0.97).unwrap_or(cap.min(refresh));
    }
    STEPS.iter().copied().filter(|x| *x <= refresh && *x as f32 * 0.95 <= low5).max().unwrap_or(30)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cap_steps_down_to_what_the_pc_holds() { assert_eq!(next_cap(144, 144, 70.0, 98.0), 100); }
    #[test]
    fn cap_steps_up_only_with_room() { assert_eq!((next_cap(90, 144, 89.0, 90.0), next_cap(90, 144, 80.0, 88.0)), (100, 90)); }
    #[test]
    fn cap_never_passes_the_screen() { assert_eq!(next_cap(60, 60, 60.0, 60.0), 60); }
    #[test]
    fn own_number_wins_over_tuning() {
        let mut p = GameProfile { tuned_fps: Some(90), ..Default::default() };
        assert_eq!(effective_cap(&p, 144), 90);
        p.cap_fps = 120;
        assert_eq!(effective_cap(&p, 144), 120);
        p.cap = false;
        assert_eq!(effective_cap(&p, 144), 0);
    }
}
