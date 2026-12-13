//! Installed games from every launcher, play time, and the switches Windows has per game.
use super::{
    backup, net,
    reg::{self, Value},
    shell,
    vdf::Vdf,
};
use crate::settings::{Settings, data_dir, exe_key, write_atomic};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};
use windows::{Management::Deployment::PackageManager, core::HSTRING};

/// An alias, because serde would otherwise try to borrow a plain `&'static str` from the text it reads.
type Name = &'static str;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Game {
    /// Stays the same across scans: "steam:730", "epic:Fortnite", "xbox:<family>", "roblox", "custom:<path>".
    pub id: String,
    pub name: String,
    #[serde(deserialize_with = "launcher_name")]
    pub launcher: Name,
    pub dir: PathBuf,
    pub exe: Option<PathBuf>,
    /// Every program that can be the game, most likely first (`exe` is the first one).
    pub exes: Vec<PathBuf>,
    /// What the launcher understands, like steam://rungameid/730.
    pub uri: Option<String>,
    /// Started when there is no `uri`.
    pub launch_exe: Option<PathBuf>,
    pub launch_args: Option<String>,
    pub poster: Option<PathBuf>,
    pub hero: Option<PathBuf>,
    /// Unix time.
    pub last_played: Option<i64>,
    pub minutes: Option<u32>,
    #[serde(deserialize_with = "anti_cheat_name")]
    pub anti_cheat: Option<Name>,
}

const LAUNCHERS: [&str; 10] = ["Steam", "Epic Games", "Xbox", "GOG", "Battle.net", "EA app", "Ubisoft Connect", "Riot", "Roblox", "Added by you"];

// ---------- Scan ----------

type Cache = Option<(Instant, Arc<Vec<Game>>)>;
static CACHE: Mutex<Cache> = Mutex::new(None);

/// Every installed game, with play time. Looks at all launchers at once.
pub fn scan(custom: &[PathBuf]) -> Vec<Game> {
    let games = collect(custom);
    *CACHE.lock().unwrap_or_else(PoisonError::into_inner) = Some((Instant::now(), Arc::new(games.clone())));
    games
}

/// The last scan, or a new one when it is older than two minutes.
pub(crate) fn installed() -> Arc<Vec<Game>> {
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    match &*cache {
        Some((at, games)) if at.elapsed() < Duration::from_secs(120) => games.clone(),
        _ => {
            let games = Arc::new(collect(&Settings::load().custom_games));
            *cache = Some((Instant::now(), games.clone()));
            games
        }
    }
}

/// A game a launcher knows about, before its programs are looked up.
struct Found {
    game: Game,
    /// Programs the launcher names itself.
    known: Vec<PathBuf>,
    /// Look through the folder too.
    search: bool,
}

fn collect(custom: &[PathBuf]) -> Vec<Game> {
    let sources: [fn() -> Vec<Found>; 8] = [steam, epic, roblox, xbox, gog, ubisoft, riot, battle_net_and_ea];
    let mut found: Vec<Found> = std::thread::scope(|s| {
        let jobs: Vec<_> = sources.iter().map(|f| s.spawn(f)).collect();
        jobs.into_iter().flat_map(|j| j.join().unwrap_or_default()).collect()
    });
    found.extend(custom.iter().filter(|p| p.is_file()).map(|exe| Found {
        game: Game {
            id: format!("custom:{}", exe.to_string_lossy().to_lowercase()),
            name: exe.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            launcher: "Added by you",
            dir: exe.parent().unwrap_or(exe).into(),
            ..Default::default()
        },
        known: vec![exe.clone()],
        search: false,
    }));
    let mut ids = HashSet::new();
    found.retain(|f| ids.insert(f.game.id.clone())); // a game can be listed twice, in the registry and in a file

    // Walking the game folders takes the longest, so that is shared between threads.
    let queue = Mutex::new(found.iter_mut());
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                while let Some(f) = { queue.lock().unwrap_or_else(PoisonError::into_inner).next() } {
                    let mut exes = if f.search { find_exes(&f.game.dir, &f.game.name) } else { vec![] };
                    for k in f.known.drain(..) {
                        if !exes.iter().any(|e| same(e, &k)) {
                            exes.push(k);
                        }
                    }
                    f.game.exe = exes.first().cloned();
                    f.game.anti_cheat = f.game.exe.as_deref().and_then(anti_cheat_of);
                    f.game.exes = exes;
                }
            });
        }
    });
    // EA also lists its own tools, which have no game in them.
    let mut games: Vec<Game> = found.into_iter().map(|f| f.game).filter(|g| g.launcher != "EA app" || g.exe.is_some()).collect();
    let played = load_played();
    for g in &mut games {
        if let Some(p) = played.get(&g.id) {
            g.last_played = g.last_played.max(p.last_played.as_deref().and_then(from_iso));
            g.minutes = g.minutes.max(Some((p.seconds / 60.0) as u32).filter(|m| *m > 0));
        }
    }
    games
}

fn same(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

fn env(name: &str) -> PathBuf {
    std::env::var_os(name).map(PathBuf::from).unwrap_or_default()
}

fn entries(dir: &Path) -> impl Iterator<Item = fs::DirEntry> + use<> {
    fs::read_dir(dir).into_iter().flatten().flatten()
}

const HELPERS: [&str; 33] = [
    "crash", "unins", "redist", "dxsetup", "directx", "setup", "installer", "easyanticheat", "battleye", "beservice", "report", "helper", "update", "prereq",
    "dotnet", "cefprocess", "touchup", "cleanup", "start_protected_game", "sentry", "eosbootstrapper", "oalinst", "physx", "robloxstudio", "launcher",
    "riotclient", "vgtray", "overlay", "anticheat", "_eac.exe", "_be.exe", "playgtav", "quicksfv",
];

/// Crash reporters, installers, launchers and the like: never the game itself.
fn is_helper(file: &str) -> bool {
    let f = file.to_lowercase();
    HELPERS.iter().any(|h| f.contains(h))
}

/// The programs in a folder that can be the game, most likely first.
fn find_exes(dir: &Path, game: &str) -> Vec<PathBuf> {
    const SKIP: [&str; 8] = ["redist", "__installer", "thirdparty", "easyanticheat", "battleye", "directx", "support", "extras"];
    let plain = |s: &str| s.to_lowercase().replace([' ', ':', '-', '\'', '’', '™', '®'], "");
    let game = plain(game);
    let mut found: Vec<(bool, bool, u64, PathBuf)> = vec![];
    let mut folders = vec![(dir.to_path_buf(), 0)];
    while let Some((folder, depth)) = folders.pop() {
        for e in entries(&folder) {
            let name = e.file_name().to_string_lossy().to_lowercase();
            // Links are neither, so they are never followed.
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() {
                if depth < 4 && !SKIP.iter().any(|s| name.contains(s)) {
                    folders.push((e.path(), depth + 1));
                }
            } else if kind.is_file() && let Some(stem) = name.strip_suffix(".exe") && !is_helper(&name) {
                let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                found.push((!game.is_empty() && plain(stem).contains(&game), stem.ends_with("-shipping"), size, e.path()));
            }
        }
    }
    found.sort_by_key(|f| Reverse((f.0, f.1, f.2)));
    found.truncate(6);
    found.into_iter().map(|f| f.3).collect()
}

// ---------- Steam ----------

pub(crate) fn steam_dir() -> Option<PathBuf> {
    let p = reg::text(r"HKCU\Software\Valve\Steam", "SteamPath").or_else(|| reg::text(r"HKLM\SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath"))?;
    Some(p.replace('/', "\\").trim_end_matches('\\').into())
}

fn steam_libraries() -> Vec<PathBuf> {
    let Some(steam) = steam_dir() else { return vec![] };
    let mut libs: Vec<PathBuf> = vec![];
    if let Ok(text) = fs::read_to_string(steam.join(r"steamapps\libraryfolders.vdf")) {
        for (_, lib) in Vdf::parse(&text).get("libraryfolders").map(Vdf::entries).unwrap_or_default() {
            if let Some(p) = lib.text("path").map(|p| PathBuf::from(p.trim_end_matches('\\'))).filter(|p| !libs.iter().any(|l| same(l, p))) {
                libs.push(p);
            }
        }
    }
    // Normally in that list already, and spelled nicer there.
    if !libs.iter().any(|l| same(l, &steam)) {
        libs.push(steam);
    }
    libs.retain(|l| l.is_dir());
    libs
}

/// Tools and runtimes Steam installs next to games: SteamVR, OBS, Wallpaper Engine, Lossless Scaling, Blender, Soundpad, 3DMark...
const STEAM_TOOLS: [&str; 13] =
    ["228980", "1070560", "1391110", "1628350", "1493710", "250820", "431960", "993090", "1905180", "365670", "629520", "223850", "1840"];

/// (Steam's steamapps folder, the manifest, is it a tool)
fn steam_apps() -> Vec<(PathBuf, Vdf, bool)> {
    let mut list = vec![];
    for apps in steam_libraries().iter().map(|l| l.join("steamapps")) {
        for e in entries(&apps) {
            let name = e.file_name().to_string_lossy().to_lowercase();
            if !name.starts_with("appmanifest_") || !name.ends_with(".acf") {
                continue;
            }
            let Ok(text) = fs::read_to_string(e.path()) else { continue };
            let app = Vdf::parse(&text);
            let Some(state) = app.get("AppState") else { continue };
            let name = state.text("name").unwrap_or_default();
            let tool = STEAM_TOOLS.contains(&state.text("appid").unwrap_or_default())
                || name.starts_with("Proton")
                || ["Redistributable", "Steam Linux Runtime", "Dedicated Server"].iter().any(|t| name.contains(t));
            list.push((apps.clone(), app, tool));
        }
    }
    list
}

static STEAM_TOOL_DIRS: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn remember_tools(apps: &[(PathBuf, Vdf, bool)]) -> HashSet<String> {
    apps.iter().filter(|a| a.2).filter_map(|a| a.1.at(&["AppState"])?.text("installdir")).map(str::to_lowercase).collect()
}

/// Is this program part of a Steam app that isn't a game?
fn is_steam_tool(path: &str) -> bool {
    const COMMON: &str = r"\steamapps\common\";
    let Some(folder) = path.find(COMMON).and_then(|i| path[i + COMMON.len()..].split('\\').next()) else { return false };
    let mut dirs = STEAM_TOOL_DIRS.lock().unwrap_or_else(PoisonError::into_inner);
    dirs.get_or_insert_with(|| remember_tools(&steam_apps())).contains(folder)
}

fn steam() -> Vec<Found> {
    let apps = steam_apps();
    *STEAM_TOOL_DIRS.lock().unwrap_or_else(PoisonError::into_inner) = Some(remember_tools(&apps));
    let Some(steam) = steam_dir() else { return vec![] };
    let stats = steam_stats(&steam);
    let mut list = vec![];
    for (root, app, _) in apps.iter().filter(|a| !a.2) {
        let Some(state) = app.get("AppState") else { continue };
        let (Some(id), Some(name), Some(folder)) = (state.text("appid"), state.text("name"), state.text("installdir")) else { continue };
        let dir = root.join("common").join(folder);
        if !dir.is_dir() {
            continue;
        }
        let (played, minutes) = stats.get(id).copied().unwrap_or_default();
        let last = state.text("LastPlayed").and_then(|t| t.parse().ok()).unwrap_or(0).max(played);
        let art = steam_art(&steam, id);
        let find = |names: &[&str]| names.iter().find_map(|n| art.iter().find(|f| f.to_string_lossy().ends_with(n))).cloned();
        list.push(Found {
            game: Game {
                id: format!("steam:{id}"),
                name: name.into(),
                launcher: "Steam",
                dir,
                uri: Some(format!("steam://rungameid/{id}")),
                poster: find(&["library_600x900_2x.jpg", "library_600x900.jpg", "library_capsule.jpg"]),
                hero: find(&["library_hero.jpg"]),
                last_played: Some(last).filter(|t| *t > 0),
                minutes: Some(minutes).filter(|m| *m > 0),
                ..Default::default()
            },
            known: vec![],
            search: true,
        });
    }
    list
}

/// Steam's own pictures for a game, in its new layout (a folder per app) or the old one.
fn steam_art(steam: &Path, id: &str) -> Vec<PathBuf> {
    let cache = steam.join(r"appcache\librarycache");
    let mut files = vec![];
    for e in entries(&cache.join(id)) {
        match e.file_type() {
            Ok(t) if t.is_dir() => files.extend(entries(&e.path()).map(|e| e.path())),
            _ => files.push(e.path()),
        }
    }
    if files.is_empty() {
        files.extend(["library_600x900.jpg", "library_hero.jpg"].map(|f| cache.join(format!("{id}_{f}"))).into_iter().filter(|f| f.is_file()));
    }
    files
}

/// App id to (last played, minutes), from the accounts that signed in on this PC.
fn steam_stats(steam: &Path) -> HashMap<String, (i64, u32)> {
    let mut stats = HashMap::new();
    for account in entries(&steam.join("userdata")) {
        let Ok(text) = fs::read_to_string(account.path().join(r"config\localconfig.vdf")) else { continue };
        let config = Vdf::parse(&text);
        for (id, app) in config.at(&["UserLocalConfigStore", "Software", "Valve", "Steam", "apps"]).map(Vdf::entries).unwrap_or_default() {
            let number = |k| app.text(k).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
            let s: &mut (i64, u32) = stats.entry(id.clone()).or_default();
            *s = (s.0.max(number("LastPlayed")), s.1.max(number("Playtime") as u32));
        }
    }
    stats
}

// ---------- Other launchers ----------

fn epic() -> Vec<Found> {
    let dir = env("ProgramData").join(r"Epic\EpicGamesLauncher\Data\Manifests");
    let item = |path: PathBuf| {
        let v: serde_json::Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        let text = |k: &str| v[k].as_str().unwrap_or_default();
        let (app, dir) = (text("AppName"), PathBuf::from(text("InstallLocation")));
        // Unreal Engine and its plugins are in the same list.
        let game = v["AppCategories"].as_array().is_none_or(|c| c.iter().any(|c| c == "games"));
        if app.is_empty() || !game || !dir.is_dir() {
            return None;
        }
        let main = dir.join(text("LaunchExecutable").replace('/', "\\"));
        let known = main.is_file() && !is_helper(&main.file_name()?.to_string_lossy());
        Some(Found {
            game: Game {
                id: format!("epic:{app}"),
                name: text("DisplayName").into(),
                launcher: "Epic Games",
                dir,
                uri: Some(format!("com.epicgames.launcher://apps/{}?action=launch&silent=true", escape(app))),
                ..Default::default()
            },
            known: if known { vec![main] } else { vec![] },
            search: true,
        })
    };
    entries(&dir).map(|e| e.path()).filter(|p| p.extension() == Some(OsStr::new("item"))).filter_map(item).collect()
}

fn escape(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn roblox() -> Vec<Found> {
    let local = env("LOCALAPPDATA");
    let folders = [local.join(r"Roblox\Versions"), local.join(r"Bloxstrap\Versions"), local.join(r"Fishstrap\Versions"), env("ProgramFiles(x86)").join(r"Roblox\Versions")];
    let mut exes: Vec<_> = folders
        .iter()
        .flat_map(|d| entries(d))
        .map(|e| e.path().join("RobloxPlayerBeta.exe"))
        .filter_map(|p| Some((fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    exes.sort_by_key(|e| Reverse(e.0));
    let exes: Vec<PathBuf> = exes.into_iter().map(|e| e.1).collect();
    let (Some(newest), Some(dir)) = (exes.first(), folders.iter().find(|d| d.is_dir())) else { return vec![] };
    // Roblox has no link that opens the app everywhere, but the launcher next to the player does.
    let launcher = [local.join(r"Bloxstrap\Bloxstrap.exe"), local.join(r"Fishstrap\Fishstrap.exe"), newest.with_file_name("RobloxPlayerLauncher.exe")];
    vec![Found {
        game: Game {
            id: "roblox".into(),
            name: "Roblox".into(),
            launcher: "Roblox",
            dir: dir.clone(),
            launch_exe: Some(launcher.into_iter().find(|p| p.is_file()).unwrap_or_else(|| newest.clone())),
            ..Default::default()
        },
        known: exes,
        search: false,
    }]
}

/// Games from the Xbox app and the Store: packages with a MicrosoftGame.config.
fn xbox() -> Vec<Found> {
    let Ok(packages) = PackageManager::new().and_then(|m| m.FindPackagesByUserSecurityId(&HSTRING::new())) else { return vec![] };
    let game = |p: windows::ApplicationModel::Package| {
        let dir = PathBuf::from(p.InstalledPath().ok()?.to_os_string());
        let config = fs::read_to_string(dir.join("MicrosoftGame.config")).ok()?;
        let family = p.Id().ok()?.FamilyName().ok()?;
        let manifest = fs::read_to_string(dir.join("AppxManifest.xml")).unwrap_or_default();
        let app = attributes(&manifest, "Application", "Id").next().unwrap_or_else(|| "Game".into());
        let name = attributes(&config, "ShellVisuals", "DefaultDisplayName").next().filter(|n| !n.is_empty() && !n.starts_with("ms-resource"));
        let known: Vec<_> = attributes(&config, "Executable", "Name").map(|e| dir.join(e)).filter(|e| e.is_file()).collect();
        Some(Found {
            game: Game {
                id: format!("xbox:{family}"),
                name: name.or_else(|| Some(p.DisplayName().ok()?.to_string()))?,
                launcher: "Xbox",
                dir,
                uri: Some(format!(r"shell:AppsFolder\{family}!{app}")),
                ..Default::default()
            },
            search: known.is_empty(),
            known,
        })
    };
    packages.into_iter().filter_map(game).collect()
}

/// The value of an attribute, for every `<tag ...>` that has it.
fn attributes<'a>(xml: &'a str, tag: &str, name: &str) -> impl Iterator<Item = String> + use<'a> {
    let (open, key) = (format!("<{tag}"), format!("{name}=\""));
    let starts: Vec<usize> = xml.match_indices(&open).map(|(i, _)| i + open.len()).collect();
    starts.into_iter().filter_map(move |i| {
        let inside = xml[i..].split('>').next()?;
        if !inside.starts_with(|c: char| c.is_whitespace()) {
            return None; // <Applications> isn't <Application>
        }
        let at = inside.match_indices(&key).find(|(i, _)| inside[..*i].ends_with(|c: char| c.is_whitespace()))?.0 + key.len();
        Some(inside[at..].split('"').next()?.replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&"))
    })
}

fn folder(value: Option<String>) -> Option<PathBuf> {
    let p = value?.trim_matches('"').replace('/', "\\");
    let p = p.trim_end_matches('\\');
    (p.len() > 3 && Path::new(p).is_dir()).then(|| p.into())
}

fn folder_name(dir: &Path) -> String {
    dir.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn gog() -> Vec<Found> {
    const KEY: &str = r"HKLM\SOFTWARE\WOW6432Node\GOG.com\Games";
    let game = |id: String| {
        let text = |n| reg::text(&format!(r"{KEY}\{id}"), n);
        let dir = folder(text("path"))?;
        if text("dependsOn").is_some() {
            return None; // extra content for another game
        }
        let exe = text("exe").map(PathBuf::from).filter(|e| e.is_file());
        Some(Found {
            game: Game { name: text("gameName").unwrap_or_else(|| folder_name(&dir)), launcher: "GOG", launch_exe: exe.clone(), dir, id: format!("gog:{id}"), ..Default::default() },
            search: exe.is_none(),
            known: exe.into_iter().collect(),
        })
    };
    reg::subkeys(KEY).into_iter().filter_map(game).collect()
}

fn ubisoft() -> Vec<Found> {
    const KEY: &str = r"HKLM\SOFTWARE\WOW6432Node\Ubisoft\Launcher\Installs";
    const UNINSTALL: &str = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Uplay Install";
    let game = |id: String| {
        let dir = folder(reg::text(&format!(r"{KEY}\{id}"), "InstallDir"))?;
        let name = reg::text(&format!("{UNINSTALL} {id}"), "DisplayName").unwrap_or_else(|| folder_name(&dir));
        let uri = Some(format!("uplay://launch/{id}/0"));
        Some(Found { game: Game { id: format!("ubi:{id}"), name, launcher: "Ubisoft Connect", dir, uri, ..Default::default() }, known: vec![], search: true })
    };
    reg::subkeys(KEY).into_iter().filter_map(game).collect()
}

fn riot() -> Vec<Found> {
    let root = env("ProgramData").join("Riot Games");
    let installs: serde_json::Value = fs::read(root.join("RiotClientInstalls.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let client = ["rc_default", "rc_live"].iter().filter_map(|k| installs[k].as_str()).map(|p| PathBuf::from(p.replace('/', "\\"))).find(|p| p.is_file());
    let game = |file: PathBuf| {
        let file_name = file.file_name()?.to_string_lossy().into_owned();
        let mut parts = file_name.strip_suffix(".product_settings.yaml")?.split('.');
        let (product, line) = (parts.next()?, parts.next().unwrap_or("live"));
        if product == "riot_client" {
            return None;
        }
        let text = fs::read_to_string(&file).ok()?;
        let path = text.lines().find_map(|l| l.trim().strip_prefix("product_install_full_path:"))?;
        let dir = folder(Some(path.trim().into()))?;
        let name = match product {
            "valorant" => "VALORANT",
            "league_of_legends" => "League of Legends",
            "bacon" => "Legends of Runeterra",
            "lion" => "2XKO",
            other => other,
        };
        Some(Found {
            game: Game {
                id: format!("riot:{product}"),
                name: name.into(),
                launcher: "Riot",
                dir,
                launch_args: client.as_ref().map(|_| format!("--launch-product={product} --launch-patchline={line}")),
                launch_exe: client.clone(),
                ..Default::default()
            },
            known: vec![],
            search: true,
        })
    };
    entries(&root.join("Metadata")).flat_map(|d| entries(&d.path())).map(|e| e.path()).filter_map(game).collect()
}

/// Both only show up in Windows' list of installed programs.
fn battle_net_and_ea() -> Vec<Found> {
    const CODES: [(&str, &str); 10] = [
        ("prometheus", "Pro"), ("wow", "WoW"), ("fenris", "Fen"), ("diablo3", "D3"), ("s2", "S2"), ("hs_beta", "WTCG"), ("heroes", "Hero"), ("osi", "OSI"), ("w3", "W3"),
        ("rtro", "RTRO"),
    ];
    let libraries = steam_libraries();
    let game = |key: String| {
        let publisher = reg::text(&key, "Publisher")?;
        let (blizzard, ea) = (publisher.contains("Blizzard"), publisher.contains("Electronic Arts"));
        if !blizzard && !ea {
            return None;
        }
        let (name, dir) = (reg::text(&key, "DisplayName")?, folder(reg::text(&key, "InstallLocation"))?);
        if ["Battle.net", "EA app", "Origin"].iter().any(|l| name.starts_with(l)) || libraries.iter().any(|l| under(&dir.to_string_lossy(), l)) {
            return None;
        }
        let mut game = Game { name, dir, ..Default::default() };
        if blizzard {
            let uninstall = reg::text(&key, "UninstallString")?;
            let uid = uninstall.split_once("--uid=")?.1.split([' ', '"']).next()?;
            game.id = format!("bnet:{uid}");
            game.launcher = "Battle.net";
            game.uri = CODES.iter().find(|c| c.0.eq_ignore_ascii_case(uid)).map(|c| format!("battlenet://{}", c.1));
        } else {
            game.id = format!("ea:{}", key.rsplit('\\').next()?);
            game.launcher = "EA app";
        }
        Some(Found { game, known: vec![], search: true })
    };
    [r"HKLM\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall", r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall"]
        .iter()
        .flat_map(|root| reg::subkeys(root).into_iter().filter(|k| !k.starts_with("Steam App")).map(move |k| format!(r"{root}\{k}")))
        .filter_map(game)
        .collect()
}

// ---------- Starting and recognizing games ----------

/// Starts the game the way its launcher expects, as the signed-in user.
pub fn launch(g: &Game) -> Result<()> {
    if let Some(uri) = &g.uri {
        return shell::start_unelevated(uri);
    }
    let exe = g.launch_exe.as_ref().or(g.exe.as_ref()).filter(|e| e.is_file()).with_context(|| format!("{} isn't installed any more", g.name))?;
    shell::start_unelevated_with(exe, g.launch_args.as_deref().unwrap_or_default())
}

/// Folders where a running program counts as a game.
pub fn roots(games: &[Game]) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = steam_libraries().iter().map(|l| l.join(r"steamapps\common")).collect();
    for g in games.iter().filter(|g| !matches!(g.launcher, "Steam" | "Added by you") && g.dir.as_os_str().len() > 3) {
        if !roots.iter().any(|r| same(r, &g.dir)) {
            roots.push(g.dir.clone());
        }
    }
    roots
}

fn under(path: &str, root: &Path) -> bool {
    let root = root.to_string_lossy().to_lowercase();
    path.to_lowercase().strip_prefix(root.trim_end_matches('\\')).is_some_and(|rest| rest.starts_with('\\'))
}

/// Is this program a game, and not a launcher, crash reporter or tool in a game folder?
pub fn is_game(path: &Path, roots: &[PathBuf], custom: &[PathBuf]) -> bool {
    let file = exe_key(path);
    if matches!(file.as_str(), "robloxplayerbeta.exe" | "rob run.exe") || custom.iter().any(|c| same(c, path)) {
        return true;
    }
    let text = path.to_string_lossy().to_lowercase();
    !is_helper(&file) && roots.iter().any(|r| under(&text, r)) && !is_steam_tool(&text)
}

const ANTI_CHEAT_FILES: [(&str, &str); 17] = [
    ("EasyAntiCheat", "Easy Anti-Cheat"), ("EasyAntiCheat_EOS", "Easy Anti-Cheat"), ("start_protected_game.exe", "Easy Anti-Cheat"),
    ("EasyAntiCheat_launcher.exe", "Easy Anti-Cheat"), ("BattlEye", "BattlEye"), ("AntiCheatExpert", "ACE"), ("ACE", "ACE"), ("GameGuard", "nProtect GameGuard"),
    ("XignCode", "XIGNCODE3"), ("EAAntiCheat.Installer.exe", "EA Javelin"), ("EAAntiCheat.GameServiceLauncher.exe", "EA Javelin"),
    ("mhyprot3.sys", "HoYoverse anti-cheat"), ("HoYoKProtect.sys", "HoYoverse anti-cheat"), ("NeacSafe64.sys", "NetEase anti-cheat"), ("pb", "PunkBuster"),
    ("EQU8", "EQU8"), ("Denuvo Anti-Cheat", "Denuvo Anti-Cheat"),
];

const ANTI_CHEAT_EXES: [(&str, &str); 16] = [
    ("valorant-win64-shipping.exe", "Vanguard"), ("league of legends.exe", "Vanguard"), ("cs2.exe", "VAC"), ("fortniteclient-win64-shipping.exe", "Easy Anti-Cheat"),
    ("cod.exe", "Ricochet"), ("cod24-cod.exe", "Ricochet"), ("bf6.exe", "EA Javelin"), ("r5apex.exe", "Easy Anti-Cheat"), ("r5apex_dx12.exe", "Easy Anti-Cheat"),
    ("genshinimpact.exe", "HoYoverse anti-cheat"), ("starrail.exe", "HoYoverse anti-cheat"), ("zenlesszonezero.exe", "HoYoverse anti-cheat"),
    ("marvel-win64-shipping.exe", "NetEase anti-cheat"), ("deltaforceclient-win64-shipping.exe", "ACE"), ("tslgame.exe", "BattlEye"), ("rainbowsix.exe", "BattlEye"),
];

/// The anti-cheat a game ships with, from well-known names and the files in its folder.
pub fn anti_cheat_of(exe: &Path) -> Option<&'static str> {
    let file = exe_key(exe);
    if file.starts_with("robloxplayer") {
        return Some("Hyperion");
    }
    if let Some((_, name)) = ANTI_CHEAT_EXES.iter().find(|(e, _)| *e == file) {
        return Some(name);
    }
    for dir in exe.ancestors().skip(1) {
        let library = dir.file_name().is_none_or(|n| n.eq_ignore_ascii_case("common")) || dir.join("steamapps").is_dir();
        if library {
            break;
        }
        if let Some((_, name)) = ANTI_CHEAT_FILES.iter().find(|(f, _)| dir.join(f).exists()) {
            return Some(name);
        }
    }
    None
}

fn launcher_name<'de, D: serde::Deserializer<'de>>(d: D) -> Result<&'static str, D::Error> {
    let name = String::deserialize(d)?;
    Ok(LAUNCHERS.into_iter().find(|l| *l == name).unwrap_or_default())
}

fn anti_cheat_name<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<&'static str>, D::Error> {
    let name = Option::<String>::deserialize(d)?.unwrap_or_default();
    Ok(ANTI_CHEAT_FILES.iter().chain(&ANTI_CHEAT_EXES).map(|a| a.1).chain(["Hyperion"]).find(|a| *a == name))
}

// ---------- Play time ----------

/// One game in playtime.json. The first three fields are the old version's.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct Played {
    seconds: f64,
    last_played: Option<String>,
    sessions: u32,
    /// Start and counted minutes of the last session, so recording it again only adds what is new.
    started: i64,
    counted: u32,
}

fn played_file() -> PathBuf {
    data_dir().join("playtime.json")
}

fn load_played() -> HashMap<String, Played> {
    let read = |f: PathBuf| serde_json::from_slice(&fs::read(f).ok()?).ok();
    read(played_file()).or_else(|| read(played_file().with_extension("json.bak"))).unwrap_or_default()
}

/// Adds a play session. Calling it again for the same `started` time updates that session instead of adding another.
pub fn record_play(id: &str, started: i64, minutes: u32) {
    let Some(_lock) = backup::Lock::take("VectorPlaytime", Duration::from_secs(5)) else { return };
    let mut all = load_played();
    let p = all.entry(id.to_owned()).or_default();
    if p.started != started {
        *p = Played { started, counted: 0, sessions: p.sessions + 1, ..std::mem::take(p) };
    }
    let more = minutes.saturating_sub(p.counted);
    p.seconds += more as f64 * 60.0;
    p.counted += more;
    p.last_played = Some(to_iso(started + minutes as i64 * 60));
    if let Ok(json) = serde_json::to_vec(&all) {
        let _ = write_atomic(&played_file(), &json);
    }
}

/// "2026-12-13T18:35:29.8651112+01:00" to Unix time.
fn from_iso(s: &str) -> Option<i64> {
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    // Days since 1970, counting years from March so leap days come last.
    let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    let days = y * 365 + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + (153 * m + 2) / 5 + d - 1 - 719_468;
    let zone = s.get(19..)?.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match zone.split_at_checked(1) {
        Some((sign @ ("+" | "-"), hm)) => {
            let (h, m) = hm.split_once(':')?;
            (h.parse::<i64>().ok()? * 3600 + m.parse::<i64>().ok()? * 60) * if sign == "+" { 1 } else { -1 }
        }
        _ => 0,
    };
    Some(days * 86_400 + n(11..13)? * 3600 + n(14..16)? * 60 + n(17..19)? - offset)
}

fn to_iso(unix: i64) -> String {
    let (days, secs) = (unix.div_euclid(86_400) + 719_468, unix.rem_euclid(86_400));
    let era = days.div_euclid(146_097);
    let day = days.rem_euclid(146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let in_year = day - (365 * year + year / 4 - year / 100);
    let m = (5 * in_year + 2) / 153;
    let (d, month) = (in_year - (153 * m + 2) / 5 + 1, if m < 10 { m + 3 } else { m - 9 });
    let y = year + era * 400 + (month <= 2) as i64;
    format!("{y:04}-{month:02}-{d:02}T{:02}:{:02}:{:02}Z", secs / 3600, secs / 60 % 60, secs % 60)
}

// ---------- Switches per game ----------

const GPU_KEY: &str = r"HKCU\Software\Microsoft\DirectX\UserGpuPreferences";
const GPU_PREFERENCE: &str = "GpuPreference";
/// Games someone took off the fast graphics card: the "all games" tweak leaves them alone.
const GPU_OFF: &str = "gpuoff.";

/// Does this game always run on the fast graphics card?
pub fn gpu_high(exe: &Path) -> bool {
    reg::text(GPU_KEY, &exe.to_string_lossy()).is_some_and(|s| reg::kv_get(&s, GPU_PREFERENCE) == Some("2"))
}

pub fn set_gpu_high(exe: &Path, on: bool) -> Result<()> {
    let name = exe.to_string_lossy();
    let opted_out = format!("{GPU_OFF}{}", name.to_lowercase());
    if on {
        backup::remove_extra(&opted_out)?;
        return prefer_fast_gpu(&format!("game-gpu:{}", name.to_lowercase()), exe);
    }
    backup::set_extra(&opted_out, "1")?;
    backup::restore_value(GPU_KEY, &name)?;
    if gpu_high(exe) { reg::kv_write(GPU_KEY, &name, GPU_PREFERENCE, None) } else { Ok(()) }
}

fn prefer_fast_gpu(id: &str, exe: &Path) -> Result<()> {
    let name = exe.to_string_lossy();
    if gpu_high(exe) {
        return Ok(());
    }
    backup::snapshot(id, [(GPU_KEY, name.as_ref())])?;
    reg::kv_write(GPU_KEY, &name, GPU_PREFERENCE, Some("2"))
}

/// The programs the "all games on the fast graphics card" tweak covers.
fn gpu_targets() -> Vec<PathBuf> {
    let data = backup::view();
    let wanted = |e: &&PathBuf| !data.extra.contains_key(&format!("{GPU_OFF}{}", e.to_string_lossy().to_lowercase()));
    // Roblox keeps several versions around and can start any of them.
    installed().iter().flat_map(|g| g.exes.iter().take(if g.id == "roblox" { usize::MAX } else { 2 })).filter(wanted).cloned().collect()
}

pub(crate) fn has_gpu_targets() -> bool {
    !gpu_targets().is_empty()
}

pub(crate) fn all_gpu_high() -> bool {
    let exes = gpu_targets();
    !exes.is_empty() && exes.iter().all(|e| gpu_high(e))
}

pub(crate) fn set_all_gpu_high(id: &str) -> Result<()> {
    gpu_targets().iter().try_for_each(|e| prefer_fast_gpu(id, e))
}

pub(crate) fn revert_all_gpu_high(id: &str) -> Result<()> {
    if backup::restore(id)? {
        return Ok(());
    }
    gpu_targets().iter().filter(|e| gpu_high(e)).try_for_each(|e| reg::kv_write(GPU_KEY, &e.to_string_lossy(), GPU_PREFERENCE, None))
}

pub(crate) fn forget_gpu_choices() -> Result<()> {
    backup::update(|d| {
        d.extra.retain(|k, _| !k.starts_with(GPU_OFF));
        Ok(())
    })
}

fn launch_options(exe_name: &str) -> Result<String> {
    ensure!(!exe_name.is_empty() && !exe_name.contains(['\\', '/']), "Not a program name");
    Ok(format!(r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\{exe_name}\PerfOptions"))
}
const PRIORITY: &str = "CpuPriorityClass";
const HIGH: Value = Value::Dword(3);

/// Does Windows start this game with high CPU priority? Windows sets it itself at launch, so it works with anti-cheat.
pub fn cpu_high(exe_name: &str) -> bool {
    launch_options(exe_name).is_ok_and(|key| reg::get(&key, PRIORITY).is_some_and(|v| v.matches(&HIGH)))
}

pub fn set_cpu_high(exe_name: &str, on: bool) -> Result<()> {
    let key = launch_options(exe_name)?;
    if on == cpu_high(exe_name) {
        return Ok(());
    }
    if on {
        return backup::set_tracked(&format!("game-cpu:{}", exe_name.to_lowercase()), &key, PRIORITY, &HIGH);
    }
    backup::restore_value(&key, PRIORITY)?;
    if cpu_high(exe_name) { reg::delete(&key, PRIORITY) } else { Ok(()) }
}

/// Is this game's traffic marked as urgent, so Wi-Fi and good routers send it first?
pub fn net_priority(exe_name: &str) -> bool {
    net::priority_on(exe_name)
}

pub fn set_net_priority(exe_name: &str, on: bool) -> Result<()> {
    net::set_priority(exe_name, on)
}

#[cfg(test)]
mod tests {
    use super::{super::testing, *};

    #[test]
    fn time_text() {
        assert_eq!(from_iso("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(from_iso("2026-12-13T18:35:29.8651112+01:00"), Some(1_797_183_329));
        assert_eq!(from_iso("2024-02-29T23:59:59-03:30"), Some(1_709_263_799));
        assert_eq!(from_iso("garbage"), None);
        for t in [0, 951_782_400, 1_709_251_199, 1_797_183_329, 4_102_444_800] {
            assert_eq!(from_iso(&to_iso(t)), Some(t), "{}", to_iso(t));
        }
        assert_eq!(to_iso(1_709_164_800), "2024-02-29T00:00:00Z");
    }

    #[test]
    fn play_time_counts_a_session_once() {
        testing::data_dir();
        fs::write(played_file(), r#"{"steam:1":{"Seconds":120,"LastPlayed":"2026-12-08T23:21:52.7503241+01:00","Sessions":1}}"#).unwrap();
        record_play("steam:1", 1_797_183_329, 5);
        record_play("steam:1", 1_797_183_329, 8);
        record_play("new", 1_797_183_329, 0);
        let p = load_played();
        assert_eq!((p["steam:1"].seconds, p["steam:1"].sessions), (600.0, 2));
        assert_eq!(p["steam:1"].last_played.as_deref().and_then(from_iso), Some(1_797_183_329 + 480));
        assert_eq!(p["new"].sessions, 1);
    }

    #[test]
    fn finds_the_real_game_program() {
        let dir = testing::data_dir().join("find-exes");
        let files = [
            ("Half Sword.exe", 10), (r"Half\Binaries\Win64\Half-Win64-Shipping.exe", 900), (r"_CommonRedist\vc\vc.exe", 9999), ("UnityCrashHandler64.exe", 5000),
            ("Tool.exe", 5000), (r"a\b\c\d\deep.exe", 1), (r"a\b\c\d\e\too-deep.exe", 1),
        ];
        for (f, size) in files {
            fs::create_dir_all(dir.join(f).parent().unwrap()).unwrap();
            fs::write(dir.join(f), vec![0; size]).unwrap();
        }
        let names: Vec<_> = find_exes(&dir, "Half Sword").iter().map(|p| exe_key(p)).collect();
        assert_eq!(names, ["half sword.exe", "half-win64-shipping.exe", "tool.exe", "deep.exe"]);
    }

    #[test]
    fn recognizes_games() {
        let roots = [PathBuf::from(r"C:\Program Files\Epic Games\rocketleague")];
        let is = |p: &str| is_game(Path::new(p), &roots, &[PathBuf::from(r"D:\Mine\Game Launcher.exe")]);
        assert!(is(r"c:\program files\epic games\RocketLeague\Binaries\Win64\RocketLeague.exe"));
        assert!(!is(r"C:\Program Files\Epic Games\rocketleague2\x.exe"));
        assert!(!is(r"C:\Program Files\Epic Games\rocketleague\CrashReporter.exe"));
        assert!(is(r"d:\mine\game launcher.exe"));
        assert!(is(r"C:\x\version-1\RobloxPlayerBeta.exe"));
        assert!(!is(r"C:\Windows\explorer.exe"));
    }

    #[test]
    fn anti_cheat_from_files() {
        let dir = testing::data_dir().join(r"ac\common\Game\bin");
        fs::create_dir_all(dir.parent().unwrap().join("EasyAntiCheat")).unwrap();
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(anti_cheat_of(&dir.join("x.exe")), Some("Easy Anti-Cheat"));
        assert_eq!(anti_cheat_of(Path::new(r"C:\a\CS2.exe")), Some("VAC"));
        assert_eq!(anti_cheat_of(Path::new(r"C:\Windows\notepad.exe")), None);
    }

    #[test]
    fn store_config() {
        let xml = r#"<Applications><Application Id="Game" Executable="a.exe"/></Applications><ShellVisuals X="1" DefaultDisplayName="Tom &amp; Co"/>
            <Executable Name="bin\a.exe" Id="Game"/><Executable Name="b.exe"/>"#;
        let get = |t, n| attributes(xml, t, n).collect::<Vec<_>>();
        assert_eq!(get("Application", "Id"), ["Game"]);
        assert_eq!(get("ShellVisuals", "DefaultDisplayName"), ["Tom & Co"]);
        assert_eq!(get("Executable", "Name"), [r"bin\a.exe", "b.exe"]);
        assert_eq!(escape("a b/ö"), "a%20b%2F%C3%B6");
    }

    #[test]
    fn game_survives_json() {
        let g = Game { id: "steam:1".into(), launcher: "Steam", anti_cheat: Some("VAC"), minutes: Some(3), ..Default::default() };
        let json = serde_json::to_string(&g).unwrap();
        assert_eq!(serde_json::from_str::<Game>(&json).unwrap(), g);
    }
}
