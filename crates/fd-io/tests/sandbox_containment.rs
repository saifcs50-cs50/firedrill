//! Containment: nothing escapes the root going in, nothing escapes the sandbox
//! going out.

mod common;

use fd_io::{CancelToken, IoError, ReadOnlyRoot, Sandbox, SandboxConfig};
use std::path::{Path, PathBuf};

fn small_sandbox_config() -> SandboxConfig {
    SandboxConfig {
        cap_bytes: 64 * 1024 * 1024,
        free_space_floor_bytes: 1024 * 1024,
    }
}

#[test]
fn parent_traversal_is_rejected_before_it_touches_the_filesystem() {
    let fixture = common::Fixture::build();
    let root = ReadOnlyRoot::open(fixture.path()).expect("open root");

    let result = root.resolve(Path::new("../../etc/hosts"));
    assert!(
        matches!(result, Err(IoError::OutsideRoot { .. })),
        "`..` must be refused, got {result:?}"
    );
}

#[test]
fn a_symlink_pointing_out_of_the_root_is_rejected() {
    let outside = tempfile::tempdir().expect("outside dir");
    common::write_file(&outside.path().join("elsewhere.txt"), b"not ours");

    let fixture = common::Fixture::build();
    common::symlink(
        &outside.path().join("elsewhere.txt"),
        &fixture.path().join("escape-link"),
    );

    let root = ReadOnlyRoot::open(fixture.path()).expect("open root");

    // Canonicalization resolves the link, and the containment check then sees
    // where it actually lands. Checking after resolution is the point.
    let result = root.resolve(Path::new("escape-link"));
    assert!(
        matches!(result, Err(IoError::OutsideRoot { .. })),
        "a symlink out of the root must be refused, got {result:?}"
    );
}

#[test]
fn opening_a_root_that_is_not_a_directory_fails() {
    let fixture = common::Fixture::build();
    let result = ReadOnlyRoot::open(&fixture.path().join("documents/report.txt"));
    assert!(
        matches!(result, Err(IoError::NotADirectory { .. })),
        "got {result:?}"
    );
}

#[test]
fn opening_a_root_that_does_not_exist_fails_rather_than_creating_it() {
    let temp = tempfile::tempdir().expect("temp");
    let missing = temp.path().join("no-such-directory");

    let result = ReadOnlyRoot::open(&missing);
    assert!(
        matches!(result, Err(IoError::NotFound { .. })),
        "got {result:?}"
    );
    assert!(!missing.exists(), "opening a root must never create it");
}

#[test]
fn restoring_the_same_file_twice_never_overwrites_the_first_copy() {
    let fixture = common::Fixture::build();
    let support = common::app_support();
    let root = ReadOnlyRoot::open(fixture.path()).expect("open root");
    let sandbox = Sandbox::create(support.path(), small_sandbox_config()).expect("sandbox");
    let cancel = CancelToken::new();

    let source = root
        .resolve(Path::new("documents/report.txt"))
        .expect("resolve");
    let reservation = sandbox.reserve(1024).expect("reserve");

    let first = sandbox
        .restore_copy(&reservation, &source, &cancel, &fd_io::no_progress)
        .expect("first restore");
    let second = sandbox
        .restore_copy(&reservation, &source, &cancel, &fd_io::no_progress)
        .expect("second restore");

    assert_ne!(
        first.path().as_path(),
        second.path().as_path(),
        "each restore gets its own file; nothing is ever written over"
    );
    assert!(first.path().as_path().exists());
    assert!(second.path().as_path().exists());
}

#[test]
fn a_restored_copy_keeps_its_extension_so_tools_can_identify_it() {
    let fixture = common::Fixture::build();
    let support = common::app_support();
    let root = ReadOnlyRoot::open(fixture.path()).expect("open root");
    let sandbox = Sandbox::create(support.path(), small_sandbox_config()).expect("sandbox");

    let source = root
        .resolve(Path::new("documents/nested/deep/notes.md"))
        .expect("resolve");
    let reservation = sandbox.reserve(1024).expect("reserve");
    let copy = sandbox
        .restore_copy(
            &reservation,
            &source,
            &CancelToken::new(),
            &fd_io::no_progress,
        )
        .expect("restore");

    // `qlmanage` and `ffmpeg` both dispatch on the extension during Phase 2
    // verification, so losing it would silently weaken every level-2 check.
    assert_eq!(
        copy.path().as_path().extension().and_then(|e| e.to_str()),
        Some("md"),
        "restored copies must keep their extension"
    );
}

#[test]
fn purging_unlinks_a_symlink_without_touching_what_it_points_at() {
    let outside = tempfile::tempdir().expect("outside dir");
    let precious = outside.path().join("precious.txt");
    common::write_file(&precious, b"a file that must survive a purge");

    let support = common::app_support();
    let sandbox = Sandbox::create(support.path(), small_sandbox_config()).expect("sandbox");

    let link: PathBuf = Path::new(&sandbox.display()).join("link-to-precious");
    common::symlink(&precious, &link);

    let report = sandbox.purge().expect("purge");

    assert!(!link.exists(), "the symlink itself must be removed");
    assert!(
        precious.exists(),
        "CRITICAL: purge followed a symlink out of the sandbox and deleted its target"
    );
    assert_eq!(
        std::fs::read(&precious).expect("read"),
        b"a file that must survive a purge",
        "the target's contents must be untouched"
    );
    assert_eq!(report.errors, 0);
}

#[test]
fn purging_deletes_nested_content_and_leaves_the_root_in_place() {
    let support = common::app_support();
    let sandbox = Sandbox::create(support.path(), small_sandbox_config()).expect("sandbox");
    let root = PathBuf::from(sandbox.display());

    common::write_file(&root.join("a.bin"), &[7u8; 4096]);
    common::write_file(&root.join("nested/deeper/b.bin"), &[9u8; 2048]);

    let report = sandbox.purge().expect("purge");

    assert_eq!(report.files_deleted, 2);
    assert_eq!(report.dirs_deleted, 2);
    assert_eq!(report.bytes_freed, 6144);
    assert_eq!(report.errors, 0);
    assert_eq!(sandbox.usage().expect("usage"), 0);
    assert!(root.is_dir(), "the sandbox root itself stays");
}

#[test]
fn the_sandbox_root_is_resolved_under_the_canonicalized_prefix() {
    let support = common::app_support();
    let elsewhere = tempfile::tempdir().expect("elsewhere");

    // Application Support reached through a symlink. The prefix is
    // canonicalized on entry, so the sandbox lands under where the symlink
    // actually points, and the recorded root reflects that rather than the
    // path the caller typed.
    let fake_support = support.path().join("Application Support");
    common::symlink(elsewhere.path(), &fake_support);

    let sandbox = Sandbox::create(&fake_support, small_sandbox_config()).expect("sandbox");
    let root = PathBuf::from(sandbox.display());
    let canonical_elsewhere = elsewhere.path().canonicalize().expect("canonicalize");

    assert!(
        root.starts_with(&canonical_elsewhere),
        "the sandbox root must sit under the canonicalized prefix, not the symlink path"
    );
    assert!(root.ends_with("restore-sandbox"));
}

#[test]
fn a_sandbox_directory_replaced_by_a_symlink_is_refused() {
    let support = common::app_support();
    let elsewhere = tempfile::tempdir().expect("elsewhere");

    // Someone plants a symlink where the sandbox directory belongs, pointing at
    // a directory full of real data. Adopting it would make every purge delete
    // that data. `ensure_dir` uses `symlink_metadata`, so a symlink is not a
    // directory and creation refuses outright.
    common::symlink(elsewhere.path(), &support.path().join("restore-sandbox"));

    let result = Sandbox::create(support.path(), small_sandbox_config());
    assert!(
        matches!(result, Err(IoError::NotADirectory { .. })),
        "a symlinked sandbox directory must be refused, got {result:?}"
    );
    assert!(
        elsewhere.path().exists(),
        "and nothing about the target is disturbed"
    );
}

#[test]
#[allow(clippy::disallowed_methods)] // locks a directory to force the delete to fail
fn a_copy_that_cannot_be_deleted_is_counted_as_left_over() {
    use std::os::unix::fs::PermissionsExt;

    let source = tempfile::tempdir().expect("temp");
    let file = source.path().join("keep.txt");
    common::write_file(&file, b"contents");
    let support = common::app_support();
    let sandbox = Sandbox::create(
        support.path(),
        SandboxConfig {
            cap_bytes: 1024 * 1024,
            free_space_floor_bytes: 1024,
        },
    )
    .expect("sandbox");
    assert_eq!(sandbox.leftover_files(), 0);

    let root = ReadOnlyRoot::open(source.path()).expect("root");
    let from = root
        .resolve(std::path::Path::new("keep.txt"))
        .expect("resolve");
    let reservation = sandbox.reserve(8).expect("reserve");
    let copy = sandbox
        .restore_copy(
            &reservation,
            &from,
            &CancelToken::new(),
            &fd_io::no_progress,
        )
        .expect("restore");

    let locked = std::path::PathBuf::from(sandbox.display());
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).expect("lock");
    drop(copy);
    let leftover = sandbox.leftover_files();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).expect("unlock");

    assert_eq!(leftover, 1);
}
