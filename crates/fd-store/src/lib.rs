//! # fd-store — SQLite persistence
//!
//! Schema is versioned from day one with forward-only migrations. A shipped
//! migration is never edited; the next number is added instead.
//!
//! The database is the only file FireDrill writes outside the restore sandbox,
//! and it lives under Application Support. Directory creation goes through
//! [`fd_io::appdir`], so even this crate has no independent write path.

#![warn(missing_debug_implementations)]

pub mod db;
pub mod migrate;
pub mod repo;
pub mod time;

pub use db::{open, open_in_memory, Db, StoreError};
pub use migrate::{applied_version, migrate_to_latest, SCHEMA_VERSION};
