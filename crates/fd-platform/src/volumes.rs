//! Volume enumeration.
//!
//! Two sources, deliberately layered. The kernel's mount table (via
//! `fd_io::mounts`) is authoritative and always available. `diskutil` adds
//! hardware detail — bus, model, and crucially the *physical* disk behind a
//! volume — and is treated as an enrichment that may be absent.
//!
//! If `diskutil` is missing or fails on a particular volume, that volume still
//! appears with everything the kernel knew. A degraded answer is right; a
//! missing volume is not.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// How a volume is attached. Used by the 3-2-1 audit, which must know whether
/// two "copies" are really one device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Connection {
    Internal,
    Usb,
    Thunderbolt,
    Network,
    DiskImage,
    Unknown,
}

impl Connection {
    /// The string stored in the `volumes.connection` column.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Internal => "internal",
            Self::Usb => "usb",
            Self::Thunderbolt => "thunderbolt",
            Self::Network => "network",
            Self::DiskImage => "diskimage",
            Self::Unknown => "unknown",
        }
    }

    /// Map `diskutil`'s `BusProtocol` string.
    fn from_bus(bus: &str, internal: bool) -> Self {
        let lowered = bus.to_ascii_lowercase();
        if lowered.contains("disk image") {
            Self::DiskImage
        } else if lowered.contains("thunderbolt") {
            Self::Thunderbolt
        } else if lowered.contains("usb") {
            Self::Usb
        } else if internal {
            Self::Internal
        } else {
            Self::Unknown
        }
    }
}

/// A mounted volume, as much as could be learned about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VolumeInfo {
    pub volume_uuid: Option<String>,
    pub name: String,
    pub mount_point: PathBuf,
    pub device_node: Option<String>,
    pub filesystem: String,
    pub connection: Connection,
    pub is_internal: bool,
    pub is_network: bool,
    pub is_removable: Option<bool>,
    pub read_only: bool,
    pub capacity_bytes: Option<u64>,
    pub free_bytes: Option<u64>,
    pub model: Option<String>,
    /// The whole physical disk this volume lives on, e.g. `disk0`.
    ///
    /// Two volumes sharing this are **not** two copies. This single field is
    /// what stops the 3-2-1 audit reporting a false green for a partitioned
    /// drive.
    pub physical_disk: Option<String>,
    /// Set when `diskutil` could not be consulted, so the UI can say the
    /// hardware detail is unknown rather than implying it is absent.
    pub detail_unavailable: Option<String>,
}

impl VolumeInfo {
    /// Whether this volume is a plausible place for user data, as opposed to a
    /// system or helper mount that would only be noise in a coverage map.
    pub fn is_user_relevant(&self) -> bool {
        let path = self.mount_point.to_string_lossy();
        if self.filesystem == "devfs" || self.filesystem == "autofs" {
            return false;
        }
        if path.starts_with("/System/Volumes/") && !path.starts_with("/System/Volumes/Data") {
            return false;
        }
        if path.starts_with("/private/var/") || path.starts_with("/dev") {
            return false;
        }
        true
    }
}

/// Enumerate every mounted volume.
pub fn enumerate() -> Result<Vec<VolumeInfo>, crate::PlatformError> {
    let mounts = fd_io::mounts().map_err(|e| {
        crate::PlatformError::Io(fd_io::IoError::Os {
            path: "<mounted filesystems>".to_string(),
            source: std::io::Error::other(e.to_string()),
        })
    })?;

    // Probe once rather than per volume: a missing binary is a fact about the
    // machine, not about each disk.
    let diskutil = fd_tools::probe(fd_tools::ToolName::Diskutil);

    Ok(mounts
        .into_iter()
        .map(|mount| {
            let space = fd_io::volume_space(&mount.mount_point).ok();
            let mut info = VolumeInfo {
                volume_uuid: None,
                name: volume_name_from_path(&mount.mount_point),
                device_node: Some(mount.device.clone()),
                filesystem: mount.filesystem.clone(),
                connection: if mount.is_network {
                    Connection::Network
                } else {
                    Connection::Unknown
                },
                is_internal: false,
                is_network: mount.is_network,
                is_removable: None,
                read_only: mount.read_only,
                capacity_bytes: space.map(|s| s.total_bytes),
                free_bytes: space.map(|s| s.available_bytes),
                model: None,
                physical_disk: None,
                detail_unavailable: None,
                mount_point: mount.mount_point.clone(),
            };

            if mount.is_network {
                // `diskutil` has nothing to say about an SMB share, and asking
                // it can block on an unreachable server.
                return info;
            }
            if !diskutil.available {
                info.detail_unavailable = Some(format!(
                    "diskutil not available — {}",
                    fd_tools::ToolName::Diskutil.install_hint()
                ));
                return info;
            }

            match describe(&mount.mount_point) {
                Ok(detail) => detail.apply_to(&mut info),
                Err(reason) => info.detail_unavailable = Some(reason),
            }
            info
        })
        .collect())
}

/// The subset of `diskutil info` FireDrill uses.
#[derive(Debug, Default)]
struct DiskDetail {
    volume_uuid: Option<String>,
    volume_name: Option<String>,
    device_node: Option<String>,
    filesystem: Option<String>,
    internal: bool,
    removable: Option<bool>,
    bus_protocol: Option<String>,
    media_name: Option<String>,
    parent_whole_disk: Option<String>,
    physical_store: Option<String>,
    total_size: Option<u64>,
}

impl DiskDetail {
    fn apply_to(self, info: &mut VolumeInfo) {
        info.volume_uuid = self.volume_uuid;
        if let Some(name) = self.volume_name.filter(|n| !n.is_empty()) {
            info.name = name;
        }
        if let Some(node) = self.device_node {
            info.device_node = Some(node);
        }
        if let Some(filesystem) = self.filesystem.filter(|f| !f.is_empty()) {
            info.filesystem = filesystem;
        }
        info.is_internal = self.internal;
        info.is_removable = self.removable;
        info.model = self.media_name.filter(|m| !m.is_empty());
        info.connection = Connection::from_bus(
            self.bus_protocol.as_deref().unwrap_or_default(),
            self.internal,
        );
        // An APFS volume's physical store points at the real disk; everything
        // else reports its parent whole disk. Both are reduced to `diskN`.
        info.physical_disk = self
            .physical_store
            .or(self.parent_whole_disk)
            .map(|d| whole_disk(&d));
        if info.capacity_bytes.is_none() {
            info.capacity_bytes = self.total_size;
        }
    }
}

/// Reduce a device identifier to its whole disk: `disk0s2` becomes `disk0`.
fn whole_disk(identifier: &str) -> String {
    let trimmed = identifier.trim_start_matches("/dev/");
    match trimmed.find('s') {
        // Skip the leading "disk" before looking for the slice separator.
        Some(_) if trimmed.starts_with("disk") => {
            let after = &trimmed[4..];
            match after.find('s') {
                Some(index) => format!("disk{}", &after[..index]),
                None => trimmed.to_string(),
            }
        }
        _ => trimmed.to_string(),
    }
}

fn volume_name_from_path(path: &std::path::Path) -> String {
    if path == std::path::Path::new("/") {
        return "Macintosh HD".to_string();
    }
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// Ask `diskutil` about one mount point.
fn describe(mount_point: &std::path::Path) -> Result<DiskDetail, String> {
    let output = fd_tools::run(
        fd_tools::ToolName::Diskutil,
        &["info", "-plist", &mount_point.to_string_lossy()],
    )
    .map_err(|e| e.to_string())?;

    let value = plist::Value::from_reader_xml(std::io::Cursor::new(output.stdout.as_bytes()))
        .map_err(|e| format!("could not parse diskutil output: {e}"))?;
    let dict = value
        .as_dictionary()
        .ok_or("diskutil returned an unexpected shape")?;

    let string = |key: &str| {
        dict.get(key)
            .and_then(|v| v.as_string())
            .map(str::to_string)
    };
    let boolean = |key: &str| dict.get(key).and_then(|v| v.as_boolean());
    let integer = |key: &str| {
        dict.get(key)
            .and_then(|v| v.as_signed_integer())
            .and_then(|n| u64::try_from(n).ok())
    };

    let physical_store = dict
        .get("APFSPhysicalStores")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|v| v.as_dictionary())
        .and_then(|d| d.get("APFSPhysicalStore"))
        .and_then(|v| v.as_string())
        .map(str::to_string);

    Ok(DiskDetail {
        volume_uuid: string("VolumeUUID"),
        volume_name: string("VolumeName"),
        device_node: string("DeviceNode"),
        filesystem: string("FilesystemType"),
        internal: boolean("Internal").unwrap_or(false),
        removable: boolean("Removable").or_else(|| boolean("Ejectable")),
        bus_protocol: string("BusProtocol"),
        media_name: string("MediaName"),
        parent_whole_disk: string("ParentWholeDisk"),
        physical_store,
        total_size: integer("TotalSize"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_identifiers_reduce_to_their_whole_disk() {
        assert_eq!(whole_disk("disk0s2"), "disk0");
        assert_eq!(whole_disk("/dev/disk1s5s1"), "disk1");
        assert_eq!(whole_disk("disk4"), "disk4");
        assert_eq!(whole_disk("disk12s3"), "disk12");
    }

    #[test]
    fn bus_protocols_map_to_connection_types() {
        assert_eq!(Connection::from_bus("USB", false), Connection::Usb);
        assert_eq!(
            Connection::from_bus("Thunderbolt", false),
            Connection::Thunderbolt
        );
        assert_eq!(
            Connection::from_bus("Disk Image", false),
            Connection::DiskImage
        );
        assert_eq!(
            Connection::from_bus("PCI-Express", true),
            Connection::Internal
        );
        assert_eq!(Connection::from_bus("", false), Connection::Unknown);
    }

    #[test]
    fn system_helper_mounts_are_not_user_relevant() {
        let base = VolumeInfo {
            volume_uuid: None,
            name: "x".into(),
            mount_point: PathBuf::from("/dev"),
            device_node: None,
            filesystem: "devfs".into(),
            connection: Connection::Unknown,
            is_internal: true,
            is_network: false,
            is_removable: None,
            read_only: false,
            capacity_bytes: None,
            free_bytes: None,
            model: None,
            physical_disk: None,
            detail_unavailable: None,
        };
        assert!(!base.is_user_relevant());

        let data = VolumeInfo {
            mount_point: PathBuf::from("/System/Volumes/Data"),
            filesystem: "apfs".into(),
            ..base.clone()
        };
        assert!(
            data.is_user_relevant(),
            "the Data volume is where user files live"
        );

        let preboot = VolumeInfo {
            mount_point: PathBuf::from("/System/Volumes/Preboot"),
            filesystem: "apfs".into(),
            ..base.clone()
        };
        assert!(!preboot.is_user_relevant());

        let external = VolumeInfo {
            mount_point: PathBuf::from("/Volumes/Archive"),
            filesystem: "hfs".into(),
            ..base
        };
        assert!(external.is_user_relevant());
    }
}
