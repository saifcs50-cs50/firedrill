//! Backup destination detection.
//!
//! Two kinds of knowledge, kept distinct:
//!
//! - **Authoritative.** `tmutil destinationinfo` asks the Time Machine daemon
//!   what it is actually configured to back up to. Confidence 1.0.
//! - **Heuristic.** A folder named `Backups.backupdb`, a `_CCC SafetyNet`
//!   directory, a `.ccc_private` marker. These are guesses. Every one carries a
//!   confidence below 1.0 and the exact evidence that produced it, because a
//!   guess presented as a fact is how somebody ends up trusting a folder that
//!   is not a backup at all.

use super::DiscoveryError;
use fd_io::{CancelToken, IoError, ReadOnlyRoot, WalkOptions};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// What kind of backup this appears to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DestinationKind {
    TimeMachine,
    Arq,
    Ccc,
    SuperDuper,
    ICloud,
    Dropbox,
    GoogleDrive,
    OneDrive,
    GenericFolder,
}

impl DestinationKind {
    /// The string stored in `destinations.kind`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::TimeMachine => "time_machine",
            Self::Arq => "arq",
            Self::Ccc => "ccc",
            Self::SuperDuper => "superduper",
            Self::ICloud => "icloud",
            Self::Dropbox => "dropbox",
            Self::GoogleDrive => "google_drive",
            Self::OneDrive => "onedrive",
            Self::GenericFolder => "generic_folder",
        }
    }

    /// How this reads in a sentence.
    pub fn label(&self) -> &'static str {
        match self {
            Self::TimeMachine => "Time Machine",
            Self::Arq => "Arq",
            Self::Ccc => "Carbon Copy Cloner",
            Self::SuperDuper => "SuperDuper!",
            Self::ICloud => "iCloud Drive",
            Self::Dropbox => "Dropbox",
            Self::GoogleDrive => "Google Drive",
            Self::OneDrive => "OneDrive",
            Self::GenericFolder => "folder copy",
        }
    }

    /// Whether a copy here survives the building burning down.
    ///
    /// Cloud sync counts as offsite. A drive on the desk does not, however
    /// diligently it is written to.
    pub fn is_offsite(&self) -> bool {
        matches!(
            self,
            Self::ICloud | Self::Dropbox | Self::GoogleDrive | Self::OneDrive
        )
    }

    /// Cloud sync is not backup, and saying so once here keeps the caveat
    /// attached to the thing it describes.
    pub fn caveat(&self) -> Option<&'static str> {
        match self {
            Self::ICloud | Self::Dropbox | Self::GoogleDrive | Self::OneDrive => Some(
                "sync, not backup: deleting a file here deletes it everywhere, \
                 and corruption syncs too",
            ),
            Self::SuperDuper | Self::Ccc => {
                Some("a clone holds one version; yesterday's file is gone once it runs")
            }
            _ => None,
        }
    }
}

/// How a destination was identified.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectionMethod {
    /// The system told us. Not a guess.
    Tmutil,
    /// A vendor-specific marker file or directory was present.
    MarkerFile,
    /// The directory layout looked like a backup.
    DirSignature,
    /// The user said so.
    UserAdded,
}

impl DetectionMethod {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Tmutil => "tmutil",
            Self::MarkerFile => "marker_file",
            Self::DirSignature => "dir_signature",
            Self::UserAdded => "user_added",
        }
    }
}

/// One detected destination.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectedDestination {
    pub kind: DestinationKind,
    pub root_path: PathBuf,
    pub label: String,
    /// 0.0 to 1.0. Only `tmutil` yields 1.0.
    pub confidence: f64,
    pub method: DetectionMethod,
    /// Exactly what matched, so the guess is auditable.
    pub evidence: Vec<String>,
    pub is_offsite: bool,
    pub last_backup_utc: Option<String>,
    pub volume_mount_point: Option<String>,
}

/// A place that could not be inspected, and why.
///
/// Reported separately from destinations, because "I could not look here" and
/// "there is no backup here" are opposite findings.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlockedLocation {
    pub path: PathBuf,
    pub reason: String,
    pub needs_full_disk_access: bool,
}

/// The result of a detection sweep.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Detection {
    pub destinations: Vec<DetectedDestination>,
    pub blocked: Vec<BlockedLocation>,
    /// Set when `tmutil` itself was unavailable, so a missing Time Machine
    /// destination is not mistaken for "no Time Machine configured".
    pub tmutil_unavailable: Option<String>,
}

/// Vendor markers, in descending order of how much they prove.
struct Marker {
    name: &'static str,
    kind: DestinationKind,
    confidence: f64,
    is_dir: bool,
}

const MARKERS: &[Marker] = &[
    Marker {
        name: "Backups.backupdb",
        kind: DestinationKind::TimeMachine,
        confidence: 0.95,
        is_dir: true,
    },
    Marker {
        name: ".com.apple.timemachine.supported",
        kind: DestinationKind::TimeMachine,
        confidence: 0.6,
        is_dir: false,
    },
    Marker {
        name: "_CCC SafetyNet",
        kind: DestinationKind::Ccc,
        confidence: 0.9,
        is_dir: true,
    },
    Marker {
        name: ".ccc_private",
        kind: DestinationKind::Ccc,
        confidence: 0.85,
        is_dir: true,
    },
    Marker {
        name: ".superduper!",
        kind: DestinationKind::SuperDuper,
        confidence: 0.8,
        is_dir: false,
    },
    Marker {
        name: "SuperDuper!.log",
        kind: DestinationKind::SuperDuper,
        confidence: 0.75,
        is_dir: false,
    },
    Marker {
        name: "arq_backup",
        kind: DestinationKind::Arq,
        confidence: 0.85,
        is_dir: true,
    },
    Marker {
        name: "arqbackup",
        kind: DestinationKind::Arq,
        confidence: 0.85,
        is_dir: true,
    },
    Marker {
        name: "backupconfig",
        kind: DestinationKind::Arq,
        confidence: 0.6,
        is_dir: false,
    },
];

/// Cloud sync roots, relative to the home directory.
const CLOUD_ROOTS: &[(&str, DestinationKind)] = &[
    (
        "Library/Mobile Documents/com~apple~CloudDocs",
        DestinationKind::ICloud,
    ),
    ("Dropbox", DestinationKind::Dropbox),
    ("Google Drive", DestinationKind::GoogleDrive),
];

/// Prefixes under `~/Library/CloudStorage`, which is where modern providers mount.
const CLOUD_STORAGE_PREFIXES: &[(&str, DestinationKind)] = &[
    ("Dropbox", DestinationKind::Dropbox),
    ("GoogleDrive", DestinationKind::GoogleDrive),
    ("OneDrive", DestinationKind::OneDrive),
    ("Box", DestinationKind::GenericFolder),
];

/// Find every destination FireDrill can see.
pub fn detect(
    home: &Path,
    mount_points: &[PathBuf],
    cancel: &CancelToken,
) -> Result<Detection, DiscoveryError> {
    let mut detection = Detection::default();

    detect_time_machine(&mut detection);
    for mount_point in mount_points {
        cancel.check()?;
        scan_volume(mount_point, &mut detection);
    }
    detect_cloud_roots(home, &mut detection);

    // Highest confidence first, so the UI leads with what is known rather than
    // what is suspected.
    detection.destinations.sort_by(|a, b| {
        b.confidence
            .partial_cmp(&a.confidence)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(detection)
}

/// Ask the Time Machine daemon what it is configured to use.
fn detect_time_machine(detection: &mut Detection) {
    let output = match fd_tools::run(fd_tools::ToolName::Tmutil, &["destinationinfo", "-X"]) {
        Ok(output) => output,
        Err(error) => {
            // Record why, so an empty result is never read as "no Time Machine".
            detection.tmutil_unavailable = Some(error.to_string());
            return;
        }
    };

    let value = match plist::Value::from_reader_xml(std::io::Cursor::new(output.stdout.as_bytes()))
    {
        Ok(value) => value,
        Err(error) => {
            detection.tmutil_unavailable = Some(format!("could not parse tmutil output: {error}"));
            return;
        }
    };

    let Some(destinations) = value
        .as_dictionary()
        .and_then(|d| d.get("Destinations"))
        .and_then(|v| v.as_array())
    else {
        // An empty dictionary is the normal shape when nothing is configured.
        return;
    };

    for entry in destinations {
        let Some(dict) = entry.as_dictionary() else {
            continue;
        };
        let mount_point = dict.get("MountPoint").and_then(|v| v.as_string());
        let url = dict.get("URL").and_then(|v| v.as_string());
        let name = dict
            .get("Name")
            .and_then(|v| v.as_string())
            .unwrap_or("Time Machine");

        let Some(root) = mount_point.or(url) else {
            continue;
        };
        let mut evidence = vec![format!(
            "tmutil destinationinfo reports this destination as configured"
        )];
        if let Some(id) = dict.get("ID").and_then(|v| v.as_string()) {
            evidence.push(format!("destination ID {id}"));
        }

        detection.destinations.push(DetectedDestination {
            kind: DestinationKind::TimeMachine,
            root_path: PathBuf::from(root),
            label: name.to_string(),
            confidence: 1.0,
            method: DetectionMethod::Tmutil,
            evidence,
            is_offsite: false,
            last_backup_utc: latest_time_machine_snapshot(Path::new(root)),
            volume_mount_point: mount_point
                .map(PathBuf::from)
                .map(|p| p.display().to_string()),
        });
    }
}

/// How many top-level directories on a volume to consider as candidate
/// destination roots. Backup tools put their markers at *their* root, which is
/// often a folder on the drive rather than the drive itself.
const MAX_CANDIDATE_ROOTS: usize = 48;

/// Look for vendor markers on one volume.
///
/// Checks the volume root *and* each of its immediate subdirectories, because
/// only Time Machine reliably owns a whole drive. Carbon Copy Cloner,
/// SuperDuper, and Arq are routinely pointed at `/Volumes/Drive/Backups`, and a
/// root-only scan walks straight past them.
fn scan_volume(mount_point: &Path, detection: &mut Detection) {
    let children = match list_children(mount_point) {
        Ok(children) => children,
        Err(error) => {
            detection.blocked.push(BlockedLocation {
                path: mount_point.to_path_buf(),
                needs_full_disk_access: error.is_permission_denied(),
                reason: error.to_string(),
            });
            return;
        }
    };

    // The volume root first, then each subdirectory.
    match_markers(mount_point, &children, detection);

    for child in children
        .iter()
        .filter(|c| c.is_dir)
        .take(MAX_CANDIDATE_ROOTS)
    {
        // A subdirectory that cannot be listed is not a finding; the volume it
        // sits on was readable, so this is an ordinary permissions quirk.
        if let Ok(grandchildren) = list_children(&child.path) {
            match_markers(&child.path, &grandchildren, detection);
        }
    }
}

/// One directory entry, reduced to what marker matching needs.
struct Child {
    path: PathBuf,
    name: String,
    is_dir: bool,
}

/// List the immediate children of a directory, read-only.
fn list_children(directory: &Path) -> Result<Vec<Child>, IoError> {
    let root = ReadOnlyRoot::open(directory)?;
    let cancel = CancelToken::new();
    let mut children = Vec::new();
    let mut first_error: Option<IoError> = None;
    let root_path = PathBuf::from(root.display().to_string());

    for entry in root.walk(
        WalkOptions::files()
            .with_dirs()
            .with_hidden()
            .with_max_depth(1),
        &cancel,
    ) {
        match entry {
            Ok(entry) => {
                let path = PathBuf::from(entry.path.display().to_string());
                // Depth 1 includes the root itself; it is not its own child.
                if path == root_path {
                    continue;
                }
                let Some(name) = entry.path.file_name().map(|n| n.to_string()) else {
                    continue;
                };
                children.push(Child {
                    path,
                    name,
                    is_dir: entry.meta.is_dir,
                });
            }
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
    }

    // An unreadable directory yields no children AND an error. Returning the
    // error rather than an empty list is what keeps "not allowed to look"
    // distinct from "nothing here" — the distinction this whole product rests on.
    match (children.is_empty(), first_error) {
        (true, Some(error)) => Err(error),
        _ => Ok(children),
    }
}

/// Match the marker table against one candidate root's children.
fn match_markers(root_path: &Path, children: &[Child], detection: &mut Detection) {
    for marker in MARKERS {
        let Some(found) = children
            .iter()
            .find(|c| c.name == marker.name && c.is_dir == marker.is_dir)
        else {
            continue;
        };

        // A root can match several markers. Keep one entry per kind and note
        // the extra evidence, rather than listing the same drive three times.
        if let Some(existing) = detection
            .destinations
            .iter_mut()
            .find(|d| d.kind == marker.kind && d.root_path == root_path)
        {
            existing
                .evidence
                .push(format!("also found `{}`", marker.name));
            existing.confidence = existing.confidence.max(marker.confidence);
            continue;
        }

        detection.destinations.push(DetectedDestination {
            kind: marker.kind,
            label: format!("{} at {}", marker.kind.label(), display_name(root_path)),
            confidence: marker.confidence,
            method: DetectionMethod::MarkerFile,
            evidence: vec![format!(
                "found `{}` ({}) in {}",
                marker.name,
                if marker.is_dir { "directory" } else { "file" },
                root_path.display()
            )],
            is_offsite: marker.kind.is_offsite(),
            last_backup_utc: match marker.kind {
                DestinationKind::TimeMachine => latest_time_machine_snapshot(root_path),
                _ => newest_mtime(&found.path.display().to_string()),
            },
            volume_mount_point: Some(volume_of(root_path)),
            root_path: root_path.to_path_buf(),
        });
    }
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// The `/Volumes/X` prefix of a path, or `/` for anything on the boot volume.
fn volume_of(path: &Path) -> String {
    let text = path.display().to_string();
    if let Some(rest) = text.strip_prefix("/Volumes/") {
        let name = rest.split('/').next().unwrap_or(rest);
        return format!("/Volumes/{name}");
    }
    "/".to_string()
}

/// Cloud sync roots in the home directory.
fn detect_cloud_roots(home: &Path, detection: &mut Detection) {
    for (relative, kind) in CLOUD_ROOTS {
        let path = home.join(relative);
        if path.is_dir() {
            detection.destinations.push(cloud_destination(
                *kind,
                path.clone(),
                format!("found `{relative}` in the home directory"),
            ));
        }
    }

    let cloud_storage = home.join("Library/CloudStorage");
    let Ok(entries) = std::fs::read_dir(&cloud_storage) else {
        return;
    };

    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some((_, kind)) = CLOUD_STORAGE_PREFIXES
            .iter()
            .find(|(prefix, _)| name.starts_with(prefix))
        else {
            continue;
        };
        if !entry.path().is_dir() {
            continue;
        }
        detection.destinations.push(cloud_destination(
            *kind,
            entry.path(),
            format!("found `Library/CloudStorage/{name}`"),
        ));
    }
}

fn cloud_destination(
    kind: DestinationKind,
    path: PathBuf,
    evidence: String,
) -> DetectedDestination {
    DetectedDestination {
        kind,
        label: kind.label().to_string(),
        // High but never 1.0: the folder is definitely there, but whether the
        // provider has actually uploaded its contents is not knowable from disk.
        confidence: 0.9,
        method: DetectionMethod::MarkerFile,
        evidence: vec![evidence],
        is_offsite: kind.is_offsite(),
        last_backup_utc: newest_mtime(&path.display().to_string()),
        volume_mount_point: None,
        root_path: path,
    }
}

/// The newest Time Machine snapshot under a destination, as an ISO timestamp.
///
/// Snapshot directories are named `YYYY-MM-DD-HHMMSS`, which sorts
/// lexicographically in chronological order, so the newest is simply the
/// maximum.
fn latest_time_machine_snapshot(root: &Path) -> Option<String> {
    let backupdb = root.join("Backups.backupdb");
    let hosts = std::fs::read_dir(&backupdb).ok()?;

    let mut newest: Option<String> = None;
    for host in hosts.flatten() {
        let Ok(snapshots) = std::fs::read_dir(host.path()) else {
            continue;
        };
        for snapshot in snapshots.flatten() {
            let name = snapshot.file_name().to_string_lossy().into_owned();
            if !looks_like_snapshot(&name) {
                continue;
            }
            if newest
                .as_deref()
                .is_none_or(|current| name.as_str() > current)
            {
                newest = Some(name);
            }
        }
    }
    newest.and_then(|name| snapshot_name_to_iso(&name))
}

fn looks_like_snapshot(name: &str) -> bool {
    // YYYY-MM-DD-HHMMSS
    name.len() == 17
        && name.as_bytes()[4] == b'-'
        && name.as_bytes()[7] == b'-'
        && name.as_bytes()[10] == b'-'
        && name.chars().filter(char::is_ascii_digit).count() == 14
}

fn snapshot_name_to_iso(name: &str) -> Option<String> {
    let date = name.get(0..10)?;
    let time = name.get(11..17)?;
    Some(format!(
        "{date}T{}:{}:{}Z",
        time.get(0..2)?,
        time.get(2..4)?,
        time.get(4..6)?
    ))
}

/// The newest modification time at or just below a path.
///
/// Bounded to the immediate children: this is a freshness hint for the
/// destination list, not a scan, and walking a multi-terabyte backup to render
/// one column would be indefensible.
fn newest_mtime(path: &str) -> Option<String> {
    let entries = std::fs::read_dir(path).ok()?;
    let mut newest: Option<std::time::SystemTime> = None;
    for entry in entries.flatten().take(500) {
        let Ok(meta) = entry.metadata() else { continue };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if newest.is_none_or(|current| modified > current) {
            newest = Some(modified);
        }
    }
    newest.map(fd_store::time::from_system_time)
}

/// Convert an `IoError` into the shape the walk reports.
impl From<IoError> for BlockedLocation {
    fn from(error: IoError) -> Self {
        Self {
            path: PathBuf::new(),
            needs_full_disk_access: error.is_permission_denied(),
            reason: error.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_names_are_recognised_and_converted() {
        assert!(looks_like_snapshot("2026-08-23-041200"));
        assert!(!looks_like_snapshot("Latest"));
        assert!(!looks_like_snapshot("2026-08-23"));
        assert!(!looks_like_snapshot("not-a-snapshot!!"));

        assert_eq!(
            snapshot_name_to_iso("2026-08-23-041200").as_deref(),
            Some("2026-08-23T04:12:00Z")
        );
    }

    #[test]
    fn only_cloud_destinations_count_as_offsite() {
        assert!(DestinationKind::ICloud.is_offsite());
        assert!(DestinationKind::Dropbox.is_offsite());
        // A drive on the desk is not offsite however diligently it is written.
        assert!(!DestinationKind::TimeMachine.is_offsite());
        assert!(!DestinationKind::Ccc.is_offsite());
    }

    #[test]
    fn sync_services_carry_the_sync_is_not_backup_caveat() {
        assert!(DestinationKind::Dropbox
            .caveat()
            .unwrap()
            .contains("deletes it everywhere"));
        assert!(DestinationKind::Ccc
            .caveat()
            .unwrap()
            .contains("one version"));
        assert!(DestinationKind::TimeMachine.caveat().is_none());
    }

    #[test]
    fn no_heuristic_ever_reaches_full_confidence() {
        for marker in MARKERS {
            assert!(
                marker.confidence < 1.0,
                "`{}` is a guess and must not claim certainty",
                marker.name
            );
        }
    }
}
