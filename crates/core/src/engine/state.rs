//! What the engine tells the window, through a small file. The window never has to talk to the engine to show it.
use crate::settings::{data_dir, write_atomic};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Heavy { pub exe: String, pub name: String, pub cpu: f32, pub memory: u64 }

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Playing {
    pub name: String,
    pub exe: String,
    pub since: i64,
    pub notes: Vec<String>,
    pub cap: u32,
    pub fps: Option<f32>,
    pub low: Option<f32>,
    pub tune: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineState {
    pub pid: u32,
    pub since: i64,
    pub beat: i64,
    pub calmed: Vec<String>,
    pub calm_total: u32,
    pub freed_total: u64,
    pub heavy: Vec<Heavy>,
    pub playing: Option<Playing>,
    /// Paused from the tray until then. 0 = not paused.
    pub paused_until: i64,
}

fn file() -> std::path::PathBuf { data_dir().join("engine.json") }

impl EngineState {
    pub fn save(&self) { if let Ok(b) = serde_json::to_vec(self) { let _ = write_atomic(&file(), &b); } }
    /// None when the engine isn't running, or stopped without cleaning up.
    pub fn load() -> Option<Self> {
        let s: Self = serde_json::from_slice(&std::fs::read(file()).ok()?).ok()?;
        (super::now() - s.beat < 45).then_some(s)
    }
    pub fn clear() { let _ = std::fs::remove_file(file()); }
}
