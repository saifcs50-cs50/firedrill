//! What a coverage scan takes in and hands back.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// How thoroughly to map coverage.
#[derive(Debug, Clone, Copy)]
pub struct CoverageOptions {
    /// How many levels below the root to classify. Deeper is slower and,
    /// past a point, less useful; nobody needs to be told about a gap five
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
    /// Could not be determined, usually permission denied.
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
/// Size dominates, but recency breaks ties: 400 GB of footage touched this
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
    /// Size dominates, but recency breaks ties: 400 GB of footage touched this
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

    pub(super) fn covers(&self, candidate: &Path) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;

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
