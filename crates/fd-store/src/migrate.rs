//! Forward-only schema migrations.
//!
//! Each phase adds a numbered file. Shipped migrations are immutable: editing
//! one silently diverges every database already in the field from every
//! database created fresh, which is the kind of bug that only shows up in a
//! customer's data.

use crate::db::StoreError;
use rusqlite::Connection;
use rusqlite_migration::{Migrations, M};

/// The schema version this build expects.
pub const SCHEMA_VERSION: usize = 3;

/// Every migration, in order. Append only.
fn migrations() -> Migrations<'static> {
    Migrations::new(vec![
        // 001 (Phase 0): settings, tool probes, volumes, scans.
        M::up(include_str!("../migrations/001_core.sql")),
        // 002 (Phase 1): destinations, coverage map, exclusions.
        M::up(include_str!("../migrations/002_discovery.sql")),
        // 003 (Phase 1): what a scan could and could not inspect.
        M::up(include_str!("../migrations/003_scan_context.sql")),
    ])
}

/// Bring a connection up to [`SCHEMA_VERSION`].
pub fn migrate_to_latest(conn: &mut Connection) -> Result<(), StoreError> {
    migrations()
        .to_latest(conn)
        .map_err(|e| StoreError::Migration(e.to_string()))
}

/// The schema version currently applied to this connection.
pub fn applied_version(conn: &Connection) -> Result<usize, StoreError> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    Ok(version.max(0) as usize)
}
