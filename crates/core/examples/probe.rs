//! Prints what vector-core sees on this PC. Read-only: it never changes a setting or a file.
use std::{path::Path, time::Instant};
use vector_core::{
    settings::{Settings, data_dir, exe_key},
    system::{apps, cleaner, cores, display, gamekits, games, hw, net, nvidia, optimize, power, startup, svc, tweaks},
};

fn timed<T>(what: &str, f: impl FnOnce() -> T) -> T {
    let t = Instant::now();
    let r = f();
    println!("\n== {what} ({} ms)", t.elapsed().as_millis());
    r
}

fn main() {
    println!("data: {}", data_dir().display());
    let (build, ram, ssd, gpus, hags, printer) =
        timed("hardware", || (hw::windows_build(), hw::plenty_of_ram(), hw::system_ssd(), hw::several_gpus(), hw::gpu_scheduling_supported(), hw::has_printer()));
    println!("build {build}, 16 GB {ram}, SSD {ssd}, several GPUs {gpus}, GPU scheduling {hags}, printer {printer}, hybrid CPU {}", cores::useful());
    println!("battery: has {}, in use {}, {:?} %", power::has_battery(), power::on_battery(), power::battery_percent());
    println!("plan: active {}, exists {}; Defender running {:?}", power::plan_active(), power::plan_exists(), svc::running("WinDefend"));
    println!("screen: {} Hz, {:?}", display::refresh_rate(None), display::stretch_modes().iter().map(|m| format!("{}x{}", m.width, m.height)).collect::<Vec<_>>());

    let custom = Settings::load().custom_games;
    let list = timed("games", || games::scan(&custom));
    for g in &list {
        println!("{} [{}] {} | {} | {} min, last {:?} | {:?} | poster {} hero {}", g.id, g.launcher, g.name, g.dir.display(), g.minutes.unwrap_or(0), g.last_played, g.anti_cheat, g.poster.is_some(), g.hero.is_some());
        println!("    start: {:?} {:?} {:?}", g.uri, g.launch_exe, g.launch_args);
        for e in &g.exes {
            let name = exe_key(e);
            println!("    {} | gpu {} cpu {} net {} cap {}", e.display(), games::gpu_high(e), games::cpu_high(&name), games::net_priority(&name), nvidia::fps_cap(&name));
        }
        if let Some(p) = gamekits::preset_for(g) {
            println!("    preset: {} | ready {} on {}", p.title, p.ready(), p.is_on());
        }
    }
    let roots = games::roots(&list);
    println!("roots: {roots:?}");
    println!("explorer is a game: {}", games::is_game(Path::new(r"C:\Windows\explorer.exe"), &roots, &custom));

    let scan = timed("tweaks", optimize::scan);
    for t in tweaks::all() {
        let s = scan[t.id];
        let state = if !s.available { t.unavailable_reason() } else if s.on { "ON" } else { "off" };
        println!("{:<22} {:<9} {:<12} {}{}", t.id, format!("{:?}", t.level), format!("{:?}", t.area), state, if t.has_backup() { " (can be undone)" } else { "" });
    }
    let t = timed("slowest tweak checks", || {
        let mut t: Vec<_> = tweaks::all().iter().map(|t| { let s = Instant::now(); if t.available() { t.is_on(); } (s.elapsed().as_millis(), t.id) }).collect();
        t.sort_by(|a, b| b.cmp(a));
        t
    });
    println!("{:?}", &t[..6]);
    println!("drifted: {:?}", optimize::drifted().iter().map(|t| t.id).collect::<Vec<_>>());
    println!("NVIDIA: present {}, profile on {}", nvidia::present(), nvidia::profile_on());

    let adapters = timed("network", net::adapters);
    adapters.iter().for_each(|a| println!("{a:?}"));
    println!("adapter tuning: {:?}", net::nic_tuning_labels());
    let host = adapters.first().map_or("1.1.1.1", |a| a.gateway.as_str());
    println!("ping {host}: {:?}", net::ping(host, 4, 100, &mut |_| true));
    println!("ping 1.1.1.1: {:?}", net::ping("1.1.1.1", 4, 100, &mut |_| true));
    timed("dns", net::dns_test).iter().for_each(|d| println!("{d:?}"));

    timed("startup", startup::list).iter().for_each(|a| println!("{a:?}"));
    timed("cleaner", || cleaner::categories().iter().map(|c| (c.id, cleaner::size(c.id) / 1_048_576)).collect::<Vec<_>>()).iter().for_each(|c| println!("{} {} MB", c.0, c.1));
    timed("store apps", apps::list).iter().for_each(|a| println!("{a:?}"));
}
