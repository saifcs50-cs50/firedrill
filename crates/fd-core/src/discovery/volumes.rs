//! Volume discovery.

use super::DiscoveryError;
use fd_platform::Platform;
use fd_store::repo::volumes::{self, NewVolume, VolumeRow};
use fd_store::Db;

/// What a refresh found.
#[derive(Debug, Clone)]
pub struct VolumeRefresh {
    /// Every volume ever seen, mounted ones first.
    pub volumes: Vec<VolumeRow>,
    /// How many were mounted at the time of the scan.
    pub mounted: usize,
    /// How many previously-seen volumes are no longer mounted.
    pub unmounted: usize,
    /// Volumes whose hardware detail could not be read, and why.
    pub degraded: Vec<(String, String)>,
}

/// Enumerate every mounted volume and record it.
///
/// Volumes that disappear are marked unmounted rather than deleted: an external
/// drive sitting in a drawer is still part of the backup story, and forgetting
/// it would make the 3-2-1 audit over-report every time someone unplugged
/// something.
pub fn refresh(db: &Db, platform: &dyn Platform) -> Result<VolumeRefresh, DiscoveryError> {
    let found = platform.volumes()?;
    let mut seen_ids = Vec::new();
    let mut degraded = Vec::new();

    for info in found.iter().filter(|v| v.is_user_relevant()) {
        if let Some(reason) = &info.detail_unavailable {
            degraded.push((info.mount_point.display().to_string(), reason.clone()));
        }

        let id = volumes::upsert(
            db,
            &NewVolume {
                volume_uuid: info.volume_uuid.clone(),
                name: info.name.clone(),
                mount_point: Some(info.mount_point.display().to_string()),
                device_node: info.device_node.clone(),
                filesystem: Some(info.filesystem.clone()),
                connection: info.connection.as_str().to_string(),
                is_internal: info.is_internal,
                is_network: info.is_network,
                is_removable: info.is_removable,
                capacity_bytes: info.capacity_bytes.and_then(|v| i64::try_from(v).ok()),
                free_bytes: info.free_bytes.and_then(|v| i64::try_from(v).ok()),
                model: info.model.clone(),
                // SMART supplies the serial in Phase 4; nothing here invents one.
                serial: None,
                physical_disk: info.physical_disk.clone(),
            },
        )?;
        seen_ids.push(id);
    }

    let unmounted = volumes::mark_unmounted_except(db, &seen_ids)?;
    let all = volumes::all(db)?;

    Ok(VolumeRefresh {
        mounted: seen_ids.len(),
        unmounted,
        volumes: all,
        degraded,
    })
}
