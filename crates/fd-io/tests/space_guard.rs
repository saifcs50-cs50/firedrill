//! The free-space and cap guards.
//!
//! Safety rule 3: never let a drill fill the user's disk. These tests assert
//! the guard fires *before* any byte moves, because a check that runs after the
//! copy has started is not a guard.

mod common;

use fd_io::{CancelToken, IoError, ReadOnlyRoot, Sandbox, SandboxConfig, SpaceError};
use std::path::Path;

#[test]
fn a_restore_that_would_breach_the_free_space_floor_is_refused() {
    let support = common::app_support();
    // A floor larger than any disk. Every reservation must fail.
    let sandbox = Sandbox::create(
        support.path(),
        SandboxConfig {
            cap_bytes: u64::MAX,
            free_space_floor_bytes: u64::MAX / 2,
        },
    )
    .expect("sandbox");

    let result = sandbox.reserve(1024);
    match result {
        Err(SpaceError::BelowFloor {
            floor_bytes,
            needed_bytes,
            ..
        }) => {
            assert_eq!(needed_bytes, 1024);
            assert_eq!(floor_bytes, u64::MAX / 2);
        }
        other => panic!("expected BelowFloor, got {other:?}"),
    }
    assert_eq!(
        sandbox.usage().expect("usage"),
        0,
        "nothing may be written before the check passes"
    );
}

#[test]
fn a_restore_that_would_exceed_the_sandbox_cap_is_refused() {
    let support = common::app_support();
    let sandbox = Sandbox::create(
        support.path(),
        SandboxConfig {
            cap_bytes: 4096,
            free_space_floor_bytes: 1024,
        },
    )
    .expect("sandbox");

    match sandbox.reserve(8192) {
        Err(SpaceError::OverCap {
            cap_bytes,
            needed_bytes,
            in_use_bytes,
        }) => {
            assert_eq!(cap_bytes, 4096);
            assert_eq!(needed_bytes, 8192);
            assert_eq!(in_use_bytes, 0);
        }
        other => panic!("expected OverCap, got {other:?}"),
    }
}

#[test]
fn the_cap_accounts_for_what_the_sandbox_already_holds() {
    let fixture = common::Fixture::build();
    let support = common::app_support();
    let root = ReadOnlyRoot::open(fixture.path()).expect("open root");
    let sandbox = Sandbox::create(
        support.path(),
        SandboxConfig {
            cap_bytes: 2_000_000,
            free_space_floor_bytes: 1024,
        },
    )
    .expect("sandbox");

    let source = root.resolve(Path::new("media/clip.bin")).expect("resolve");
    let reservation = sandbox.reserve(1_500_000).expect("first reserve");
    let _held = sandbox
        .restore_copy(
            &reservation,
            &source,
            &CancelToken::new(),
            &fd_io::no_progress,
        )
        .expect("restore");

    // 1.5 MB is already held against a 2 MB cap, so another 1.5 MB cannot fit.
    match sandbox.reserve(1_500_000) {
        Err(SpaceError::OverCap { in_use_bytes, .. }) => {
            assert_eq!(in_use_bytes, 1_500_000);
        }
        other => panic!("expected OverCap once the sandbox is occupied, got {other:?}"),
    }
}

#[test]
fn a_reservation_smaller_than_the_file_is_refused() {
    let fixture = common::Fixture::build();
    let support = common::app_support();
    let root = ReadOnlyRoot::open(fixture.path()).expect("open root");
    let sandbox = Sandbox::create(
        support.path(),
        SandboxConfig {
            cap_bytes: 64 * 1024 * 1024,
            free_space_floor_bytes: 1024,
        },
    )
    .expect("sandbox");

    let source = root.resolve(Path::new("media/clip.bin")).expect("resolve");
    let reservation = sandbox.reserve(1024).expect("reserve");

    let result = sandbox.restore_copy(
        &reservation,
        &source,
        &CancelToken::new(),
        &fd_io::no_progress,
    );

    match result {
        Err(IoError::ReservationExceeded { reserved, needed }) => {
            assert_eq!(reserved, 1024);
            assert_eq!(needed, 1_500_000);
        }
        other => panic!("expected ReservationExceeded, got {other:?}"),
    }
    assert_eq!(
        sandbox.usage().expect("usage"),
        0,
        "the oversized copy must not be started"
    );
}

#[test]
fn space_errors_read_as_sentences_a_person_can_act_on() {
    let error = SpaceError::BelowFloor {
        free_bytes: 12 * 1024 * 1024 * 1024,
        needed_bytes: 5 * 1024 * 1024 * 1024,
        floor_bytes: 10 * 1024 * 1024 * 1024,
    };
    let text = error.to_string();
    assert!(text.contains("5.0 GB"), "{text}");
    assert!(text.contains("7.0 GB"), "{text}");
    assert!(text.contains("10.0 GB"), "{text}");
}

#[test]
fn free_space_is_reported_for_a_real_volume() {
    let temp = tempfile::tempdir().expect("temp");
    let space = fd_io::volume_space(temp.path()).expect("statfs");
    assert!(space.total_bytes > 0);
    assert!(space.available_bytes > 0);
    assert!(space.available_bytes <= space.total_bytes);
}
