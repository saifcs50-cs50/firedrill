//! Scans.
//!
//! Scanning a multi-terabyte volume takes time, so a scan is a resumable
//! record rather than a function call. `cursor` holds the last path fully
//! processed; a resumed scan skips forward to it instead of starting over.

use crate::db::{Db, StoreError};
use crate::time::now_utc;
use rusqlite::params;

/// What a scan is looking at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanKind {
    Coverage,
    HashIndex,
}

impl ScanKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Coverage => "coverage",
            Self::HashIndex => "hash_index",
        }
    }
}

/// Where a scan got to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanStatus {
    Running,
    Paused,
    Completed,
    Cancelled,
    Failed,
}

impl ScanStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }

    /// Whether a scan in this state can be picked up again.
    pub fn is_resumable(&self) -> bool {
        matches!(self, Self::Paused | Self::Cancelled)
    }
}

/// A scan row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanRow {
    pub id: i64,
    pub kind: String,
    pub root_path: String,
    pub volume_id: Option<i64>,
    pub status: String,
    /// Last path fully processed. Resume point.
    pub cursor: Option<String>,
    pub dirs_scanned: i64,
    pub files_scanned: i64,
    pub bytes_scanned: i64,
    pub started_utc: String,
    pub finished_utc: Option<String>,
    pub error: Option<String>,
    /// JSON: what the scan could and could not inspect. `None` for scans that
    /// predate migration 003 — which is "not recorded", never "nothing blocked".
    pub context: Option<String>,
}

impl ScanRow {
    pub fn is_resumable(&self) -> bool {
        matches!(self.status.as_str(), "paused" | "cancelled")
    }
}

/// Start a scan, returning its id.
pub fn begin(
    db: &Db,
    kind: ScanKind,
    root_path: &str,
    volume_id: Option<i64>,
) -> Result<i64, StoreError> {
    db.conn().execute(
        "INSERT INTO scans (kind, root_path, volume_id, status, started_utc)
         VALUES (?1, ?2, ?3, 'running', ?4)",
        params![kind.as_str(), root_path, volume_id, now_utc()],
    )?;
    Ok(db.conn().last_insert_rowid())
}

/// Record progress mid-scan.
///
/// Called periodically rather than per file: writing a row for every file on a
/// million-file volume would cost more than the scan itself.
pub fn progress(
    db: &Db,
    id: i64,
    cursor: Option<&str>,
    dirs: u64,
    files: u64,
    bytes: u64,
) -> Result<(), StoreError> {
    db.conn().execute(
        "UPDATE scans SET cursor = COALESCE(?2, cursor), dirs_scanned = ?3,
                          files_scanned = ?4, bytes_scanned = ?5
         WHERE id = ?1",
        params![id, cursor, dirs as i64, files as i64, bytes as i64],
    )?;
    Ok(())
}

/// Close a scan out.
pub fn finish(db: &Db, id: i64, status: ScanStatus, error: Option<&str>) -> Result<(), StoreError> {
    db.conn().execute(
        "UPDATE scans SET status = ?2, finished_utc = ?3, error = ?4 WHERE id = ?1",
        params![id, status.as_str(), now_utc(), error],
    )?;
    Ok(())
}

/// Record what a scan could and could not inspect, as JSON.
///
/// Written once the scan has finished, because the count of unreadable entries
/// is only known then.
pub fn set_context(db: &Db, id: i64, context_json: &str) -> Result<(), StoreError> {
    db.conn().execute(
        "UPDATE scans SET context = ?2 WHERE id = ?1",
        params![id, context_json],
    )?;
    Ok(())
}

const COLUMNS: &str = "id, kind, root_path, volume_id, status, cursor, dirs_scanned,
     files_scanned, bytes_scanned, started_utc, finished_utc, error, context";

fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<ScanRow> {
    Ok(ScanRow {
        id: row.get(0)?,
        kind: row.get(1)?,
        root_path: row.get(2)?,
        volume_id: row.get(3)?,
        status: row.get(4)?,
        cursor: row.get(5)?,
        dirs_scanned: row.get(6)?,
        files_scanned: row.get(7)?,
        bytes_scanned: row.get(8)?,
        started_utc: row.get(9)?,
        finished_utc: row.get(10)?,
        error: row.get(11)?,
        context: row.get(12)?,
    })
}

/// One scan by id.
pub fn get(db: &Db, id: i64) -> Result<Option<ScanRow>, StoreError> {
    let sql = format!("SELECT {COLUMNS} FROM scans WHERE id = ?1");
    let mut stmt = db.conn().prepare(&sql)?;
    let mut rows = stmt.query(params![id])?;
    match rows.next()? {
        Some(row) => Ok(Some(read(row)?)),
        None => Ok(None),
    }
}

/// The most recent completed scan of a kind, which is the one whose results the
/// UI should show.
pub fn latest_completed(db: &Db, kind: ScanKind) -> Result<Option<ScanRow>, StoreError> {
    let sql = format!(
        "SELECT {COLUMNS} FROM scans
         WHERE kind = ?1 AND status = 'completed'
         ORDER BY started_utc DESC LIMIT 1"
    );
    let mut stmt = db.conn().prepare(&sql)?;
    let mut rows = stmt.query(params![kind.as_str()])?;
    match rows.next()? {
        Some(row) => Ok(Some(read(row)?)),
        None => Ok(None),
    }
}

/// A scan of this root that stopped partway and could be picked up.
pub fn resumable(db: &Db, kind: ScanKind, root_path: &str) -> Result<Option<ScanRow>, StoreError> {
    let sql = format!(
        "SELECT {COLUMNS} FROM scans
         WHERE kind = ?1 AND root_path = ?2 AND status IN ('paused','cancelled')
         ORDER BY started_utc DESC LIMIT 1"
    );
    let mut stmt = db.conn().prepare(&sql)?;
    let mut rows = stmt.query(params![kind.as_str(), root_path])?;
    match rows.next()? {
        Some(row) => Ok(Some(read(row)?)),
        None => Ok(None),
    }
}

/// Recent scans, newest first.
pub fn recent(db: &Db, limit: usize) -> Result<Vec<ScanRow>, StoreError> {
    let sql = format!("SELECT {COLUMNS} FROM scans ORDER BY started_utc DESC LIMIT ?1");
    let mut stmt = db.conn().prepare(&sql)?;
    let rows = stmt.query_map(params![limit as i64], read)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// Mark any scan still flagged `running` as failed.
///
/// Called at startup: a scan that was running when the process died is not
/// running now, and leaving it that way would make the UI wait forever for
/// something that will never finish.
pub fn reap_orphans(db: &Db) -> Result<usize, StoreError> {
    Ok(db.conn().execute(
        "UPDATE scans SET status = 'failed', finished_utc = ?1,
                          error = 'interrupted — FireDrill exited while this scan was running'
         WHERE status = 'running'",
        params![now_utc()],
    )?)
}
