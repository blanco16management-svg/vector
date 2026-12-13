//! Everything Vector does to Windows. No UI in here.
#![cfg(windows)]
pub mod engine;
pub mod settings;
pub mod system;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// GitHub repository that updates come from.
pub const REPO: &str = "blanco16management-svg/vector";
