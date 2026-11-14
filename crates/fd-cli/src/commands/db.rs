//! `firedrill db` — database location and schema state.

use super::{app_support, heading};

pub fn run() -> Result<(), String> {
    let dir = app_support()?;
    let db = fd_store::open(&dir).map_err(|e| e.to_string())?;

    heading("Database");
    println!(
        "path              {}",
        db.path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "(memory)".into())
    );
    println!(
        "schema version    {} (expected {})",
        fd_store::applied_version(db.conn()).map_err(|e| e.to_string())?,
        fd_store::SCHEMA_VERSION
    );

    let foreign_keys: i64 = db
        .conn()
        .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let journal: String = db
        .conn()
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    println!(
        "foreign_keys      {}",
        if foreign_keys == 1 { "ON" } else { "OFF" }
    );
    println!("journal_mode      {journal}");

    heading("Settings");
    for (key, value) in fd_store::repo::settings::all(&db).map_err(|e| e.to_string())? {
        println!("{key:<28} {value}");
    }
    Ok(())
}
