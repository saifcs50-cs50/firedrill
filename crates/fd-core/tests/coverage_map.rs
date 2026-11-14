//! The coverage map, against a real directory tree and a real partial backup.
//!
//! The unit tests cover sampling and ranking. This covers the thing that
//! actually decides the answer: whether a sampled file is found where the
//! destination layout says it should be. A mistake there would mark everything
//! uncovered and look entirely plausible.
#![allow(clippy::disallowed_methods)]

use fd_core::coverage::{scan, CoverageOptions, CoverageStatus, Exclusion, ExclusionSource};
use fd_core::discovery::destinations::{DestinationKind, DetectedDestination, DetectionMethod};
use fd_io::CancelToken;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    let mut file = fs::File::create(path).expect("create file");
    file.write_all(bytes).expect("write");
}

/// A home directory with three fates: mirrored, not mirrored, and excluded.
struct Scenario {
    _temp: tempfile::TempDir,
    home: PathBuf,
    backup: PathBuf,
}

fn scenario() -> Scenario {
    let temp = tempfile::tempdir().expect("temp");
    let home = temp.path().join("home");
    let backup = temp.path().join("backup");

    // Backed up.
    write_file(&home.join("Documents/invoices/0041.txt"), &vec![b'a'; 4096]);
    write_file(&home.join("Documents/invoices/0042.txt"), &vec![b'b'; 4096]);
    write_file(&home.join("Documents/contracts/msa.pdf"), &vec![b'c'; 8192]);

    // Not backed up — the 400 GB of client footage, in miniature.
    write_file(
        &home.join("Projects/wedding/footage/a.mov"),
        &vec![b'd'; 400_000],
    );
    write_file(
        &home.join("Projects/wedding/footage/b.mov"),
        &vec![b'e'; 400_000],
    );

    // Half backed up.
    write_file(&home.join("Photos/2026/one.raw"), &vec![b'f'; 8192]);
    write_file(&home.join("Photos/2026/two.raw"), &vec![b'g'; 8192]);
    write_file(&home.join("Photos/2026/three.raw"), &vec![b'h'; 8192]);
    write_file(&home.join("Photos/2026/four.raw"), &vec![b'i'; 8192]);

    // Deliberately excluded.
    write_file(&home.join("Library/Caches/junk.bin"), &vec![b'z'; 100_000]);

    // The destination mirrors the home directory, minus Projects, and with only
    // part of Photos.
    write_file(
        &backup.join("Documents/invoices/0041.txt"),
        &vec![b'a'; 4096],
    );
    write_file(
        &backup.join("Documents/invoices/0042.txt"),
        &vec![b'b'; 4096],
    );
    write_file(
        &backup.join("Documents/contracts/msa.pdf"),
        &vec![b'c'; 8192],
    );
    write_file(&backup.join("Photos/2026/one.raw"), &vec![b'f'; 8192]);
    write_file(&backup.join("Photos/2026/two.raw"), &vec![b'g'; 8192]);

    Scenario {
        _temp: temp,
        home,
        backup,
    }
}

fn destination(root: &Path) -> DetectedDestination {
    DetectedDestination {
        kind: DestinationKind::GenericFolder,
        root_path: root.to_path_buf(),
        label: "test backup".into(),
        confidence: 0.7,
        method: DetectionMethod::DirSignature,
        evidence: vec!["fixture".into()],
        is_offsite: false,
        last_backup_utc: None,
        volume_mount_point: None,
    }
}

fn options() -> CoverageOptions {
    // Every directory in the fixture is tiny, so the size threshold is dropped
    // rather than the fixture being inflated to gigabytes.
    CoverageOptions {
        max_depth: 4,
        min_size_bytes: 1,
        sample_per_dir: 4,
    }
}

fn status_of(map: &fd_core::coverage::CoverageMap, relative: &str) -> CoverageStatus {
    map.entries
        .iter()
        .find(|entry| entry.path.ends_with(relative))
        .unwrap_or_else(|| {
            panic!(
                "no coverage entry for {relative}: {:?}",
                map.entries
                    .iter()
                    .map(|e| e.path.display().to_string())
                    .collect::<Vec<_>>()
            )
        })
        .status
}

#[test]
fn a_mirrored_directory_is_reported_as_covered() {
    let world = scenario();
    let destinations = [destination(&world.backup)];

    let map = scan(
        &world.home,
        &world.home,
        &world.home,
        &destinations,
        &[],
        options(),
        &CancelToken::new(),
        &|_, _| {},
    )
    .expect("scan");

    assert_eq!(
        status_of(&map, "Documents/invoices"),
        CoverageStatus::Covered
    );
    assert_eq!(
        status_of(&map, "Documents/contracts"),
        CoverageStatus::Covered
    );
}

#[test]
fn a_directory_absent_from_every_destination_is_reported_as_uncovered() {
    let world = scenario();
    let destinations = [destination(&world.backup)];

    let map = scan(
        &world.home,
        &world.home,
        &world.home,
        &destinations,
        &[],
        options(),
        &CancelToken::new(),
        &|_, _| {},
    )
    .expect("scan");

    assert_eq!(
        status_of(&map, "Projects/wedding/footage"),
        CoverageStatus::Uncovered
    );

    // And it is the headline: the biggest gap, ranked first.
    let gaps = map.gaps();
    assert!(!gaps.is_empty());
    assert!(
        gaps[0].path.ends_with("Projects/wedding/footage")
            || gaps[0].path.ends_with("Projects/wedding")
            || gaps[0].path.ends_with("Projects"),
        "the footage should rank first, got {}",
        gaps[0].path.display()
    );
    assert!(gaps[0].note.is_some(), "a gap must explain itself");
}

#[test]
fn a_half_mirrored_directory_is_reported_as_partial_not_covered() {
    let world = scenario();
    let destinations = [destination(&world.backup)];

    let map = scan(
        &world.home,
        &world.home,
        &world.home,
        &destinations,
        &[],
        options(),
        &CancelToken::new(),
        &|_, _| {},
    )
    .expect("scan");

    // Two of four files are in the backup. Reporting this as covered would be
    // the exact false reassurance the product exists to prevent.
    let entry = map
        .entries
        .iter()
        .find(|e| e.path.ends_with("Photos/2026"))
        .expect("Photos/2026 entry");
    assert_eq!(entry.status, CoverageStatus::Partial, "{:?}", entry);
    assert!(entry.sampled_found < entry.sampled_total);
    assert!(entry.sampled_found > 0);
    assert!(entry
        .note
        .as_deref()
        .unwrap()
        .contains("sampled files found"));
}

#[test]
fn an_excluded_directory_is_neither_a_gap_nor_counted_against_the_score() {
    let world = scenario();
    let destinations = [destination(&world.backup)];
    let exclusions = [Exclusion::resolve(
        "~/Library/Caches",
        &world.home,
        ExclusionSource::System,
    )];

    let map = scan(
        &world.home,
        &world.home,
        &world.home,
        &destinations,
        &exclusions,
        options(),
        &CancelToken::new(),
        &|_, _| {},
    )
    .expect("scan");

    assert_eq!(status_of(&map, "Library/Caches"), CoverageStatus::Excluded);
    assert!(
        !map.gaps()
            .iter()
            .any(|e| e.path.ends_with("Library/Caches")),
        "an exclusion is the user's own decision, not a finding"
    );
    assert!(map.excluded_bytes >= 100_000);
    // The 100 KB of cache is bigger than everything else combined; if it were
    // counted, the score would be dominated by data nobody wants backed up.
    assert!(map.covered_fraction() > 0.0);
}

#[test]
fn with_no_destinations_everything_reads_as_uncovered() {
    let world = scenario();

    let map = scan(
        &world.home,
        &world.home,
        &world.home,
        &[],
        &[],
        options(),
        &CancelToken::new(),
        &|_, _| {},
    )
    .expect("scan");

    assert!(map
        .entries
        .iter()
        .all(|e| e.status == CoverageStatus::Uncovered));
    assert_eq!(map.covered_bytes, 0);
    assert!(map.covered_fraction() < 0.001);
}

#[test]
fn a_cloud_root_covers_whatever_is_physically_inside_it() {
    let world = scenario();
    let mut cloud = destination(&world.home.join("Documents"));
    cloud.kind = DestinationKind::ICloud;

    let map = scan(
        &world.home,
        &world.home,
        &world.home,
        &[cloud],
        &[],
        options(),
        &CancelToken::new(),
        &|_, _| {},
    )
    .expect("scan");

    assert_eq!(
        status_of(&map, "Documents/invoices"),
        CoverageStatus::Covered
    );
    // But nothing outside it is.
    assert_eq!(
        status_of(&map, "Projects/wedding/footage"),
        CoverageStatus::Uncovered
    );
}

#[test]
fn a_scan_reports_progress_and_can_be_cancelled() {
    let world = scenario();
    let seen = std::cell::RefCell::new(Vec::new());

    let map = scan(
        &world.home,
        &world.home,
        &world.home,
        &[],
        &[],
        options(),
        &CancelToken::new(),
        &|files, dirs| seen.borrow_mut().push((files, dirs)),
    )
    .expect("scan");
    assert!(
        !seen.into_inner().is_empty(),
        "progress must be reported at least once"
    );
    assert!(map.files_walked >= 10);

    let cancel = CancelToken::new();
    cancel.cancel();
    let cancelled = scan(
        &world.home,
        &world.home,
        &world.home,
        &[],
        &[],
        options(),
        &cancel,
        &|_, _| {},
    )
    .expect("cancelled scan still returns what it had");
    assert!(cancelled.cancelled, "a cancelled scan must say so");
}

fn size_of(map: &fd_core::coverage::CoverageMap, relative: &str) -> u64 {
    map.entries
        .iter()
        .find(|entry| entry.path.ends_with(relative))
        .unwrap_or_else(|| panic!("no coverage entry for {relative}"))
        .size_bytes
}

#[test]
fn a_deep_file_is_counted_in_every_ancestor_within_the_reporting_depth() {
    // Found by the first scan of a real home directory: `Documents/Media` read
    // 142.5 GB while `Documents` read 35.0 GB. Each file was being credited to
    // its four *nearest* folders, so anything nested deeper than four levels
    // never reached the top-level folder it actually lives in.
    let temp = tempfile::tempdir().expect("temp");
    let home = temp.path().join("home");
    write_file(
        &home.join("Media/Phone/DCIM/Camera/2026/08/deep.jpg"),
        &vec![b'x'; 300_000],
    );
    write_file(&home.join("Media/top.jpg"), &vec![b'y'; 1_000]);

    let map = scan(
        &home,
        &home,
        &home,
        &[],
        &[],
        options(),
        &CancelToken::new(),
        &|_, _| {},
    )
    .expect("scan");

    assert_eq!(
        size_of(&map, "Media"),
        301_000,
        "the top folder holds everything below it"
    );
    assert_eq!(size_of(&map, "Media/Phone"), 300_000);
    assert_eq!(size_of(&map, "Media/Phone/DCIM/Camera"), 300_000);
    assert_eq!(map.total_bytes, 301_000);
    for entry in &map.entries {
        assert!(
            entry.depth <= 4,
            "{} is below the reporting depth",
            entry.path.display()
        );
    }
}

#[test]
fn nested_gaps_are_not_counted_twice_in_the_totals() {
    // Found by the same scan: 966.5 GB "uncovered" on a disk holding 477 GB,
    // because a folder and each of its sub-folders were all summed.
    let world = scenario();
    let map = scan(
        &world.home,
        &world.home,
        &world.home,
        &[destination(&world.backup)],
        &[],
        options(),
        &CancelToken::new(),
        &|_, _| {},
    )
    .expect("scan");

    // Every file in this scenario sits inside a classified folder, so every
    // byte must be attributed exactly once: no more, and no less.
    let counted = map.covered_bytes + map.uncovered_bytes + map.excluded_bytes;
    assert_eq!(
        counted, map.total_bytes,
        "{counted} bytes classified out of {} that exist",
        map.total_bytes
    );
    // `Projects`, `Projects/wedding` and `Projects/wedding/footage` are all gaps
    // holding the same 800 KB: at risk once, not three times. The partial
    // `Photos/2026` and, with no exclusions passed, `Library/Caches` join it.
    assert_eq!(map.uncovered_bytes, 800_000 + 32_768 + 100_000);
    assert_eq!(map.covered_bytes, 16_384, "Documents, once");
}
