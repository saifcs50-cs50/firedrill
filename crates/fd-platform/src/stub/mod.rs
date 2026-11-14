//! Non-macOS placeholder.
//!
//! Every method reports `Unsupported` rather than guessing. A port begins by
//! replacing this file, not by rewriting `fd-core`.

use crate::{Platform, PlatformError};
use std::path::PathBuf;

/// Host services on a platform FireDrill does not support yet.
#[derive(Debug, Default, Clone, Copy)]
pub struct Stub;

impl Stub {
    pub fn new() -> Self {
        Self
    }
}

impl Platform for Stub {
    fn name(&self) -> &'static str {
        "unsupported"
    }

    fn home_dir(&self) -> Result<PathBuf, PlatformError> {
        Err(PlatformError::Unsupported {
            platform: "this platform",
            service: "home_dir",
        })
    }

    fn app_support_dir(&self) -> Result<PathBuf, PlatformError> {
        Err(PlatformError::Unsupported {
            platform: "this platform",
            service: "app_support_dir",
        })
    }

    fn volumes(&self) -> Result<Vec<crate::volumes::VolumeInfo>, PlatformError> {
        Err(PlatformError::Unsupported {
            platform: "this platform",
            service: "volumes",
        })
    }
}
