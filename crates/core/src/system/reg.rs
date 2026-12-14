//! Registry helper: takes "HKLM\\..." paths and always uses the 64-bit view.
use anyhow::{bail, Context, Result};
use std::io::ErrorKind::NotFound;
use winreg::{enums::*, RegKey, RegValue};

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Dword(u32),
    Qword(u64),
    Str(String),
    Expand(String),
    Multi(Vec<String>),
    Binary(Vec<u8>),
}

impl Value {
    /// Same setting? Text ignores case, and a number matches whether it is stored in 32 or 64 bits.
    pub fn matches(&self, wanted: &Value) -> bool {
        match (self, wanted) {
            (Value::Qword(a), Value::Dword(b)) => *a == *b as u64,
            (Value::Str(a) | Value::Expand(a), Value::Str(b) | Value::Expand(b)) => a.eq_ignore_ascii_case(b),
            (a, b) => a == b,
        }
    }
}

fn split(path: &str) -> Result<(RegKey, &str)> {
    let (hive, sub) = path.split_once('\\').unwrap_or((path, ""));
    let root = match hive.to_ascii_uppercase().as_str() {
        "HKLM" | "HKEY_LOCAL_MACHINE" => HKEY_LOCAL_MACHINE,
        "HKCU" | "HKEY_CURRENT_USER" => HKEY_CURRENT_USER,
        "HKCR" | "HKEY_CLASSES_ROOT" => HKEY_CLASSES_ROOT,
        "HKU" | "HKEY_USERS" => HKEY_USERS,
        _ => bail!("Unknown registry hive in {path}"),
    };
    Ok((RegKey::predef(root), sub))
}

fn open(path: &str, access: u32) -> Result<Option<RegKey>> {
    let (root, sub) = split(path)?;
    match root.open_subkey_with_flags(sub, access | KEY_WOW64_64KEY) {
        Ok(k) => Ok(Some(k)),
        Err(e) if e.kind() == NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("Can't open {path}")),
    }
}

fn wide(bytes: &[u8]) -> String {
    String::from_utf16_lossy(&bytes.as_chunks().0.iter().map(|b| u16::from_le_bytes(*b)).collect::<Vec<_>>())
}

fn bytes(s: &str) -> impl Iterator<Item = u8> + '_ {
    s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes)
}

fn decode(raw: RegValue) -> Option<Value> {
    let text = |b: &[u8]| wide(b).split('\0').next().unwrap_or_default().to_owned();
    Some(match raw.vtype {
        REG_DWORD => Value::Dword(u32::from_le_bytes(raw.bytes.try_into().ok()?)),
        REG_QWORD => Value::Qword(u64::from_le_bytes(raw.bytes.try_into().ok()?)),
        REG_SZ => Value::Str(text(&raw.bytes)),
        REG_EXPAND_SZ => Value::Expand(text(&raw.bytes)),
        REG_MULTI_SZ => Value::Multi(wide(&raw.bytes).trim_end_matches('\0').split('\0').filter(|s| !s.is_empty()).map(str::to_owned).collect()),
        REG_BINARY => Value::Binary(raw.bytes),
        _ => return None,
    })
}

fn encode(v: &Value) -> RegValue {
    let (bytes, vtype) = match v {
        Value::Dword(n) => (n.to_le_bytes().to_vec(), REG_DWORD),
        Value::Qword(n) => (n.to_le_bytes().to_vec(), REG_QWORD),
        Value::Str(s) => (bytes(s).collect(), REG_SZ),
        Value::Expand(s) => (bytes(s).collect(), REG_EXPAND_SZ),
        Value::Multi(list) => (list.iter().flat_map(|s| bytes(s)).chain([0, 0]).collect(), REG_MULTI_SZ),
        Value::Binary(b) => (b.clone(), REG_BINARY),
    };
    RegValue { bytes, vtype }
}

/// None when the value doesn't exist. An error means "can't tell", which must never be mistaken for "not there".
pub fn read(path: &str, name: &str) -> Result<Option<Value>> {
    let Some(key) = open(path, KEY_QUERY_VALUE)? else { return Ok(None) };
    match key.get_raw_value(name) {
        Ok(raw) => decode(raw).map(Some).with_context(|| format!("{path}\\{name} has an unusual type")),
        Err(e) if e.kind() == NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("Can't read {path}\\{name}")),
    }
}

pub fn get(path: &str, name: &str) -> Option<Value> {
    read(path, name).ok().flatten()
}

/// The value as text. Numbers are converted, empty text counts as missing.
pub fn text(path: &str, name: &str) -> Option<String> {
    match get(path, name)? {
        Value::Str(s) | Value::Expand(s) => Some(s).filter(|s| !s.is_empty()),
        Value::Dword(n) => Some(n.to_string()),
        Value::Qword(n) => Some(n.to_string()),
        _ => None,
    }
}

pub fn dword(path: &str, name: &str) -> Option<u32> {
    match get(path, name)? {
        Value::Dword(n) => Some(n),
        Value::Qword(n) => n.try_into().ok(),
        _ => None,
    }
}

pub fn set(path: &str, name: &str, value: &Value) -> Result<()> {
    let (root, sub) = split(path)?;
    root.create_subkey_with_flags(sub, KEY_SET_VALUE | KEY_WOW64_64KEY)
        .and_then(|(key, _)| key.set_raw_value(name, &encode(value)))
        .with_context(|| format!("Can't write {path}\\{name}"))
}

/// Deleting something that isn't there is fine.
pub fn delete(path: &str, name: &str) -> Result<()> {
    let Some(key) = open(path, KEY_SET_VALUE)? else { return Ok(()) };
    match key.delete_value(name) {
        Err(e) if e.kind() != NotFound => Err(e).with_context(|| format!("Can't remove {path}\\{name}")),
        _ => {
            tidy_policies(path);
            Ok(())
        }
    }
}

/// Policy keys only exist to hold policies. Empty ones go, so undo leaves nothing behind.
fn tidy_policies(path: &str) {
    let Some(root) = path.to_ascii_lowercase().find(r"\policies\").map(|at| at + r"\policies".len()) else { return };
    let mut path = path;
    while path.len() > root {
        let empty = open(path, KEY_READ).ok().flatten().is_some_and(|k| k.query_info().is_ok_and(|i| i.sub_keys == 0 && i.values == 0));
        let Ok((hive, sub)) = split(path) else { return };
        if !empty || hive.delete_subkey_with_flags(sub, KEY_WOW64_64KEY).is_err() {
            return;
        }
        path = path.rsplit_once('\\').map_or("", |p| p.0);
    }
}

pub fn key_exists(path: &str) -> bool {
    open(path, KEY_QUERY_VALUE).ok().flatten().is_some()
}

pub fn subkeys(path: &str) -> Vec<String> {
    open(path, KEY_ENUMERATE_SUB_KEYS).ok().flatten().map(|k| k.enum_keys().flatten().collect()).unwrap_or_default()
}

pub fn value_names(path: &str) -> Vec<String> {
    open(path, KEY_QUERY_VALUE).ok().flatten().map(|k| k.enum_values().flatten().map(|(n, _)| n).collect()).unwrap_or_default()
}

// ---------- "a=1;b=2;" text, as in UserGpuPreferences ----------

fn pairs(s: &str) -> impl Iterator<Item = (&str, &str)> {
    s.split(';').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.trim(), v.trim())).filter(|(k, _)| !k.is_empty())
}

pub fn kv_get<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    pairs(s).find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v)
}

/// Changes (or removes, with None) one key and leaves the others alone.
pub fn kv_set(s: &str, key: &str, value: Option<&str>) -> String {
    let mut list: Vec<(&str, &str)> = pairs(s).collect();
    match (list.iter().position(|(k, _)| k.eq_ignore_ascii_case(key)), value) {
        (Some(i), Some(v)) => list[i].1 = v,
        (Some(i), None) => drop(list.remove(i)),
        (None, Some(v)) => list.push((key, v)),
        (None, None) => {}
    }
    list.iter().map(|(k, v)| format!("{k}={v};")).collect()
}

/// Changes one key of a "a=1;b=2;" registry value. The value disappears when nothing is left in it.
pub fn kv_write(path: &str, name: &str, key: &str, value: Option<&str>) -> Result<()> {
    match kv_set(&text(path, name).unwrap_or_default(), key, value) {
        s if s.is_empty() => delete(path, name),
        s => set(path, name, &Value::Str(s)),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A registry key under HKCU\Software\VectorTest that is deleted again.
    pub struct TestKey(pub String);
    impl TestKey {
        pub fn new(name: &str) -> Self {
            Self(format!(r"HKCU\Software\VectorTest\{}-{name}", std::process::id()))
        }
    }
    impl Drop for TestKey {
        fn drop(&mut self) {
            let sub = self.0.trim_start_matches("HKCU\\");
            assert!(sub.starts_with(r"Software\VectorTest\"));
            let user = RegKey::predef(HKEY_CURRENT_USER);
            let _ = user.delete_subkey_all(sub);
            let _ = user.delete_subkey(r"Software\VectorTest"); // only works once it is empty
        }
    }

    #[test]
    fn values_round_trip() {
        let key = TestKey::new("values");
        let all = [
            Value::Dword(0xFFFF_FFFF),
            Value::Qword(1 << 40),
            Value::Str("Hög prestanda".into()),
            Value::Expand("%TEMP%\\x".into()),
            Value::Multi(vec!["a".into(), "b c".into()]),
            Value::Binary(vec![3, 0, 255]),
        ];
        for v in &all {
            set(&key.0, "x", v).unwrap();
            assert_eq!(read(&key.0, "x").unwrap().as_ref(), Some(v));
        }
        delete(&key.0, "x").unwrap();
        delete(&key.0, "x").unwrap();
        assert_eq!(read(&key.0, "x").unwrap(), None);
        assert_eq!(read(&format!("{}\\nope", key.0), "x").unwrap(), None);
    }

    #[test]
    fn empty_policy_keys_go_and_others_stay() {
        let key = TestKey::new("policy");
        let at = |s: &str| format!(r"{}\{s}", key.0);
        for (path, name) in [(r"Policies\Maker\App", "a"), (r"Policies\Maker\App", "b"), (r"Policies\Other\App\Deep", "c"), (r"Policies\Other", "d"), ("Plain", "e")] {
            set(&at(path), name, &Value::Dword(1)).unwrap();
        }
        delete(&at(r"Policies\Maker\App"), "a").unwrap();
        assert!(key_exists(&at(r"Policies\Maker\App")));
        delete(&at(r"Policies\Maker\App"), "b").unwrap();
        assert!(!key_exists(&at(r"Policies\Maker")) && key_exists(&at("Policies")));
        delete(&at(r"Policies\Other\App\Deep"), "c").unwrap();
        assert!(!key_exists(&at(r"Policies\Other\App")) && dword(&at(r"Policies\Other"), "d") == Some(1));
        delete(&at(r"Policies\Other"), "d").unwrap();
        assert!(!key_exists(&at(r"Policies\Other")) && key_exists(&at("Policies")));
        delete(&at("Plain"), "e").unwrap();
        assert!(key_exists(&at("Plain")));
    }

    #[test]
    fn matching_ignores_width_and_case() {
        assert!(Value::Qword(5).matches(&Value::Dword(5)));
        assert!(Value::Str("HIGH".into()).matches(&Value::Str("High".into())));
        assert!(!Value::Str("5".into()).matches(&Value::Dword(5)));
    }

    #[test]
    fn key_value_text() {
        let s = "VRROptimizeEnable=1; SwapEffectUpgradeEnable=0;junk;";
        assert_eq!(kv_get(s, "swapeffectupgradeenable"), Some("0"));
        assert_eq!(kv_set(s, "SwapEffectUpgradeEnable", Some("1")), "VRROptimizeEnable=1;SwapEffectUpgradeEnable=1;");
        assert_eq!(kv_set(s, "VRROptimizeEnable", None), "SwapEffectUpgradeEnable=0;");
        assert_eq!(kv_set("", "GpuPreference", Some("2")), "GpuPreference=2;");
    }
}
