//! Platform abstraction.
//!
//! `fd-core` never names `tmutil`, `diskutil`, or any other macOS tool. It sees
//! only this trait. The macOS implementation is the only one shipped today; the
//! stub exists so the engine still compiles elsewhere, which is the cheapest
//! possible way to keep the "port without a rewrite" non-goal honest.

use std::fmt;
use std::path::PathBuf;

pub mod macos;
pub mod stub;
pub mod volumes;

/// Host services FireDrill needs that differ by operating system.
pub trait Platform: fmt::Debug + Send + Sync {
    /// Short name for logs and reports.
    fn name(&self) -> &'static str;

    /// The current user's home directory.
    fn home_dir(&self) -> Result<PathBuf, PlatformError>;

    /// FireDrill's own support directory, created if absent.
    fn app_support_dir(&self) -> Result<PathBuf, PlatformError>;

    /// Every mounted volume, with as much hardware detail as is available.
    fn volumes(&self) -> Result<Vec<volumes::VolumeInfo>, PlatformError>;
}

/// Failures from platform services.
#[derive(Debug)]
pub enum PlatformError {
    /// This platform has no implementation for the requested service.
    Unsupported {
        platform: &'static str,
        service: &'static str,
    },
    /// A required environment variable was missing or unusable.
    Environment { variable: &'static str },
    /// The filesystem refused.
    Io(fd_io::IoError),
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported { platform, service } => {
                write!(f, "{service} is not available on {platform}")
            }
            Self::Environment { variable } => write!(f, "environment variable {variable} is unset"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for PlatformError {}

impl From<fd_io::IoError> for PlatformError {
    fn from(value: fd_io::IoError) -> Self {
        Self::Io(value)
    }
}

/// The platform this binary is running on.
pub fn host() -> Box<dyn Platform> {
    #[cfg(target_os = "macos")]
    {
        Box::new(macos::MacOs::new())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Box::new(stub::Stub::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_platform_identifies_itself() {
        let platform = host();
        #[cfg(target_os = "macos")]
        assert_eq!(platform.name(), "macos");
        #[cfg(not(target_os = "macos"))]
        assert_eq!(platform.name(), "unsupported");
    }

    #[test]
    fn the_stub_refuses_rather_than_guessing() {
        // A port begins by replacing the stub. Until then it must never invent
        // a plausible-looking path — a wrong Application Support directory is a
        // silent data-loss bug waiting for someone to file.
        let stub = stub::Stub::new();
        assert!(matches!(
            stub.home_dir(),
            Err(PlatformError::Unsupported { .. })
        ));
        assert!(matches!(
            stub.app_support_dir(),
            Err(PlatformError::Unsupported { .. })
        ));
    }

    #[test]
    fn platform_errors_are_readable() {
        let error = PlatformError::Environment { variable: "HOME" };
        assert_eq!(error.to_string(), "environment variable HOME is unset");

        let error = PlatformError::Unsupported {
            platform: "linux",
            service: "app_support_dir",
        };
        assert_eq!(
            error.to_string(),
            "app_support_dir is not available on linux"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_support_directory_lives_under_application_support() {
        let dir = host().app_support_dir().expect("support dir");
        assert!(dir.ends_with("com.firedrill.app"), "{dir:?}");
        assert!(
            dir.to_string_lossy().contains("Application Support"),
            "{dir:?}"
        );
        assert!(dir.is_dir(), "it must exist once resolved");
    }
}
