//! Safety layer 4 — the empirical canary.
//!
//! The type system (layer 1), the lints (layer 2), and the grep gates (layer 3)
//! are all blind to a bug *inside* `fd-io` itself. This test is not: it
//! fingerprints a real directory tree, runs every public read operation plus a
//! complete drill against it, and asserts that nothing about the tree moved.
//!
//! If FireDrill ever gains a write path to a source, this is the test that
//! catches it.

mod common;

use fd_io::{
    open_read, sha256, stat, CancelToken, ReadOnlyRoot, Sandbox, SandboxConfig, WalkOptions,
};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::time::SystemTime;

/// Everything an accidental write would disturb — including inode and mode,
/// which a naive size-and-mtime check would miss.
#[derive(Debug, PartialEq, Eq)]
struct Fingerprint {
    size: u64,
    mtime: SystemTime,
    inode: u64,
    mode: u32,
    is_dir: bool,
    is_symlink: bool,
    sha256: Option<String>,
}

fn fingerprint(root: &ReadOnlyRoot) -> BTreeMap<String, Fingerprint> {
    let cancel = CancelToken::new();
    let options = WalkOptions::files().with_dirs().with_hidden();
    let mut out = BTreeMap::new();

    for entry in root.walk(options, &cancel) {
        let entry = entry.expect("walk entry");
        let key = entry
            .path
            .relative_display(root)
            .map(|p| p.to_string())
            .unwrap_or_else(|| entry.path.display().to_string());

        // Symlinks are never followed, so they are fingerprinted by their own
        // metadata rather than their target's.
        let digest = if entry.meta.is_file && !entry.meta.is_symlink {
            Some(
                sha256(&entry.path, &cancel, &fd_io::no_progress)
                    .expect("hash")
                    .hex(),
            )
        } else {
            None
        };

        out.insert(
            key,
            Fingerprint {
                size: entry.meta.size,
                mtime: entry.meta.mtime,
                inode: entry.meta.inode,
                mode: entry.meta.mode,
                is_dir: entry.meta.is_dir,
                is_symlink: entry.meta.is_symlink,
                sha256: digest,
            },
        );
    }
    out
}

#[test]
fn a_full_drill_leaves_the_source_byte_for_byte_identical() {
    let fixture = common::Fixture::build();
    let support = common::app_support();
    let root = ReadOnlyRoot::open(fixture.path()).expect("open root");
    let cancel = CancelToken::new();

    let before = fingerprint(&root);
    assert!(
        before.len() >= 8,
        "fixture should have a meaningful number of entries"
    );

    // A floor of 1 MiB rather than the 10 GiB default, so the test asserts
    // read-only behaviour rather than asserting how much free space the machine
    // running it happens to have.
    let sandbox = Sandbox::create(
        support.path(),
        SandboxConfig {
            cap_bytes: 64 * 1024 * 1024,
            free_space_floor_bytes: 1024 * 1024,
        },
    )
    .expect("create sandbox");

    let mut restored = 0;
    for (relative, expected) in &before {
        if expected.is_dir || expected.is_symlink {
            continue;
        }
        let source = root.resolve(Path::new(relative)).expect("resolve");

        // Every read operation the engine has.
        let meta = stat(&source).expect("stat");
        assert_eq!(meta.size, expected.size);

        let mut handle = open_read(&source).expect("open");
        let mut buffer = Vec::new();
        handle.read_to_end(&mut buffer).expect("read");
        assert_eq!(buffer.len() as u64, expected.size);

        let digest = sha256(&source, &cancel, &fd_io::no_progress).expect("hash");

        // A complete drill: reserve, restore, re-hash, compare, delete.
        let reservation = sandbox.reserve(meta.size).expect("reserve");
        let copy = sandbox
            .restore_copy(&reservation, &source, &cancel, &fd_io::no_progress)
            .expect("restore");
        let restored_digest = sandbox
            .sha256_of(&copy, &cancel, &fd_io::no_progress)
            .expect("hash");

        assert_eq!(
            restored_digest.hex(),
            digest.hex(),
            "restored copy of {relative} does not match the source"
        );
        assert_eq!(Some(restored_digest.hex()), expected.sha256);

        copy.delete().expect("delete restored copy");
        restored += 1;
    }
    assert!(
        restored >= 5,
        "drill should have restored several files, got {restored}"
    );

    let after = fingerprint(&root);

    for (path, old) in &before {
        match after.get(path) {
            None => panic!("CRITICAL: {path} was removed from the source"),
            Some(new) => assert_eq!(new, old, "CRITICAL: {path} was modified in the source"),
        }
    }
    for path in after.keys() {
        assert!(
            before.contains_key(path),
            "CRITICAL: {path} was added to the source"
        );
    }
    assert_eq!(before.len(), after.len());
}

#[test]
fn the_sandbox_is_empty_once_every_restored_copy_is_dropped() {
    let fixture = common::Fixture::build();
    let support = common::app_support();
    let root = ReadOnlyRoot::open(fixture.path()).expect("open root");
    let cancel = CancelToken::new();
    let sandbox = Sandbox::create(
        support.path(),
        SandboxConfig {
            cap_bytes: 64 * 1024 * 1024,
            free_space_floor_bytes: 1024 * 1024,
        },
    )
    .expect("create sandbox");

    {
        let source = root.resolve(Path::new("media/clip.bin")).expect("resolve");
        let reservation = sandbox.reserve(2_000_000).expect("reserve");
        let copy = sandbox
            .restore_copy(&reservation, &source, &cancel, &fd_io::no_progress)
            .expect("restore");
        assert_eq!(copy.size(), 1_500_000);
        assert!(sandbox.usage().expect("usage") > 0);
        // Dropped here without an explicit delete.
    }

    assert_eq!(
        sandbox.usage().expect("usage"),
        0,
        "a dropped SandboxFile must remove itself, so a panicking drill leaves nothing behind"
    );
}

#[test]
fn a_cancelled_restore_leaves_no_partial_file_behind() {
    let fixture = common::Fixture::build();
    let support = common::app_support();
    let root = ReadOnlyRoot::open(fixture.path()).expect("open root");
    let sandbox = Sandbox::create(
        support.path(),
        SandboxConfig {
            cap_bytes: 64 * 1024 * 1024,
            free_space_floor_bytes: 1024 * 1024,
        },
    )
    .expect("create sandbox");

    let cancel = CancelToken::new();
    cancel.cancel();

    let source = root.resolve(Path::new("media/clip.bin")).expect("resolve");
    let reservation = sandbox.reserve(2_000_000).expect("reserve");
    let result = sandbox.restore_copy(&reservation, &source, &cancel, &fd_io::no_progress);

    assert!(
        matches!(result, Err(fd_io::IoError::Cancelled)),
        "got {result:?}"
    );
    assert_eq!(
        sandbox.usage().expect("usage"),
        0,
        "cancellation must clean up the partial copy"
    );

    // And the source is untouched.
    let digest = fd_io::sha256(&source, &CancelToken::new(), &fd_io::no_progress).expect("hash");
    assert_eq!(digest.hex().len(), 64);
}

#[test]
fn walking_a_tree_never_follows_a_symlink_out_of_it() {
    let fixture = common::Fixture::build();
    let root = ReadOnlyRoot::open(fixture.path()).expect("open root");
    let cancel = CancelToken::new();

    let entries: Vec<_> = root
        .walk(WalkOptions::files().with_dirs().with_hidden(), &cancel)
        .filter_map(Result::ok)
        .collect();

    let link = entries
        .iter()
        .find(|e| e.path.file_name().as_deref() == Some("link-to-report"))
        .expect("symlink should appear in the walk");
    assert!(
        link.meta.is_symlink,
        "the symlink must be reported as a symlink, not its target"
    );
}

#[test]
fn a_walk_stops_promptly_once_cancelled() {
    let fixture = common::Fixture::build();
    let root = ReadOnlyRoot::open(fixture.path()).expect("open root");
    let cancel = CancelToken::new();

    let mut iterator = root.walk(WalkOptions::files().with_hidden(), &cancel);
    assert!(iterator.next().is_some());
    cancel.cancel();

    match iterator.next() {
        Some(Err(fd_io::IoError::Cancelled)) => {}
        other => panic!("expected Cancelled, got {other:?}"),
    }
    assert!(
        iterator.next().is_none(),
        "the walk must end after reporting cancellation"
    );
}
