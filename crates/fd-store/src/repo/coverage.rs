//! The coverage map.
//!
//! Rows are written per scan, so history is preserved and a scan in progress
//! never disturbs the results the UI is currently showing.

use crate::db::{Db, StoreError};
use rusqlite::params;
use std::collections::HashMap;

/// One classified directory as the store holds it.
#[derive(Debug, Clone, PartialEq)]
pub struct CoverageRow {
    pub id: i64,
    pub scan_id: i64,
    pub path: String,
    pub volume_id: Option<i64>,
    pub depth: i64,
    pub size_bytes: i64,
    pub file_count: i64,
    pub newest_mtime_utc: Option<String>,
    pub status: String,
    /// JSON array of destination ids.
    pub covered_by: Option<String>,
    pub sampled_found: i64,
    pub sampled_total: i64,
    pub excluded_by: Option<String>,
    pub note: Option<String>,
}

impl CoverageRow {
    /// Whether this row is real exposure the user should act on.
    pub fn is_a_gap(&self) -> bool {
        matches!(self.status.as_str(), "uncovered" | "partial")
    }

    /// Destination ids covering this, or empty if the column will not parse.
    pub fn covered_by_ids(&self) -> Vec<i64> {
        self.covered_by
            .as_deref()
            .and_then(|json| serde_json::from_str::<Vec<i64>>(json).ok())
            .unwrap_or_default()
    }
}

/// What a caller supplies to record one classified directory.
#[derive(Debug, Clone, Default)]
pub struct NewCoverageEntry {
    pub path: String,
    pub volume_id: Option<i64>,
    pub depth: i64,
    pub size_bytes: i64,
    pub file_count: i64,
    pub newest_mtime_utc: Option<String>,
    pub status: String,
    pub covered_by: Vec<i64>,
    pub sampled_found: i64,
    pub sampled_total: i64,
    pub excluded_by: Option<String>,
    pub note: Option<String>,
}

/// Write a whole scan's worth of entries in one transaction.
///
/// A partially written coverage map is worse than none: it would show gaps that
/// are only gaps because the write stopped halfway. All or nothing.
pub fn insert_all(
    db: &mut Db,
    scan_id: i64,
    entries: &[NewCoverageEntry],
) -> Result<usize, StoreError> {
    let transaction = db.conn_mut().transaction()?;
    {
        let mut stmt = transaction.prepare(
            "INSERT INTO coverage_entries
                (scan_id, path, volume_id, depth, size_bytes, file_count, newest_mtime_utc,
                 status, covered_by, sampled_found, sampled_total, excluded_by, note)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)
             ON CONFLICT (scan_id, path) DO NOTHING",
        )?;
        for entry in entries {
            let covered =
                serde_json::to_string(&entry.covered_by).unwrap_or_else(|_| "[]".to_string());
            stmt.execute(params![
                scan_id,
                entry.path,
                entry.volume_id,
                entry.depth,
                entry.size_bytes,
                entry.file_count,
                entry.newest_mtime_utc,
                entry.status,
                covered,
                entry.sampled_found,
                entry.sampled_total,
                entry.excluded_by,
                entry.note,
            ])?;
        }
    }
    transaction.commit()?;
    Ok(entries.len())
}

const COLUMNS: &str = "id, scan_id, path, volume_id, depth, size_bytes, file_count,
     newest_mtime_utc, status, covered_by, sampled_found, sampled_total, excluded_by, note";

fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<CoverageRow> {
    Ok(CoverageRow {
        id: row.get(0)?,
        scan_id: row.get(1)?,
        path: row.get(2)?,
        volume_id: row.get(3)?,
        depth: row.get(4)?,
        size_bytes: row.get(5)?,
        file_count: row.get(6)?,
        newest_mtime_utc: row.get(7)?,
        status: row.get(8)?,
        covered_by: row.get(9)?,
        sampled_found: row.get(10)?,
        sampled_total: row.get(11)?,
        excluded_by: row.get(12)?,
        note: row.get(13)?,
    })
}

/// Every entry from one scan, biggest first.
pub fn for_scan(db: &Db, scan_id: i64) -> Result<Vec<CoverageRow>, StoreError> {
    let sql = format!(
        "SELECT {COLUMNS} FROM coverage_entries WHERE scan_id = ?1
         ORDER BY size_bytes DESC, path"
    );
    let mut stmt = db.conn().prepare(&sql)?;
    let rows = stmt.query_map(params![scan_id], read)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// The gaps from one scan, worst first.
///
/// This is the query behind the headline: *"your Documents are covered; the
/// 400 GB of client footage on the external SSD is not."*
pub fn gaps(db: &Db, scan_id: i64, limit: usize) -> Result<Vec<CoverageRow>, StoreError> {
    let sql = format!(
        "SELECT {COLUMNS} FROM coverage_entries
         WHERE scan_id = ?1 AND status IN ('uncovered','partial')
         ORDER BY size_bytes DESC, newest_mtime_utc DESC
         LIMIT ?2"
    );
    let mut stmt = db.conn().prepare(&sql)?;
    let rows = stmt.query_map(params![scan_id, limit as i64], read)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// Byte totals for one scan, by status.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CoverageTotals {
    pub covered_bytes: i64,
    pub partial_bytes: i64,
    pub uncovered_bytes: i64,
    pub excluded_bytes: i64,
    pub unknown_bytes: i64,
    pub entries: i64,
}

impl CoverageTotals {
    /// Share of *considered* bytes that are covered.
    ///
    /// Excluded bytes are left out of both halves. Counting the user's own
    /// deliberate exclusions against their score would be dishonest, and would
    /// make the number impossible to ever improve.
    pub fn covered_fraction(&self) -> f64 {
        let considered = self.covered_bytes + self.partial_bytes + self.uncovered_bytes;
        if considered <= 0 {
            return 1.0;
        }
        self.covered_bytes as f64 / considered as f64
    }

    /// Bytes that are genuinely exposed.
    pub fn at_risk_bytes(&self) -> i64 {
        self.uncovered_bytes + self.partial_bytes
    }
}

/// Roll up one scan.
///
/// Entries nest — `Documents`, `Documents/Media` and `Documents/Media/DCIM`
/// can all be rows — so summing `size_bytes` counts the same bytes once per
/// level. It once reported 966.5 GB uncovered on a disk holding 477 GB. Each
/// byte is attributed to the deepest entry holding it instead; see
/// [`exclusive_sizes`].
pub fn totals(db: &Db, scan_id: i64) -> Result<CoverageTotals, StoreError> {
    let mut stmt = db
        .conn()
        .prepare("SELECT path, size_bytes, status FROM coverage_entries WHERE scan_id = ?1")?;
    let rows = stmt.query_map(params![scan_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    let mut entries = Vec::new();
    for row in rows {
        entries.push(row?);
    }

    let pairs: Vec<(&str, u64)> = entries
        .iter()
        .map(|(path, size, _)| (path.as_str(), u64::try_from(*size).unwrap_or(0)))
        .collect();
    let attributed = exclusive_sizes(&pairs);

    let mut totals = CoverageTotals {
        entries: entries.len() as i64,
        ..Default::default()
    };
    for ((_, _, status), bytes) in entries.iter().zip(attributed) {
        let bytes = i64::try_from(bytes).unwrap_or(i64::MAX);
        let slot = match status.as_str() {
            "covered" => &mut totals.covered_bytes,
            "partial" => &mut totals.partial_bytes,
            "uncovered" => &mut totals.uncovered_bytes,
            "excluded" => &mut totals.excluded_bytes,
            _ => &mut totals.unknown_bytes,
        };
        *slot = slot.saturating_add(bytes);
    }
    Ok(totals)
}

/// How many bytes each entry holds that no deeper entry claims.
///
/// Returns one value per input, in input order. An entry's parent is its
/// nearest ancestor *that is itself an entry*, found by trimming whole path
/// components — so `/r/Ab` is never mistaken for a child of `/r/A`, which a
/// string-prefix test would do.
pub fn exclusive_sizes(entries: &[(&str, u64)]) -> Vec<u64> {
    let index: HashMap<&str, usize> = entries
        .iter()
        .enumerate()
        .map(|(i, (path, _))| (*path, i))
        .collect();
    let mut exclusive: Vec<u64> = entries.iter().map(|(_, size)| *size).collect();

    for (path, size) in entries {
        if let Some(parent) = nearest_listed_ancestor(path, &index) {
            // A child larger than its parent would be a scan bug; saturating
            // keeps it from wrapping into a nonsense number while the tests
            // catch the bug itself.
            exclusive[parent] = exclusive[parent].saturating_sub(*size);
        }
    }
    exclusive
}

/// The index of the closest ancestor of `path` that appears in `index`.
pub fn nearest_listed_ancestor(path: &str, index: &HashMap<&str, usize>) -> Option<usize> {
    let mut current = path.trim_end_matches('/');
    while let Some((parent, _)) = current.rsplit_once('/') {
        if let Some(&found) = index.get(parent) {
            return Some(found);
        }
        current = parent;
    }
    None
}
