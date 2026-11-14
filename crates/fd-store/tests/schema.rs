//! Schema and migration behaviour.

use fd_store::repo::settings;
use fd_store::repo::tool_probes::{self, ToolProbeRow};

#[test]
fn a_fresh_database_lands_on_the_expected_schema_version() {
    let db = fd_store::open_in_memory().expect("open");
    assert_eq!(
        fd_store::applied_version(db.conn()).expect("version"),
        fd_store::SCHEMA_VERSION
    );
}

#[test]
fn migrating_twice_is_a_no_op() {
    let temp = tempfile::tempdir().expect("temp");
    let first = fd_store::open(temp.path()).expect("first open");
    let version = fd_store::applied_version(first.conn()).expect("version");
    drop(first);

    let second = fd_store::open(temp.path()).expect("second open");
    assert_eq!(
        fd_store::applied_version(second.conn()).expect("version"),
        version
    );
}

#[test]
fn foreign_keys_are_enforced_on_every_connection() {
    // SQLite defaults foreign_keys OFF per connection. Referential integrity
    // that is silently absent is worse than none, so this is asserted rather
    // than assumed.
    let db = fd_store::open_in_memory().expect("open");
    let enabled: i64 = db
        .conn()
        .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
        .expect("pragma");
    assert_eq!(enabled, 1);

    let result = db.conn().execute(
        "INSERT INTO scans (kind, root_path, volume_id, status, started_utc)
         VALUES ('coverage', '/tmp', 99999, 'running', '2026-08-24T00:00:00Z')",
        [],
    );
    assert!(
        result.is_err(),
        "a scan referencing a nonexistent volume must be rejected"
    );
}

#[test]
fn check_constraints_reject_nonsense_enum_values() {
    let db = fd_store::open_in_memory().expect("open");
    let result = db.conn().execute(
        "INSERT INTO scans (kind, root_path, status, started_utc)
         VALUES ('not-a-real-kind', '/tmp', 'running', '2026-08-24T00:00:00Z')",
        [],
    );
    assert!(result.is_err(), "the kind CHECK constraint must hold");
}

#[test]
fn the_safety_defaults_are_seeded_and_readable_as_numbers() {
    let db = fd_store::open_in_memory().expect("open");

    assert_eq!(
        settings::get_u64(&db, "sandbox_cap_bytes").expect("read"),
        Some(fd_io::DEFAULT_SANDBOX_CAP_BYTES)
    );
    assert_eq!(
        settings::get_u64(&db, "free_space_floor_bytes").expect("read"),
        Some(fd_io::DEFAULT_FREE_SPACE_FLOOR_BYTES)
    );
}

#[test]
fn a_corrupt_numeric_setting_is_reported_rather_than_silently_defaulted() {
    // The settings this covers are the sandbox cap and the free-space floor.
    // Substituting a default for either of those would turn a corrupt row into
    // a safety failure, so it must surface as an error.
    let db = fd_store::open_in_memory().expect("open");
    settings::set(&db, "free_space_floor_bytes", "not a number").expect("set");

    let result = settings::get_u64(&db, "free_space_floor_bytes");
    assert!(
        matches!(result, Err(fd_store::StoreError::Corrupt { .. })),
        "got {result:?}"
    );
}

#[test]
fn a_missing_setting_reads_as_none_not_as_an_error() {
    let db = fd_store::open_in_memory().expect("open");
    assert_eq!(settings::get(&db, "no-such-key").expect("read"), None);
    assert_eq!(settings::get_u64(&db, "no-such-key").expect("read"), None);
}

#[test]
fn settings_round_trip_and_overwrite() {
    let db = fd_store::open_in_memory().expect("open");
    settings::set(&db, "business_name", "Example Post").expect("set");
    assert_eq!(
        settings::get(&db, "business_name").expect("get"),
        Some("Example Post".into())
    );

    settings::set(&db, "business_name", "Example Post Ltd").expect("update");
    assert_eq!(
        settings::get(&db, "business_name").expect("get"),
        Some("Example Post Ltd".into())
    );
}

#[test]
fn tool_probes_record_availability_and_survive_a_re_probe() {
    let db = fd_store::open_in_memory().expect("open");

    let mut row = ToolProbeRow {
        name: "smartctl".into(),
        path: None,
        version: None,
        available: false,
        needs_elevation: true,
        capability: "SMART drive health".into(),
        install_hint: "brew install smartmontools".into(),
        probed_utc: "2026-08-24T00:00:00Z".into(),
    };
    tool_probes::upsert(&db, &row).expect("insert");
    assert_eq!(tool_probes::unavailable(&db).expect("query").len(), 1);

    row.available = true;
    row.path = Some("/usr/local/sbin/smartctl".into());
    row.version = Some("smartctl 7.5".into());
    tool_probes::upsert(&db, &row).expect("update");

    let all = tool_probes::all(&db).expect("query");
    assert_eq!(
        all.len(),
        1,
        "a re-probe updates the row rather than adding one"
    );
    assert!(all[0].available);
    assert_eq!(all[0].path.as_deref(), Some("/usr/local/sbin/smartctl"));
    assert!(tool_probes::unavailable(&db).expect("query").is_empty());
}

#[test]
fn every_table_the_schema_promises_exists() {
    let db = fd_store::open_in_memory().expect("open");
    let mut stmt = db
        .conn()
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
        .expect("prepare");
    let tables: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .expect("query")
        .filter_map(Result::ok)
        .collect();

    for expected in ["settings", "tool_probes", "volumes", "scans"] {
        assert!(
            tables.contains(&expected.to_string()),
            "missing table {expected} in {tables:?}"
        );
    }
}
