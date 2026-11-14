//! External command-line tools, and what to do when they are not installed.
//!
//! FireDrill shells out to `ffmpeg`, `ffprobe`, `smartctl`, `qlmanage`, and
//! `tmutil`. Every one of them may be absent. The rule is the same in all five
//! cases: **detect, disable the feature, tell the user how to install it, and
//! never crash.** A missing binary is a degraded capability, not an error state.
//!
//! Absence is therefore modelled as data ([`ToolStatus`]) rather than as a
//! failure, and every call path is exercised by a test that runs with an empty
//! `PATH`.

#![warn(missing_debug_implementations)]

pub mod probe;
pub mod run;

pub use probe::{probe, probe_all, probe_in, which, ToolName, ToolStatus};
pub use run::{run, run_in, Output, ToolError};
