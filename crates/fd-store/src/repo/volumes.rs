//! Volumes.
//!
//! Rows are kept after a volume is unmounted. An external drive that is
//! currently unplugged is still part of your backup story, and forgetting it
//! would make the 3-2-1 audit silently over-report every time someone tidied
//! their desk.

use crate::db::{Db, StoreError};
use crate::time::now_utc;
use rusqlite::params;

/// A volume as the store holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeRow {
    pub id: i64,
    pub volume_uuid: Option<String>,
    pub name: String,
    /// `None` means currently unmounted.
    pub mount_point: Option<String>,
    pub device_node: Option<String>,
    pub filesystem: Option<String>,
    pub connection: String,
    pub is_internal: bool,
    pub is_network: bool,
    pub is_removable: Option<bool>,
    pub capacity_bytes: Option<i64>,
    pub free_bytes: Option<i64>,
    pub model: Option<String>,
    pub serial: Option<String>,
    pub physical_disk: Option<String>,
    pub first_seen_utc: String,
    pub last_seen_utc: String,
}

impl VolumeRow {
    /// Whether this volume is mounted right now.
    pub fn is_mounted(&self) -> bool {
        self.mount_point.is_some()
    }
}

/// What a caller supplies to record a volume it just saw.
#[derive(Debug, Clone, Default)]
pub struct NewVolume {
    pub volume_uuid: Option<String>,
    pub name: String,
    pub mount_point: Option<String>,
    pub device_node: Option<String>,
    pub filesystem: Option<String>,
    pub connection: String,
    pub is_internal: bool,
    pub is_network: bool,
    pub is_removable: Option<bool>,
    pub capacity_bytes: Option<i64>,
    pub free_bytes: Option<i64>,
    pub model: Option<String>,
    pub serial: Option<String>,
    pub physical_disk: Option<String>,
}

/// Record a volume, returning its id.
///
/// Identity is the volume UUID when there is one, and the mount point
/// otherwise. UUID is preferred because a drive that gets remounted at
/// `/Volumes/Archive 1` is still the same drive, and treating it as new would
/// scatter its history.
pub fn upsert(db: &Db, volume: &NewVolume) -> Result<i64, StoreError> {
    let now = now_utc();

    let existing: Option<i64> = match &volume.volume_uuid {
        Some(uuid) => db
            .conn()
            .query_row(
                "SELECT id FROM volumes WHERE volume_uuid = ?1",
                params![uuid],
                |r| r.get(0),
            )
            .ok(),
        None => db
            .conn()
            .query_row(
                "SELECT id FROM volumes WHERE volume_uuid IS NULL AND mount_point = ?1",
                params![volume.mount_point],
                |r| r.get(0),
            )
            .ok(),
    };

    if let Some(id) = existing {
        db.conn().execute(
            "UPDATE volumes SET
                name = ?2, mount_point = ?3, device_node = ?4, filesystem = ?5,
                connection = ?6, is_internal = ?7, is_network = ?8, is_removable = ?9,
                capacity_bytes = ?10, free_bytes = ?11, model = ?12,
                serial = COALESCE(?13, serial), physical_disk = ?14, last_seen_utc = ?15
             WHERE id = ?1",
            params![
                id,
                volume.name,
                volume.mount_point,
                volume.device_node,
                volume.filesystem,
                volume.connection,
                volume.is_internal as i64,
                volume.is_network as i64,
                volume.is_removable.map(|r| r as i64),
                volume.capacity_bytes,
                volume.free_bytes,
                volume.model,
                volume.serial,
                volume.physical_disk,
                now,
            ],
        )?;
        return Ok(id);
    }

    db.conn().execute(
        "INSERT INTO volumes
            (volume_uuid, name, mount_point, device_node, filesystem, connection,
             is_internal, is_network, is_removable, capacity_bytes, free_bytes,
             model, serial, physical_disk, first_seen_utc, last_seen_utc)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?15)",
        params![
            volume.volume_uuid,
            volume.name,
            volume.mount_point,
            volume.device_node,
            volume.filesystem,
            volume.connection,
            volume.is_internal as i64,
            volume.is_network as i64,
            volume.is_removable.map(|r| r as i64),
            volume.capacity_bytes,
            volume.free_bytes,
            volume.model,
            volume.serial,
            volume.physical_disk,
            now,
        ],
    )?;
    Ok(db.conn().last_insert_rowid())
}

/// Clear the mount point of every volume not in `still_mounted`.
///
/// The row survives; only its mounted-ness changes.
pub fn mark_unmounted_except(db: &Db, still_mounted: &[i64]) -> Result<usize, StoreError> {
    let placeholders = if still_mounted.is_empty() {
        "SELECT NULL".to_string()
    } else {
        still_mounted
            .iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(",")
    };
    let sql = format!(
        "UPDATE volumes SET mount_point = NULL, free_bytes = NULL
         WHERE mount_point IS NOT NULL AND id NOT IN ({placeholders})"
    );
    Ok(db.conn().execute(&sql, [])?)
}

fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<VolumeRow> {
    Ok(VolumeRow {
        id: row.get(0)?,
        volume_uuid: row.get(1)?,
        name: row.get(2)?,
        mount_point: row.get(3)?,
        device_node: row.get(4)?,
        filesystem: row.get(5)?,
        connection: row.get(6)?,
        is_internal: row.get::<_, i64>(7)? != 0,
        is_network: row.get::<_, i64>(8)? != 0,
        is_removable: row.get::<_, Option<i64>>(9)?.map(|v| v != 0),
        capacity_bytes: row.get(10)?,
        free_bytes: row.get(11)?,
        model: row.get(12)?,
        serial: row.get(13)?,
        physical_disk: row.get(14)?,
        first_seen_utc: row.get(15)?,
        last_seen_utc: row.get(16)?,
    })
}

const COLUMNS: &str = "id, volume_uuid, name, mount_point, device_node, filesystem, connection,
     is_internal, is_network, is_removable, capacity_bytes, free_bytes, model, serial,
     physical_disk, first_seen_utc, last_seen_utc";

/// Every volume ever seen, mounted first, then by name.
pub fn all(db: &Db) -> Result<Vec<VolumeRow>, StoreError> {
    let sql = format!(
        "SELECT {COLUMNS} FROM volumes
         ORDER BY (mount_point IS NULL), is_internal DESC, name"
    );
    let mut stmt = db.conn().prepare(&sql)?;
    let rows = stmt.query_map([], read)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// Look one up by mount point.
pub fn by_mount_point(db: &Db, mount_point: &str) -> Result<Option<VolumeRow>, StoreError> {
    let sql = format!("SELECT {COLUMNS} FROM volumes WHERE mount_point = ?1");
    let mut stmt = db.conn().prepare(&sql)?;
    let mut rows = stmt.query(params![mount_point])?;
    match rows.next()? {
        Some(row) => Ok(Some(read(row)?)),
        None => Ok(None),
    }
}

/// Volumes grouped by the physical disk they sit on.
///
/// Used by the 3-2-1 audit: every group with more than one member is a set of
/// "copies" that would all be lost together.
///
/// Only a *mounted* volume is grouped by its disk. See [`hardware_key`].
pub fn by_physical_disk(db: &Db) -> Result<Vec<(String, Vec<VolumeRow>)>, StoreError> {
    let mut groups: Vec<(String, Vec<VolumeRow>)> = Vec::new();
    for volume in all(db)? {
        let key = hardware_key(&volume);
        match groups.iter_mut().find(|(existing, _)| *existing == key) {
            Some((_, members)) => members.push(volume),
            None => groups.push((key, vec![volume])),
        }
    }
    Ok(groups)
}

/// The identity used to decide which volumes share hardware.
///
/// A BSD identifier such as `disk2` is handed out at attach time and given to
/// the next device once this one goes away. So an unmounted volume's recorded
/// `physical_disk` names whatever holds that identifier *now*, not the disk the
/// volume lived on. Grouping by it once told a user that an ejected installer
/// image and a live backup drive "fail together". An unmounted volume is keyed
/// by its own identity instead, and stands alone until it is seen again.
///
/// [`crate::repo::destinations::independent_locations`] applies the same rule
/// in SQL; the two must not drift apart.
pub fn hardware_key(volume: &VolumeRow) -> String {
    volume
        .physical_disk
        .clone()
        .filter(|_| volume.is_mounted())
        .or_else(|| volume.volume_uuid.clone())
        .unwrap_or_else(|| volume.name.clone())
}
