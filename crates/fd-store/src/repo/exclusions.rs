//! Paths deliberately not backed up.
//!
//! Reporting a folder the user chose to exclude as a coverage gap is the
//! fastest way to teach them to ignore FireDrill, so these are respected. Each
//! row keeps its source, so a report can say *whose* decision an exclusion was.

use crate::db::{Db, StoreError};

/// An exclusion as the store holds it. `path` may begin with `~/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExclusionRow {
    pub path: String,
    /// `time_machine`, `user`, or `system`.
    pub source: String,
    pub note: Option<String>,
}

/// Every stored exclusion.
pub fn all(db: &Db) -> Result<Vec<ExclusionRow>, StoreError> {
    let mut stmt = db
        .conn()
        .prepare("SELECT path, source, note FROM exclusions ORDER BY source, path")?;
    let rows = stmt.query_map([], |row| {
        Ok(ExclusionRow {
            path: row.get(0)?,
            source: row.get(1)?,
            note: row.get(2)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}
