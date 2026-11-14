//! CLI subcommands.

pub mod coverage;
pub mod db;
pub mod discover;
pub mod doctor;
pub mod sandbox;
pub mod selftest;
pub mod tools;

use std::path::PathBuf;

/// Resolve FireDrill's Application Support directory, or explain why not.
pub fn app_support() -> Result<PathBuf, String> {
    let platform = fd_platform::host();
    platform
        .app_support_dir()
        .map_err(|e| format!("{} ({})", e, platform.name()))
}

/// A section heading, so long outputs stay readable in a terminal.
pub fn heading(text: &str) {
    println!("\n\x1b[1m{text}\x1b[0m");
    println!("{}", "─".repeat(text.chars().count()));
}
