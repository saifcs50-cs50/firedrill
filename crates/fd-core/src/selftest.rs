//! The read-only proof, as a reusable operation.
//!
//! Safety layer 4 run against real data rather than a fixture. It fingerprints
//! a directory, performs a complete drill over it (walk, stat, hash, restore
//! into the sandbox, re-hash, compare, delete), then fingerprints again and
//! reports whether anything moved.
//!
//! Lives here rather than in the CLI so the terminal and the UI run the *same*
//! proof. Two implementations of a safety claim will eventually disagree, and
//! the one you are not looking at is the one that will be wrong.

use fd_io::{CancelToken, IoError, ReadOnlyRoot, Sandbox, SourcePath, SpaceError, WalkOptions};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::time::Instant;

/// How many files one selftest samples.
pub const DEFAULT_MAX_FILES: usize = 400;

/// Files larger than this are left out of a selftest.
pub const DEFAULT_MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Bounds, so pointing a selftest at a 4 TB volume is not a mistake measured in
/// hours. A proof over a representative sample is the product's whole premise.
#[derive(Debug, Clone, Copy)]
pub struct SelftestLimits {
    pub max_files: usize,
    pub max_file_bytes: u64,
}

impl Default for SelftestLimits {
    fn default() -> Self {
        Self {
            max_files: DEFAULT_MAX_FILES,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
        }
    }
}

/// Everything an accidental write would disturb, including inode and mode,
/// which a size-and-mtime check would miss.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Fingerprint {
    size: u64,
    mtime_utc: String,
    inode: u64,
    mode: u32,
    sha256: String,
}

/// Entries the walk could not read. Counted, never discarded.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skipped {
    /// macOS refused access. Usually means Full Disk Access is not granted.
    pub denied: usize,
    /// Anything else: a vanished file, an I/O error on a failing disk.
    pub other: usize,
}

impl Skipped {
    pub fn total(&self) -> usize {
        self.denied + self.other
    }
}

/// The outcome of a selftest.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SelftestReport {
    pub target: String,
    pub files_fingerprinted: usize,
    pub files_restored: usize,
    pub files_verified: usize,
    pub files_mismatched: usize,
    pub bytes_moved: u64,
    pub duration_ms: u64,
    pub throughput_bytes_per_sec: u64,
    pub skipped: Skipped,
    /// Files seen but left out for being over the size limit.
    pub files_too_large: usize,
    /// True when there were more files than the drill samples.
    pub file_limit_reached: bool,
    /// Fingerprinted files that could not be restored into the sandbox.
    pub restores_failed: usize,
    /// True only if every fingerprinted file was byte-for-byte unchanged and
    /// nothing was added or removed.
    pub source_unchanged: bool,
    /// Human-readable descriptions of anything that did change.
    pub differences: Vec<String>,
    /// Bytes still sitting in the sandbox afterwards. Should always be zero.
    pub sandbox_residue: u64,
    /// Set when the drill stopped early: space, cancellation, or a limit.
    pub stopped_early: Option<String>,
    pub engine: String,
}

impl SelftestReport {
    /// Whether this run proves what it set out to prove.
    pub fn passed(&self) -> bool {
        self.source_unchanged
            && self.files_mismatched == 0
            && self.restores_failed == 0
            && self.sandbox_residue == 0
    }

    /// Whether the proof covers only part of the target.
    ///
    /// A partial proof must announce that it is partial; silently narrowing the
    /// claim is the failure mode this whole product is a reaction to.
    pub fn is_partial(&self) -> bool {
        self.skipped.total() > 0
            || self.files_too_large > 0
            || self.file_limit_reached
            || self.restores_failed > 0
            || self.stopped_early.is_some()
    }
}

/// Why a selftest could not run at all.
#[derive(Debug)]
pub enum SelftestError {
    /// The target could not be opened.
    Target(IoError),
    /// Nothing readable was found, and access was denied for `denied` entries.
    AccessDenied { target: String, denied: usize },
    /// The target has no files to verify, and nothing was denied either.
    Empty { target: String },
    /// The sandbox refused before any bytes moved.
    Space(SpaceError),
    /// An unexpected I/O failure.
    Io(IoError),
}

impl fmt::Display for SelftestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Target(e) => write!(f, "{e}"),
            Self::AccessDenied { target, denied } => write!(
                f,
                "cannot read {target}: macOS denied access to {denied} entries. \
                 Grant Full Disk Access in System Settings > Privacy & Security, then try again. \
                 Time Machine destinations lock the entire volume, not just the backup folder."
            ),
            Self::Empty { target } => {
                write!(
                    f,
                    "{target} contains no readable files, so there is nothing to prove"
                )
            }
            Self::Space(e) => write!(f, "{e}"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for SelftestError {}

/// Run the proof.
pub fn run(
    target: &Path,
    sandbox: &Sandbox,
    limits: SelftestLimits,
    cancel: &CancelToken,
) -> Result<SelftestReport, SelftestError> {
    let root = ReadOnlyRoot::open(target).map_err(SelftestError::Target)?;
    let target_display = root.display().to_string();

    let Walked {
        files: before,
        skipped,
        too_large,
        limit_reached,
    } = fingerprint(&root, limits, cancel);

    if before.is_empty() {
        // Never report "nothing to verify" when the truth is "not allowed to
        // look". Those are opposite findings and only one of them is good news.
        return Err(if skipped.denied > 0 {
            SelftestError::AccessDenied {
                target: target_display,
                denied: skipped.denied,
            }
        } else {
            SelftestError::Empty {
                target: target_display,
            }
        });
    }

    let started = Instant::now();
    let mut restored = 0usize;
    let mut verified = 0usize;
    let mut mismatched = 0usize;
    let mut failed = 0usize;
    let mut bytes = 0u64;
    let mut stopped_early = None;

    for (relative, expected) in &before {
        if cancel.is_cancelled() {
            stopped_early = Some("cancelled".to_string());
            break;
        }

        let Ok(source) = root.resolve(Path::new(relative)) else {
            failed += 1;
            continue;
        };

        // Reserve first. No bytes move until the space check has passed.
        let reservation = match sandbox.reserve(expected.size) {
            Ok(r) => r,
            Err(e) => {
                stopped_early = Some(e.to_string());
                break;
            }
        };

        let copy = match sandbox.restore_copy(&reservation, &source, cancel, &fd_io::no_progress) {
            Ok(c) => c,
            Err(IoError::Cancelled) => {
                stopped_early = Some("cancelled".to_string());
                break;
            }
            Err(_) => {
                failed += 1;
                continue;
            }
        };
        restored += 1;
        bytes = bytes.saturating_add(copy.size());

        match sandbox.sha256_of(&copy, cancel, &fd_io::no_progress) {
            Ok(actual) if actual.hex() == expected.sha256 => verified += 1,
            Ok(_) => mismatched += 1,
            Err(IoError::Cancelled) => {
                stopped_early = Some("cancelled".to_string());
                break;
            }
            Err(_) => mismatched += 1,
        }

        // Verify, hash, then delete; the sandbox never accumulates. A failed
        // delete is not ignored for good: it shows up as `sandbox_residue`.
        let _ = copy.delete();
    }

    let elapsed = started.elapsed();
    let throughput = if elapsed.as_secs_f64() > 0.0 {
        (bytes as f64 / elapsed.as_secs_f64()) as u64
    } else {
        0
    };

    let after = fingerprint(&root, limits, &CancelToken::new()).files;
    let differences = compare(&before, &after);

    Ok(SelftestReport {
        target: target_display,
        files_fingerprinted: before.len(),
        files_restored: restored,
        files_verified: verified,
        files_mismatched: mismatched,
        bytes_moved: bytes,
        duration_ms: elapsed.as_millis() as u64,
        throughput_bytes_per_sec: throughput,
        skipped,
        files_too_large: too_large,
        file_limit_reached: limit_reached,
        restores_failed: failed,
        source_unchanged: differences.is_empty(),
        differences,
        sandbox_residue: sandbox.usage().unwrap_or(0),
        stopped_early,
        engine: crate::engine_identity(),
    })
}

/// What one pass over the target found, and what it left out.
struct Walked {
    files: BTreeMap<String, Fingerprint>,
    skipped: Skipped,
    too_large: usize,
    limit_reached: bool,
}

fn fingerprint(root: &ReadOnlyRoot, limits: SelftestLimits, cancel: &CancelToken) -> Walked {
    let mut out = BTreeMap::new();
    let mut skipped = Skipped::default();
    let mut too_large = 0;
    let mut limit_reached = false;

    for entry in root.walk(WalkOptions::files(), cancel) {
        let entry = match entry {
            Ok(e) => e,
            // An unreadable entry is a fact about the filesystem, not a reason
            // to abandon the proof for everything else, but it is reported.
            Err(e) if e.is_permission_denied() => {
                skipped.denied += 1;
                continue;
            }
            Err(IoError::Cancelled) => break,
            Err(_) => {
                skipped.other += 1;
                continue;
            }
        };

        if !entry.meta.is_file || entry.meta.is_symlink {
            continue;
        }
        if entry.meta.size > limits.max_file_bytes {
            too_large += 1;
            continue;
        }
        if out.len() >= limits.max_files {
            limit_reached = true;
            break;
        }
        let Some(relative) = entry.path.relative_display(root) else {
            continue;
        };

        match hash_of(&entry.path, cancel) {
            Ok(digest) => {
                out.insert(
                    relative.to_string(),
                    Fingerprint {
                        size: entry.meta.size,
                        mtime_utc: fd_store::time::from_system_time(entry.meta.mtime),
                        inode: entry.meta.inode,
                        mode: entry.meta.mode,
                        sha256: digest,
                    },
                );
            }
            Err(e) if e.is_permission_denied() => skipped.denied += 1,
            Err(IoError::Cancelled) => break,
            Err(_) => skipped.other += 1,
        }
    }
    Walked {
        files: out,
        skipped,
        too_large,
        limit_reached,
    }
}

fn hash_of(path: &SourcePath, cancel: &CancelToken) -> Result<String, IoError> {
    fd_io::sha256(path, cancel, &fd_io::no_progress).map(|d| d.hex())
}

fn compare(
    before: &BTreeMap<String, Fingerprint>,
    after: &BTreeMap<String, Fingerprint>,
) -> Vec<String> {
    let mut differences = Vec::new();
    for (path, old) in before {
        match after.get(path) {
            None => differences.push(format!("REMOVED  {path}")),
            Some(new) if new != old => {
                differences.push(format!(
                    "MODIFIED {path} ({} -> {})",
                    old.sha256, new.sha256
                ));
            }
            Some(_) => {}
        }
    }
    for path in after.keys() {
        if !before.contains_key(path) {
            differences.push(format!("ADDED    {path}"));
        }
    }
    differences
}
