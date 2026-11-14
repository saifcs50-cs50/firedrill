//! FireDrill's own directories.
//!
//! The only directories FireDrill ever creates are its own, under Application
//! Support. Nothing here can be pointed at a source or a backup.

use crate::error::IoError;
use crate::raw;
use std::path::{Path, PathBuf};

/// The bundle identifier, used as the Application Support folder name.
pub const APP_DIR_NAME: &str = "com.firedrill.app";

/// FireDrill's Application Support directory, created if absent.
///
/// `home` is injected rather than read from the environment so tests never
/// touch the real one.
pub fn app_support_dir(home: &Path) -> Result<PathBuf, IoError> {
    let dir = home
        .join("Library")
        .join("Application Support")
        .join(APP_DIR_NAME);
    ensure_dir(&dir)?;
    dir.canonicalize().map_err(|e| IoError::from_os(&dir, e))
}

/// Create a directory FireDrill owns, if it is not already there.
///
/// Refuses to create anything that already exists as a non-directory rather
/// than doing something clever with it.
pub fn ensure_dir(path: &Path) -> Result<(), IoError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err(IoError::NotADirectory {
            path: path.display().to_string(),
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            raw::create_dir_all(path).map_err(|e| IoError::from_os(path, e))
        }
        Err(e) => Err(IoError::from_os(path, e)),
    }
}
