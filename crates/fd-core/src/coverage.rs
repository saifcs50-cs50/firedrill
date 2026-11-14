//! The coverage map.
//!
//! The question this answers is the one nobody can currently answer: *what on
//! this machine is not backed up anywhere?*
//!
//! It works by walking the source once, rolling up recursive size, file count,
//! and newest modification time per directory, then — for each directory big
//! enough to matter — resolving where that directory *would* live inside each
//! detected destination and spot-checking whether a sample of its files is
//! actually there.
//!
//! Coverage is therefore evidence, not an assertion: every entry records how
//! many sampled files were found out of how many were looked for.

use crate::discovery::destinations::{DestinationKind, DetectedDestination};
use fd_io::{CancelToken, IoError, ReadOnlyRoot, WalkOptions};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// How thoroughly to map coverage.
#[derive(Debug, Clone, Copy)]
pub struct CoverageOptions {
    /// How many levels below the root to classify. Deeper is slower and,
    /// past a point, less useful — nobody needs to be told about a gap five
    /// directories inside a project.
    pub max_depth: usize,
    /// Directories smaller than this are rolled into their parent rather than
    /// reported. A coverage map full of 4 KB directories hides the 400 GB one.
    pub min_size_bytes: u64,
    /// How many files to spot-check per directory.
    pub sample_per_dir: usize,
}

impl Default for CoverageOptions {
    fn default() -> Self {
        Self {
            max_depth: 4,
            min_size_bytes: 16 * 1024 * 1024,
            sample_per_dir: 6,
        }
    }
}

/// What is known about one directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverageStatus {
    /// Every sampled file was found in at least one destination.
    Covered,
    /// The directory exists in a destination but some sampled files do not.
    Partial,
    /// No destination has this directory at all.
    Uncovered,
    /// Deliberately not backed up.
    Excluded,
    /// Could not be determined — usually permission denied.
    Unknown,
}

impl CoverageStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Covered => "covered",
            Self::Partial => "partial",
            Self::Uncovered => "uncovered",
            Self::Excluded => "excluded",
            Self::Unknown => "unknown",
        }
    }

    /// Whether this status represents real exposure the user should act on.
    pub fn is_a_gap(&self) -> bool {
        matches!(self, Self::Uncovered | Self::Partial)
    }

    /// Read back the string stored in `coverage_entries.status`.
    pub fn parse(stored: &str) -> Option<Self> {
        match stored {
            "covered" => Some(Self::Covered),
            "partial" => Some(Self::Partial),
            "uncovered" => Some(Self::Uncovered),
            "excluded" => Some(Self::Excluded),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }
}

/// How exposed a directory is, for ranking gaps worst first.
///
/// Size dominates, but recency breaks ties — 400 GB of footage touched this
/// week matters more than 400 GB of an archive nobody has opened in years.
/// Shared by [`CoverageEntry::exposure`] and anything ranking stored rows, so
/// the CLI and the app list gaps in the same order.
pub fn exposure(status: CoverageStatus, size_bytes: u64, newest_mtime_utc: Option<&str>) -> u64 {
    if !status.is_a_gap() {
        return 0;
    }
    let recency_bonus = match newest_mtime_utc {
        Some(stamp) if stamp >= "2026-01-01" => 2,
        _ => 1,
    };
    size_bytes.saturating_mul(recency_bonus)
}

/// Why a directory is excluded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExclusionSource {
    TimeMachine,
    User,
    System,
}

impl ExclusionSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::TimeMachine => "time_machine",
            Self::User => "user",
            Self::System => "system",
        }
    }
}

/// One classified directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoverageEntry {
    pub path: PathBuf,
    pub depth: usize,
    /// Recursive.
    pub size_bytes: u64,
    /// Recursive.
    pub file_count: u64,
    pub newest_mtime_utc: Option<String>,
    pub status: CoverageStatus,
    /// Indices into the destination list that cover this.
    pub covered_by: Vec<usize>,
    pub sampled_found: usize,
    pub sampled_total: usize,
    pub excluded_by: Option<ExclusionSource>,
    pub note: Option<String>,
}

impl CoverageEntry {
    /// How exposed this directory is, for ranking.
    ///
    /// Size dominates, but recency breaks ties — 400 GB of footage touched this
    /// week matters more than 400 GB of an archive nobody has opened in years.
    pub fn exposure(&self) -> u64 {
        exposure(
            self.status,
            self.size_bytes,
            self.newest_mtime_utc.as_deref(),
        )
    }
}

/// The result of a coverage scan.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CoverageMap {
    pub entries: Vec<CoverageEntry>,
    pub root: PathBuf,
    /// Everything inside the root's sub-folders. Files sitting directly in the
    /// root belong to no entry and are not counted.
    pub total_bytes: u64,
    /// The byte counts below each count a byte once, toward the deepest entry
    /// holding it; entries nest, so their `size_bytes` cannot be summed.
    pub covered_bytes: u64,
    /// Uncovered and partial together: both are exposure.
    pub uncovered_bytes: u64,
    pub excluded_bytes: u64,
    pub files_walked: u64,
    /// Folders within the reporting depth that hold at least one file. The
    /// walk visits files, so deeper folders are not counted individually.
    pub dirs_walked: u64,
    /// Entries the walk could not read.
    pub unreadable: usize,
    /// True when the scan was stopped before finishing.
    pub cancelled: bool,
}

impl CoverageMap {
    /// Gaps, worst first.
    pub fn gaps(&self) -> Vec<&CoverageEntry> {
        let mut gaps: Vec<&CoverageEntry> = self
            .entries
            .iter()
            .filter(|e| e.status.is_a_gap())
            .collect();
        gaps.sort_by_key(|e| std::cmp::Reverse(e.exposure()));
        gaps
    }

    /// Share of considered bytes that are covered, 0.0 to 1.0.
    ///
    /// Excluded bytes are left out of both numerator and denominator: counting
    /// the user's own deliberate exclusions against them would be dishonest.
    pub fn covered_fraction(&self) -> f64 {
        let considered = self.covered_bytes + self.uncovered_bytes;
        if considered == 0 {
            return 1.0;
        }
        self.covered_bytes as f64 / considered as f64
    }
}

/// A path that is deliberately not backed up.
#[derive(Debug, Clone)]
pub struct Exclusion {
    pub path: PathBuf,
    pub source: ExclusionSource,
}

impl Exclusion {
    /// Expand a stored path, which may start with `~`.
    pub fn resolve(path: &str, home: &Path, source: ExclusionSource) -> Self {
        let expanded = match path.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            None => PathBuf::from(path),
        };
        Self {
            path: expanded,
            source,
        }
    }

    fn covers(&self, candidate: &Path) -> bool {
        candidate.starts_with(&self.path)
    }
}

/// Read Time Machine's own exclusion list.
///
/// Respecting it matters: reporting a directory the user deliberately excluded
/// as a coverage gap is the fastest way to teach them to ignore FireDrill.
pub fn time_machine_exclusions() -> Vec<Exclusion> {
    let Ok(output) = fd_tools::run(fd_tools::ToolName::Tmutil, &["listexclusions"]) else {
        return Vec::new();
    };
    output
        .stdout
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with('/'))
        .map(|line| Exclusion {
            path: PathBuf::from(line),
            source: ExclusionSource::TimeMachine,
        })
        .collect()
}

/// Per-directory accumulator, filled during the single walk.
#[derive(Debug, Default)]
struct DirStats {
    size_bytes: u64,
    file_count: u64,
    newest_mtime: Option<SystemTime>,
    /// A bounded reservoir of files to spot-check later.
    candidates: Vec<Candidate>,
}

#[derive(Debug, Clone)]
struct Candidate {
    relative: PathBuf,
    size: u64,
    mtime: SystemTime,
}

/// How many candidates to retain per directory before selecting a sample.
/// Bounded so a directory with a million files costs the same as one with ten.
const RESERVOIR: usize = 64;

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
    let root_canonical = PathBuf::from(root.display().to_string());

    // `root_canonical` is symlink-resolved, so the volume and home paths must be
    // too or every `strip_prefix` silently fails and the whole map reads
    // uncovered. On macOS this bites immediately: `/var` resolves to
    // `/private/var`, and a home directory can be a symlink on any machine.
    let volume_mount_point = &canonicalize_or_keep(volume_mount_point);
    let home = &canonicalize_or_keep(home);

    // Destination roots and exclusion paths are compared against `absolute`, so
    // they need the same treatment. Resolved once here rather than per
    // directory, which would be thousands of redundant syscalls.
    let resolved: Vec<ResolvedDestination<'_>> = destinations
        .iter()
        .map(|detected| ResolvedDestination {
            root: canonicalize_or_keep(&detected.root_path),
            detected,
        })
        .collect();
    let exclusions: Vec<Exclusion> = exclusions
        .iter()
        .map(|e| Exclusion {
            path: canonicalize_or_keep(&e.path),
            source: e.source,
        })
        .collect();

    let mut stats: HashMap<PathBuf, DirStats> = HashMap::new();
    let mut map = CoverageMap {
        root: root_canonical.clone(),
        ..Default::default()
    };

    // ── One walk, rolling every file up into each of its ancestors ───────────
    for entry in root.walk(WalkOptions::files().with_hidden(), cancel) {
        let entry = match entry {
            Ok(entry) => entry,
            Err(IoError::Cancelled) => {
                map.cancelled = true;
                break;
            }
            Err(_) => {
                map.unreadable += 1;
                continue;
            }
        };
        if !entry.meta.is_file || entry.meta.is_symlink {
            continue;
        }

        map.files_walked += 1;
        if map.files_walked % 2000 == 0 {
            progress(map.files_walked, stats.len() as u64);
        }

        let Some(relative) = entry
            .path
            .relative_display(&root)
            .map(|d| PathBuf::from(d.to_string()))
        else {
            continue;
        };

        // Attribute this file to every ancestor within the reporting depth —
        // the shallowest ones. `ancestors()` yields the nearest first, so a
        // `take(max_depth)` here once credited a deeply nested file to its four
        // nearest folders and never to the top-level folder it lives in, which
        // made `Documents/Media` read four times larger than `Documents`.
        let ancestors: Vec<PathBuf> = relative
            .ancestors()
            .skip(1)
            .filter(|a| !a.as_os_str().is_empty())
            .filter(|a| a.components().count() <= options.max_depth)
            .map(Path::to_path_buf)
            .collect();

        for ancestor in ancestors {
            let depth = ancestor.components().count();
            let bucket = stats.entry(ancestor.clone()).or_default();
            bucket.size_bytes = bucket.size_bytes.saturating_add(entry.meta.size);
            bucket.file_count += 1;
            if bucket
                .newest_mtime
                .is_none_or(|current| entry.meta.mtime > current)
            {
                bucket.newest_mtime = Some(entry.meta.mtime);
            }
            if depth <= options.max_depth && bucket.candidates.len() < RESERVOIR {
                bucket.candidates.push(Candidate {
                    relative: relative.clone(),
                    size: entry.meta.size,
                    mtime: entry.meta.mtime,
                });
            }
        }
    }
    map.dirs_walked = stats.len() as u64;
    progress(map.files_walked, map.dirs_walked);

    // ── Classify each directory big enough to matter ─────────────────────────
    let mut entries = Vec::new();

    for (relative, bucket) in stats.iter() {
        cancel.check()?;
        let depth = relative.components().count();
        if depth > options.max_depth || bucket.size_bytes < options.min_size_bytes {
            continue;
        }

        let absolute = root_canonical.join(relative);

        if let Some(exclusion) = exclusions.iter().find(|e| e.covers(&absolute)) {
            entries.push(CoverageEntry {
                path: absolute,
                depth,
                size_bytes: bucket.size_bytes,
                file_count: bucket.file_count,
                newest_mtime_utc: bucket.newest_mtime.map(fd_store::time::from_system_time),
                status: CoverageStatus::Excluded,
                covered_by: Vec::new(),
                sampled_found: 0,
                sampled_total: 0,
                excluded_by: Some(exclusion.source),
                // Name the rule, not just its owner: "excluded by system" left a
                // whole external drive unexplained when `/Volumes` matched it.
                note: Some(format!(
                    "excluded by the {} rule for {}",
                    exclusion.source.as_str(),
                    exclusion.path.display()
                )),
            });
            continue;
        }

        let sample = select_sample(&bucket.candidates, options.sample_per_dir);
        let verdict = classify(
            &absolute,
            &sample,
            volume_mount_point,
            home,
            &resolved,
            &root_canonical,
        );

        entries.push(CoverageEntry {
            path: absolute,
            depth,
            size_bytes: bucket.size_bytes,
            file_count: bucket.file_count,
            newest_mtime_utc: bucket.newest_mtime.map(fd_store::time::from_system_time),
            status: verdict.status,
            covered_by: verdict.covered_by,
            sampled_found: verdict.found,
            sampled_total: verdict.total,
            excluded_by: None,
            note: verdict.note,
        });
    }

    map.total_bytes = stats
        .iter()
        .filter(|(path, _)| path.components().count() == 1)
        .map(|(_, bucket)| bucket.size_bytes)
        .sum();

    // Entries nest, so their sizes cannot simply be summed. Each byte counts
    // once, toward the deepest entry holding it.
    for (entry, bytes) in entries.iter().zip(attributed_sizes(&entries)) {
        match entry.status {
            CoverageStatus::Covered => map.covered_bytes += bytes,
            CoverageStatus::Uncovered | CoverageStatus::Partial => map.uncovered_bytes += bytes,
            CoverageStatus::Excluded => map.excluded_bytes += bytes,
            CoverageStatus::Unknown => {}
        }
    }

    entries.sort_by_key(|entry| std::cmp::Reverse(entry.exposure()));
    map.entries = entries;
    Ok(map)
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

/// A destination paired with its symlink-resolved root.
struct ResolvedDestination<'a> {
    detected: &'a DetectedDestination,
    root: PathBuf,
}

/// Resolve symlinks, keeping the original if the path cannot be resolved.
///
/// A path that does not exist is not an error here: it just cannot match
/// anything, which is the correct outcome.
fn canonicalize_or_keep(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// Pick a sample that looks where problems actually live.
///
/// Newest and largest first, then a spread across the rest. Corruption and
/// misconfiguration cluster at the edges — a file added after the last backup
/// ran, or one too big for a quota — and a purely random sample walks straight
/// past both.
fn select_sample(candidates: &[Candidate], want: usize) -> Vec<Candidate> {
    if candidates.len() <= want {
        return candidates.to_vec();
    }

    let mut chosen: Vec<Candidate> = Vec::with_capacity(want);
    let mut by_mtime: Vec<&Candidate> = candidates.iter().collect();
    by_mtime.sort_by_key(|c| std::cmp::Reverse(c.mtime));
    let mut by_size: Vec<&Candidate> = candidates.iter().collect();
    by_size.sort_by_key(|c| std::cmp::Reverse(c.size));

    let newest = want.div_ceil(3);
    let largest = want / 3;

    for candidate in by_mtime.iter().take(newest) {
        chosen.push((*candidate).clone());
    }
    for candidate in by_size.iter().take(largest) {
        if !chosen.iter().any(|c| c.relative == candidate.relative) {
            chosen.push((*candidate).clone());
        }
    }
    // Spread the remainder evenly rather than clustering at one end.
    let stride = candidates.len() / want.max(1);
    let mut index = 0;
    while chosen.len() < want && index < candidates.len() {
        let candidate = &candidates[index];
        if !chosen.iter().any(|c| c.relative == candidate.relative) {
            chosen.push(candidate.clone());
        }
        index += stride.max(1);
    }
    chosen.truncate(want);
    chosen
}

struct Verdict {
    status: CoverageStatus,
    covered_by: Vec<usize>,
    found: usize,
    total: usize,
    note: Option<String>,
}

/// Decide whether a directory is backed up, by looking for its files.
fn classify(
    absolute: &Path,
    sample: &[Candidate],
    volume_mount_point: &Path,
    home: &Path,
    destinations: &[ResolvedDestination<'_>],
    root_canonical: &Path,
) -> Verdict {
    if sample.is_empty() {
        return Verdict {
            status: CoverageStatus::Unknown,
            covered_by: Vec::new(),
            found: 0,
            total: 0,
            note: Some("no files could be sampled".into()),
        };
    }

    let mut best_found = 0usize;
    let mut covered_by = Vec::new();

    for (index, resolved) in destinations.iter().enumerate() {
        let destination = resolved.detected;
        // A cloud root covers whatever is physically inside it.
        if matches!(
            destination.kind,
            DestinationKind::ICloud
                | DestinationKind::Dropbox
                | DestinationKind::GoogleDrive
                | DestinationKind::OneDrive
        ) {
            if absolute.starts_with(&resolved.root) {
                return Verdict {
                    status: CoverageStatus::Covered,
                    covered_by: vec![index],
                    found: sample.len(),
                    total: sample.len(),
                    note: Some(format!("inside the {} folder", destination.kind.label())),
                };
            }
            continue;
        }

        let roots = candidate_roots(resolved, absolute, volume_mount_point, home);
        if roots.is_empty() {
            continue;
        }

        // `candidate.relative` is relative to the scan root; `roots` are
        // candidate locations for *this directory*. Re-base each sampled file
        // onto the directory before joining, or every lookup misses.
        let dir_relative = absolute
            .strip_prefix(root_canonical)
            .unwrap_or(Path::new(""));
        let mut found_here = 0usize;
        for candidate in sample {
            let within_dir = candidate
                .relative
                .strip_prefix(dir_relative)
                .unwrap_or(&candidate.relative);
            if roots.iter().any(|root| root.join(within_dir).exists()) {
                found_here += 1;
            }
        }

        if found_here > 0 {
            covered_by.push(index);
            best_found = best_found.max(found_here);
        }
    }

    let total = sample.len();
    let status = if covered_by.is_empty() {
        CoverageStatus::Uncovered
    } else if best_found == total {
        CoverageStatus::Covered
    } else {
        CoverageStatus::Partial
    };

    let note = match status {
        CoverageStatus::Partial => Some(format!(
            "{best_found} of {total} sampled files found — the rest are missing from every destination"
        )),
        CoverageStatus::Uncovered => {
            Some(format!("none of {total} sampled files found in any destination"))
        }
        _ => None,
    };

    Verdict {
        status,
        covered_by,
        found: best_found,
        total,
        note,
    }
}

/// Where a source directory would live inside a destination.
///
/// Several layouts are tried because these tools genuinely differ: Time Machine
/// nests under `Backups.backupdb/<host>/<snapshot>/<volume>/`, clones mirror the
/// volume root, and hand-rolled folder backups often start at the home
/// directory. First match wins.
fn candidate_roots(
    resolved: &ResolvedDestination<'_>,
    absolute: &Path,
    volume_mount_point: &Path,
    home: &Path,
) -> Vec<PathBuf> {
    let destination = resolved.detected;
    let destination_root = &resolved.root;
    let relative_to_volume = absolute.strip_prefix(volume_mount_point).ok();
    let relative_to_home = absolute.strip_prefix(home).ok();
    let mut roots = Vec::new();

    match destination.kind {
        DestinationKind::TimeMachine => {
            let volume_name = if volume_mount_point == Path::new("/") {
                "Macintosh HD".to_string()
            } else {
                volume_mount_point
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            };
            for snapshot in time_machine_snapshot_roots(destination_root) {
                if let Some(relative) = relative_to_volume {
                    roots.push(snapshot.join(&volume_name).join(relative));
                }
            }
        }
        _ => {
            if let Some(relative) = relative_to_volume {
                roots.push(destination_root.join(relative));
            }
            if let Some(relative) = relative_to_home {
                roots.push(destination_root.join(relative));
                // Clones commonly keep the full `/Users/<name>` prefix.
                if let Some(user) = home.file_name() {
                    roots.push(destination_root.join("Users").join(user).join(relative));
                }
            }
        }
    }
    roots
}

/// The newest snapshot roots in a Time Machine destination, newest first.
fn time_machine_snapshot_roots(destination_root: &Path) -> Vec<PathBuf> {
    let backupdb = destination_root.join("Backups.backupdb");
    let Ok(hosts) = std::fs::read_dir(&backupdb) else {
        return Vec::new();
    };

    let mut snapshots = Vec::new();
    for host in hosts.flatten() {
        // `Latest` is a symlink to the newest snapshot and is the cheapest
        // correct answer when it is present.
        let latest = host.path().join("Latest");
        if latest.exists() {
            snapshots.push(latest);
            continue;
        }
        let Ok(entries) = std::fs::read_dir(host.path()) else {
            continue;
        };
        let mut named: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        named.sort();
        named.reverse();
        snapshots.extend(named.into_iter().take(2));
    }
    snapshots
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn candidate(name: &str, size: u64, age_secs: u64) -> Candidate {
        Candidate {
            relative: PathBuf::from(name),
            size,
            mtime: SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 - age_secs),
        }
    }

    #[test]
    fn a_small_candidate_set_is_used_whole() {
        let candidates = vec![candidate("a", 1, 0), candidate("b", 2, 1)];
        assert_eq!(select_sample(&candidates, 6).len(), 2);
    }

    #[test]
    fn sampling_reaches_for_the_newest_and_the_largest() {
        let mut candidates = Vec::new();
        for i in 0..50u64 {
            candidates.push(candidate(&format!("f{i}"), i * 100, 50 - i));
        }
        // f49 is both newest and largest; f48 is next on both counts.
        let sample = select_sample(&candidates, 6);
        assert_eq!(sample.len(), 6);
        let names: Vec<String> = sample
            .iter()
            .map(|c| c.relative.display().to_string())
            .collect();
        assert!(names.contains(&"f49".to_string()), "{names:?}");
        assert!(names.contains(&"f48".to_string()), "{names:?}");
        // And it does not return the same file twice.
        let mut unique = names.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), names.len(), "{names:?}");
    }

    #[test]
    fn exclusions_expand_a_leading_tilde() {
        let home = Path::new("/Users/alex");
        let exclusion = Exclusion::resolve("~/Library/Caches", home, ExclusionSource::System);
        assert_eq!(exclusion.path, PathBuf::from("/Users/alex/Library/Caches"));
        assert!(exclusion.covers(Path::new("/Users/alex/Library/Caches/com.apple.Safari")));
        assert!(!exclusion.covers(Path::new("/Users/alex/Documents")));

        let absolute = Exclusion::resolve("/System", home, ExclusionSource::System);
        assert_eq!(absolute.path, PathBuf::from("/System"));
    }

    #[test]
    fn only_gaps_carry_exposure() {
        let mut entry = CoverageEntry {
            path: PathBuf::from("/Users/alex/Footage"),
            depth: 2,
            size_bytes: 400_000_000_000,
            file_count: 900,
            newest_mtime_utc: Some("2026-08-01T00:00:00Z".into()),
            status: CoverageStatus::Covered,
            covered_by: vec![0],
            sampled_found: 6,
            sampled_total: 6,
            excluded_by: None,
            note: None,
        };
        assert_eq!(entry.exposure(), 0, "a covered directory is not exposure");

        entry.status = CoverageStatus::Uncovered;
        assert!(
            entry.exposure() > 400_000_000_000,
            "recent work should rank above its raw size"
        );

        entry.newest_mtime_utc = Some("2019-01-01T00:00:00Z".into());
        assert_eq!(entry.exposure(), 400_000_000_000);
    }

    #[test]
    fn excluded_bytes_do_not_count_against_the_user() {
        let map = CoverageMap {
            covered_bytes: 300,
            uncovered_bytes: 100,
            excluded_bytes: 9_000_000,
            ..Default::default()
        };
        // 300 of 400 considered, not 300 of 9,000,400.
        assert!((map.covered_fraction() - 0.75).abs() < 1e-9);
    }

    #[test]
    fn an_empty_map_is_fully_covered_rather_than_dividing_by_zero() {
        assert_eq!(CoverageMap::default().covered_fraction(), 1.0);
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Persistence
// ─────────────────────────────────────────────────────────────────────────────

use fd_store::repo::coverage as coverage_repo;
use fd_store::repo::scans::{self, ScanKind, ScanStatus};
use fd_store::Db;

/// A completed, stored coverage scan.
#[derive(Debug, Clone)]
pub struct StoredCoverage {
    pub scan_id: i64,
    pub map: CoverageMap,
    pub totals: coverage_repo::CoverageTotals,
}

/// Run a coverage scan and record it.
///
/// The scan row is opened first and closed last, so a crash leaves a `running`
/// row that startup will reap into `failed` rather than a silent absence.
/// Entries are written in one transaction: a half-written coverage map would
/// show gaps that are only gaps because the write stopped.
#[allow(clippy::too_many_arguments)]
pub fn run_and_store(
    db: &mut Db,
    root_path: &Path,
    volume_mount_point: &Path,
    volume_id: Option<i64>,
    home: &Path,
    destinations: &[DetectedDestination],
    destination_ids: &[i64],
    exclusions: &[Exclusion],
    options: CoverageOptions,
    cancel: &CancelToken,
    progress: &dyn Fn(u64, u64),
) -> Result<StoredCoverage, IoError> {
    let scan_id = scans::begin(
        db,
        ScanKind::Coverage,
        &root_path.display().to_string(),
        volume_id,
    )
    .map_err(|e| IoError::Os {
        path: root_path.display().to_string(),
        source: std::io::Error::other(e.to_string()),
    })?;

    let outcome = scan(
        root_path,
        volume_mount_point,
        home,
        destinations,
        exclusions,
        options,
        cancel,
        progress,
    );

    let map = match outcome {
        Ok(map) => map,
        Err(error) => {
            // A user stopping a scan is not a scan failing, and the record says so.
            let status = match error {
                IoError::Cancelled => ScanStatus::Cancelled,
                _ => ScanStatus::Failed,
            };
            let _ = scans::finish(db, scan_id, status, Some(&error.to_string()));
            return Err(error);
        }
    };

    let rows: Vec<coverage_repo::NewCoverageEntry> = map
        .entries
        .iter()
        .map(|entry| coverage_repo::NewCoverageEntry {
            path: entry.path.display().to_string(),
            volume_id,
            depth: entry.depth as i64,
            size_bytes: i64::try_from(entry.size_bytes).unwrap_or(i64::MAX),
            file_count: i64::try_from(entry.file_count).unwrap_or(i64::MAX),
            newest_mtime_utc: entry.newest_mtime_utc.clone(),
            status: entry.status.as_str().to_string(),
            // Translate positional indices into real destination ids so the row
            // still means something after the detection list is gone.
            covered_by: entry
                .covered_by
                .iter()
                .filter_map(|index| destination_ids.get(*index).copied())
                .collect(),
            sampled_found: entry.sampled_found as i64,
            sampled_total: entry.sampled_total as i64,
            excluded_by: entry.excluded_by.map(|e| e.as_str().to_string()),
            note: entry.note.clone(),
        })
        .collect();

    let store_error = |e: fd_store::StoreError| IoError::Os {
        path: root_path.display().to_string(),
        source: std::io::Error::other(e.to_string()),
    };

    coverage_repo::insert_all(db, scan_id, &rows).map_err(store_error)?;
    scans::progress(
        db,
        scan_id,
        Some(&root_path.display().to_string()),
        map.dirs_walked,
        map.files_walked,
        map.total_bytes,
    )
    .map_err(store_error)?;

    let status = if map.cancelled {
        ScanStatus::Cancelled
    } else {
        ScanStatus::Completed
    };
    scans::finish(db, scan_id, status, None).map_err(store_error)?;

    let totals = coverage_repo::totals(db, scan_id).map_err(store_error)?;
    Ok(StoredCoverage {
        scan_id,
        map,
        totals,
    })
}
