//! Running an external tool, with absence as a first-class outcome.

use crate::probe::{probe_in, ToolName};
use std::ffi::OsStr;
use std::fmt;
use std::process::Command;
use std::time::{Duration, Instant};

/// What went wrong running a tool.
#[derive(Debug)]
pub enum ToolError {
    /// The binary is not installed. Carries the exact install command so the
    /// message the user sees is always actionable.
    Unavailable {
        binary: &'static str,
        capability: &'static str,
        install_hint: &'static str,
    },
    /// The tool ran and reported failure.
    Failed {
        binary: &'static str,
        code: Option<i32>,
        stderr: String,
    },
    /// The tool refused for lack of privileges. FireDrill never escalates.
    NeedsElevation {
        binary: &'static str,
        suggestion: String,
    },
    /// The process could not be spawned at all.
    Spawn {
        binary: &'static str,
        source: std::io::Error,
    },
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable { binary, capability, install_hint } => write!(
                f,
                "{binary} is not installed, so {capability} is unavailable. Install it with: {install_hint}"
            ),
            Self::Failed { binary, code, stderr } => {
                let code = code.map(|c| c.to_string()).unwrap_or_else(|| "signal".into());
                write!(f, "{binary} exited {code}: {}", stderr.trim())
            }
            Self::NeedsElevation { binary, suggestion } => write!(
                f,
                "{binary} needs elevated privileges. FireDrill does not escalate. Run this yourself if you want the data: {suggestion}"
            ),
            Self::Spawn { binary, source } => write!(f, "could not run {binary}: {source}"),
        }
    }
}

impl std::error::Error for ToolError {}

impl ToolError {
    /// Whether this represents a missing capability rather than a real fault.
    ///
    /// Callers use it to record `skipped_no_tool` instead of a drill failure —
    /// a drill that could not run a check must never be reported as a pass, and
    /// must never be reported as a corruption finding either.
    pub fn is_missing_capability(&self) -> bool {
        matches!(self, Self::Unavailable { .. } | Self::NeedsElevation { .. })
    }
}

/// A finished tool invocation.
#[derive(Debug, Clone)]
pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub code: Option<i32>,
    pub duration: Duration,
}

/// Run a tool, using the process `PATH`.
pub fn run<S: AsRef<OsStr>>(name: ToolName, args: &[S]) -> Result<Output, ToolError> {
    run_in(name, args, std::env::var_os("PATH").as_deref())
}

/// Run a tool against an explicit `PATH`. Used by tests to exercise the
/// absent-binary path deterministically.
pub fn run_in<S: AsRef<OsStr>>(
    name: ToolName,
    args: &[S],
    path_var: Option<&OsStr>,
) -> Result<Output, ToolError> {
    let status = probe_in(name, path_var);
    let Some(path) = status.path else {
        return Err(ToolError::Unavailable {
            binary: name.binary(),
            capability: name.capability(),
            install_hint: name.install_hint(),
        });
    };

    let started = Instant::now();
    let output = Command::new(&path)
        .args(args)
        .output()
        .map_err(|source| ToolError::Spawn {
            binary: name.binary(),
            source,
        })?;
    let duration = started.elapsed();

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();

    if !output.status.success() {
        if looks_like_permission_problem(&stderr) {
            return Err(ToolError::NeedsElevation {
                binary: name.binary(),
                suggestion: format!("sudo {} {}", path, render_args(args)),
            });
        }
        return Err(ToolError::Failed {
            binary: name.binary(),
            code: output.status.code(),
            stderr,
        });
    }

    Ok(Output {
        stdout,
        stderr,
        code: output.status.code(),
        duration,
    })
}

fn looks_like_permission_problem(stderr: &str) -> bool {
    let lowered = stderr.to_ascii_lowercase();
    lowered.contains("permission denied")
        || lowered.contains("operation not permitted")
        || lowered.contains("must be run as root")
        || lowered.contains("requires root")
}

fn render_args<S: AsRef<OsStr>>(args: &[S]) -> String {
    args.iter()
        .map(|a| a.as_ref().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}
