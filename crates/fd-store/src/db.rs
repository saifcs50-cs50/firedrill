//! Opening the database.

use crate::migrate;
use rusqlite::Connection;
use std::fmt;
use std::path::{Path, PathBuf};

/// The database file name inside Application Support.
pub const DB_FILE_NAME: &str = "firedrill.sqlite3";

/// Failures from the store.
#[derive(Debug)]
pub enum StoreError {
    /// SQLite itself refused.
    Sqlite(rusqlite::Error),
    /// A migration could not be applied.
    Migration(String),
    /// The containing directory could not be prepared.
    Io(fd_io::IoError),
    /// A stored value could not be parsed back into its type.
    Corrupt { detail: String },
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(e) => write!(f, "database error: {e}"),
            Self::Migration(m) => write!(f, "schema migration failed: {m}"),
            Self::Io(e) => write!(f, "{e}"),
            Self::Corrupt { detail } => write!(f, "unreadable stored value: {detail}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(value: rusqlite::Error) -> Self {
        Self::Sqlite(value)
    }
}

impl From<fd_io::IoError> for StoreError {
    fn from(value: fd_io::IoError) -> Self {
        Self::Io(value)
    }
}

/// A migrated, ready-to-use connection.
#[derive(Debug)]
pub struct Db {
    conn: Connection,
    path: Option<PathBuf>,
}

impl Db {
    /// Borrow the connection for queries.
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Borrow the connection mutably, for transactions.
    pub fn conn_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    /// Where the database lives, if it is not in memory.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
}

/// Open (creating if needed) the database under an Application Support
/// directory, and migrate it to the latest schema.
pub fn open(app_support: &Path) -> Result<Db, StoreError> {
    fd_io::appdir::ensure_dir(app_support)?;
    let path = app_support.join(DB_FILE_NAME);
    let mut conn = Connection::open(&path)?;
    configure(&conn)?;
    migrate::migrate_to_latest(&mut conn)?;
    Ok(Db {
        conn,
        path: Some(path),
    })
}

/// An in-memory database, migrated. Used by tests.
pub fn open_in_memory() -> Result<Db, StoreError> {
    let mut conn = Connection::open_in_memory()?;
    configure(&conn)?;
    migrate::migrate_to_latest(&mut conn)?;
    Ok(Db { conn, path: None })
}

/// Connection-level settings.
///
/// WAL keeps a background drill's writes from blocking the UI's reads.
/// `foreign_keys` is off by default in SQLite and must be enabled per
/// connection, which is a classic way for referential integrity to be quietly
/// absent, so it is set here and asserted in tests.
fn configure(conn: &Connection) -> Result<(), StoreError> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    Ok(())
}
