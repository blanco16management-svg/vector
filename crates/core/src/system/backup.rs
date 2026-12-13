//! Remembers the original value of everything Vector changes, so undo puts the PC back exactly.
//! `backup.json` has the same format as the C# version, so changes made by the old app can still be undone.
use super::reg::{self, Value};
use crate::settings::{data_dir, write_atomic};
use anyhow::{bail, Context, Result};
use base64::{prelude::BASE64_STANDARD, Engine};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::{
    io::ErrorKind::NotFound,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use windows::{
    core::HSTRING,
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0},
        System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
    },
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Snapshot {
    pub path: String,
    pub name: String,
    pub existed: bool,
    /// .NET's RegistryValueKind.
    pub kind: i32,
    pub data: Option<String>,
}

/// Both maps keep their order: the oldest record of a value holds the real original.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Data {
    pub registry: IndexMap<String, Vec<Snapshot>>,
    pub extra: IndexMap<String, String>,
    pub restore_point_created: bool,
}

impl Data {
    pub fn has_registry(&self, id: &str) -> bool {
        self.registry.get(id).is_some_and(|l| !l.is_empty())
    }
    pub fn extras<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = (&'a str, &'a str)> {
        self.extra.iter().filter(move |(k, _)| k.starts_with(prefix)).map(|(k, v)| (k.as_str(), v.as_str()))
    }
    pub fn set_once(&mut self, key: &str, value: &str) {
        self.extra.entry(key.into()).or_insert_with(|| value.into());
    }
}

/// A named mutex: the UI and the background engine are separate processes that share the same files.
pub struct Lock(HANDLE);

impl Lock {
    /// None when someone else still holds it after `wait`.
    pub fn take(name: &str, wait: Duration) -> Option<Lock> {
        // Refused (made by a process with more rights): that process is then the only one able to change anything anyway.
        let Ok(h) = (unsafe { CreateMutexW(None, false, &HSTRING::from(format!("Global\\{name}"))) }) else { return Some(Lock(HANDLE::default())) };
        let r = unsafe { WaitForSingleObject(h, wait.as_millis() as u32) };
        if r == WAIT_OBJECT_0 || r == WAIT_ABANDONED {
            return Some(Lock(h));
        }
        let _ = unsafe { CloseHandle(h) };
        None
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = ReleaseMutex(self.0);
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn file() -> PathBuf {
    data_dir().join("backup.json")
}

fn with_suffix(file: &Path, suffix: &str) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// Reads the backup, or its .bak when the file is missing or damaged. With `before_write` a damaged file is copied aside
/// first, and the change is refused if that isn't possible: undo data is never overwritten unread.
fn load(file: &Path, before_write: bool) -> Result<Data> {
    for f in [file.to_path_buf(), with_suffix(file, ".bak")] {
        let bytes = match std::fs::read(&f) {
            Ok(b) => b,
            Err(e) if e.kind() == NotFound => continue,
            Err(e) => return Err(e).context("Can't read Vector's undo data"),
        };
        match serde_json::from_slice(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)) {
            Ok(data) => return Ok(data),
            Err(_) if before_write => {
                let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
                std::fs::copy(&f, with_suffix(&f, &format!(".corrupt-{now}"))).context("Vector's undo data is damaged and can't be copied")?;
            }
            Err(_) => {}
        }
    }
    Ok(Data::default())
}

/// The current state, read fresh from disk.
pub fn view() -> Data {
    load(&file(), false).unwrap_or_default()
}

/// Reads, changes and saves in one step, safe against the other Vector process. Nothing is saved when `change` fails.
pub fn update<T>(change: impl FnOnce(&mut Data) -> Result<T>) -> Result<T> {
    update_file(&file(), change)
}

fn update_file<T>(file: &Path, change: impl FnOnce(&mut Data) -> Result<T>) -> Result<T> {
    let _lock = Lock::take("VectorBackup", Duration::from_secs(20)).context("Vector is busy with another change")?;
    let old = load(file, true)?;
    let mut data = old.clone();
    let result = change(&mut data)?;
    if data != old {
        let json = serde_json::to_vec_pretty(&data)?;
        // Antivirus and indexers can hold the file open for a moment.
        let mut tries = 0;
        while let Err(e) = write_atomic(file, &json) {
            tries += 1;
            if tries == 5 {
                return Err(e).context("Can't save Vector's undo data");
            }
            std::thread::sleep(Duration::from_millis(60));
        }
    }
    Ok(result)
}

/// Records the current values under `id`. Only the first original of each value is kept.
pub fn snapshot<'a>(id: &str, values: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<()> {
    update(|d| {
        let list = d.registry.entry(id.into()).or_default();
        for (path, name) in values {
            if list.iter().any(|s| s.path.eq_ignore_ascii_case(path) && s.name.eq_ignore_ascii_case(name)) {
                continue;
            }
            let mut snap = Snapshot { path: path.into(), name: name.into(), ..Default::default() };
            if let Some(v) = reg::read(path, name)? {
                let (kind, data) = to_text(&v);
                snap = Snapshot { existed: true, kind, data: Some(data), ..snap };
            }
            list.push(snap);
        }
        Ok(())
    })
}

/// Records the original, then writes the new value.
pub fn set_tracked(id: &str, path: &str, name: &str, value: &Value) -> Result<()> {
    snapshot(id, [(path, name)])?;
    reg::set(path, name, value)
}

/// Puts back every value recorded for `id`. False when nothing was recorded.
/// Values that can't be put back stay recorded, so a later undo can try again.
pub fn restore(id: &str) -> Result<bool> {
    let problem = update(|d| {
        let Some(list) = d.registry.get_mut(id) else { return Ok(None) };
        let mut problem = String::new();
        list.retain(|s| match put_back(s) {
            Ok(()) => false,
            Err(e) => {
                problem = format!("{e:#}");
                true
            }
        });
        if list.is_empty() {
            d.registry.shift_remove(id);
        }
        Ok(Some(problem))
    })?;
    match problem {
        None => Ok(false),
        Some(p) if p.is_empty() => Ok(true),
        Some(p) => bail!(p),
    }
}

/// Puts back one value, whichever change recorded it first, and forgets it. False when it was never recorded.
pub fn restore_value(path: &str, name: &str) -> Result<bool> {
    let same = |s: &Snapshot| s.path.eq_ignore_ascii_case(path) && s.name.eq_ignore_ascii_case(name);
    update(|d| {
        let Some(original) = d.registry.values().flatten().find(|s| same(s)) else { return Ok(false) };
        put_back(original)?;
        d.registry.retain(|_, list| {
            list.retain(|s| !same(s));
            !list.is_empty()
        });
        Ok(true)
    })
}

fn put_back(s: &Snapshot) -> Result<()> {
    match &s.data {
        Some(data) if s.existed => reg::set(&s.path, &s.name, &from_text(s.kind, data)?),
        _ => reg::delete(&s.path, &s.name),
    }
}

pub fn extra(key: &str) -> Option<String> {
    view().extra.get(key).cloned()
}
pub fn set_extra(key: &str, value: &str) -> Result<()> {
    update(|d| {
        d.extra.insert(key.into(), value.into());
        Ok(())
    })
}
pub fn set_extra_once(key: &str, value: &str) -> Result<()> {
    update(|d| {
        d.set_once(key, value);
        Ok(())
    })
}
pub fn remove_extra(key: &str) -> Result<()> {
    update(|d| {
        d.extra.shift_remove(key);
        Ok(())
    })
}

/// .NET wrote numbers as signed, binary as base64 and lists joined with NUL.
fn to_text(v: &Value) -> (i32, String) {
    match v {
        Value::Str(s) => (1, s.clone()),
        Value::Expand(s) => (2, s.clone()),
        Value::Binary(b) => (3, BASE64_STANDARD.encode(b)),
        Value::Dword(n) => (4, (*n as i32).to_string()),
        Value::Multi(list) => (7, list.join("\0")),
        Value::Qword(n) => (11, (*n as i64).to_string()),
    }
}

fn from_text(kind: i32, s: &str) -> Result<Value> {
    Ok(match kind {
        1 => Value::Str(s.into()),
        2 => Value::Expand(s.into()),
        3 => Value::Binary(BASE64_STANDARD.decode(s)?),
        4 => Value::Dword(s.parse::<i64>()? as u32),
        7 => Value::Multi(s.split('\0').filter(|x| !x.is_empty()).map(str::to_owned).collect()),
        11 => Value::Qword(s.parse::<i128>()? as u64),
        _ => bail!("Unknown registry type {kind} in the undo data"),
    })
}

#[cfg(test)]
mod tests {
    use super::{super::reg::tests::TestKey, super::testing, *};

    /// What the C# version wrote, including its \u escapes.
    const OLD: &str = r#"{
  "Registry": {
    "ntfs-lastaccess": [
      { "Path": "HKLM\\SYSTEM\\X", "Name": "NtfsDisableLastAccessUpdate", "Existed": true, "Kind": 4, "Data": "-2147483646" }
    ],
    "gamma-range": [ { "Path": "HKLM\\SOFTWARE\\Y", "Name": "Gdi", "Existed": false, "Kind": 0, "Data": null } ]
  },
  "Extra": { "dns.{EB}": "", "dnsname.{EB}": "Tr\u00E5dl\u00F6st \u0027n\u00E4t\u0027", "wifi.adapter": "Wi-Fi" },
  "RestorePointCreated": true
}"#;

    #[test]
    fn reads_and_keeps_the_old_format() {
        let d: Data = serde_json::from_str(OLD).unwrap();
        assert!(d.restore_point_created);
        assert_eq!(d.extra["dnsname.{EB}"], "Trådlöst 'nät'");
        assert_eq!(d.extras("dns.").collect::<Vec<_>>(), [("dns.{EB}", "")]);
        let s = &d.registry["ntfs-lastaccess"][0];
        assert_eq!(from_text(s.kind, s.data.as_ref().unwrap()).unwrap(), Value::Dword(0x8000_0002));
        assert_eq!(serde_json::to_value(&d).unwrap(), serde_json::from_str::<serde_json::Value>(OLD).unwrap());
        assert_eq!(d.registry.keys().collect::<Vec<_>>(), ["ntfs-lastaccess", "gamma-range"]);
    }

    /// Read-only check against the real file on a PC that has one.
    #[test]
    fn real_file_survives_a_round_trip() {
        let Ok(raw) = std::fs::read(r"C:\ProgramData\Vector\backup.json") else { return };
        let d: Data = serde_json::from_slice(&raw).unwrap();
        assert_eq!(serde_json::to_value(&d).unwrap(), serde_json::from_slice::<serde_json::Value>(&raw).unwrap());
        for s in d.registry.values().flatten().filter(|s| s.existed) {
            let (kind, data) = to_text(&from_text(s.kind, s.data.as_ref().unwrap()).unwrap());
            assert_eq!((kind, Some(data)), (s.kind, s.data.clone()));
        }
    }

    #[test]
    fn snapshot_keeps_the_first_original_and_restores_it() {
        testing::data_dir();
        let key = TestKey::new("backup");
        reg::set(&key.0, "old", &Value::Dword(u32::MAX)).unwrap();
        for v in [1, 2] {
            set_tracked("t-restore", &key.0, "old", &Value::Dword(v)).unwrap();
            set_tracked("t-restore", &key.0, "new", &Value::Str("x".into())).unwrap();
        }
        assert_eq!(view().registry["t-restore"].len(), 2);
        assert!(restore("t-restore").unwrap());
        assert_eq!(reg::get(&key.0, "old"), Some(Value::Dword(u32::MAX)));
        assert_eq!(reg::get(&key.0, "new"), None);
        assert!(!view().has_registry("t-restore"));
        assert!(!restore("t-restore").unwrap());
    }

    #[test]
    fn one_value_goes_back_to_the_oldest_original() {
        testing::data_dir();
        let key = TestKey::new("one-value");
        reg::set(&key.0, "a", &Value::Dword(1)).unwrap();
        set_tracked("t-first", &key.0, "a", &Value::Dword(2)).unwrap();
        set_tracked("t-second", &key.0, "A", &Value::Dword(3)).unwrap();
        set_tracked("t-second", &key.0, "b", &Value::Dword(3)).unwrap();
        assert!(restore_value(&key.0, "a").unwrap());
        assert_eq!(reg::get(&key.0, "a"), Some(Value::Dword(1)));
        assert!(!view().registry.contains_key("t-first") && view().registry["t-second"].len() == 1);
        assert!(!restore_value(&key.0, "a").unwrap());
        restore("t-second").unwrap();
    }

    #[test]
    fn damaged_file_is_kept_and_the_bak_is_used() {
        let dir = testing::data_dir().join("damaged");
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("backup.json");
        std::fs::write(&f, "{ \"Registry\": ").unwrap();
        std::fs::write(with_suffix(&f, ".bak"), OLD).unwrap();
        assert!(load(&f, false).unwrap().restore_point_created);
        update_file(&f, |d| {
            d.set_once("new", "1");
            Ok(())
        })
        .unwrap();
        let d = load(&f, false).unwrap();
        assert!(d.registry.contains_key("gamma-range") && d.extra.contains_key("new"));
        let copies = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".corrupt-")).count();
        assert_eq!(copies, 1);
    }

    #[test]
    fn failed_change_saves_nothing() {
        let f = testing::data_dir().join("failed").join("backup.json");
        assert!(update_file(&f, |d| -> Result<()> {
            d.set_once("x", "1");
            bail!("no")
        })
        .is_err());
        assert!(!f.exists());
    }
}
