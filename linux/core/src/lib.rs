//! Everything except the UI, usable headless.

pub mod byedpi;
pub mod config;
pub mod daemon;
pub mod diagnostics;
pub mod engine;
pub mod health;
pub mod pac;
pub mod paths;
pub mod platform;
pub mod state;
pub mod update;
pub mod warp;

pub use engine::{codes, Engine, Error};
pub use paths::LinuxPaths;
pub use platform::{AppPaths, Autostart, PlatformProxy, WarpService};

/// unix seconds, the only clock the JSON surfaces expose.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
