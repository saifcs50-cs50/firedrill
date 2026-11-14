//! Volume grouping and destination independence.
//!
//! These two functions decide whether FireDrill tells someone their copies
//! "fail together". Getting that wrong in either direction is a false finding,
//! so both directions are pinned here.

use fd_store::repo::destinations::{self, NewDestination};
use fd_store::repo::volumes::{self, NewVolume};
use fd_store::Db;

fn volume(db: &Db, name: &str, uuid: &str, mount: Option<&str>, disk: &str) -> i64 {
    volumes::upsert(
        db,
        &NewVolume {
            volume_uuid: Some(uuid.to_string()),
            name: name.to_string(),
            mount_point: mount.map(str::to_string),
            connection: "usb".into(),
            physical_disk: Some(disk.to_string()),
            ..Default::default()
        },
    )
    .expect("upsert volume")
}

fn destination(db: &Db, volume_id: i64, root: &str) {
    destinations::upsert(
        db,
        &NewDestination {
            volume_id: Some(volume_id),
            kind: "ccc".into(),
            root_path: root.to_string(),
            detection_method: "marker_file".into(),
            confidence: 0.85,
            ..Default::default()
        },
    )
    .expect("upsert destination");
}

/// Disk grouping as `(disk, [volume names])`, for readable assertions.
fn groups(db: &Db) -> Vec<(String, Vec<String>)> {
    volumes::by_physical_disk(db)
        .expect("group")
        .into_iter()
        .map(|(disk, members)| (disk, members.into_iter().map(|v| v.name).collect()))
        .collect()
}

#[test]
fn mounted_volumes_on_one_disk_are_grouped_together() {
    let db = fd_store::open_in_memory().expect("open");
    volume(&db, "Macintosh HD", "u-1", Some("/"), "disk0");
    volume(
        &db,
        "Macintosh HD - Data",
        "u-2",
        Some("/System/Volumes/Data"),
        "disk0",
    );

    let grouped = groups(&db);
    let disk0 = grouped
        .iter()
        .find(|(disk, _)| disk == "disk0")
        .expect("disk0 group");
    assert_eq!(
        disk0.1.len(),
        2,
        "two volumes on one disk are one copy: {grouped:?}"
    );
}

#[test]
fn a_stale_disk_identifier_does_not_group_an_unmounted_volume_with_a_live_one() {
    // Measured on real data: an installer image last mounted as `disk2` stayed
    // in the table after it was ejected, then a backup drive was attached and
    // macOS handed it `disk2`. The two were reported as sharing hardware.
    let db = fd_store::open_in_memory().expect("open");
    volume(&db, "Claude", "u-installer", None, "disk2");
    volume(
        &db,
        "FireDrillBackup",
        "u-backup",
        Some("/Volumes/FireDrillBackup"),
        "disk2",
    );

    for (disk, members) in groups(&db) {
        assert!(
            members.len() == 1,
            "{disk} groups {members:?}, but BSD disk ids are recycled — an unmounted \
             volume's recorded id says nothing about the device holding it now"
        );
    }
}

#[test]
fn a_destination_on_an_unplugged_drive_stays_independent_of_whatever_now_holds_its_disk_id() {
    let db = fd_store::open_in_memory().expect("open");
    let unplugged = volume(&db, "Offsite", "u-offsite", None, "disk3");
    let attached = volume(&db, "Studio", "u-studio", Some("/Volumes/Studio"), "disk3");
    destination(&db, unplugged, "/Volumes/Offsite/Backups");
    destination(&db, attached, "/Volumes/Studio/Backups");

    assert_eq!(
        destinations::independent_locations(&db).expect("count"),
        2,
        "two different drives were counted as one because of a recycled disk id"
    );
}

#[test]
fn two_destinations_on_one_mounted_disk_count_once() {
    let db = fd_store::open_in_memory().expect("open");
    let first = volume(&db, "Backup A", "u-a", Some("/Volumes/Backup A"), "disk4");
    let second = volume(&db, "Backup B", "u-b", Some("/Volumes/Backup B"), "disk4");
    destination(&db, first, "/Volumes/Backup A/CCC");
    destination(&db, second, "/Volumes/Backup B/CCC");

    assert_eq!(
        destinations::independent_locations(&db).expect("count"),
        1,
        "a partitioned drive must never read as two independent copies"
    );
}

#[test]
fn a_scan_remembers_what_it_could_not_inspect() {
    use fd_store::repo::scans::{self, ScanKind};
    let db = fd_store::open_in_memory().expect("open");
    let id = scans::begin(&db, ScanKind::Coverage, "/Users/someone", None).expect("begin");

    let before = scans::get(&db, id).expect("get").expect("row");
    assert_eq!(
        before.context, None,
        "unwritten context reads as not recorded, not as empty"
    );

    let json =
        r#"{"blocked":[{"path":"/Volumes/TM","reason":"EPERM","needs_full_disk_access":true}]}"#;
    scans::set_context(&db, id, json).expect("set");
    let after = scans::get(&db, id).expect("get").expect("row");
    assert_eq!(after.context.as_deref(), Some(json));
}

#[test]
fn the_seeded_exclusions_are_readable_with_their_source() {
    use fd_store::repo::exclusions;
    let db = fd_store::open_in_memory().expect("open");
    let rows = exclusions::all(&db).expect("exclusions");
    assert!(
        rows.iter()
            .any(|r| r.path == "~/Library/Caches" && r.source == "system"),
        "{rows:?}"
    );
}
