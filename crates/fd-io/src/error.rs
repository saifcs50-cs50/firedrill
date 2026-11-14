//! Error types for the read-only I/O layer.
//!
//! Every variant carries the path it concerns as a display string. Paths are
//! stringified here on purpose: an error must be renderable in the UI without
//! handing any caller something it could feed back into the filesystem.

use std::fmt;

/// Failures from source reads, walks, and sandbox operations.
#[derive(Debug)]
pub enum IoError {
    /// The path does not exist.
    NotFound { path: String },
    /// A directory was required but the path is not one.
    NotADirectory { path: String },
    /// The OS refused access. On macOS this usually means Full Disk Access
    /// has not been granted for this signed binary.
    PermissionDenied { path: String },
    /// A relative path resolved outside the root it was resolved against.
    OutsideRoot { path: String, root: String },
    /// A sandbox path resolved outside the sandbox root after creation.
    /// This is the symlink-escape and `..`-traversal guard.
    SandboxEscape { path: String, root: String },
    /// The target already exists. Restores never overwrite.
    AlreadyExists { path: String },
    /// The sandbox root is not under the directory it is required to live in.
    SandboxMisplaced {
        root: String,
        required_prefix: String,
    },
    /// A copy was attempted for more bytes than the reservation covers.
    ReservationExceeded { reserved: u64, needed: u64 },
    /// The caller cancelled the operation.
    Cancelled,
    /// Anything else the OS reported.
    Os {
        path: String,
        source: std::io::Error,
    },
}

impl fmt::Display for IoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound { path } => write!(f, "not found: {path}"),
            Self::NotADirectory { path } => write!(f, "not a directory: {path}"),
            Self::PermissionDenied { path } => write!(
                f,
                "permission denied: {path} \
                 (FireDrill may need Full Disk Access in System Settings > Privacy & Security)"
            ),
            Self::OutsideRoot { path, root } => {
                write!(f, "path {path} resolves outside its root {root}")
            }
            Self::SandboxEscape { path, root } => {
                write!(f, "sandbox escape blocked: {path} is not under {root}")
            }
            Self::AlreadyExists { path } => {
                write!(f, "refusing to overwrite an existing file: {path}")
            }
            Self::SandboxMisplaced {
                root,
                required_prefix,
            } => write!(
                f,
                "refusing to operate on sandbox {root}: it is not under {required_prefix}"
            ),
            Self::ReservationExceeded { reserved, needed } => write!(
                f,
                "reservation covers {reserved} bytes but {needed} are needed"
            ),
            Self::Cancelled => write!(f, "operation cancelled"),
            Self::Os { path, source } => write!(f, "{path}: {source}"),
        }
    }
}

impl std::error::Error for IoError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Os { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl IoError {
    /// Whether this is macOS refusing access rather than an absence of data.
    ///
    /// The distinction is load-bearing. A scan that could not read a directory
    /// must never be reported as a scan that found nothing there — that is
    /// precisely the false reassurance FireDrill exists to eliminate.
    pub fn is_permission_denied(&self) -> bool {
        matches!(self, Self::PermissionDenied { .. })
    }

    /// Classify a `std::io::Error` against the path that produced it.
    pub(crate) fn from_os(path: &std::path::Path, source: std::io::Error) -> Self {
        let p = path.display().to_string();
        match source.kind() {
            std::io::ErrorKind::NotFound => Self::NotFound { path: p },
            std::io::ErrorKind::PermissionDenied => Self::PermissionDenied { path: p },
            std::io::ErrorKind::AlreadyExists => Self::AlreadyExists { path: p },
            _ => Self::Os { path: p, source },
        }
    }
}

/// Failures from the pre-flight space check. Separate from [`IoError`] because
/// these are the errors a drill must abort on *before* moving a single byte.
#[derive(Debug)]
pub enum SpaceError {
    /// Restoring would push the volume below the configured free-space floor.
    BelowFloor {
        free_bytes: u64,
        needed_bytes: u64,
        floor_bytes: u64,
    },
    /// The sandbox would exceed its configured size cap.
    OverCap {
        in_use_bytes: u64,
        needed_bytes: u64,
        cap_bytes: u64,
    },
    /// The free-space query itself failed.
    Query {
        path: String,
        source: std::io::Error,
    },
}

impl fmt::Display for SpaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BelowFloor {
                free_bytes,
                needed_bytes,
                floor_bytes,
            } => write!(
                f,
                "aborting: restoring {} would leave {} free, below the {} floor",
                human(*needed_bytes),
                human(free_bytes.saturating_sub(*needed_bytes)),
                human(*floor_bytes)
            ),
            Self::OverCap {
                in_use_bytes,
                needed_bytes,
                cap_bytes,
            } => write!(
                f,
                "aborting: sandbox holds {} and needs {} more, over the {} cap",
                human(*in_use_bytes),
                human(*needed_bytes),
                human(*cap_bytes)
            ),
            Self::Query { path, source } => {
                write!(f, "could not determine free space on {path}: {source}")
            }
        }
    }
}

impl std::error::Error for SpaceError {}

/// Render a byte count the way a person reads it. Used in user-facing messages.
pub fn human(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
