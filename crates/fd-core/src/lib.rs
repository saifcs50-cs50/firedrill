//! # fd-core — FireDrill's domain logic
//!
//! Coverage classification, drill sampling, verification, integrity scanning,
//! scoring, and reports live here. This crate reaches the filesystem only
//! through [`fd_io`] and the operating system only through [`fd_platform`].
//!
//! Phase 0 establishes the crate and the engine identity that every immutable
//! drill record is stamped with. Feature modules land in phases 1 through 5.

#![warn(missing_debug_implementations)]

pub mod coverage;
pub mod coverage_run;
pub mod discovery;
pub mod selftest;

/// The engine version recorded on every drill and report, so a result can
/// always be attributed to the code that produced it.
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// A one-line identity string for reports and logs.
pub fn engine_identity() -> String {
    format!("firedrill-engine/{ENGINE_VERSION}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_identity_carries_the_version() {
        assert!(engine_identity().starts_with("firedrill-engine/"));
        assert!(engine_identity().contains(ENGINE_VERSION));
    }
}
