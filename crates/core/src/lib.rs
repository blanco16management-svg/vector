//! Everything Vector does to Windows. No UI in here.
#![cfg(windows)]
pub mod engine;
pub mod settings;
pub mod system;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// GitHub repository that updates come from.
pub const REPO: &str = "blanco16management-svg/vector";

/// An error for people: without the codes Windows and Rust put behind their messages.
pub fn plain_error(e: &anyhow::Error) -> String {
    let mut s = format!("{e:#}");
    for code in ["(os error ", "(0x"] {
        while let Some(a) = s.find(code) {
            let Some(len) = s[a..].find(')') else { break };
            s.replace_range(a..a + len + 1, "");
        }
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ").trim_end_matches(['.', ' ']).to_string()
}

#[cfg(test)]
mod tests {
    #[test]
    fn errors_without_codes() {
        let e = anyhow::anyhow!("Access is denied. (os error 5)").context("Couldn't copy Vector");
        assert_eq!(super::plain_error(&e), "Couldn't copy Vector: Access is denied");
        assert_eq!(super::plain_error(&anyhow::anyhow!("Åtkomst nekad. (0x80070005)")), "Åtkomst nekad");
    }
    #[test]
    fn a_restart_ends_the_wait() {
        let up = super::engine::booted();
        assert!(up < super::engine::now());
        let s = |t| super::settings::Settings { restart_since: t, ..Default::default() };
        assert!(s(super::engine::now()).restart_needed() && !s(up - 60).restart_needed() && !s(0).restart_needed());
    }
}
