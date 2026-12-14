//! Turns improvements on and back off on this PC, to check that undo really works. Needs administrator rights.
//!
//! `roundtrip <folder> <id> <id> ...` first does them one by one, then all together. With everything on it writes `on.flag` in the folder
//! and waits for `go.flag` (at most four minutes), so you can look around. The folder also gets its own undo data and `log.txt`.
use std::{fmt::Write, path::PathBuf, time::{Duration, Instant}};
use vector_core::system::{backup, optimize, tweaks};

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = PathBuf::from(args.next().expect("a folder for the undo data and the log"));
    // SAFETY: nothing else runs yet.
    unsafe { std::env::set_var("VECTOR_DATA", dir.join("data")) };
    let (mut log, mut bad) = (String::new(), 0);
    let mut note = |ok: bool, text: String| {
        bad += !ok as u32;
        let _ = writeln!(log, "{} {text}", if ok { "ok  " } else { "FAIL" });
        let _ = std::fs::write(dir.join("log.txt"), &log);
    };

    let mut ready = vec![];
    for id in args {
        let Some(t) = tweaks::get(&id) else { note(false, format!("{id}: unknown")); continue };
        if !t.available() || t.is_on() {
            note(true, format!("{id}: skipped, {}", if t.available() { "already on" } else { t.unavailable_reason() }));
            continue;
        }
        let start = Instant::now();
        let on = optimize::set(t.id, true);
        let (is_on, took) = (t.is_on(), start.elapsed().as_millis());
        let off = optimize::set(t.id, false);
        let clean = !t.is_on() && !t.has_backup();
        note(on.is_ok() && is_on && off.is_ok() && clean, format!("{id}: on {on:?} {is_on} in {took} ms, off {off:?}, nothing left {clean}"));
        ready.push(t);
    }

    for t in &ready {
        let r = optimize::set(t.id, true);
        note(r.is_ok(), format!("together: {} on {r:?}", t.id));
    }
    note(ready.iter().all(|t| t.is_on()), "together: all on".into());
    let _ = std::fs::write(dir.join("on.flag"), "");
    let until = Instant::now() + Duration::from_secs(240);
    while !dir.join("go.flag").exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(200));
    }
    for t in &ready {
        let r = optimize::set(t.id, false);
        note(r.is_ok(), format!("together: {} off {r:?}", t.id));
    }
    let left = backup::view();
    note(left.registry.is_empty() && left.extra.is_empty(), format!("undo data left: {:?} {:?}", left.registry.keys(), left.extra.keys()));
    let end = if bad == 0 { "ALL GOOD".to_owned() } else { format!("{bad} PROBLEMS") };
    let _ = std::fs::write(dir.join("log.txt"), format!("{log}{end}\n"));
    let _ = std::fs::write(dir.join("done.flag"), "");
}
