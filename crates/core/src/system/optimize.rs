//! Applies and undoes tweaks together: one click on, one click back.
use super::{
    backup::{self, Data, Lock},
    gamekits, games, net, nvidia,
    reg::{self, Value},
    shell,
    tweaks::{self, Tweak},
};
use crate::settings::Level;
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Status {
    pub available: bool,
    pub on: bool,
    /// Vector turned it on, so Vector can undo it.
    pub ours: bool,
}

pub type Scan = HashMap<&'static str, Status>;

#[derive(Clone, Debug, PartialEq)]
pub enum StepState {
    Running,
    Done,
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct Step {
    /// A tweak's id, "restore-point", or "other" for undoing things that aren't tweaks any more.
    pub id: &'static str,
    pub title: String,
    pub state: StepState,
    /// From 1 to `total`.
    pub index: usize,
    pub total: usize,
    pub ms: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub changed: usize,
    /// What was changed, in the order it happened.
    pub done: Vec<String>,
    /// (title, what went wrong)
    pub errors: Vec<(String, String)>,
    pub restart: bool,
    pub sign_out: bool,
    pub restore_point_warning: Option<String>,
}

/// You may have changed these on purpose (security, and how things look and feel), so they are never put back by themselves.
const NEVER_REPAIR: [&str; 14] = [
    "fast-dns", "vbs-off", "defender-games", "mouse-accel-off", "keyboard-fast", "transparency-off", "reduce-animations", "snappy-menus",
    "screen-hz", "explorer-fast", "big-folders", "lock-screen-off", "sound-duck-off", "real-shutdown",
];

/// Checks one tweak, right after it was switched.
pub fn check(id: &str) -> Option<Status> {
    let t = tweaks::get(id)?;
    let available = t.available();
    Some(Status { available, on: available && t.is_on(), ours: t.backed(&backup::view()) })
}

/// Checks every tweak, four at a time.
pub fn scan() -> Scan {
    let data = backup::view();
    let (next, result) = (AtomicUsize::new(0), Mutex::new(Scan::new()));
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while let Some(t) = tweaks::all().get(next.fetch_add(1, Relaxed)) {
                    let available = t.available();
                    let status = Status { available, on: available && t.is_on(), ours: t.backed(&data) };
                    if let Ok(mut r) = result.lock() {
                        r.insert(t.id, status);
                    }
                }
            });
        }
    });
    result.into_inner().unwrap_or_default()
}

/// One optimize, undo or repair at a time, also between the window and the background engine.
fn work(wait: Duration) -> Option<Lock> {
    Lock::take("VectorWork", wait)
}
const PATIENT: Duration = Duration::from_secs(600);
const BUSY: &str = "Vector is busy with another change";

struct Job<'a> {
    id: &'static str,
    title: String,
    run: Box<dyn FnOnce() -> Result<()> + 'a>,
}

impl<'a> Job<'a> {
    fn new(id: &'static str, title: impl Into<String>, run: impl FnOnce() -> Result<()> + 'a) -> Job<'a> {
        Job { id, title: title.into(), run: Box::new(run) }
    }
}

/// Runs the jobs one after another. A job that fails doesn't stop the rest.
fn perform(jobs: Vec<Job>, report: &mut Report, on: &mut dyn FnMut(Step)) {
    let total = jobs.len();
    for (i, Job { id, title, run }) in jobs.into_iter().enumerate() {
        let started = Instant::now();
        let mut tell = |state| on(Step { id, title: title.clone(), state, index: i + 1, total, ms: started.elapsed().as_millis() as u64 });
        tell(StepState::Running);
        match run() {
            Ok(()) => {
                tell(StepState::Done);
                if id == RESTORE_POINT {
                    continue;
                }
                report.changed += 1;
                report.done.push(title);
                if let Some(t) = tweaks::get(id) {
                    report.restart |= t.restart;
                    report.sign_out |= t.sign_out;
                }
            }
            Err(e) => {
                let text = format!("{e:#}");
                tell(StepState::Failed(text.clone()));
                if id == RESTORE_POINT {
                    report.restore_point_warning = Some(format!("Windows couldn't create a restore point: {text}. Vector can still undo its own changes."));
                } else {
                    report.errors.push((title, text));
                }
            }
        }
    }
}

fn busy() -> Report {
    Report { errors: vec![("Vector".into(), BUSY.into())], ..Default::default() }
}

/// Makes every change of this level that isn't made yet. The first time, Windows creates a restore point before anything else.
pub fn run(level: Level, on: &mut dyn FnMut(Step)) -> Report {
    run_where(&|t| t.in_level && t.level <= level, on)
}

/// The same for a few picked ones.
pub fn run_some(ids: &[&str], on: &mut dyn FnMut(Step)) -> Report {
    run_where(&|t| ids.contains(&t.id), on)
}

fn run_where(wanted: &dyn Fn(&Tweak) -> bool, on: &mut dyn FnMut(Step)) -> Report {
    let Some(_lock) = work(PATIENT) else { return busy() };
    let found = scan();
    let missing = |t: &&Tweak| wanted(t) && found.get(t.id).is_some_and(|s| s.available && !s.on);
    let mut jobs: Vec<Job> = tweaks::all().iter().filter(missing).map(|t| Job::new(t.id, t.title, || apply(t))).collect();
    if !jobs.is_empty() && !backup::view().restore_point_created {
        jobs.insert(0, Job::new(RESTORE_POINT, "Creating a restore point", restore_point));
    }
    let mut report = Report::default();
    perform(jobs, &mut report, on);
    report
}

fn apply(t: &Tweak) -> Result<()> {
    t.apply()?;
    ensure!(t.is_on(), "Windows didn't keep this change");
    Ok(())
}

const RESTORE_POINT: &str = "restore-point";

fn restore_point() -> Result<()> {
    const KEY: &str = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\SystemRestore";
    const FREQUENCY: &str = "SystemRestorePointCreationFrequency";
    // Windows normally skips a restore point when there is one from the last day.
    let before = reg::read(KEY, FREQUENCY)?;
    reg::set(KEY, FREQUENCY, &Value::Dword(0))?;
    let script = "Enable-ComputerRestore -Drive \"$env:SystemDrive\\\";Checkpoint-Computer -Description 'Before Vector' -RestorePointType MODIFY_SETTINGS";
    let result = shell::powershell(script, Duration::from_secs(300));
    match before {
        Some(v) => reg::set(KEY, FREQUENCY, &v)?,
        None => reg::delete(KEY, FREQUENCY)?,
    }
    result?;
    backup::update(|d| {
        d.restore_point_created = true;
        Ok(())
    })
}

/// Puts back everything Vector ever changed, newest first: tweaks, switches per game, game settings and driver profiles.
/// Also covers changes from older versions that no longer exist as tweaks.
pub fn undo_all(on: &mut dyn FnMut(Step)) -> Report {
    let Some(_lock) = work(PATIENT) else { return busy() };
    let mut report = Report::default();
    perform(undo_jobs(&backup::view()), &mut report, on);
    // With everything back, the choices about single games mean nothing any more.
    if report.errors.is_empty() {
        let _ = games::forget_gpu_choices();
    }
    report
}

fn undo_jobs(data: &Data) -> Vec<Job<'static>> {
    let mut jobs = vec![];
    for id in data.registry.keys().rev() {
        match tweaks::get(id) {
            Some(t) => jobs.push(Job::new(t.id, t.title, || t.revert())),
            None if net::is_priority_id(id) => {}
            None => {
                let key = id.clone();
                jobs.push(Job::new("other", old_title(id), move || backup::restore(&key).map(drop)));
            }
        }
    }
    let others = tweaks::all().iter().rev().filter(|t| !data.registry.contains_key(t.id) && t.backed(data));
    jobs.extend(others.map(|t| Job::new(t.id, t.title, || t.revert())));
    if data.registry.keys().any(|id| net::is_priority_id(id)) {
        jobs.push(Job::new("other", "Network priority for games", net::remove_all_priorities));
    }
    jobs.extend(gamekits::applied(data).into_iter().map(|p| Job::new("other", p.title, move || p.revert())));
    if data.extras("drv.").next().is_some() {
        jobs.push(Job::new("other", "Graphics driver settings for games", nvidia::clear_game_profiles));
    }
    jobs
}

/// A readable name for an undo record that isn't a tweak.
fn old_title(id: &str) -> String {
    let file = |path: &str| path.rsplit('\\').next().unwrap_or(path).to_owned();
    match id.split_once(':') {
        Some(("game-cpu", exe)) => format!("Processor priority for {exe}"),
        Some(("game-gpu", path)) => format!("Graphics card for {}", file(path)),
        _ => match id {
            "robrun-priority" => "Processor priority for ROB RUN".into(),
            "robrun-gpu" => "Graphics card for ROB RUN".into(),
            "gamma-range" => "Screen colour range".into(),
            _ => format!("Earlier change ({id})"),
        },
    }
}

/// After switching to a lower level: undoes exactly what that level doesn't include.
pub fn undo_above(level: Level, on: &mut dyn FnMut(Step)) -> Report {
    let Some(_lock) = work(PATIENT) else { return busy() };
    let data = backup::view();
    let jobs = tweaks::all().iter().rev().filter(|t| t.level > level && t.backed(&data)).map(|t| Job::new(t.id, t.title, || t.revert())).collect();
    let mut report = Report::default();
    perform(jobs, &mut report, on);
    report
}

/// Turns one tweak on or off.
pub fn set(id: &str, on: bool) -> Result<()> {
    let _lock = work(Duration::from_secs(60)).context(BUSY)?;
    let t = tweaks::get(id).context("Unknown setting")?;
    if on {
        return apply(t);
    }
    t.revert()?;
    if t.is_on() {
        // It was already on before Vector. Without a record, undo means Windows' own default.
        t.revert()?;
    }
    ensure!(!t.is_on(), "Windows has this on by default");
    Ok(())
}

/// Changes Vector made that something else, such as a Windows update, has undone.
pub fn drifted() -> Vec<&'static Tweak> {
    let data = backup::view();
    tweaks::all().iter().filter(|t| t.backed(&data) && t.available() && !t.is_on()).collect()
}

/// Puts drifted changes back and returns their titles. Skips a round while Vector is busy.
pub fn repair(level: Level) -> Vec<&'static str> {
    let Some(_lock) = work(Duration::ZERO) else { return vec![] };
    let data = backup::view();
    let wanted = |t: &&Tweak| t.level <= level && !t.drops_network && !NEVER_REPAIR.contains(&t.id) && t.backed(&data);
    tweaks::all().iter().filter(wanted).filter(|t| t.available() && !t.is_on() && apply(t).is_ok()).map(|t| t.title).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;

    #[test]
    fn undo_covers_old_and_new_records_newest_first() {
        let data: Data = serde_json::from_str(
            r#"{"Registry":{"game-mode":[{"Path":"x","Name":"y"}],"robrun-priority":[{"Path":"x","Name":"y"}],"robrun-qos":[{"Path":"x","Name":"y"}],
                "gamma-range":[{"Path":"x","Name":"y"}],"game-gpu:c:\\g\\a.exe":[{"Path":"x","Name":"y"}]},
                "Extra":{"tcp.rss":"enabled","drv.a.exe":"Nvidia","robrun.preset":"1","power.prev":"x","drv.b.exe":"Nvidia|60"}}"#,
        )
        .unwrap();
        let titles: Vec<_> = undo_jobs(&data).into_iter().map(|j| j.title).collect();
        assert_eq!(titles[..4], ["Graphics card for a.exe", "Screen colour range", "Processor priority for ROB RUN", "Game Mode"]);
        for t in ["Healthy download settings", "Vector power plan", "Network priority for games", "Graphics driver settings for games"] {
            assert_eq!(titles.iter().filter(|x| *x == t).count(), 1, "{t} in {titles:?}");
        }
        assert_eq!(titles.len(), 9);
    }

    #[test]
    fn steps_and_report() {
        let jobs = vec![
            Job::new(RESTORE_POINT, "Point", || bail!("off")),
            Job::new("hags", "Cards", || Ok(())),
            Job::new("other", "Bad", || bail!("no")),
        ];
        let (mut steps, mut report) = (vec![], Report::default());
        perform(jobs, &mut report, &mut |s| steps.push((s.index, s.total, s.state)));
        assert_eq!(steps.len(), 6);
        assert_eq!((steps[0].clone(), steps[5].clone()), ((1, 3, StepState::Running), (3, 3, StepState::Failed("no".into()))));
        assert_eq!((report.changed, report.restart, report.sign_out), (1, true, false));
        assert_eq!(report.done, ["Cards"]);
        assert_eq!(report.errors, [("Bad".to_owned(), "no".to_owned())]);
        assert!(report.restore_point_warning.unwrap().contains("off"));
    }
}
