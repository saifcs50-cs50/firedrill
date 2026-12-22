//! The single walk over the source, and the map built from it.

use super::classify::{classify, select_sample, Candidate, Places, ResolvedDestination, Verdict};
use super::types::{CoverageEntry, CoverageMap, CoverageOptions, CoverageStatus, Exclusion};
use crate::discovery::destinations::DetectedDestination;
use fd_io::{CancelToken, IoError, ReadOnlyRoot, WalkOptions};
use fd_store::repo::coverage as coverage_repo;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Per-directory accumulator, filled during the single walk.
#[derive(Debug, Default)]
struct DirStats {
    size_bytes: u64,
    file_count: u64,
    newest_mtime: Option<SystemTime>,
    /// A bounded reservoir of files to spot-check later.
    candidates: Vec<Candidate>,
}

/// How many candidates to retain per directory before selecting a sample.
/// Bounded so a directory with a million files costs the same as one with ten.
const RESERVOIR: usize = 64;

/// Report progress once per this many files.
const PROGRESS_EVERY: u64 = 2000;

/// What the walk found.
#[derive(Default)]
struct Walked {
    /// Keyed by path relative to the root.
    dirs: HashMap<PathBuf, DirStats>,
    files_walked: u64,
    unreadable: usize,
    cancelled: bool,
}

impl Walked {
    /// Attribute one file to every ancestor within the reporting depth: the
    /// shallowest ones. `ancestors()` yields the nearest first, so a
    /// `take(max_depth)` here once credited a deeply nested file to its four
    /// nearest folders and never to the top-level folder it lives in, which
    /// made `Documents/Media` read four times larger than `Documents`.
    fn add_file(&mut self, file: Candidate, max_depth: usize) {
        let ancestors = file
            .relative
            .ancestors()
            .skip(1)
            .filter(|a| !a.as_os_str().is_empty())
            .filter(|a| a.components().count() <= max_depth);

        for ancestor in ancestors {
            let bucket = self.dirs.entry(ancestor.to_path_buf()).or_default();
            bucket.size_bytes = bucket.size_bytes.saturating_add(file.size);
            bucket.file_count += 1;
            if bucket
                .newest_mtime
                .is_none_or(|current| file.mtime > current)
            {
                bucket.newest_mtime = Some(file.mtime);
            }
            if bucket.candidates.len() < RESERVOIR {
                bucket.candidates.push(file.clone());
            }
        }
    }
}

/// Build a coverage map for one root.
#[allow(clippy::too_many_arguments)]
pub fn scan(
    root_path: &Path,
    volume_mount_point: &Path,
    home: &Path,
    destinations: &[DetectedDestination],
    exclusions: &[Exclusion],
    options: CoverageOptions,
    cancel: &CancelToken,
    progress: &dyn Fn(u64, u64),
) -> Result<CoverageMap, IoError> {
    let root = ReadOnlyRoot::open(root_path)?;
    let places = resolve_places(&root, volume_mount_point, home, destinations);
    let exclusions = resolve_exclusions(exclusions);

    let walked = walk(&root, options.max_depth, cancel, progress);
    let mut entries = classify_dirs(&walked.dirs, &places, &exclusions, options, cancel)?;

    let mut map = CoverageMap {
        root: places.scan_root,
        total_bytes: top_level_bytes(&walked.dirs),
        files_walked: walked.files_walked,
        dirs_walked: walked.dirs.len() as u64,
        unreadable: walked.unreadable,
        cancelled: walked.cancelled,
        ..Default::default()
    };
    tally_bytes(&mut map, &entries);
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.exposure()));
    map.entries = entries;
    Ok(map)
}

/// Resolve symlinks in everything the scan compares paths against.
///
/// The root comes back symlink-resolved, so the volume and home paths must be
/// too or every `strip_prefix` silently fails and the whole map reads
/// uncovered. On macOS this bites immediately: `/var` resolves to
/// `/private/var`, and a home directory can be a symlink on any machine.
/// Destination roots are resolved once here rather than per directory, which
/// would be thousands of redundant syscalls.
fn resolve_places<'a>(
    root: &ReadOnlyRoot,
    volume_mount_point: &Path,
    home: &Path,
    destinations: &'a [DetectedDestination],
) -> Places<'a> {
    Places {
        scan_root: PathBuf::from(root.display().to_string()),
        volume_mount_point: canonicalize_or_keep(volume_mount_point),
        home: canonicalize_or_keep(home),
        destinations: destinations
            .iter()
            .map(|detected| ResolvedDestination {
                root: canonicalize_or_keep(&detected.root_path),
                detected,
            })
            .collect(),
    }
}

fn resolve_exclusions(exclusions: &[Exclusion]) -> Vec<Exclusion> {
    exclusions
        .iter()
        .map(|e| Exclusion {
            path: canonicalize_or_keep(&e.path),
            source: e.source,
        })
        .collect()
}

/// Resolve symlinks, keeping the original if the path cannot be resolved.
///
/// A path that does not exist is not an error here: it just cannot match
/// anything, which is the correct outcome.
fn canonicalize_or_keep(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// One walk, rolling every file up into each of its ancestors.
fn walk(
    root: &ReadOnlyRoot,
    max_depth: usize,
    cancel: &CancelToken,
    progress: &dyn Fn(u64, u64),
) -> Walked {
    let mut walked = Walked::default();
    for entry in root.walk(WalkOptions::files().with_hidden(), cancel) {
        let entry = match entry {
            Ok(entry) => entry,
            Err(IoError::Cancelled) => {
                walked.cancelled = true;
                break;
            }
            Err(_) => {
                walked.unreadable += 1;
                continue;
            }
        };
        if !entry.meta.is_file || entry.meta.is_symlink {
            continue;
        }

        walked.files_walked += 1;
        if walked.files_walked % PROGRESS_EVERY == 0 {
            progress(walked.files_walked, walked.dirs.len() as u64);
        }

        let Some(relative) = entry
            .path
            .relative_display(root)
            .map(|d| PathBuf::from(d.to_string()))
        else {
            continue;
        };
        let file = Candidate {
            relative,
            size: entry.meta.size,
            mtime: entry.meta.mtime,
        };
        walked.add_file(file, max_depth);
    }
    progress(walked.files_walked, walked.dirs.len() as u64);
    walked
}

/// Classify each directory big enough to matter.
fn classify_dirs(
    dirs: &HashMap<PathBuf, DirStats>,
    places: &Places<'_>,
    exclusions: &[Exclusion],
    options: CoverageOptions,
    cancel: &CancelToken,
) -> Result<Vec<CoverageEntry>, IoError> {
    let mut entries = Vec::new();
    for (relative, bucket) in dirs {
        cancel.check()?;
        let depth = relative.components().count();
        if depth > options.max_depth || bucket.size_bytes < options.min_size_bytes {
            continue;
        }

        let absolute = places.scan_root.join(relative);
        let verdict = match exclusions.iter().find(|e| e.covers(&absolute)) {
            Some(exclusion) => Verdict::excluded(exclusion),
            None => {
                let sample = select_sample(&bucket.candidates, options.sample_per_dir);
                classify(&absolute, &sample, places)
            }
        };
        entries.push(entry_for(absolute, depth, bucket, verdict));
    }
    Ok(entries)
}

fn entry_for(path: PathBuf, depth: usize, bucket: &DirStats, verdict: Verdict) -> CoverageEntry {
    CoverageEntry {
        path,
        depth,
        size_bytes: bucket.size_bytes,
        file_count: bucket.file_count,
        newest_mtime_utc: bucket.newest_mtime.map(fd_store::time::from_system_time),
        status: verdict.status,
        covered_by: verdict.covered_by,
        sampled_found: verdict.found,
        sampled_total: verdict.total,
        excluded_by: verdict.excluded_by,
        note: verdict.note,
    }
}

/// Everything inside the root's sub-folders.
fn top_level_bytes(dirs: &HashMap<PathBuf, DirStats>) -> u64 {
    dirs.iter()
        .filter(|(path, _)| path.components().count() == 1)
        .map(|(_, bucket)| bucket.size_bytes)
        .sum()
}

/// Entries nest, so their sizes cannot simply be summed. Each byte counts once,
/// toward the deepest entry holding it.
fn tally_bytes(map: &mut CoverageMap, entries: &[CoverageEntry]) {
    for (entry, bytes) in entries.iter().zip(attributed_sizes(entries)) {
        match entry.status {
            CoverageStatus::Covered => map.covered_bytes += bytes,
            CoverageStatus::Uncovered | CoverageStatus::Partial => map.uncovered_bytes += bytes,
            CoverageStatus::Excluded => map.excluded_bytes += bytes,
            CoverageStatus::Unknown => {}
        }
    }
}

/// Bytes each entry holds that no deeper entry claims, in entry order.
fn attributed_sizes(entries: &[CoverageEntry]) -> Vec<u64> {
    let paths: Vec<String> = entries
        .iter()
        .map(|e| e.path.display().to_string())
        .collect();
    let pairs: Vec<(&str, u64)> = paths
        .iter()
        .map(String::as_str)
        .zip(entries.iter().map(|e| e.size_bytes))
        .collect();
    coverage_repo::exclusive_sizes(&pairs)
}
