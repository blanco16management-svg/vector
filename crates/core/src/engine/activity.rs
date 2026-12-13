//! What Vector did, newest last, one JSON object per line.
use crate::settings::{data_dir, write_atomic};
use serde::{Deserialize, Serialize};
use std::io::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind { Calm, Memory, Game, Tweak, Clean, Update, Problem }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry { pub t: i64, pub kind: Kind, pub title: String, #[serde(default)] pub detail: String }

const KEEP: usize = 400;
fn file() -> std::path::PathBuf { data_dir().join("activity.jsonl") }

pub fn log(kind: Kind, title: impl Into<String>, detail: impl Into<String>) {
    let e = Entry { t: super::now(), kind, title: title.into(), detail: detail.into() };
    let Ok(mut line) = serde_json::to_vec(&e) else { return };
    line.push(b'\n');
    let path = file();
    let _ = std::fs::create_dir_all(data_dir());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = f.write_all(&line);
        if f.metadata().is_ok_and(|m| m.len() > 128 * 1024) { drop(f); trim(); }
    }
}

fn trim() {
    let all = read(KEEP);
    let out: Vec<u8> = all.iter().rev().filter_map(|e| serde_json::to_vec(e).ok()).flat_map(|mut l| { l.push(b'\n'); l }).collect();
    let _ = write_atomic(&file(), &out);
}

/// Newest first.
pub fn read(max: usize) -> Vec<Entry> {
    let text = std::fs::read_to_string(file()).unwrap_or_default();
    text.lines().rev().filter_map(|l| serde_json::from_str(l).ok()).take(max).collect()
}

pub fn modified() -> Option<std::time::SystemTime> { std::fs::metadata(file()).and_then(|m| m.modified()).ok() }
pub fn clear() { let _ = std::fs::remove_file(file()); }
