//! macOS implementation.

use crate::{Platform, PlatformError};
use std::path::PathBuf;

/// macOS host services.
#[derive(Debug, Default, Clone, Copy)]
pub struct MacOs;

impl MacOs {
    pub fn new() -> Self {
        Self
    }
}

impl Platform for MacOs {
    fn name(&self) -> &'static str {
        "macos"
    }

    fn home_dir(&self) -> Result<PathBuf, PlatformError> {
        // Read from the environment rather than `NSHomeDirectory` so this stays
        // free of Objective-C bindings, which would need a linker setup that
        // Command Line Tools alone does not reliably provide.
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or(PlatformError::Environment { variable: "HOME" })
    }

    fn app_support_dir(&self) -> Result<PathBuf, PlatformError> {
        let home = self.home_dir()?;
        Ok(fd_io::appdir::app_support_dir(&home)?)
    }

    fn volumes(&self) -> Result<Vec<crate::volumes::VolumeInfo>, PlatformError> {
        crate::volumes::enumerate()
    }
}
