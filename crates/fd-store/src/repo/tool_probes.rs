//! Cached tool availability.
//!
//! Persisted so a report can state which verification levels were even possible
//! when it ran. A report that does not distinguish "decode check passed" from
//! "decode check could not run" is worse than no report.

use crate::db::{Db, StoreError};
use crate::time::now_utc;

/// One probe result, in the shape the store holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolProbeRow {
    pub name: String,
    pub path: Option<String>,
    pub version: Option<String>,
    pub available: bool,
    pub needs_elevation: bool,
    pub capability: String,
    pub install_hint: String,
    pub probed_utc: String,
}

/// Record a probe result, replacing any previous one for that tool.
pub fn upsert(db: &Db, row: &ToolProbeRow) -> Result<(), StoreError> {
    db.conn().execute(
        "INSERT INTO tool_probes
            (name, path, version, available, needs_elevation, capability, install_hint, probed_utc)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT (name) DO UPDATE SET
            path = excluded.path,
            version = excluded.version,
            available = excluded.available,
            needs_elevation = excluded.needs_elevation,
            capability = excluded.capability,
            install_hint = excluded.install_hint,
            probed_utc = excluded.probed_utc",
        rusqlite::params![
            row.name,
            row.path,
            row.version,
            row.available as i64,
            row.needs_elevation as i64,
            row.capability,
            row.install_hint,
            if row.probed_utc.is_empty() {
                now_utc()
            } else {
                row.probed_utc.clone()
            },
        ],
    )?;
    Ok(())
}

/// Every recorded probe.
pub fn all(db: &Db) -> Result<Vec<ToolProbeRow>, StoreError> {
    let mut stmt = db.conn().prepare(
        "SELECT name, path, version, available, needs_elevation, capability, install_hint, probed_utc
         FROM tool_probes ORDER BY name",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(ToolProbeRow {
            name: row.get(0)?,
            path: row.get(1)?,
            version: row.get(2)?,
            available: row.get::<_, i64>(3)? != 0,
            needs_elevation: row.get::<_, i64>(4)? != 0,
            capability: row.get(5)?,
            install_hint: row.get(6)?,
            probed_utc: row.get(7)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// Tools that are missing, for the "what is disabled" banner.
pub fn unavailable(db: &Db) -> Result<Vec<ToolProbeRow>, StoreError> {
    Ok(all(db)?.into_iter().filter(|r| !r.available).collect())
}
