//! Sources and backup destinations — readable, never writable.
//!
//! # Safety layer 1: direction is encoded in the type system
//!
//! A [`SourcePath`] is the only way to name a file on a source or a backup
//! destination, and it can only be produced by a [`ReadOnlyRoot`]. It
//! deliberately implements **none** of `AsRef<Path>`, `Deref<Target = Path>`,
//! or `Into<PathBuf>`, because the moment it does, `fs::remove_file(&src)`
//! compiles. There is no function in this crate that takes a `SourcePath` and
//! writes, and there is no conversion from `SourcePath` to
//! [`SandboxPath`](crate::sandbox::SandboxPath) in either direction.
//!
//! [`ReadOnlyFile`] implements `Read + Seek` and not `Write`, and never exposes
//! the `File` it wraps, so even a leaked handle has no write path.
//!
//! This makes mutating a source **impossible by accident**. Layers 2, 3 and 4
//! (see `clippy.toml`, `scripts/check-write-calls.sh`, and
//! `tests/readonly_canary.rs`) make it impossible *silently*.

use crate::cancel::CancelToken;
use crate::error::IoError;
use std::borrow::Cow;
use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

/// A directory subtree that FireDrill may read and may never modify.
///
/// Construction canonicalizes the path, so every [`SourcePath`] derived from it
/// is already symlink-resolved and can be containment-checked cheaply.
#[derive(Debug, Clone)]
pub struct ReadOnlyRoot {
    canonical: PathBuf,
}

impl ReadOnlyRoot {
    /// Open a directory as a read-only root.
    ///
    /// Fails if the path does not exist or is not a directory. Does not create
    /// anything — a root that is not there is an error, never an invitation.
    pub fn open(path: &Path) -> Result<Self, IoError> {
        let canonical = path.canonicalize().map_err(|e| IoError::from_os(path, e))?;
        let meta = std::fs::metadata(&canonical).map_err(|e| IoError::from_os(&canonical, e))?;
        if !meta.is_dir() {
            return Err(IoError::NotADirectory {
                path: canonical.display().to_string(),
            });
        }
        Ok(Self { canonical })
    }

    /// The root itself, as a source path.
    pub fn as_source(&self) -> SourcePath {
        SourcePath(self.canonical.clone())
    }

    /// For display and persistence only.
    pub fn display(&self) -> DisplayPath<'_> {
        DisplayPath(&self.canonical)
    }

    /// Resolve a path inside this root.
    ///
    /// Accepts either a relative path or an absolute one already inside the
    /// root. The result is canonicalized and then verified to still be under
    /// the root, which is what defeats `..` traversal and symlinks pointing out
    /// of the tree — the check happens *after* resolution, when it is real.
    pub fn resolve(&self, path: &Path) -> Result<SourcePath, IoError> {
        let joined = if path.is_absolute() {
            path.to_path_buf()
        } else {
            if path.components().any(|c| matches!(c, Component::ParentDir)) {
                return Err(IoError::OutsideRoot {
                    path: path.display().to_string(),
                    root: self.canonical.display().to_string(),
                });
            }
            self.canonical.join(path)
        };

        let canonical = joined
            .canonicalize()
            .map_err(|e| IoError::from_os(&joined, e))?;
        if !canonical.starts_with(&self.canonical) {
            return Err(IoError::OutsideRoot {
                path: canonical.display().to_string(),
                root: self.canonical.display().to_string(),
            });
        }
        Ok(SourcePath(canonical))
    }

    /// Walk the tree, depth-first, without following symlinks out of it.
    ///
    /// The iterator checks `cancel` before every entry, so a walk over a slow
    /// network mount stops promptly.
    pub fn walk(&self, options: WalkOptions, cancel: &CancelToken) -> WalkIter {
        let mut builder = walkdir::WalkDir::new(&self.canonical).follow_links(false);
        if let Some(depth) = options.max_depth {
            builder = builder.max_depth(depth);
        }
        WalkIter {
            inner: builder.into_iter(),
            options,
            cancel: cancel.clone(),
            finished: false,
        }
    }
}

/// An opaque, canonical path to a file or directory on a source or backup.
///
/// See the module docs for why this type is deliberately hard to turn back into
/// a `Path`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SourcePath(PathBuf);

impl SourcePath {
    pub(crate) fn from_canonical(path: PathBuf) -> Self {
        Self(path)
    }

    /// Read access for this crate only. Not public, and never will be.
    pub(crate) fn as_path(&self) -> &Path {
        &self.0
    }

    /// Render for the UI, logs, and database storage.
    ///
    /// Returns a wrapper that implements `Display` and nothing else. Getting a
    /// `&str` out of it takes a deliberate `.to_string()`, which is exactly the
    /// friction this type exists to create.
    pub fn display(&self) -> DisplayPath<'_> {
        DisplayPath(&self.0)
    }

    /// The final component, if there is one.
    pub fn file_name(&self) -> Option<Cow<'_, str>> {
        self.0.file_name().map(|n| n.to_string_lossy())
    }

    /// The lowercased extension, if there is one. Used to route verification.
    pub fn extension(&self) -> Option<String> {
        self.0
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
    }

    /// The containing directory, for display only.
    pub fn parent_display(&self) -> Option<DisplayPath<'_>> {
        self.0.parent().map(DisplayPath)
    }

    /// Path relative to `root`, for display only.
    pub fn relative_display(&self, root: &ReadOnlyRoot) -> Option<DisplayPath<'_>> {
        self.0.strip_prefix(&root.canonical).ok().map(DisplayPath)
    }
}

/// A path rendered for humans. Implements `Display` and deliberately not
/// `AsRef<Path>`.
#[derive(Debug, Clone, Copy)]
pub struct DisplayPath<'a>(&'a Path);

impl fmt::Display for DisplayPath<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.display())
    }
}

/// Metadata about a source entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Meta {
    pub size: u64,
    pub mtime: SystemTime,
    pub inode: u64,
    pub mode: u32,
    pub is_dir: bool,
    pub is_file: bool,
    pub is_symlink: bool,
}

impl Meta {
    fn from_metadata(m: &std::fs::Metadata) -> Self {
        Self {
            size: m.len(),
            mtime: m.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            inode: m.ino(),
            mode: m.mode(),
            is_dir: m.is_dir(),
            is_file: m.is_file(),
            is_symlink: m.file_type().is_symlink(),
        }
    }
}

/// Stat a source path without following a final symlink.
pub fn stat(path: &SourcePath) -> Result<Meta, IoError> {
    let m = std::fs::symlink_metadata(path.as_path())
        .map_err(|e| IoError::from_os(path.as_path(), e))?;
    Ok(Meta::from_metadata(&m))
}

/// Open a source file for reading.
///
/// Uses `File::open`, which is `O_RDONLY` at the syscall level, so the kernel
/// itself rejects a write on this descriptor even before our types do.
pub fn open_read(path: &SourcePath) -> Result<ReadOnlyFile, IoError> {
    let file = File::open(path.as_path()).map_err(|e| IoError::from_os(path.as_path(), e))?;
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    Ok(ReadOnlyFile { inner: file, len })
}

/// A readable, non-writable handle to a source file.
///
/// Implements `Read + Seek`. Does not implement `Write`, and does not expose
/// the underlying `File`.
#[derive(Debug)]
pub struct ReadOnlyFile {
    inner: File,
    len: u64,
}

impl ReadOnlyFile {
    /// Size in bytes at the time the handle was opened.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether the file was empty at open time.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Read for ReadOnlyFile {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.inner.read(buf)
    }
}

impl Seek for ReadOnlyFile {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// What to include in a walk.
#[derive(Debug, Clone, Default)]
pub struct WalkOptions {
    /// Maximum depth below the root. `None` means unlimited.
    pub max_depth: Option<usize>,
    /// Yield directory entries as well as files.
    pub include_dirs: bool,
    /// Yield dot-files and dot-directories.
    pub include_hidden: bool,
    /// Skip files smaller than this.
    pub min_size: Option<u64>,
}

impl WalkOptions {
    /// Files only, no hidden entries, unlimited depth.
    pub fn files() -> Self {
        Self::default()
    }

    pub fn with_max_depth(mut self, depth: usize) -> Self {
        self.max_depth = Some(depth);
        self
    }

    pub fn with_dirs(mut self) -> Self {
        self.include_dirs = true;
        self
    }

    pub fn with_hidden(mut self) -> Self {
        self.include_hidden = true;
        self
    }

    pub fn with_min_size(mut self, bytes: u64) -> Self {
        self.min_size = Some(bytes);
        self
    }
}

/// One entry produced by a walk.
#[derive(Debug, Clone)]
pub struct Entry {
    pub path: SourcePath,
    pub meta: Meta,
}

/// A cancellable, symlink-safe directory walk.
///
/// Errors on individual entries are yielded rather than aborting the walk: an
/// unreadable subdirectory in someone's home folder must not abandon the scan
/// of everything else.
pub struct WalkIter {
    inner: walkdir::IntoIter,
    options: WalkOptions,
    cancel: CancelToken,
    finished: bool,
}

impl fmt::Debug for WalkIter {
    // `walkdir::IntoIter` is not `Debug`, so this is written by hand rather
    // than dropping the crate-wide `missing_debug_implementations` warning.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WalkIter")
            .field("options", &self.options)
            .field("cancelled", &self.cancel.is_cancelled())
            .field("finished", &self.finished)
            .finish_non_exhaustive()
    }
}

impl Iterator for WalkIter {
    type Item = Result<Entry, IoError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        loop {
            if self.cancel.is_cancelled() {
                self.finished = true;
                return Some(Err(IoError::Cancelled));
            }

            let entry = match self.inner.next() {
                None => {
                    self.finished = true;
                    return None;
                }
                Some(Ok(e)) => e,
                Some(Err(e)) => {
                    let path = e.path().map(Path::to_path_buf).unwrap_or_default();
                    let io = e
                        .into_io_error()
                        .unwrap_or_else(|| std::io::Error::other("directory walk failed"));
                    return Some(Err(IoError::from_os(&path, io)));
                }
            };

            let is_hidden =
                entry.file_name().to_string_lossy().starts_with('.') && entry.depth() > 0;
            if is_hidden && !self.options.include_hidden {
                if entry.file_type().is_dir() {
                    self.inner.skip_current_dir();
                }
                continue;
            }

            let metadata = match entry.metadata() {
                Ok(m) => m,
                Err(e) => {
                    let path = entry.path().to_path_buf();
                    let io = e
                        .into_io_error()
                        .unwrap_or_else(|| std::io::Error::other("stat failed"));
                    return Some(Err(IoError::from_os(&path, io)));
                }
            };
            let meta = Meta::from_metadata(&metadata);

            if meta.is_dir && !self.options.include_dirs {
                continue;
            }
            if meta.is_file {
                if let Some(min) = self.options.min_size {
                    if meta.size < min {
                        continue;
                    }
                }
            }

            return Some(Ok(Entry {
                path: SourcePath::from_canonical(entry.path().to_path_buf()),
                meta,
            }));
        }
    }
}
