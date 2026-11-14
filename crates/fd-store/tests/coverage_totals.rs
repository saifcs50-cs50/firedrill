//! Coverage totals count every byte once.
//!
//! Coverage rows nest: a folder and its sub-folders are all rows. The first
//! scan of a real home directory summed them and reported 966.5 GB uncovered
//! on a disk holding 477 GB. These tests pin the accounting.

use fd_store::repo::coverage::{self, exclusive_sizes, NewCoverageEntry};
use fd_store::repo::scans::{self, ScanKind};

#[test]
fn each_byte_is_attributed_to_the_deepest_entry_holding_it() {
    let sizes = exclusive_sizes(&[
        ("/r/A", 100),
        ("/r/A/B", 60),
        ("/r/A/B/C", 60),
        ("/r/D", 10),
    ]);
    assert_eq!(sizes, vec![40, 0, 60, 10]);
}

#[test]
fn a_sibling_whose_name_extends_another_is_not_its_child() {
    // A string-prefix test would call `/r/Ab` a child of `/r/A`.
    let sizes = exclusive_sizes(&[("/r/A", 100), ("/r/Ab", 50), ("/r/A/b", 30)]);
    assert_eq!(sizes, vec![70, 50, 30]);
}

#[test]
fn a_gap_is_found_through_an_unlisted_intermediate_folder() {
    // `/r/A/B` fell under the size threshold and has no row, so `/r/A/B/C`
    // belongs to `/r/A`.
    let sizes = exclusive_sizes(&[("/r/A", 100), ("/r/A/B/C", 70)]);
    assert_eq!(sizes, vec![30, 70]);
}

#[test]
fn stored_totals_do_not_count_nested_rows_twice() {
    let mut db = fd_store::open_in_memory().expect("open");
    let scan = scans::begin(&db, ScanKind::Coverage, "/r", None).expect("scan");
    let row = |path: &str, size: i64, status: &str| NewCoverageEntry {
        path: path.to_string(),
        depth: path.matches('/').count() as i64 - 1,
        size_bytes: size,
        status: status.to_string(),
        ..Default::default()
    };
    coverage::insert_all(
        &mut db,
        scan,
        &[
            row("/r/Media", 142, "uncovered"),
            row("/r/Media/Phone", 137, "uncovered"),
            row("/r/Media/Phone/DCIM", 137, "uncovered"),
            row("/r/Docs", 35, "covered"),
            row("/r/Docs/Old", 5, "partial"),
            row("/r/Cache", 11, "excluded"),
        ],
    )
    .expect("insert");

    let totals = coverage::totals(&db, scan).expect("totals");
    assert_eq!(totals.uncovered_bytes, 142, "Media once, not three times");
    assert_eq!(totals.covered_bytes, 30);
    assert_eq!(totals.partial_bytes, 5);
    assert_eq!(totals.excluded_bytes, 11);
    assert_eq!(totals.at_risk_bytes(), 147);
    assert_eq!(totals.entries, 6);
}
