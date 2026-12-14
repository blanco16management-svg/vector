//! Windows tweaks, games, network, graphics driver, tools.
pub mod apps;
pub mod backup;
pub mod browsers;
pub mod cleaner;
pub mod cores;
pub mod display;
pub mod gamekits;
pub mod games;
pub mod hw;
pub mod net;
pub mod nvidia;
pub mod optimize;
pub mod power;
pub mod reg;
pub mod shell;
pub mod startup;
pub mod svc;
mod tasks;
pub mod tweaks;
mod vdf;

#[cfg(test)]
pub(crate) mod testing {
    use std::{path::PathBuf, sync::OnceLock};

    /// A throwaway data folder for this test run, so tests never touch C:\ProgramData\Vector.
    pub fn data_dir() -> PathBuf {
        static DIR: OnceLock<PathBuf> = OnceLock::new();
        DIR.get_or_init(|| {
            if std::env::var_os("VECTOR_DATA").is_none() {
                // SAFETY: tests only, and Windows' environment calls are thread-safe.
                unsafe { std::env::set_var("VECTOR_DATA", std::env::temp_dir().join(format!("vector-test-{}", std::process::id()))) };
            }
            let dir = crate::settings::data_dir();
            std::fs::create_dir_all(&dir).unwrap();
            dir
        })
        .clone()
    }
}
