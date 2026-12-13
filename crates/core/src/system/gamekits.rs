//! Recommended graphics settings for a few games, written to the game's own settings file with a copy kept for undo.
//! Never touches a game's memory, install folder or launch options, so it is safe with anti-cheat.
use super::{
    backup::{self, Data},
    display,
    games::{self, Game},
    shell,
};
use crate::settings::data_dir;
use anyhow::{Context, Result, bail, ensure};
use indexmap::IndexMap;
use serde_json::{Map, Value as Json, json};
use std::{
    fs,
    ops::Range,
    path::{Path, PathBuf},
};
use windows::Win32::Security::Cryptography::{BCRYPT_SHA1_ALG_HANDLE, BCryptHash};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kit {
    RobRun,
    Cs2,
    Roblox,
}

#[derive(Clone, Debug)]
pub struct Preset {
    pub title: &'static str,
    pub desc: &'static str,
    /// What it changes, one line each.
    pub lines: &'static [&'static str],
    kit: Kit,
    /// Roblox keeps some settings next to the program.
    exe: Option<PathBuf>,
}

pub fn preset_for(g: &Game) -> Option<Preset> {
    let kit = match g.id.as_str() {
        "steam:4262460" => Kit::RobRun,
        "steam:730" => Kit::Cs2,
        "roblox" => Kit::Roblox,
        _ => return None,
    };
    Some(preset(kit, g.exe.clone()))
}

/// The presets that have something to undo.
pub(crate) fn applied(data: &Data) -> Vec<Preset> {
    [Kit::RobRun, Kit::Cs2, Kit::Roblox].into_iter().filter(|k| data.extra.contains_key(k.record())).map(|k| preset(k, None)).collect()
}

fn preset(kit: Kit, exe: Option<PathBuf>) -> Preset {
    let (title, desc, lines): (_, _, &[_]) = match kit {
        Kit::RobRun => (
            "Recommended graphics for ROB RUN",
            "Keeps the game sharp and turns down what costs the most: shadows, grass, reflections and blur. Your own settings are saved first.",
            &["Smooth edges, full textures and lighting on", "No motion blur or background blur", "Low shadows and grass, no reflections", "No glare when you leave a tunnel"],
        ),
        Kit::Cs2 => (
            "Recommended video settings for CS2",
            "Low delay and a clean picture, using the same file as the game's own video menu. Your own settings are saved first.",
            &["V-Sync off and NVIDIA Reflex on", "4x edge smoothing without upscaling", "Simple particles, shaders and shading"],
        ),
        Kit::Roblox => (
            "Recommended graphics for Roblox",
            "A steady graphics level, a frame limit that fits your screen, and no grass. Your own settings are saved first.",
            &["Graphics quality 4 of 10", "Frame limit matched to your screen", "No grass"],
        ),
    };
    Preset { title, desc, lines, kit, exe }
}

impl Preset {
    /// Has the game created its settings file yet?
    pub fn ready(&self) -> bool {
        !self.kit.files().is_empty()
    }

    pub fn is_on(&self) -> bool {
        let files = self.kit.files();
        let fits = |f: &PathBuf| {
            read(f).is_ok_and(|text| match self.kit {
                Kit::RobRun => rob_run_fits(&text),
                Kit::Cs2 => CS2.iter().all(|(k, v)| quoted_value(&text, k).is_none_or(|r| text[r] == **v)),
                Kit::Roblox => xml_number(&text, "SavedQualityLevel").is_none_or(|r| text[r] == *ROBLOX_QUALITY),
            })
        };
        let flags = || self.flag_files().iter().all(|f| read(f).ok().and_then(|t| object(&t)).is_some_and(|o| ROBLOX_FLAGS.iter().all(|k| o.get(*k).is_some_and(is_zero))));
        !files.is_empty() && files.iter().all(fits) && flags()
    }

    pub fn apply(&self) -> Result<()> {
        self.kit.ensure_closed()?;
        let files = self.kit.files();
        ensure!(!files.is_empty(), "Start {} once so it creates its settings file", self.kit.name());
        let mut writes: Vec<(PathBuf, String)> = vec![];
        for f in files {
            let mut text = read(&f)?;
            match self.kit {
                Kit::RobRun => text = rob_run_change(&text).with_context(|| unreadable(&f))?,
                Kit::Cs2 => CS2.iter().for_each(|(k, v)| replace(&mut text, |t| quoted_value(t, k), v)),
                Kit::Roblox => {
                    let limit = match display::refresh_rate(None) {
                        240.. => "240",
                        144.. => "144",
                        120.. => "120",
                        _ => "60",
                    };
                    for (key, value) in [("SavedQualityLevel", ROBLOX_QUALITY), ("GraphicsQualityLevel", ROBLOX_QUALITY), ("FramerateCap", limit)] {
                        replace(&mut text, |t| xml_number(t, key), value);
                    }
                }
            }
            writes.push((f, text));
        }
        for f in self.flag_files() {
            let mut flags = if f.exists() { object(&read(&f)?).with_context(|| unreadable(&f))? } else { Map::new() };
            ROBLOX_FLAGS.iter().for_each(|k| drop(flags.insert((*k).into(), json!(0))));
            writes.push((f, serde_json::to_string_pretty(&flags)?));
        }
        self.kit.remember(writes.iter().map(|w| w.0.as_path()))?;
        writes.iter().try_for_each(|(f, text)| write(f, text.as_bytes()))
    }

    pub fn revert(&self) -> Result<()> {
        self.kit.ensure_closed()?;
        let record = self.kit.record();
        let Some(saved) = backup::extra(record) else { return Ok(()) };
        // Roblox's record lists its files, because some didn't exist before and the rest move with every update.
        let files: IndexMap<PathBuf, String> = match self.kit {
            Kit::Roblox => serde_json::from_str(&saved).context("The record of Roblox's old settings is damaged")?,
            _ => self.kit.files().into_iter().map(|f| (f, "backup".into())).collect(),
        };
        for (f, how) in files {
            let copy = self.kit.copy_of(&f);
            if how == "absent" {
                if f.exists() {
                    fs::remove_file(&f).with_context(|| format!("Can't remove {}", f.display()))?;
                }
            } else if copy.exists() {
                if f.parent().is_some_and(Path::is_dir) {
                    write(&f, &fs::read(&copy)?)?;
                }
                fs::remove_file(&copy)?;
            }
        }
        backup::remove_extra(record)
    }

    /// Where Roblox reads its extra settings: next to the player, and in the folders of its alternative launchers.
    fn flag_files(&self) -> Vec<PathBuf> {
        if self.kit != Kit::Roblox {
            return vec![];
        }
        let launchers = ["Bloxstrap", "Fishstrap"].map(|l| local().join(l).join("Modifications")).into_iter().filter(|d| d.is_dir());
        let player = self.exe.as_ref().and_then(|e| e.parent()).filter(|d| d.is_dir()).map(Path::to_path_buf);
        player.into_iter().chain(launchers).map(|d| d.join(r"ClientSettings\ClientAppSettings.json")).collect()
    }
}

impl Kit {
    fn name(self) -> &'static str {
        match self {
            Kit::RobRun => "ROB RUN",
            Kit::Cs2 => "Counter-Strike 2",
            Kit::Roblox => "Roblox",
        }
    }

    /// Extra in the undo data that says this preset was applied.
    fn record(self) -> &'static str {
        match self {
            Kit::RobRun => "robrun.preset",
            Kit::Cs2 => "cs2.preset",
            Kit::Roblox => "roblox.preset",
        }
    }

    fn ensure_closed(self) -> Result<()> {
        let exe = match self {
            Kit::RobRun => "ROB RUN.exe",
            Kit::Cs2 => "cs2.exe",
            Kit::Roblox => "RobloxPlayerBeta.exe",
        };
        ensure!(!shell::is_running(exe), "Close {} first. It saves its settings when it closes and would overwrite these", self.name());
        Ok(())
    }

    /// The settings files that exist, one per account.
    fn files(self) -> Vec<PathBuf> {
        let list = |dir: PathBuf, start: &str, end: &str| -> Vec<PathBuf> {
            let fits = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().to_lowercase()).is_some_and(|n| n.starts_with(start) && n.ends_with(end) && !n.contains("studio"));
            fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(fits).collect()
        };
        match self {
            Kit::RobRun => list(home().join(r"AppData\LocalLow\Kefir\ROB RUN\settings"), "settings_", ".dat"),
            Kit::Roblox => list(local().join("Roblox"), "globalbasicsettings_", ".xml"),
            Kit::Cs2 => {
                let accounts = games::steam_dir().and_then(|s| fs::read_dir(s.join("userdata")).ok());
                accounts.into_iter().flatten().flatten().map(|a| a.path().join(r"730\local\cfg\cs2_video.txt")).filter(|f| f.is_file()).collect()
            }
        }
    }

    /// Where the original of a settings file is kept. Same names as the old version.
    fn copy_of(self, file: &Path) -> PathBuf {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        data_dir().join(match self {
            Kit::RobRun => format!("robrun-{name}.bak"),
            Kit::Cs2 => format!("cs2-{}-{name}.bak", short_hash(file)),
            Kit::Roblox => format!("roblox-{}-{name}.bak", short_hash(file)),
        })
    }

    /// Keeps the originals, before anything is written. Copies from an earlier time are the real originals, so they stay.
    fn remember<'a>(self, files: impl Iterator<Item = &'a Path>) -> Result<()> {
        fs::create_dir_all(data_dir())?;
        let old = backup::extra(self.record());
        let mut record: IndexMap<PathBuf, String> = old.and_then(|o| serde_json::from_str(&o).ok()).unwrap_or_default();
        for f in files {
            let copy = self.copy_of(f);
            let exists = f.exists();
            if exists && !copy.exists() && record.get(f).is_none_or(|how| how != "absent") {
                fs::copy(f, &copy).with_context(|| format!("Can't save a copy of {}", f.display()))?;
            }
            record.entry(f.into()).or_insert_with(|| if exists { "backup" } else { "absent" }.into());
        }
        backup::set_extra(self.record(), &if self == Kit::Roblox { serde_json::to_string(&record)? } else { "1".into() })
    }
}

fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default()
}
fn local() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| home().join(r"AppData\Local"))
}

/// First 10 characters of the SHA-1 of the lower-case path, as the old version named its copies.
fn short_hash(path: &Path) -> String {
    let mut hash = [0u8; 20];
    let _ = unsafe { BCryptHash(BCRYPT_SHA1_ALG_HANDLE, None, path.to_string_lossy().to_lowercase().as_bytes(), &mut hash) };
    hash[..5].iter().map(|b| format!("{b:02X}")).collect()
}

fn unreadable(f: &Path) -> String {
    format!("Can't read {}", f.display())
}

fn read(f: &Path) -> Result<String> {
    String::from_utf8(fs::read(f).with_context(|| unreadable(f))?).with_context(|| unreadable(f))
}

/// Through a temporary file, so a crash never leaves half a settings file.
fn write(f: &Path, bytes: &[u8]) -> Result<()> {
    let temp = f.with_extension("vector-tmp");
    if let Some(dir) = f.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(&temp, bytes).and_then(|_| fs::rename(&temp, f)).with_context(|| format!("Can't write {}", f.display()))
}

fn object(text: &str) -> Option<Map<String, Json>> {
    match serde_json::from_str(text.trim_start_matches('\u{feff}')) {
        Ok(Json::Object(o)) => Some(o),
        _ => None,
    }
}

fn is_zero(v: &Json) -> bool {
    v.as_f64() == Some(0.0) || v.as_str() == Some("0")
}

fn replace(text: &mut String, find: impl Fn(&str) -> Option<Range<usize>>, value: &str) {
    if let Some(r) = find(text) {
        text.replace_range(r, value);
    }
}

// ---------- ROB RUN: one JSON object ----------

fn rob_run() -> [(&'static str, Json); 14] {
    [
        ("anti_aliasing_mode_id_setting", json!("smaa")),
        ("post_processing_setting", json!(true)),
        ("hdr_setting", json!(true)),
        ("global_texture_mipmap_limit", json!(0)),
        ("lod_cross_fade_setting", json!(true)),
        ("lod_bias_setting", json!(1)),
        ("depth_of_field", json!(false)),
        ("motion_blur_setting", json!(false)),
        ("auto_exposure_setting", json!(false)),
        ("screen_space_reflections_setting", json!(false)),
        ("settings_grass", json!("low")),
        ("grass_vibile_distance_factor_setting", json!("low")),
        ("settings_water", json!("medium")),
        ("cast_shadow_setting", json!("low")),
    ]
}

fn rob_run_fits(text: &str) -> bool {
    let same = |a: &Json, b: &Json| a == b || (a.is_number() && a.as_f64() == b.as_f64()); // 1 is 1.0
    // The game leaves settings out of the file while they are off or zero.
    let off = |v: &Json| is_zero(v) || *v == json!(false);
    object(text).is_some_and(|o| rob_run().iter().all(|(k, v)| o.get(*k).map_or_else(|| off(v), |now| same(now, v))))
}

fn rob_run_change(text: &str) -> Result<String> {
    let Some(mut o) = object(text) else { bail!("Not a settings file") };
    for (k, v) in rob_run() {
        o.insert(k.into(), v);
    }
    Ok(serde_json::to_string(&o)?)
}

// ---------- Counter-Strike 2: "key" "value" lines, only the ones that are already there ----------

/// Shadows and textures are left alone: shadows help you see other players.
const CS2: [(&str, &str); 8] = [
    ("setting.mat_vsync", "0"),
    ("setting.r_low_latency", "1"),
    ("setting.videocfg_fsr_detail", "0"),
    ("setting.msaa_samples", "4"),
    ("setting.videocfg_ao_detail", "0"),
    ("setting.videocfg_particle_detail", "0"),
    ("setting.shaderquality", "0"),
    ("setting.videocfg_hdr_detail", "3"),
];

/// Where the value after `"key"` is.
fn quoted_value(text: &str, key: &str) -> Option<Range<usize>> {
    let key = format!("\"{key}\"").to_ascii_lowercase();
    let after = text.to_ascii_lowercase().find(&key)? + key.len();
    let start = after + text[after..].len() - text[after..].trim_start().len();
    let inside = text[start..].strip_prefix('"').filter(|_| start > after)?;
    Some(start + 1..start + 1 + inside.find(['"', '\n'])?)
}

// ---------- Roblox: numbers in an XML file, and a JSON file with the few flags Roblox allows ----------

const ROBLOX_QUALITY: &str = "4";
const ROBLOX_FLAGS: [&str; 3] = ["FIntFRMMinGrassDistance", "FIntFRMMaxGrassDistance", "FIntRenderGrassDetailStrands"];

/// Where the number in `<int name="key">number</int>` is.
fn xml_number(text: &str, key: &str) -> Option<Range<usize>> {
    ["int", "token"].iter().find_map(|tag| {
        let open = format!("<{tag} name=\"{key}\">");
        let start = text.find(&open)? + open.len();
        let end = start + text[start..].find("</")?;
        text[start..end].parse::<i64>().is_ok().then_some(start..end)
    })
}

#[cfg(test)]
mod tests {
    use super::{super::testing, *};

    #[test]
    fn cs2_changes_only_existing_lines() {
        let old = "\"video.cfg\"\r\n{\r\n\t\"setting.mat_vsync\"\t\t\"1\"\r\n\t\"Setting.MSAA_samples\" \"8\"\r\n\t\"setting.defaultres\"\t\"1920\"\r\n}\r\n";
        let mut text = old.to_owned();
        CS2.iter().for_each(|(k, v)| replace(&mut text, |t| quoted_value(t, k), v));
        assert_eq!(text, old.replace("\"1\"", "\"0\"").replace("\"8\"", "\"4\""));
    }

    #[test]
    fn roblox_xml() {
        let mut text = "<int name=\"FramerateCap\">-1</int><token name=\"SavedQualityLevel\">10</token><int name=\"X\">a</int>".to_owned();
        replace(&mut text, |t| xml_number(t, "FramerateCap"), "144");
        replace(&mut text, |t| xml_number(t, "SavedQualityLevel"), "4");
        assert_eq!(text, "<int name=\"FramerateCap\">144</int><token name=\"SavedQualityLevel\">4</token><int name=\"X\">a</int>");
        assert!(xml_number(&text, "X").is_none());
    }

    #[test]
    fn rob_run_keeps_everything_else() {
        let old = r#"{"sound_volume":0.600000024,"lod_bias_setting":2,"å":{"b":[1.0]},"cast_shadow_setting":"high"}"#;
        assert!(!rob_run_fits(old));
        let new = rob_run_change(old).unwrap();
        assert!(new.starts_with(r#"{"sound_volume":0.600000024,"lod_bias_setting":1,"å":{"b":[1.0]},"cast_shadow_setting":"low""#), "{new}");
        assert!(rob_run_fits(&new) && rob_run_fits(&new.replace("\"lod_bias_setting\":1", "\"lod_bias_setting\":1.0")));
        assert!(rob_run_fits(&new.replace("\"motion_blur_setting\":false,", "")) && !rob_run_fits(&new.replace("\"hdr_setting\":true,", "")));
        assert!(rob_run_change("[]").is_err());
    }

    /// Against the old version's naming: SHA1("c:\x") in .NET.
    #[test]
    fn copies_have_the_old_names() {
        testing::data_dir();
        assert_eq!(short_hash(Path::new(r"C:\X")).len(), 10);
        assert_eq!(short_hash(Path::new("ABC")), "A9993E3647"); // the well-known SHA-1 of "abc"
        assert_eq!(Kit::RobRun.copy_of(Path::new(r"C:\a\settings_1.dat")), data_dir().join("robrun-settings_1.dat.bak"));
    }

    #[test]
    fn originals_come_back() {
        let dir = testing::data_dir().join("kit");
        fs::create_dir_all(&dir).unwrap();
        let (old, new) = (dir.join("old.xml"), dir.join(r"sub\new.json"));
        fs::write(&old, "original").unwrap();
        for round in ["1", "2"] {
            Kit::Roblox.remember([old.as_path(), new.as_path()].into_iter()).unwrap();
            write(&old, round.as_bytes()).unwrap();
            write(&new, round.as_bytes()).unwrap();
        }
        assert_eq!(applied(&backup::view()).len(), 1);
        if shell::is_running("RobloxPlayerBeta.exe") {
            return;
        }
        preset(Kit::Roblox, None).revert().unwrap();
        assert_eq!(fs::read_to_string(&old).unwrap(), "original");
        assert!(!new.exists() && !Kit::Roblox.copy_of(&old).exists() && applied(&backup::view()).is_empty());
    }
}
