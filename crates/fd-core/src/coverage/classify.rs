//! Deciding whether one directory is backed up, by looking for a sample of
//! its files in each destination.

use super::types::{CoverageStatus, Exclusion, ExclusionSource};
use crate::discovery::destinations::{DestinationKind, DetectedDestination};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// A file that may be picked for spot-checking.
#[derive(Debug, Clone)]
pub(super) struct Candidate {
    /// Relative to the scan root.
    pub(super) relative: PathBuf,
    pub(super) size: u64,
    pub(super) mtime: SystemTime,
}

/// A destination paired with its symlink-resolved root.
pub(super) struct ResolvedDestination<'a> {
    pub(super) detected: &'a DetectedDestination,
    pub(super) root: PathBuf,
}

/// The symlink-resolved places a directory is compared against.
pub(super) struct Places<'a> {
    pub(super) scan_root: PathBuf,
    pub(super) volume_mount_point: PathBuf,
    pub(super) home: PathBuf,
    pub(super) destinations: Vec<ResolvedDestination<'a>>,
}

pub(super) struct Verdict {
    pub(super) status: CoverageStatus,
    pub(super) covered_by: Vec<usize>,
    pub(super) found: usize,
    pub(super) total: usize,
    pub(super) excluded_by: Option<ExclusionSource>,
    pub(super) note: Option<String>,
}

impl Verdict {
    fn new(status: CoverageStatus, covered_by: Vec<usize>, found: usize, total: usize) -> Self {
        Self {
            status,
            covered_by,
            found,
            total,
            excluded_by: None,
            note: None,
        }
    }

    pub(super) fn excluded(exclusion: &Exclusion) -> Self {
        // Name the rule, not just its owner: "excluded by system" left a whole
        // external drive unexplained when `/Volumes` matched it.
        let note = format!(
            "excluded by the {} rule for {}",
            exclusion.source.as_str(),
            exclusion.path.display()
        );
        Self {
            excluded_by: Some(exclusion.source),
            note: Some(note),
            ..Self::new(CoverageStatus::Excluded, Vec::new(), 0, 0)
        }
    }

    fn nothing_to_sample() -> Self {
        Self {
            note: Some("no files could be sampled".into()),
            ..Self::new(CoverageStatus::Unknown, Vec::new(), 0, 0)
        }
    }

    fn inside_cloud_folder(index: usize, kind: DestinationKind, total: usize) -> Self {
        Self {
            note: Some(format!("inside the {} folder", kind.label())),
            ..Self::new(CoverageStatus::Covered, vec![index], total, total)
        }
    }

    /// `best_found` is the most sampled files any single destination held.
    fn from_search(covered_by: Vec<usize>, best_found: usize, total: usize) -> Self {
        let (status, note) = if covered_by.is_empty() {
            let note = format!("none of {total} sampled files found in any destination");
            (CoverageStatus::Uncovered, Some(note))
        } else if best_found == total {
            (CoverageStatus::Covered, None)
        } else {
            let note = format!(
                "{best_found} of {total} sampled files found — the rest are missing from every destination"
            );
            (CoverageStatus::Partial, Some(note))
        };
        Self {
            note,
            ..Self::new(status, covered_by, best_found, total)
        }
    }
}

/// Pick a sample that looks where problems actually live.
///
/// Newest and largest first, then a spread across the rest. Corruption and
/// misconfiguration cluster at the edges (a file added after the last backup
/// ran, or one too big for a quota) and a purely random sample walks straight
/// past both.
pub(super) fn select_sample(candidates: &[Candidate], want: usize) -> Vec<Candidate> {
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

/// Decide whether a directory is backed up, by looking for its files.
pub(super) fn classify(absolute: &Path, sample: &[Candidate], places: &Places<'_>) -> Verdict {
    if sample.is_empty() {
        return Verdict::nothing_to_sample();
    }

    let dir_relative = absolute
        .strip_prefix(&places.scan_root)
        .unwrap_or(Path::new(""));
    let mut best_found = 0usize;
    let mut covered_by = Vec::new();

    for (index, resolved) in places.destinations.iter().enumerate() {
        let kind = resolved.detected.kind;
        // A cloud root covers whatever is physically inside it.
        if is_cloud(kind) {
            if absolute.starts_with(&resolved.root) {
                return Verdict::inside_cloud_folder(index, kind, sample.len());
            }
            continue;
        }

        let roots = candidate_roots(resolved, absolute, places);
        let found_here = count_found(sample, dir_relative, &roots);
        if found_here > 0 {
            covered_by.push(index);
            best_found = best_found.max(found_here);
        }
    }

    Verdict::from_search(covered_by, best_found, sample.len())
}

fn is_cloud(kind: DestinationKind) -> bool {
    matches!(
        kind,
        DestinationKind::ICloud
            | DestinationKind::Dropbox
            | DestinationKind::GoogleDrive
            | DestinationKind::OneDrive
    )
}

/// How many sampled files exist under any of `roots`.
///
/// `candidate.relative` is relative to the scan root, while `roots` are places
/// this one directory might be. Each file is re-based onto the directory before
/// joining, or every lookup misses.
fn count_found(sample: &[Candidate], dir_relative: &Path, roots: &[PathBuf]) -> usize {
    sample
        .iter()
        .filter(|candidate| {
            let within_dir = candidate
                .relative
                .strip_prefix(dir_relative)
                .unwrap_or(&candidate.relative);
            roots.iter().any(|root| root.join(within_dir).exists())
        })
        .count()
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
    places: &Places<'_>,
) -> Vec<PathBuf> {
    let volume_mount_point = places.volume_mount_point.as_path();
    let home = places.home.as_path();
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
}
