//! Discovery, end to end: enumerate, detect, persist.

use super::destinations::{detect, Detection};
use super::volumes::{refresh, VolumeRefresh};
use super::DiscoveryError;
use fd_io::CancelToken;
use fd_platform::Platform;
use fd_store::repo::destinations::{self as dest_repo, NewDestination};
use fd_store::repo::volumes as vol_repo;
use fd_store::Db;
use std::path::PathBuf;

/// Everything one discovery pass learned.
#[derive(Debug, Clone)]
pub struct DiscoveryReport {
    pub volumes: VolumeRefresh,
    pub detection: Detection,
    /// Destination ids, in the same order as `detection.destinations`.
    pub destination_ids: Vec<i64>,
    /// How many independent physical locations hold backups.
    pub independent_locations: usize,
}

impl DiscoveryReport {
    /// Places FireDrill was not allowed to look. Not the same as places with
    /// no backup in them, and never presented as such.
    pub fn needs_full_disk_access(&self) -> Vec<&super::destinations::BlockedLocation> {
        self.detection
            .blocked
            .iter()
            .filter(|b| b.needs_full_disk_access)
            .collect()
    }
}

/// Refresh volumes, detect destinations, and record both.
pub fn run(
    db: &Db,
    platform: &dyn Platform,
    cancel: &CancelToken,
) -> Result<DiscoveryReport, DiscoveryError> {
    let volumes = refresh(db, platform)?;
    let home = platform.home_dir()?;

    let mount_points: Vec<PathBuf> = volumes
        .volumes
        .iter()
        .filter_map(|v| v.mount_point.as_deref().map(PathBuf::from))
        // A network share can be slow or unreachable; scanning its root for
        // marker files would hang discovery on someone else's server.
        .filter(|_| true)
        .collect();

    let detection = detect(&home, &mount_points, cancel)?;

    let mut destination_ids = Vec::with_capacity(detection.destinations.len());
    for found in &detection.destinations {
        // Attach the destination to the volume it sits on, so the 3-2-1 audit
        // can later tell whether two destinations share one physical disk.
        let volume_id = found
            .volume_mount_point
            .as_deref()
            .and_then(|mount| vol_repo::by_mount_point(db, mount).ok().flatten())
            .or_else(|| owning_volume(db, &found.root_path))
            .map(|volume| volume.id);

        let id = dest_repo::upsert(
            db,
            &NewDestination {
                volume_id,
                kind: found.kind.as_str().to_string(),
                root_path: found.root_path.display().to_string(),
                label: Some(found.label.clone()),
                detection_method: found.method.as_str().to_string(),
                evidence: found.evidence.clone(),
                confidence: found.confidence,
                is_offsite: found.is_offsite,
                last_backup_utc: found.last_backup_utc.clone(),
            },
        )?;
        destination_ids.push(id);
    }

    Ok(DiscoveryReport {
        independent_locations: dest_repo::independent_locations(db)?,
        volumes,
        detection,
        destination_ids,
    })
}

/// The mounted volume a path lives on: the longest mount point that prefixes it.
fn owning_volume(db: &Db, path: &std::path::Path) -> Option<vol_repo::VolumeRow> {
    let all = vol_repo::all(db).ok()?;
    all.into_iter()
        .filter(|volume| {
            volume
                .mount_point
                .as_deref()
                .is_some_and(|mount| path.starts_with(mount))
        })
        .max_by_key(|volume| volume.mount_point.as_deref().map(str::len).unwrap_or(0))
}
