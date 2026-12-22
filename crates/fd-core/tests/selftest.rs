//! The shared read-only proof.
//!
//! `fd-core::selftest` is what both `firedrill selftest` and the app's "Prove
//! it" button run. It is the single implementation of the safety claim, so it
//! gets its own tests rather than being covered only incidentally through the
//! CLI.
//!
//! Fixture construction writes to disk, hence the allow; the write-surface
//! audit counts suppressions in `src/` only.
#![allow(clippy::disallowed_methods)]

use fd_core::selftest::{self, SelftestError, SelftestLimits};
use fd_io::{CancelToken, Sandbox, SandboxConfig};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    let mut file = fs::File::create(path).expect("create file");
    file.write_all(bytes).expect("write");
}

fn source_tree() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp");
    let root = dir.path();
    write_file(
        &root.join("invoices/0041.txt"),
        b"Invoice 0041, do not lose",
    );
    write_file(
        &root.join("invoices/0042.txt"),
        b"Invoice 0042, also important",
    );
    write_file(&root.join("footage/clip.dat"), &vec![0x5Au8; 1_400_000]);
    write_file(&root.join("notes.md"), b"# notes\n");
    dir
}

/// A floor of 1 MiB rather than the 10 GB default, so these tests assert
/// behaviour rather than asserting how much free space the machine has.
fn sandbox_in(support: &Path) -> Sandbox {
    Sandbox::create(
        support,
        SandboxConfig {
            cap_bytes: 64 * 1024 * 1024,
            free_space_floor_bytes: 1024 * 1024,
        },
    )
    .expect("create sandbox")
}

#[test]
fn a_clean_source_passes_and_is_reported_as_unchanged() {
    let source = source_tree();
    let support = tempfile::tempdir().expect("temp");
    let sandbox = sandbox_in(support.path());

    let report = selftest::run(
        source.path(),
        &sandbox,
        SelftestLimits::default(),
        &CancelToken::new(),
    )
    .expect("selftest");

    assert!(report.passed(), "{report:?}");
    assert!(!report.is_partial());
    assert!(report.source_unchanged);
    assert!(report.differences.is_empty());
    assert_eq!(report.files_fingerprinted, 4);
    assert_eq!(report.files_restored, 4);
    assert_eq!(report.files_verified, 4);
    assert_eq!(report.files_mismatched, 0);
    assert_eq!(report.skipped.total(), 0);
    assert_eq!(
        report.sandbox_residue, 0,
        "the sandbox must be empty afterwards"
    );
    assert!(report.bytes_moved > 1_400_000);
    assert!(report.stopped_early.is_none());
    assert!(report.engine.starts_with("firedrill-engine/"));
}

#[test]
fn an_empty_directory_is_reported_as_empty_not_as_a_pass() {
    let source = tempfile::tempdir().expect("temp");
    let support = tempfile::tempdir().expect("temp");
    let sandbox = sandbox_in(support.path());

    let result = selftest::run(
        source.path(),
        &sandbox,
        SelftestLimits::default(),
        &CancelToken::new(),
    );

    // A directory with nothing in it proves nothing, and must never be
    // presented as a clean bill of health.
    assert!(
        matches!(result, Err(SelftestError::Empty { .. })),
        "got {result:?}"
    );
}

#[test]
fn a_missing_target_is_reported_rather_than_created() {
    let temp = tempfile::tempdir().expect("temp");
    let support = tempfile::tempdir().expect("temp");
    let sandbox = sandbox_in(support.path());
    let missing: PathBuf = temp.path().join("no-such-folder");

    let result = selftest::run(
        &missing,
        &sandbox,
        SelftestLimits::default(),
        &CancelToken::new(),
    );

    assert!(
        matches!(result, Err(SelftestError::Target(_))),
        "got {result:?}"
    );
    assert!(!missing.exists(), "a selftest must never create its target");
}

#[test]
fn the_file_limit_is_honoured_and_the_result_says_it_is_partial() {
    let source = tempfile::tempdir().expect("temp");
    for i in 0..12 {
        write_file(&source.path().join(format!("file-{i:02}.txt")), b"contents");
    }
    let support = tempfile::tempdir().expect("temp");
    let sandbox = sandbox_in(support.path());

    let report = selftest::run(
        source.path(),
        &sandbox,
        SelftestLimits {
            max_files: 5,
            max_file_bytes: 1024,
        },
        &CancelToken::new(),
    )
    .expect("selftest");

    assert_eq!(report.files_fingerprinted, 5);
    assert_eq!(report.files_verified, 5);
    assert!(report.passed());
    assert!(report.file_limit_reached);
    assert!(report.is_partial(), "{report:?}");
}

#[test]
fn a_folder_exactly_at_the_file_limit_is_not_partial() {
    let source = source_tree();
    let support = tempfile::tempdir().expect("temp");
    let sandbox = sandbox_in(support.path());

    let report = selftest::run(
        source.path(),
        &sandbox,
        SelftestLimits {
            max_files: 4,
            max_file_bytes: 64 * 1024 * 1024,
        },
        &CancelToken::new(),
    )
    .expect("selftest");

    assert!(!report.file_limit_reached);
    assert!(!report.is_partial(), "{report:?}");
}

#[test]
fn a_file_over_the_size_limit_makes_the_result_partial() {
    let source = source_tree();
    let support = tempfile::tempdir().expect("temp");
    let sandbox = sandbox_in(support.path());

    let report = selftest::run(
        source.path(),
        &sandbox,
        SelftestLimits {
            max_files: 400,
            max_file_bytes: 1024,
        },
        &CancelToken::new(),
    )
    .expect("selftest");

    assert_eq!(report.files_too_large, 1);
    assert!(report.is_partial(), "{report:?}");
}

#[test]
fn a_restore_that_fails_is_counted_and_is_not_a_pass() {
    use std::os::unix::fs::PermissionsExt;

    let source = source_tree();
    let support = tempfile::tempdir().expect("temp");
    let sandbox = sandbox_in(support.path());
    let root = PathBuf::from(sandbox.display());
    fs::set_permissions(&root, fs::Permissions::from_mode(0o500)).expect("lock sandbox");

    let report = selftest::run(
        source.path(),
        &sandbox,
        SelftestLimits::default(),
        &CancelToken::new(),
    );
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).expect("unlock sandbox");
    let report = report.expect("selftest");

    assert_eq!(report.restores_failed, 4);
    assert_eq!(report.files_verified, 0);
    assert!(!report.passed(), "{report:?}");
    assert!(report.is_partial());
}

#[test]
fn a_cancelled_selftest_stops_early_and_leaves_the_sandbox_empty() {
    let source = source_tree();
    let support = tempfile::tempdir().expect("temp");
    let sandbox = sandbox_in(support.path());

    let cancel = CancelToken::new();
    cancel.cancel();

    let result = selftest::run(source.path(), &sandbox, SelftestLimits::default(), &cancel);

    // Cancelling before the walk yields nothing to fingerprint, which is
    // reported as empty rather than as a pass over zero files.
    assert!(
        matches!(result, Err(SelftestError::Empty { .. })),
        "got {result:?}"
    );
    assert_eq!(sandbox.usage().expect("usage"), 0);
}

#[test]
fn cancelling_mid_drill_records_why_it_stopped() {
    let source = source_tree();
    let support = tempfile::tempdir().expect("temp");
    let sandbox = sandbox_in(support.path());

    // A cap that fits the small files but not the 1.4 MB one, so the drill hits
    // the space guard partway through and must say so rather than silently
    // reporting fewer files.
    let tight = Sandbox::create(
        support.path(),
        SandboxConfig {
            cap_bytes: 1000,
            free_space_floor_bytes: 1024,
        },
    )
    .expect("sandbox");
    drop(sandbox);

    let report = selftest::run(
        source.path(),
        &tight,
        SelftestLimits::default(),
        &CancelToken::new(),
    )
    .expect("selftest");

    assert!(
        report.stopped_early.is_some(),
        "a drill that could not complete must record why: {report:?}"
    );
    assert!(report.files_restored < report.files_fingerprinted);
    assert!(report.is_partial(), "{report:?}");
    assert!(
        report.source_unchanged,
        "stopping early must still leave the source untouched"
    );
}

#[test]
fn a_selftest_does_not_follow_a_symlink_out_of_the_target() {
    let outside = tempfile::tempdir().expect("temp");
    write_file(&outside.path().join("elsewhere.txt"), b"not ours");

    let source = source_tree();
    std::os::unix::fs::symlink(
        outside.path().join("elsewhere.txt"),
        source.path().join("escape"),
    )
    .expect("symlink");

    let support = tempfile::tempdir().expect("temp");
    let sandbox = sandbox_in(support.path());

    let report = selftest::run(
        source.path(),
        &sandbox,
        SelftestLimits::default(),
        &CancelToken::new(),
    )
    .expect("selftest");

    assert_eq!(
        report.files_fingerprinted, 4,
        "the symlink must not be verified as a file"
    );
    assert!(report.passed());
    assert!(outside.path().join("elsewhere.txt").exists());
}
