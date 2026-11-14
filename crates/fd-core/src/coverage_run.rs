//! A coverage run, end to end: discover, resolve, scan, record.
//!
//! The CLI and the app both call [`run`], so the two can never disagree about
//! whether a folder is backed up.

use crate::coverage::{self, CoverageOptions, Exclusion, ExclusionSource, StoredCoverage};
use crate::discovery::destinations::{BlockedLocation, DestinationKind, DetectionMethod};
use crate::discovery::run::DiscoveryReport;
use crate::discovery::DiscoveryError;
use fd_io::CancelToken;
use fd_platform::Platform;
use fd_store::repo::{exclusions, scans, volumes};
use fd_store::{Db, StoreError};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Where a run has got to, for a progress display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum RunProgress {
    /// Refreshing volumes and looking for backup destinations.
    Discovering,
    /// Walking the source. `folders` counts folders within the reporting depth.
    Walking { files: u64, folders: u64 },
}

/// A destination a scan compared the source against.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckedDestination {
    pub id: i64,
    pub label: String,
    pub kind: DestinationKind,
    pub method: DetectionMethod,
    pub confidence: f64,
}

/// An exclusion that applied to a scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExclusionInEffect {
    pub path: PathBuf,
    pub source: ExclusionSource,
}

/// What a scan could and could not see. Stored with the scan as JSON.
///
/// "Uncovered" means "not found in any destination FireDrill could inspect".
/// This is the "could inspect" half of that sentence, and a coverage map shown
/// without it overstates what is known.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanContext {
    pub destinations_checked: Vec<CheckedDestination>,
    /// Places FireDrill was refused. A backup living there reads as a gap.
    pub blocked: Vec<BlockedLocation>,
    /// Why `tmutil` could not be asked, when it could not.
    pub tmutil_unavailable: Option<String>,
    /// Source entries the walk could not read. Their bytes are in no total.
    pub unreadable: usize,
    pub exclusions: Vec<ExclusionInEffect>,
    pub volume_mount_point: PathBuf,
    pub max_depth: usize,
    pub min_size_bytes: u64,
    pub sample_per_dir: usize,
}

/// A finished, recorded run.
#[derive(Debug, Clone)]
pub struct CoverageRun {
    pub stored: StoredCoverage,
    pub discovery: DiscoveryReport,
    pub context: ScanContext,
}

/// Map coverage for `root` — the home directory when `None` — and record it.
///
/// A cancelled walk that had read nothing yet comes back `Ok` with
/// `stored.map.cancelled` set; one cancelled later comes back as
/// [`DiscoveryError::is_cancelled`]. Callers must treat both as cancellation.
pub fn run(
    db: &mut Db,
    platform: &dyn Platform,
    root: Option<&Path>,
    options: CoverageOptions,
    cancel: &CancelToken,
    progress: &dyn Fn(RunProgress),
) -> Result<CoverageRun, DiscoveryError> {
    progress(RunProgress::Discovering);
    let home = platform.home_dir()?;
    let root = root.map(Path::to_path_buf).unwrap_or_else(|| home.clone());
    let discovery = crate::discovery::run::run(db, platform, cancel)?;

    let exclusions = exclusions_in_effect(db, &home)?;
    let volume_mount = owning_mount_point(db, &root)?.unwrap_or_else(|| PathBuf::from("/"));
    let volume_id = volumes::by_mount_point(db, &volume_mount.display().to_string())?.map(|v| v.id);

    let walk_progress = |files, folders| progress(RunProgress::Walking { files, folders });
    let stored = coverage::run_and_store(
        db,
        &root,
        &volume_mount,
        volume_id,
        &home,
        &discovery.detection.destinations,
        &discovery.destination_ids,
        &exclusions,
        options,
        cancel,
        &walk_progress,
    )?;

    let context = ScanContext {
        destinations_checked: discovery
            .detection
            .destinations
            .iter()
            .zip(&discovery.destination_ids)
            .map(|(found, id)| CheckedDestination {
                id: *id,
                label: found.label.clone(),
                kind: found.kind,
                method: found.method,
                confidence: found.confidence,
            })
            .collect(),
        blocked: discovery.detection.blocked.clone(),
        tmutil_unavailable: discovery.detection.tmutil_unavailable.clone(),
        unreadable: stored.map.unreadable,
        exclusions: exclusions
            .iter()
            .map(|e| ExclusionInEffect {
                path: e.path.clone(),
                source: e.source,
            })
            .collect(),
        volume_mount_point: volume_mount,
        max_depth: options.max_depth,
        min_size_bytes: options.min_size_bytes,
        sample_per_dir: options.sample_per_dir,
    };
    let json = serde_json::to_string(&context).map_err(|e| StoreError::Corrupt {
        detail: format!("could not encode the scan context: {e}"),
    })?;
    scans::set_context(db, stored.scan_id, &json)?;

    Ok(CoverageRun {
        stored,
        discovery,
        context,
    })
}

/// Read a stored context back. `None` when it was never written or will not
/// parse — both of which mean "not recorded", never "nothing was blocked".
pub fn stored_context(json: Option<&str>) -> Option<ScanContext> {
    serde_json::from_str(json?).ok()
}

/// Stored exclusions plus Time Machine's own list.
///
/// Respecting the user's own Time Machine exclusions matters: reporting a
/// folder they deliberately excluded as a gap teaches them to ignore FireDrill.
pub fn exclusions_in_effect(db: &Db, home: &Path) -> Result<Vec<Exclusion>, StoreError> {
    let mut resolved: Vec<Exclusion> = exclusions::all(db)?
        .iter()
        .map(|row| {
            // The column's CHECK constraint admits only these three values.
            let source = match row.source.as_str() {
                "time_machine" => ExclusionSource::TimeMachine,
                "user" => ExclusionSource::User,
                _ => ExclusionSource::System,
            };
            Exclusion::resolve(&row.path, home, source)
        })
        .collect();
    resolved.extend(coverage::time_machine_exclusions());
    Ok(resolved)
}

/// The mounted volume a path lives on: the longest mount point prefixing it.
pub fn owning_mount_point(db: &Db, path: &Path) -> Result<Option<PathBuf>, StoreError> {
    Ok(volumes::all(db)?
        .into_iter()
        .filter_map(|v| v.mount_point)
        .filter(|mount| path.starts_with(mount))
        .max_by_key(String::len)
        .map(PathBuf::from))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_or_unreadable_context_is_not_recorded_rather_than_empty() {
        assert!(stored_context(None).is_none());
        assert!(stored_context(Some("{not json")).is_none());
    }

    #[test]
    fn a_context_survives_the_round_trip_with_its_blocked_locations() {
        let context = ScanContext {
            destinations_checked: vec![CheckedDestination {
                id: 3,
                label: "Time Machine at TM".into(),
                kind: DestinationKind::TimeMachine,
                method: DetectionMethod::MarkerFile,
                confidence: 0.95,
            }],
            blocked: vec![BlockedLocation {
                path: PathBuf::from("/Volumes/TM"),
                reason: "permission denied".into(),
                needs_full_disk_access: true,
            }],
            tmutil_unavailable: None,
            unreadable: 153,
            exclusions: vec![ExclusionInEffect {
                path: PathBuf::from("/Volumes"),
                source: ExclusionSource::System,
            }],
            volume_mount_point: PathBuf::from("/"),
            max_depth: 4,
            min_size_bytes: 16 * 1024 * 1024,
            sample_per_dir: 6,
        };
        let json = serde_json::to_string(&context).expect("encode");
        let back = stored_context(Some(&json)).expect("decode");

        assert_eq!(back.blocked.len(), 1);
        assert!(back.blocked[0].needs_full_disk_access);
        assert_eq!(back.unreadable, 153);
        assert_eq!(back.destinations_checked, context.destinations_checked);
        assert_eq!(back.exclusions, context.exclusions);
    }

    #[test]
    fn progress_serialises_with_a_stage_tag_the_frontend_can_switch_on() {
        let walking = serde_json::to_value(RunProgress::Walking {
            files: 2000,
            folders: 40,
        })
        .expect("encode");
        assert_eq!(walking["stage"], "walking");
        assert_eq!(walking["files"], 2000);
        let discovering = serde_json::to_value(RunProgress::Discovering).expect("encode");
        assert_eq!(discovering["stage"], "discovering");
    }
}
