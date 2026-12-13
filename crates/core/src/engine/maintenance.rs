//! Scheduled cleanup and a check that Windows hasn't undone any tweaks.
use super::{activity::{self, Kind}, now};
use crate::settings::{Schedule, Settings};
use crate::system::{cleaner, optimize};

const DAY: i64 = 86_400;

pub fn period(s: Schedule) -> Option<i64> {
    match s { Schedule::Off => None, Schedule::Daily => Some(DAY), Schedule::Weekly => Some(7 * DAY), Schedule::Monthly => Some(30 * DAY) }
}

/// Due once its period has passed and the chosen hour is reached. A PC that was off at that hour catches up the next time it's on.
pub fn due(s: &Settings, now: i64, hour: u32) -> bool {
    let Some(p) = period(s.schedule) else { return false };
    let since = now - s.last_maintenance;
    s.setup_done && (since >= p + DAY || since >= p - 6 * 3600 && hour >= s.schedule_hour)
}

pub struct Outcome { pub freed: u64, pub repaired: Vec<&'static str> }

pub fn run(s: &Settings) -> Outcome {
    let freed = s.clean_ids.iter().filter_map(|id| cleaner::clean(id).ok()).sum();
    let repaired = if s.keep_tweaks { optimize::repair(s.level) } else { vec![] };
    if freed > 0 { activity::log(Kind::Clean, format!("Cleaned up {}", bytes(freed)), "Scheduled maintenance"); }
    log_repaired(&repaired);
    let _ = Settings::update(|s| s.last_maintenance = now());
    Outcome { freed, repaired }
}

pub fn log_repaired(r: &[&str]) {
    if !r.is_empty() { activity::log(Kind::Tweak, if r.len() == 1 { "Restored 1 setting".into() } else { format!("Restored {} settings", r.len()) }, format!("Something had changed: {}", r.join(", "))); }
}

pub fn bytes(b: u64) -> String {
    match b as f64 { x if x >= 1_073_741_824.0 => format!("{:.1} GB", x / 1_073_741_824.0), x if x >= 1_048_576.0 => format!("{:.0} MB", x / 1_048_576.0), x => format!("{:.0} KB", x / 1024.0) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn schedule() {
        let mut s = Settings { setup_done: true, schedule: Schedule::Weekly, schedule_hour: 18, last_maintenance: 0, ..Default::default() };
        assert!(!due(&s, 6 * DAY, 20) && !due(&s, 7 * DAY, 10) && due(&s, 7 * DAY, 18) && due(&s, 9 * DAY, 3));
        s.schedule = Schedule::Off;
        assert!(!due(&s, 99 * DAY, 18));
    }
}
