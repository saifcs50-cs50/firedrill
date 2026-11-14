//! Free-space queries.
//!
//! This is the only place in FireDrill that talks to `statfs`. It exists so a
//! drill can refuse to start rather than discover mid-restore that it has
//! filled the user's disk.

use crate::error::SpaceError;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Capacity figures for the volume containing `path`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VolumeSpace {
    /// Total size of the volume in bytes.
    pub total_bytes: u64,
    /// Bytes available to an unprivileged process. This is `f_bavail`, not
    /// `f_bfree` — the difference is the root-reserved pool, which FireDrill
    /// must never count as usable.
    pub available_bytes: u64,
}

/// Query the volume containing `path`.
///
/// Read-only: `statfs(2)` does not modify anything.
pub fn volume_space(path: &Path) -> Result<VolumeSpace, SpaceError> {
    let c_path = CString::new(path.as_os_str().as_bytes()).map_err(|_| SpaceError::Query {
        path: path.display().to_string(),
        source: std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "path contains an interior NUL byte",
        ),
    })?;

    // SAFETY: `buf` is a valid, correctly-sized, zeroed `statfs` and `c_path`
    // is a NUL-terminated C string that outlives the call. `statfs` only reads.
    let (rc, buf) = unsafe {
        let mut buf: libc::statfs = std::mem::zeroed();
        let rc = libc::statfs(c_path.as_ptr(), &mut buf);
        (rc, buf)
    };

    if rc != 0 {
        return Err(SpaceError::Query {
            path: path.display().to_string(),
            source: std::io::Error::last_os_error(),
        });
    }

    let block = u64::from(buf.f_bsize.max(1));
    Ok(VolumeSpace {
        total_bytes: buf.f_blocks.saturating_mul(block),
        available_bytes: buf.f_bavail.saturating_mul(block),
    })
}

/// One mounted filesystem, as the kernel reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountPoint {
    /// Where it is mounted, e.g. `/Volumes/Archive`.
    pub mount_point: PathBuf,
    /// What is mounted, e.g. `/dev/disk4s2` or `//user@server/share`.
    pub device: String,
    /// Filesystem type, e.g. `apfs`, `hfs`, `smbfs`, `nfs`.
    pub filesystem: String,
    /// Mounted read-only.
    pub read_only: bool,
    /// A network filesystem rather than a local one.
    pub is_network: bool,
}

/// Filesystem types that mean "this data lives on another machine".
const NETWORK_FILESYSTEMS: [&str; 6] = ["smbfs", "afpfs", "nfs", "webdav", "ftp", "cifs"];

/// Every currently mounted filesystem.
///
/// Uses `MNT_NOWAIT`, which returns cached values rather than querying each
/// filesystem. That matters: a hung SMB or NFS mount would otherwise block this
/// call indefinitely, and a scan must never be at the mercy of an unreachable
/// server.
pub fn mounts() -> Result<Vec<MountPoint>, SpaceError> {
    let mut raw: *mut libc::statfs = std::ptr::null_mut();

    // SAFETY: `getmntinfo` writes a pointer to a statically allocated array
    // owned by libc and returns its length. It only reads kernel state. The
    // array stays valid until the next call on this thread, and it is fully
    // copied out below before returning.
    let count = unsafe { libc::getmntinfo(&mut raw, libc::MNT_NOWAIT) };

    if count < 0 || raw.is_null() {
        return Err(SpaceError::Query {
            path: "<mounted filesystems>".to_string(),
            source: std::io::Error::last_os_error(),
        });
    }

    // SAFETY: `count` entries were just reported at `raw`, and `count >= 0`.
    let entries = unsafe { std::slice::from_raw_parts(raw, count as usize) };

    Ok(entries
        .iter()
        .map(|entry| {
            let filesystem = c_str(&entry.f_fstypename);
            MountPoint {
                mount_point: PathBuf::from(c_str(&entry.f_mntonname)),
                device: c_str(&entry.f_mntfromname),
                is_network: NETWORK_FILESYSTEMS.contains(&filesystem.as_str()),
                read_only: entry.f_flags & libc::MNT_RDONLY as u32 != 0,
                filesystem,
            }
        })
        .collect())
}

/// Copy a fixed-size C string field out of a `statfs`.
///
/// Stops at the first NUL and replaces invalid UTF-8 rather than failing: a
/// volume with a strange name must appear in the list, not vanish from it.
fn c_str<const N: usize>(field: &[libc::c_char; N]) -> String {
    let bytes: Vec<u8> = field
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}
