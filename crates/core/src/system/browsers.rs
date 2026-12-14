//! Brave, Chrome, Edge and Vivaldi, set through their official policies. Files inside the browser's profile are only read, never written.
use super::{
    backup::{self, Data},
    reg::{self, Value},
};
use anyhow::Result;
use serde_json::Value as Json;
use std::path::PathBuf;
use windows::{
    Win32::System::SystemInformation::{ComputerNameDnsDomain, GetComputerNameExW},
    core::PWSTR,
};

pub struct Browser {
    name: &'static str,
    /// Where its policies live.
    pub key: &'static str,
    exe: &'static str,
    /// Its folder in %LOCALAPPDATA%.
    data: &'static str,
}

pub const BRAVE: Browser = Browser { name: "Brave", key: r"HKLM\SOFTWARE\Policies\BraveSoftware\Brave", exe: "brave.exe", data: r"BraveSoftware\Brave-Browser\User Data" };
pub const CHROME: Browser = Browser { name: "Chrome", key: r"HKLM\SOFTWARE\Policies\Google\Chrome", exe: "chrome.exe", data: r"Google\Chrome\User Data" };
pub const EDGE: Browser = Browser { name: "Edge", key: r"HKLM\SOFTWARE\Policies\Microsoft\Edge", exe: "msedge.exe", data: r"Microsoft\Edge\User Data" };
const VIVALDI: Browser = Browser { name: "Vivaldi", key: r"HKLM\SOFTWARE\Policies\Vivaldi", exe: "vivaldi.exe", data: r"Vivaldi\User Data" };
static ALL: [Browser; 4] = [BRAVE, CHROME, EDGE, VIVALDI];

impl Browser {
    pub fn installed(&self) -> bool {
        ["HKLM", "HKCU"].iter().any(|hive| {
            let key = format!(r"{hive}\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{}", self.exe);
            reg::text(&key, "").is_some_and(|exe| PathBuf::from(exe.trim_matches('"')).is_file())
        })
    }

    fn data_dir(&self) -> Option<PathBuf> {
        std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join(self.data))
    }

    fn mark(&self) -> String {
        format!("doh.{}", self.name)
    }
}

pub fn installed() -> impl Iterator<Item = &'static Browser> {
    ALL.iter().filter(|b| b.installed())
}

// ---------- Secure DNS ----------
// A browser with any policy turns its secure DNS off, unless a policy says what it should be. Vector writes down
// what you already had, so a switch about tabs never makes your browsing less private.

const DNS_MODE: &str = "DnsOverHttpsMode";
const DNS_SERVERS: &str = "DnsOverHttpsTemplates";

#[derive(Debug, PartialEq)]
enum Dns {
    Leave,
    Write,
    Remove,
}

/// `ours`: Vector has policies here. `others`: someone else does too, so the browser was already managed. `written`: Vector wrote the DNS policy.
fn decide(ours: bool, others: bool, written: bool) -> Dns {
    match (ours, others, written) {
        (false, _, true) => Dns::Remove,
        (true, false, false) => Dns::Write,
        _ => Dns::Leave,
    }
}

/// Runs after every change to a browser's policies.
pub fn keep_secure_dns() {
    let data = backup::view();
    for b in &ALL {
        let _ = keep_dns(b, &data);
    }
}

fn keep_dns(b: &Browser, data: &Data) -> Result<()> {
    let names: Vec<String> = reg::value_names(b.key);
    let added = |name: &str| data.registry.values().flatten().any(|s| !s.existed && s.path.eq_ignore_ascii_case(b.key) && s.name.eq_ignore_ascii_case(name));
    let written = data.extra.get(&b.mark());
    let in_mark = |name: &str| written.is_some_and(|w| w.split('|').any(|n| n == name));
    let ours = names.iter().any(|n| added(n));
    let user_key = b.key.replacen("HKLM", "HKCU", 1);
    let others = names.iter().any(|n| !added(n) && !in_mark(n)) || !reg::subkeys(b.key).is_empty() || !reg::value_names(&user_key).is_empty() || in_domain();
    match decide(ours, others, written.is_some()) {
        Dns::Leave => Ok(()),
        Dns::Remove => {
            for name in written.into_iter().flat_map(|w| w.split('|')) {
                reg::delete(b.key, name)?;
            }
            backup::remove_extra(&b.mark())
        }
        Dns::Write => {
            let state = b.data_dir().and_then(|d| std::fs::read(d.join("Local State")).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Json::Null);
            let (mode, servers) = dns_choice(&state);
            let list = if servers.is_empty() { DNS_MODE.to_owned() } else { format!("{DNS_MODE}|{DNS_SERVERS}") };
            backup::set_extra(&b.mark(), &list)?;
            if !servers.is_empty() {
                reg::set(b.key, DNS_SERVERS, &Value::Str(servers))?;
            }
            reg::set(b.key, DNS_MODE, &Value::Str(mode))
        }
    }
}

/// (mode, servers) as chosen in the browser's own settings. "automatic" is what a browser does when nobody chose.
fn dns_choice(state: &Json) -> (String, String) {
    let get = |k: &str| state["dns_over_https"][k].as_str().unwrap_or_default().trim().to_owned();
    match (get("mode").as_str(), get("templates")) {
        ("off", _) => ("off".into(), String::new()),
        // "secure" without a server would stop every page from loading.
        ("secure", servers) if !servers.is_empty() => ("secure".into(), servers),
        (_, servers) => ("automatic".into(), servers),
    }
}

/// Part of a company or school network, where the browser follows that network's rules.
fn in_domain() -> bool {
    let mut buf = [0u16; 256];
    let mut len = buf.len() as u32;
    unsafe { GetComputerNameExW(ComputerNameDnsDomain, Some(PWSTR(buf.as_mut_ptr())), &mut len) }.is_ok() && len > 0
}

// ---------- Brave ----------

/// Does any Brave profile have a crypto wallet, or Rewards switched on? A profile that can't be read counts as yes.
pub fn brave_crypto_used() -> bool {
    let Some(profiles) = BRAVE.data_dir().and_then(|d| std::fs::read_dir(d).ok()) else { return false };
    profiles.flatten().map(|p| p.path().join("Preferences")).filter(|p| p.is_file()).any(|p| {
        std::fs::read(p).ok().and_then(|b| serde_json::from_slice::<Json>(&b).ok()).is_none_or(|j| crypto_used(&j))
    })
}

fn crypto_used(prefs: &Json) -> bool {
    let filled = |v: &Json| match v {
        Json::Object(o) => !o.is_empty(),
        Json::String(s) => !s.is_empty(),
        _ => false,
    };
    let (wallet, rewards) = (&prefs["brave"]["wallet"], &prefs["brave"]["rewards"]);
    filled(&wallet["keyrings"]) || rewards["enabled"] == true || filled(&rewards["external_wallet_type"]) || filled(&rewards["wallets"])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dns_policy_is_only_written_when_vector_made_the_browser_managed() {
        assert_eq!(decide(true, false, false), Dns::Write);
        assert_eq!(decide(true, false, true), Dns::Leave);
        assert_eq!(decide(true, true, false), Dns::Leave);
        assert_eq!(decide(false, true, true), Dns::Remove);
        assert_eq!(decide(false, false, true), Dns::Remove);
        assert_eq!(decide(false, false, false), Dns::Leave);
    }

    #[test]
    fn dns_choice_is_kept() {
        let pick = |mode: &str, templates: &str| dns_choice(&json!({"dns_over_https": {"mode": mode, "templates": templates}}));
        let s = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(dns_choice(&Json::Null), s("automatic", ""));
        assert_eq!(pick("off", "https://x/dns"), s("off", ""));
        assert_eq!(pick("secure", "https://x/dns"), s("secure", "https://x/dns"));
        assert_eq!(pick("secure", ""), s("automatic", ""));
        assert_eq!(pick("automatic", ""), s("automatic", ""));
    }

    #[test]
    fn notices_a_wallet_or_rewards() {
        assert!(!crypto_used(&json!({})));
        assert!(!crypto_used(&json!({"brave": {"wallet": {"keyrings": {}, "hidden_networks": {"x": []}}, "rewards": {"notifications": "{}"}}})));
        assert!(crypto_used(&json!({"brave": {"wallet": {"keyrings": {"default": {}}}}})));
        assert!(crypto_used(&json!({"brave": {"rewards": {"enabled": true}}})));
        assert!(crypto_used(&json!({"brave": {"rewards": {"external_wallet_type": "uphold"}}})));
    }
}
