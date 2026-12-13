//! Updates from GitHub Releases. Only asks GitHub for the newest version; nothing about the PC or the user is sent.
//! A download is run only if it matches the SHA-256 that GitHub publishes for the file.
use super::wide;
use anyhow::{Context, Result, bail, ensure};
use std::path::PathBuf;
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
use windows::core::PCWSTR;

#[derive(Clone, Debug, PartialEq)]
pub struct Release { pub version: String, pub notes: String, url: String, sha256: String, size: u64 }

const MAX: u64 = 200 << 20;

/// The newest release, if it's newer than this version.
pub fn check() -> Result<Option<Release>> {
    let body = get(&format!("https://api.github.com/repos/{}/releases/latest", crate::REPO), 2 << 20, &mut |_| {});
    match body {
        Ok(b) => Ok(parse(&b)?.filter(|r| newer(&r.version, crate::VERSION))),
        Err(e) if e.to_string().contains("404") => Ok(None), // no release published yet
        Err(e) => Err(e),
    }
}

fn parse(body: &[u8]) -> Result<Option<Release>> {
    let v: serde_json::Value = serde_json::from_slice(body)?;
    let Some(a) = v["assets"].as_array().and_then(|a| a.iter().find(|a| a["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case("Vector-Setup.exe")))) else { return Ok(None) };
    let (Some(url), Some(hash)) = (a["browser_download_url"].as_str(), a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:"))) else { return Ok(None) };
    Ok(Some(Release {
        version: v["tag_name"].as_str().unwrap_or("").trim_start_matches('v').into(),
        notes: v["body"].as_str().unwrap_or("").trim().into(),
        url: url.into(), sha256: hash.to_lowercase(), size: a["size"].as_u64().unwrap_or(0),
    }))
}

fn newer(a: &str, b: &str) -> bool {
    let n = |s: &str| s.split('.').map(|p| p.parse::<u32>().unwrap_or(0)).chain([0, 0, 0]).take(3).collect::<Vec<_>>();
    n(a) > n(b)
}

/// Downloads and verifies the installer. `progress` gets 0.0 to 1.0.
pub fn download(r: &Release, progress: &mut dyn FnMut(f32)) -> Result<PathBuf> {
    ensure!(r.url.starts_with(&format!("https://github.com/{}/releases/", crate::REPO)), "Unexpected download address");
    let size = r.size.max(1) as f32;
    let data = get(&r.url, MAX, &mut |n| progress((n as f32 / size).min(1.0)))?;
    let mut hash = [0u8; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, &data, &mut hash).ok()?; }
    let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    ensure!(hex == r.sha256, "The download was damaged. Try again.");
    // Program Files, because other programs could replace the file in a temp folder before it runs.
    let dir = super::autostart::home().join("update");
    std::fs::create_dir_all(&dir)?;
    let file = dir.join("Vector-Setup.exe");
    std::fs::write(&file, &data)?;
    Ok(file)
}

pub fn install(file: &std::path::Path) -> Result<()> {
    std::process::Command::new(file).args(["/S", "/RESTART"]).spawn().context("Couldn't start the installer")?;
    Ok(())
}

struct H(*mut std::ffi::c_void);
impl Drop for H { fn drop(&mut self) { if !self.0.is_null() { unsafe { let _ = WinHttpCloseHandle(self.0); } } } }

fn get(url: &str, limit: u64, progress: &mut dyn FnMut(u64)) -> Result<Vec<u8>> {
    let rest = url.strip_prefix("https://").context("Only https is allowed")?;
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let (agent, host, path, verb) = (wide("Vector"), wide(host), wide(path), wide("GET"));
    unsafe {
        let s = H(WinHttpOpen(PCWSTR(agent.as_ptr()), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0));
        ensure!(!s.0.is_null(), "No internet access");
        let _ = WinHttpSetTimeouts(s.0, 8000, 8000, 15000, 30000);
        let c = H(WinHttpConnect(s.0, PCWSTR(host.as_ptr()), 443, 0));
        let r = H(WinHttpOpenRequest(c.0, PCWSTR(verb.as_ptr()), PCWSTR(path.as_ptr()), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE));
        ensure!(!r.0.is_null(), "No internet access");
        WinHttpSendRequest(r.0, None, None, 0, 0, 0).context("Couldn't reach GitHub")?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut()).context("Couldn't reach GitHub")?;
        let (mut code, mut len) = (0u32, 4u32);
        WinHttpQueryHeaders(r.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some((&raw mut code).cast()), &mut len, std::ptr::null_mut())?;
        if code != 200 { bail!("GitHub answered {code}"); }
        let mut out = vec![];
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut n = 0;
            WinHttpReadData(r.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n).context("The download stopped")?;
            if n == 0 { break; }
            out.extend_from_slice(&buf[..n as usize]);
            ensure!(out.len() as u64 <= limit, "The download is too large");
            progress(out.len() as u64);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions() { assert!(newer("2.0.1", "2.0.0") && newer("2.10.0", "2.9.9") && !newer("2.0.0", "2.0.0") && !newer("1.9", "2.0.0")); }
    #[test]
    fn release_without_hash_is_ignored() {
        let j = |d: &str| format!(r#"{{"tag_name":"v2.1.0","body":"x","assets":[{{"name":"Vector-Setup.exe","browser_download_url":"https://github.com/a/b","size":5{d}}}]}}"#);
        assert!(parse(j("").as_bytes()).unwrap().is_none());
        assert_eq!(parse(j(r#","digest":"sha256:AB""#).as_bytes()).unwrap().unwrap().sha256, "ab");
    }
}
