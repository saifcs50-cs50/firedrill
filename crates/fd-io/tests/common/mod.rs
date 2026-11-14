//! Fixture construction for the fd-io test suite.
//!
//! This module writes to disk, so it carries the allow that production code may
//! not. `tests/no_write_api.rs` counts allows in `src/` directories only, and
//! separately asserts that no production file outside `raw.rs` has one — test
//! fixtures needing to create files is expected; production code needing to is
//! the thing being guarded against.
#![allow(clippy::disallowed_methods)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// A fixture tree covering the shapes that trip naive filesystem code: nested
/// directories, an empty file, a multi-chunk file, spaces, non-ASCII names,
/// hidden entries, and a symlink.
pub struct Fixture {
    pub dir: tempfile::TempDir,
}

impl Fixture {
    pub fn build() -> Self {
        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dir.path();

        write_file(
            &root.join("documents/report.txt"),
            b"quarterly report, do not lose",
        );
        write_file(
            &root.join("documents/nested/deep/notes.md"),
            b"# notes\n\nnested deeply\n",
        );
        write_file(&root.join("media/empty.bin"), b"");
        write_file(&root.join("media/space name.txt"), b"a name with spaces");
        write_file(
            &root.join("media/\u{fc}n\u{ef}code.txt"),
            "n\u{f6}n-ascii".as_bytes(),
        );
        write_file(&root.join(".hidden/secret.txt"), b"hidden but still ours");

        // 1.5 MB exercises the multi-chunk path in both the hasher and the
        // sandbox copier, whose chunk size is 1 MB.
        let mut large = Vec::with_capacity(1_500_000);
        for i in 0..1_500_000u32 {
            large.push((i % 251) as u8);
        }
        write_file(&root.join("media/clip.bin"), &large);

        symlink(
            &root.join("documents/report.txt"),
            &root.join("link-to-report"),
        );

        Self { dir }
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }
}

/// A separate directory standing in for Application Support, so tests never
/// touch the real one.
pub fn app_support() -> tempfile::TempDir {
    tempfile::tempdir().expect("create app support dir")
}

pub fn write_file(path: &PathBuf, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dir");
    }
    let mut file = fs::File::create(path).expect("create file");
    file.write_all(bytes).expect("write file");
}

/// Create a symlink for a fixture.
///
/// Kept here rather than inline in each test so that every filesystem write in
/// the fd-io test suite lives in this one module, mirroring how every write in
/// production lives in `raw.rs`.
pub fn symlink(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).expect("create symlink");
}
