//! The coverage map.
//!
//! The question this answers is the one nobody can currently answer: *what on
//! this machine is not backed up anywhere?*
//!
//! It works by walking the source once, rolling up recursive size, file count,
//! and newest modification time per directory, then, for each directory big
//! enough to matter, resolving where that directory *would* live inside each
//! detected destination and spot-checking whether a sample of its files is
//! actually there.
//!
//! Coverage is therefore evidence, not an assertion: every entry records how
//! many sampled files were found out of how many were looked for.

mod classify;
mod scan;
mod store;
mod types;

pub use scan::scan;
pub use store::{run_and_store, StoredCoverage};
pub use types::{
    exposure, time_machine_exclusions, CoverageEntry, CoverageMap, CoverageOptions, CoverageStatus,
    Exclusion, ExclusionSource,
};
