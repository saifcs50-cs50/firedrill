//! Recording a coverage scan in the database.

use super::scan::scan;
use super::types::{CoverageEntry, CoverageMap, CoverageOptions, Exclusion};
use crate::discovery::destinations::DetectedDestination;
use fd_io::{CancelToken, IoError};
use fd_store::repo::coverage as coverage_repo;
use fd_store::repo::scans::{self, ScanKind, ScanStatus};
use fd_store::{Db, StoreError};
use std::path::Path;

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
    let root = root_path.display().to_string();
    let store_error = |e: StoreError| IoError::Os {
        path: root.clone(),
        source: std::io::Error::other(e.to_string()),
    };
    let scan_id = scans::begin(db, ScanKind::Coverage, &root, volume_id).map_err(store_error)?;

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
            record_failure(db, scan_id, &error);
            return Err(error);
        }
    };

    let rows: Vec<coverage_repo::NewCoverageEntry> = map
        .entries
        .iter()
        .map(|entry| to_row(entry, volume_id, destination_ids))
        .collect();
    let totals = record(db, scan_id, &root, &map, &rows).map_err(store_error)?;
    Ok(StoredCoverage {
        scan_id,
        map,
        totals,
    })
}

/// A user stopping a scan is not a scan failing, and the record says so.
fn record_failure(db: &Db, scan_id: i64, error: &IoError) {
    let status = match error {
        IoError::Cancelled => ScanStatus::Cancelled,
        _ => ScanStatus::Failed,
    };
    // The scan's own error is what the caller needs. If this write also fails,
    // the next coverage run reaps the `running` row into `failed`.
    let _ = scans::finish(db, scan_id, status, Some(&error.to_string()));
}

fn to_row(
    entry: &CoverageEntry,
    volume_id: Option<i64>,
    destination_ids: &[i64],
) -> coverage_repo::NewCoverageEntry {
    coverage_repo::NewCoverageEntry {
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
    }
}

/// Write the entries, close the scan row, and read back its totals.
fn record(
    db: &mut Db,
    scan_id: i64,
    root: &str,
    map: &CoverageMap,
    rows: &[coverage_repo::NewCoverageEntry],
) -> Result<coverage_repo::CoverageTotals, StoreError> {
    coverage_repo::insert_all(db, scan_id, rows)?;
    scans::progress(
        db,
        scan_id,
        Some(root),
        map.dirs_walked,
        map.files_walked,
        map.total_bytes,
    )?;
    let status = if map.cancelled {
        ScanStatus::Cancelled
    } else {
        ScanStatus::Completed
    };
    scans::finish(db, scan_id, status, None)?;
    coverage_repo::totals(db, scan_id)
}
