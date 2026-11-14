//! Backup destinations.
//!
//! Every row carries the confidence and the evidence that produced it, so a
//! heuristic guess can never be mistaken later for something the system was
//! told. See `fd_core::discovery::destinations`.

use crate::db::{Db, StoreError};
use crate::time::now_utc;
use rusqlite::params;

/// A destination as the store holds it.
#[derive(Debug, Clone, PartialEq)]
pub struct DestinationRow {
    pub id: i64,
    pub volume_id: Option<i64>,
    pub kind: String,
    pub root_path: String,
    pub label: Option<String>,
    pub detection_method: String,
    /// JSON array of strings: exactly what matched.
    pub detection_evidence: Option<String>,
    pub confidence: f64,
    pub is_offsite: bool,
    pub enabled: bool,
    pub last_backup_utc: Option<String>,
    pub first_seen_utc: String,
    pub last_seen_utc: String,
}

impl DestinationRow {
    /// Whether this destination was reported by the system rather than guessed.
    pub fn is_authoritative(&self) -> bool {
        self.detection_method == "tmutil" || self.detection_method == "user_added"
    }

    /// The evidence list, or an empty vector if it will not parse.
    ///
    /// A malformed row degrades to "no evidence shown" rather than taking down
    /// the destinations screen.
    pub fn evidence(&self) -> Vec<String> {
        self.detection_evidence
            .as_deref()
            .and_then(|json| serde_json::from_str::<Vec<String>>(json).ok())
            .unwrap_or_default()
    }
}

/// What a caller supplies to record a detected destination.
#[derive(Debug, Clone, Default)]
pub struct NewDestination {
    pub volume_id: Option<i64>,
    pub kind: String,
    pub root_path: String,
    pub label: Option<String>,
    pub detection_method: String,
    pub evidence: Vec<String>,
    pub confidence: f64,
    pub is_offsite: bool,
    pub last_backup_utc: Option<String>,
}

/// Record a destination, returning its id.
///
/// Identity is `(root_path, kind)`. Re-detecting refreshes confidence,
/// evidence, and freshness but never resurrects a destination the user
/// disabled — `enabled` is deliberately absent from the update list.
pub fn upsert(db: &Db, destination: &NewDestination) -> Result<i64, StoreError> {
    let now = now_utc();
    let evidence =
        serde_json::to_string(&destination.evidence).unwrap_or_else(|_| "[]".to_string());

    db.conn().execute(
        "INSERT INTO destinations
            (volume_id, kind, root_path, label, detection_method, detection_evidence,
             confidence, is_offsite, enabled, last_backup_utc, first_seen_utc, last_seen_utc)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,1,?9,?10,?10)
         ON CONFLICT (root_path, kind) DO UPDATE SET
            volume_id = excluded.volume_id,
            label = excluded.label,
            detection_method = excluded.detection_method,
            detection_evidence = excluded.detection_evidence,
            confidence = excluded.confidence,
            is_offsite = excluded.is_offsite,
            last_backup_utc = excluded.last_backup_utc,
            last_seen_utc = excluded.last_seen_utc",
        params![
            destination.volume_id,
            destination.kind,
            destination.root_path,
            destination.label,
            destination.detection_method,
            evidence,
            destination.confidence,
            destination.is_offsite as i64,
            destination.last_backup_utc,
            now,
        ],
    )?;

    let id: i64 = db.conn().query_row(
        "SELECT id FROM destinations WHERE root_path = ?1 AND kind = ?2",
        params![destination.root_path, destination.kind],
        |row| row.get(0),
    )?;
    Ok(id)
}

const COLUMNS: &str = "id, volume_id, kind, root_path, label, detection_method,
     detection_evidence, confidence, is_offsite, enabled, last_backup_utc,
     first_seen_utc, last_seen_utc";

fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<DestinationRow> {
    Ok(DestinationRow {
        id: row.get(0)?,
        volume_id: row.get(1)?,
        kind: row.get(2)?,
        root_path: row.get(3)?,
        label: row.get(4)?,
        detection_method: row.get(5)?,
        detection_evidence: row.get(6)?,
        confidence: row.get(7)?,
        is_offsite: row.get::<_, i64>(8)? != 0,
        enabled: row.get::<_, i64>(9)? != 0,
        last_backup_utc: row.get(10)?,
        first_seen_utc: row.get(11)?,
        last_seen_utc: row.get(12)?,
    })
}

/// Every destination, most trustworthy first.
pub fn all(db: &Db) -> Result<Vec<DestinationRow>, StoreError> {
    let sql =
        format!("SELECT {COLUMNS} FROM destinations ORDER BY enabled DESC, confidence DESC, kind");
    let mut stmt = db.conn().prepare(&sql)?;
    let rows = stmt.query_map([], read)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// Destinations the user has not switched off.
pub fn enabled(db: &Db) -> Result<Vec<DestinationRow>, StoreError> {
    Ok(all(db)?.into_iter().filter(|d| d.enabled).collect())
}

/// Turn a destination on or off.
pub fn set_enabled(db: &Db, id: i64, enabled: bool) -> Result<(), StoreError> {
    db.conn().execute(
        "UPDATE destinations SET enabled = ?2 WHERE id = ?1",
        params![id, enabled as i64],
    )?;
    Ok(())
}

/// How many independent places hold copies.
///
/// Independence is by physical disk, falling back to the destination's own
/// root when the volume is unknown. Two destinations on one drive count once —
/// that is the whole point, and it is what makes the 3-2-1 audit refuse to
/// report a false green for a partitioned disk.
///
/// The disk is only trusted while its volume is mounted, because BSD disk
/// identifiers are recycled — the same rule as
/// [`crate::repo::volumes::hardware_key`].
pub fn independent_locations(db: &Db) -> Result<usize, StoreError> {
    let mut keys: Vec<String> = Vec::new();
    for destination in enabled(db)? {
        let key = match destination.volume_id {
            Some(volume_id) => db
                .conn()
                .query_row(
                    "SELECT COALESCE(
                         CASE WHEN mount_point IS NOT NULL THEN physical_disk END,
                         volume_uuid, name)
                     FROM volumes WHERE id = ?1",
                    params![volume_id],
                    |row| row.get::<_, String>(0),
                )
                .unwrap_or_else(|_| destination.root_path.clone()),
            // Cloud destinations have no volume; each provider is its own site.
            None => destination.kind.clone(),
        };
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    Ok(keys.len())
}
