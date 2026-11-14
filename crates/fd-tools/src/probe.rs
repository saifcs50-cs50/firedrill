//! Locating tools and recording what we found.

use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The external tools FireDrill knows about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ToolName {
    /// Media decode verification (drill level 3).
    Ffmpeg,
    /// Media stream inspection.
    Ffprobe,
    /// SMART drive health.
    Smartctl,
    /// Thumbnail generation as an "does it still open" check (drill level 2).
    Qlmanage,
    /// Time Machine destination discovery.
    Tmutil,
    /// Volume hardware details: bus, model, physical disk.
    Diskutil,
}

impl ToolName {
    /// Every tool, for a full probe sweep.
    pub const ALL: [ToolName; 5] = [
        Self::Ffmpeg,
        Self::Ffprobe,
        Self::Smartctl,
        Self::Qlmanage,
        Self::Tmutil,
    ];

    /// The binary name to look for on `PATH`.
    pub fn binary(&self) -> &'static str {
        match self {
            Self::Ffmpeg => "ffmpeg",
            Self::Ffprobe => "ffprobe",
            Self::Smartctl => "smartctl",
            Self::Qlmanage => "qlmanage",
            Self::Tmutil => "tmutil",
            Self::Diskutil => "diskutil",
        }
    }

    /// What the user loses without it. Shown in the UI next to the install hint.
    pub fn capability(&self) -> &'static str {
        match self {
            Self::Ffmpeg => "media decode verification (drill level 3)",
            Self::Ffprobe => "media stream inspection",
            Self::Smartctl => "SMART drive health",
            Self::Qlmanage => "file-opens verification (drill level 2)",
            Self::Tmutil => "Time Machine destination discovery",
            Self::Diskutil => "volume hardware details (bus, model, physical disk)",
        }
    }

    /// Exactly what to type to get it. Never a vague "install ffmpeg".
    pub fn install_hint(&self) -> &'static str {
        match self {
            Self::Ffmpeg | Self::Ffprobe => "brew install ffmpeg",
            Self::Smartctl => "brew install smartmontools",
            Self::Qlmanage => {
                "ships with macOS at /usr/bin/qlmanage; absence suggests a damaged system"
            }
            Self::Tmutil => {
                "ships with macOS at /usr/bin/tmutil; absence suggests a damaged system"
            }
            Self::Diskutil => {
                "ships with macOS at /usr/sbin/diskutil; absence suggests a damaged system"
            }
        }
    }

    /// Arguments that make the tool print its version and exit.
    pub fn version_args(&self) -> &'static [&'static str] {
        match self {
            Self::Ffmpeg | Self::Ffprobe => &["-version"],
            Self::Smartctl => &["--version"],
            // qlmanage and tmutil have no version flag; `-h` exits non-zero on
            // some releases, so presence on disk is all we assert.
            Self::Qlmanage | Self::Tmutil | Self::Diskutil => &[],
        }
    }

    /// Whether the tool typically needs elevated privileges to be useful.
    ///
    /// `smartctl` generally cannot read a device without root. FireDrill does
    /// not escalate; it reports the limitation and offers the command.
    pub fn typically_needs_elevation(&self) -> bool {
        matches!(self, Self::Smartctl)
    }
}

/// The result of looking for a tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolStatus {
    pub name: ToolName,
    pub available: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub needs_elevation: bool,
    pub capability: &'static str,
    pub install_hint: &'static str,
}

impl ToolStatus {
    /// Build the "not installed" status. This is a normal outcome.
    pub fn unavailable(name: ToolName) -> Self {
        Self {
            name,
            available: false,
            path: None,
            version: None,
            needs_elevation: name.typically_needs_elevation(),
            capability: name.capability(),
            install_hint: name.install_hint(),
        }
    }

    /// A one-line explanation for the UI.
    pub fn summary(&self) -> String {
        match (&self.path, &self.version) {
            (Some(path), Some(version)) => format!("{} ({version}) at {path}", self.name.binary()),
            (Some(path), None) => format!("{} at {path}", self.name.binary()),
            _ => format!(
                "{} not installed — {} is disabled. Install with: {}",
                self.name.binary(),
                self.capability,
                self.install_hint
            ),
        }
    }
}

/// Find an executable on a `PATH`-style variable.
///
/// Pure and injectable so the absent-binary path is testable without touching
/// the real environment.
pub fn which(binary: &str, path_var: Option<&OsStr>) -> Option<PathBuf> {
    let path_var = path_var?;
    for dir in std::env::split_paths(path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(binary);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(path) {
        Ok(meta) => meta.is_file() && meta.permissions().mode() & 0o111 != 0,
        Err(_) => false,
    }
}

/// Probe one tool using the process `PATH`.
pub fn probe(name: ToolName) -> ToolStatus {
    probe_in(name, std::env::var_os("PATH").as_deref())
}

/// Probe one tool against an explicit `PATH`. Used by tests.
pub fn probe_in(name: ToolName, path_var: Option<&OsStr>) -> ToolStatus {
    let Some(path) = which(name.binary(), path_var) else {
        return ToolStatus::unavailable(name);
    };

    let version = read_version(&path, name.version_args());

    ToolStatus {
        name,
        available: true,
        path: Some(path.display().to_string()),
        version,
        needs_elevation: name.typically_needs_elevation(),
        capability: name.capability(),
        install_hint: name.install_hint(),
    }
}

/// Probe every known tool.
pub fn probe_all() -> Vec<ToolStatus> {
    ToolName::ALL.iter().copied().map(probe).collect()
}

/// Best-effort version string. A tool that refuses to report one is still
/// usable, so failure here degrades to `None` rather than to unavailable.
fn read_version(path: &Path, args: &[&str]) -> Option<String> {
    if args.is_empty() {
        return None;
    }
    let output = std::process::Command::new(path).args(args).output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let first = text.lines().next()?.trim();
    if first.is_empty() {
        None
    } else {
        Some(first.chars().take(120).collect())
    }
}
