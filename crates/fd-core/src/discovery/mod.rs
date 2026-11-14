//! Phase 1 — discovery.
//!
//! What volumes exist, which of them hold backups, and what on this machine is
//! actually covered by one.

pub mod destinations;
pub mod run;
pub mod volumes;

use std::fmt;

/// Why discovery could not complete.
#[derive(Debug)]
pub enum DiscoveryError {
    Platform(fd_platform::PlatformError),
    Store(fd_store::StoreError),
    Io(fd_io::IoError),
}

impl fmt::Display for DiscoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Platform(e) => write!(f, "{e}"),
            Self::Store(e) => write!(f, "{e}"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for DiscoveryError {}

impl DiscoveryError {
    /// Whether this is the user cancelling rather than something failing.
    /// A cancellation is not an error to report, and never a finding.
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Io(fd_io::IoError::Cancelled))
    }
}

impl From<fd_platform::PlatformError> for DiscoveryError {
    fn from(value: fd_platform::PlatformError) -> Self {
        Self::Platform(value)
    }
}
impl From<fd_store::StoreError> for DiscoveryError {
    fn from(value: fd_store::StoreError) -> Self {
        Self::Store(value)
    }
}
impl From<fd_io::IoError> for DiscoveryError {
    fn from(value: fd_io::IoError) -> Self {
        Self::Io(value)
    }
}
