//! Every shell-out must have a tested absent-binary path.
//!
//! A missing tool is a normal condition on a user's machine, not an error
//! state. These tests run against an empty `PATH`, so they exercise the absent
//! path deterministically rather than depending on what happens to be installed
//! on the machine running them.
//!
//! This file creates a fixture directory, so it carries the allow that
//! production code may not. The write-surface audit counts suppressions in
//! `src/` only — a test needing to create a directory is expected; production
//! code needing to is the thing being guarded against.
#![allow(clippy::disallowed_methods)]

use fd_tools::probe::probe_in;
use fd_tools::run::run_in;
use fd_tools::{ToolError, ToolName};
use std::ffi::OsString;

fn empty_path() -> OsString {
    OsString::from("")
}

fn nonexistent_path() -> OsString {
    OsString::from("/nonexistent-directory-for-tests")
}

#[test]
fn every_tool_reports_unavailable_rather_than_panicking() {
    for name in ToolName::ALL {
        let status = probe_in(name, Some(&empty_path()));
        assert!(
            !status.available,
            "{} should be unavailable on an empty PATH",
            name.binary()
        );
        assert!(status.path.is_none());
        assert!(status.version.is_none());
    }
}

#[test]
fn an_absent_tool_explains_exactly_how_to_install_it() {
    let status = probe_in(ToolName::Smartctl, Some(&nonexistent_path()));
    let summary = status.summary();

    assert!(summary.contains("smartctl"), "{summary}");
    assert!(summary.contains("SMART drive health"), "{summary}");
    assert!(summary.contains("brew install smartmontools"), "{summary}");
}

#[test]
fn running_an_absent_tool_returns_unavailable_not_a_spawn_failure() {
    for name in ToolName::ALL {
        let result = run_in(name, &["--version"], Some(&empty_path()));
        match result {
            Err(ToolError::Unavailable {
                binary,
                install_hint,
                ..
            }) => {
                assert_eq!(binary, name.binary());
                assert!(!install_hint.is_empty());
            }
            other => panic!("expected Unavailable for {}, got {other:?}", name.binary()),
        }
    }
}

#[test]
fn unavailability_is_classified_as_a_missing_capability() {
    // Callers use this to record `skipped_no_tool`. A check that could not run
    // must never be reported as a pass, and never as a corruption finding.
    let error = ToolError::Unavailable {
        binary: "ffmpeg",
        capability: "media decode verification (drill level 3)",
        install_hint: "brew install ffmpeg",
    };
    assert!(error.is_missing_capability());

    let failure = ToolError::Failed {
        binary: "ffmpeg",
        code: Some(1),
        stderr: "corrupt stream".into(),
    };
    assert!(
        !failure.is_missing_capability(),
        "a real failure is a finding, not a skip"
    );
}

#[test]
fn a_privilege_refusal_is_a_missing_capability_and_never_an_escalation() {
    let error = ToolError::NeedsElevation {
        binary: "smartctl",
        suggestion: "sudo /usr/local/sbin/smartctl -a /dev/disk0".into(),
    };
    assert!(error.is_missing_capability());

    let text = error.to_string();
    assert!(text.contains("does not escalate"), "{text}");
    assert!(text.contains("sudo /usr/local/sbin/smartctl"), "{text}");
}

#[test]
fn which_ignores_a_directory_that_merely_shares_the_name() {
    let temp = tempfile::tempdir().expect("temp");
    std::fs::create_dir(temp.path().join("ffmpeg")).expect("create dir named ffmpeg");

    let path_var = OsString::from(temp.path().to_string_lossy().to_string());
    assert!(
        fd_tools::which("ffmpeg", Some(&path_var)).is_none(),
        "a directory named ffmpeg is not the ffmpeg binary"
    );
}

#[test]
fn which_finds_a_real_executable() {
    // `/bin/sh` exists on every macOS install; this asserts the positive path
    // so the absent-path tests above cannot pass by simply never finding
    // anything.
    let path_var = OsString::from("/bin");
    let found = fd_tools::which("sh", Some(&path_var));
    assert_eq!(found, Some(std::path::PathBuf::from("/bin/sh")));
}

#[test]
fn a_missing_path_variable_is_handled() {
    assert!(fd_tools::which("ffmpeg", None).is_none());
    let status = probe_in(ToolName::Ffmpeg, None);
    assert!(!status.available);
}
