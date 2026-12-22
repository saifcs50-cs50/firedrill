//! The restore sandbox: the only writable surface in FireDrill.
//!
//! Restores land here and nowhere else. Never in place, never over an existing
//! file, never without a free-space check first, and never left behind.
//!
//! # The deliberate asymmetry
//!
//! [`SandboxPath`] *does* expose [`SandboxPath::as_path`], because restored
//! copies must be handed to `ffmpeg` and `qlmanage` by path. [`SourcePath`]
//! never will. That asymmetry is the design: the type you can hand to a tool is
//! precisely the type that lives inside a directory FireDrill owns.

use crate::cancel::{CancelToken, Progress};
use crate::error::{IoError, SpaceError};
use crate::hash::Digest;
use crate::source::{self, SourcePath};
use crate::{appdir, hash, raw, space};
use std::fmt;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Directory name under Application Support. Also used as a purge guard: the
/// sandbox root must end with this, so `purge` can never be aimed elsewhere.
pub const SANDBOX_DIR_NAME: &str = "restore-sandbox";

/// Default free-space floor. A drill aborts rather than pushing the volume
/// below this. Configurable, per the safety rules.
pub const DEFAULT_FREE_SPACE_FLOOR_BYTES: u64 = 10 * 1024 * 1024 * 1024;

/// Default cap on total sandbox size.
pub const DEFAULT_SANDBOX_CAP_BYTES: u64 = 8 * 1024 * 1024 * 1024;

/// Copy chunk size, matching the hasher so cancellation granularity is uniform.
const CHUNK_BYTES: usize = 1024 * 1024;

/// Monotonic counter making restored file names unique within a process run.
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Sandbox limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SandboxConfig {
    /// Maximum total bytes the sandbox may hold at once.
    pub cap_bytes: u64,
    /// Abort if a restore would leave the volume with less than this free.
    pub free_space_floor_bytes: u64,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            cap_bytes: DEFAULT_SANDBOX_CAP_BYTES,
            free_space_floor_bytes: DEFAULT_FREE_SPACE_FLOOR_BYTES,
        }
    }
}

/// A size-capped, self-cleaning directory that FireDrill owns outright.
#[derive(Debug, Clone)]
pub struct Sandbox {
    root: PathBuf,
    /// The sandbox root must live under this. Checked on every destructive op.
    guard_prefix: PathBuf,
    config: SandboxConfig,
}

impl Sandbox {
    /// Create (or adopt) the sandbox under an Application Support directory.
    pub fn create(app_support: &Path, config: SandboxConfig) -> Result<Self, IoError> {
        let guard_prefix = app_support
            .canonicalize()
            .map_err(|e| IoError::from_os(app_support, e))?;
        let root = guard_prefix.join(SANDBOX_DIR_NAME);
        appdir::ensure_dir(&root)?;
        let root = root
            .canonicalize()
            .map_err(|e| IoError::from_os(&root, e))?;

        // Canonicalization can move the root if Application Support is itself a
        // symlink, so re-verify rather than trusting the join.
        if !root.starts_with(&guard_prefix) {
            return Err(IoError::SandboxMisplaced {
                root: root.display().to_string(),
                required_prefix: guard_prefix.display().to_string(),
            });
        }
        Ok(Self {
            root,
            guard_prefix,
            config,
        })
    }

    /// The sandbox root, for display only.
    pub fn display(&self) -> String {
        self.root.display().to_string()
    }

    /// The configured limits.
    pub fn config(&self) -> SandboxConfig {
        self.config
    }

    /// Total bytes currently held in the sandbox.
    pub fn usage(&self) -> Result<u64, IoError> {
        let mut total = 0u64;
        for entry in walkdir::WalkDir::new(&self.root).follow_links(false) {
            let entry = match entry {
                Ok(e) => e,
                Err(_) => continue,
            };
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    total = total.saturating_add(meta.len());
                }
            }
        }
        Ok(total)
    }

    /// Restored copies still on disk. Anything above zero between drills means
    /// a delete failed or a run was killed; `purge` removes them.
    pub fn leftover_files(&self) -> u64 {
        walkdir::WalkDir::new(&self.root)
            .follow_links(false)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|entry| !entry.file_type().is_dir())
            .count() as u64
    }

    /// Free space on the volume holding the sandbox.
    pub fn free_space(&self) -> Result<u64, SpaceError> {
        Ok(space::volume_space(&self.root)?.available_bytes)
    }

    /// Reserve capacity before any bytes move.
    ///
    /// This is the pre-flight check the safety rules require: it consults both
    /// the sandbox cap and the volume's free space, and returns the actual
    /// numbers in the error so the UI can say *why* a drill will not run rather
    /// than just that it failed.
    pub fn reserve(&self, needed_bytes: u64) -> Result<Reservation, SpaceError> {
        let in_use = self.usage().unwrap_or(0);
        if in_use.saturating_add(needed_bytes) > self.config.cap_bytes {
            return Err(SpaceError::OverCap {
                in_use_bytes: in_use,
                needed_bytes,
                cap_bytes: self.config.cap_bytes,
            });
        }

        let free = self.free_space()?;
        if free.saturating_sub(needed_bytes) < self.config.free_space_floor_bytes {
            return Err(SpaceError::BelowFloor {
                free_bytes: free,
                needed_bytes,
                floor_bytes: self.config.free_space_floor_bytes,
            });
        }

        Ok(Reservation {
            bytes: needed_bytes,
        })
    }

    /// Copy a source file into the sandbox.
    ///
    /// Requires a [`Reservation`], so this cannot be reached without the
    /// free-space check having passed. Creates with `O_EXCL`, then re-verifies
    /// that the *created* path is still inside the sandbox; checking after
    /// creation is what catches a symlink planted between check and use.
    ///
    /// On cancellation or any error the partial file is removed before
    /// returning, so a failed drill leaves nothing behind.
    pub fn restore_copy(
        &self,
        reservation: &Reservation,
        from: &SourcePath,
        cancel: &CancelToken,
        progress: Progress<'_>,
    ) -> Result<SandboxFile, IoError> {
        let meta = source::stat(from)?;
        if meta.size > reservation.bytes {
            return Err(IoError::ReservationExceeded {
                reserved: reservation.bytes,
                needed: meta.size,
            });
        }

        let target = self.root.join(self.unique_name(from));
        let mut writer = raw::create_new_file(&target).map_err(|e| IoError::from_os(&target, e))?;

        // Verify containment of the path that now actually exists.
        let canonical = match target.canonicalize() {
            Ok(c) => c,
            Err(e) => {
                remove_or_warn(&target);
                return Err(IoError::from_os(&target, e));
            }
        };
        if !canonical.starts_with(&self.root) {
            remove_or_warn(&target);
            return Err(IoError::SandboxEscape {
                path: canonical.display().to_string(),
                root: self.root.display().to_string(),
            });
        }

        match copy_stream(from, &mut writer, &canonical, cancel, progress) {
            Ok(size) => Ok(SandboxFile {
                path: SandboxPath(canonical),
                size,
                released: false,
            }),
            Err(e) => {
                drop(writer);
                remove_or_warn(&canonical);
                Err(e)
            }
        }
    }

    /// Hash a restored copy.
    pub fn sha256_of(
        &self,
        file: &SandboxFile,
        cancel: &CancelToken,
        progress: Progress<'_>,
    ) -> Result<Digest, IoError> {
        hash::sha256_at(file.path.as_path(), cancel, progress)
    }

    /// Delete everything in the sandbox, leaf by leaf.
    ///
    /// Refuses to run unless the root is under the guard prefix *and* is named
    /// [`SANDBOX_DIR_NAME`], and re-verifies containment for every individual
    /// path before deleting it. There is no recursive delete anywhere in
    /// FireDrill for exactly this reason.
    pub fn purge(&self) -> Result<PurgeReport, IoError> {
        self.assert_purgeable()?;

        let mut report = PurgeReport::default();
        let mut directories: Vec<PathBuf> = Vec::new();

        for entry in walkdir::WalkDir::new(&self.root)
            .contents_first(true)
            .follow_links(false)
        {
            let entry = match entry {
                Ok(e) => e,
                Err(_) => {
                    report.errors += 1;
                    continue;
                }
            };
            let path = entry.path();

            // Per-path containment check. Not redundant: an entry could be a
            // symlink, and we must never follow one out of the sandbox.
            if !path.starts_with(&self.root) {
                report.errors += 1;
                continue;
            }
            if path == self.root {
                continue;
            }

            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(_) => {
                    report.errors += 1;
                    continue;
                }
            };

            if meta.is_dir() {
                directories.push(path.to_path_buf());
                continue;
            }

            // Symlinks are unlinked, never followed. `remove_file` removes the
            // link itself, not its target.
            match raw::remove_file(path) {
                Ok(()) => {
                    report.files_deleted += 1;
                    report.bytes_freed = report.bytes_freed.saturating_add(meta.len());
                }
                Err(_) => report.errors += 1,
            }
        }

        // `contents_first` already yields deepest-first; reverse-sorting by
        // component count makes the ordering explicit rather than incidental.
        directories.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
        for dir in directories {
            if !dir.starts_with(&self.root) || dir == self.root {
                report.errors += 1;
                continue;
            }
            match raw::remove_dir(&dir) {
                Ok(()) => report.dirs_deleted += 1,
                Err(_) => report.errors += 1,
            }
        }

        Ok(report)
    }

    fn assert_purgeable(&self) -> Result<(), IoError> {
        let named_correctly = self
            .root
            .file_name()
            .map(|n| n == SANDBOX_DIR_NAME)
            .unwrap_or(false);
        if !self.root.starts_with(&self.guard_prefix) || !named_correctly {
            return Err(IoError::SandboxMisplaced {
                root: self.root.display().to_string(),
                required_prefix: self
                    .guard_prefix
                    .join(SANDBOX_DIR_NAME)
                    .display()
                    .to_string(),
            });
        }
        Ok(())
    }

    /// Build a collision-free name that preserves the original extension, since
    /// `qlmanage` and `ffmpeg` both dispatch on it during verification.
    fn unique_name(&self, from: &SourcePath) -> String {
        let sequence = SEQUENCE.fetch_add(1, Ordering::SeqCst);
        let original = from
            .file_name()
            .map(|n| n.to_string())
            .unwrap_or_else(|| "restored".to_string());
        let sanitized: String = original
            .chars()
            .map(|c| if c == '/' || c == '\0' { '_' } else { c })
            .take(180)
            .collect();
        format!("{}-{}", sequence, sanitized)
    }
}

/// Best-effort cleanup for paths where there is no error to return (`Drop`, or
/// an earlier error that matters more). A failure is printed rather than
/// swallowed, because it leaves restored data on disk until the next purge.
fn remove_or_warn(path: &Path) {
    if let Err(error) = raw::remove_file(path) {
        eprintln!(
            "firedrill: could not delete restored copy {}: {error}. Run `firedrill sandbox purge`.",
            path.display()
        );
    }
}

fn copy_stream(
    from: &SourcePath,
    writer: &mut std::fs::File,
    target: &Path,
    cancel: &CancelToken,
    progress: Progress<'_>,
) -> Result<u64, IoError> {
    let mut reader = source::open_read(from)?;
    let mut buffer = vec![0u8; CHUNK_BYTES];
    let mut written: u64 = 0;

    loop {
        cancel.check()?;
        let read = reader
            .read(&mut buffer)
            .map_err(|e| IoError::from_os(target, e))?;
        if read == 0 {
            break;
        }
        writer
            .write_all(&buffer[..read])
            .map_err(|e| IoError::from_os(target, e))?;
        written = written.saturating_add(read as u64);
        progress(written);
    }
    writer.flush().map_err(|e| IoError::from_os(target, e))?;
    Ok(written)
}

/// Proof that a free-space and cap check passed. Cannot be constructed outside
/// this module, so [`Sandbox::restore_copy`] is unreachable without one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reservation {
    bytes: u64,
}

impl Reservation {
    /// How many bytes this reservation covers.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

/// A path inside the sandbox. Unlike [`SourcePath`], this one converts to
/// `&Path` on purpose; see the module docs.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SandboxPath(PathBuf);

impl SandboxPath {
    /// The real path, for handing to `ffmpeg`, `qlmanage`, and the hasher.
    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

impl fmt::Display for SandboxPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.display())
    }
}

/// A restored copy. Deletes itself on drop.
///
/// The `Drop` impl is what makes "verify, hash, then delete" hold even when a
/// drill panics or is cancelled halfway through.
#[derive(Debug)]
pub struct SandboxFile {
    path: SandboxPath,
    size: u64,
    released: bool,
}

impl SandboxFile {
    /// Where the copy lives.
    pub fn path(&self) -> &SandboxPath {
        &self.path
    }

    /// Bytes actually written.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// Delete now and report whether it worked, rather than relying on `Drop`,
    /// which can only swallow errors.
    pub fn delete(mut self) -> Result<(), IoError> {
        self.released = true;
        raw::remove_file(self.path.as_path()).map_err(|e| IoError::from_os(self.path.as_path(), e))
    }
}

impl Drop for SandboxFile {
    fn drop(&mut self) {
        if !self.released {
            remove_or_warn(self.path.as_path());
        }
    }
}

/// What a purge actually did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PurgeReport {
    pub files_deleted: u64,
    pub dirs_deleted: u64,
    pub bytes_freed: u64,
    /// Entries that could not be removed. Reported, never retried silently.
    pub errors: u64,
}
