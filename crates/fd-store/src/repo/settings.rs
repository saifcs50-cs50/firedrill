//! Key-value settings.

use crate::db::{Db, StoreError};
use crate::time::now_utc;

/// Read a setting.
pub fn get(db: &Db, key: &str) -> Result<Option<String>, StoreError> {
    let mut stmt = db
        .conn()
        .prepare("SELECT value FROM settings WHERE key = ?1")?;
    let mut rows = stmt.query([key])?;
    match rows.next()? {
        Some(row) => Ok(Some(row.get(0)?)),
        None => Ok(None),
    }
}

/// Read a setting as `u64`.
///
/// A value that will not parse is reported as [`StoreError::Corrupt`] rather
/// than silently falling back to a default, because the settings that use this
/// are the sandbox cap and the free-space floor, and quietly substituting a
/// default for either of those is a safety failure.
pub fn get_u64(db: &Db, key: &str) -> Result<Option<u64>, StoreError> {
    match get(db, key)? {
        None => Ok(None),
        Some(raw) => raw
            .parse::<u64>()
            .map(Some)
            .map_err(|_| StoreError::Corrupt {
                detail: format!("setting `{key}` is not a number: {raw:?}"),
            }),
    }
}

/// Write a setting.
pub fn set(db: &Db, key: &str, value: &str) -> Result<(), StoreError> {
    db.conn().execute(
        "INSERT INTO settings (key, value, updated_utc) VALUES (?1, ?2, ?3)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value, updated_utc = excluded.updated_utc",
        rusqlite::params![key, value, now_utc()],
    )?;
    Ok(())
}

/// Every setting, for the settings screen and for report provenance.
pub fn all(db: &Db) -> Result<Vec<(String, String)>, StoreError> {
    let mut stmt = db
        .conn()
        .prepare("SELECT key, value FROM settings ORDER BY key")?;
    let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}
