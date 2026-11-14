//! The audited write surface.
//!
//! **Four functions. Nothing else in FireDrill writes to a filesystem.**
//!
//! These are the only places in the entire workspace carrying
//! `#[allow(clippy::disallowed_methods)]`. `tests/no_write_api.rs` asserts that
//! the count is exactly four and that all four live in this file, so adding a
//! fifth write path anywhere turns a test red rather than passing silently.
//!
//! Every caller is inside `crate::sandbox` or `crate::appdir`, both of which
//! containment-check the path before calling in here. Nothing in this module
//! validates anything itself — that is the callers' job, and keeping this file
//! free of logic is what makes it auditable at a glance.

use std::fs::File;
use std::path::Path;

/// Create a directory and its parents.
#[allow(clippy::disallowed_methods)]
pub(crate) fn create_dir_all(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)
}

/// Create a file, failing if it already exists.
///
/// `File::create_new` is `O_CREAT | O_EXCL | O_WRONLY`, so "never restore over
/// an existing file" is enforced by the kernel rather than by a prior
/// `exists()` check that could race.
#[allow(clippy::disallowed_methods)]
pub(crate) fn create_new_file(path: &Path) -> std::io::Result<File> {
    File::create_new(path)
}

/// Delete one file.
#[allow(clippy::disallowed_methods)]
pub(crate) fn remove_file(path: &Path) -> std::io::Result<()> {
    std::fs::remove_file(path)
}

/// Delete one empty directory.
///
/// Note the absence of `remove_dir_all`: sandbox cleanup walks and deletes leaf
/// by leaf, re-verifying containment for every single path, so no recursive
/// delete can ever be pointed at the wrong root.
#[allow(clippy::disallowed_methods)]
pub(crate) fn remove_dir(path: &Path) -> std::io::Result<()> {
    std::fs::remove_dir(path)
}
