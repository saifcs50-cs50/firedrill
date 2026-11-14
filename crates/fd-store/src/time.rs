//! Timestamps.
//!
//! Everything stored is ISO-8601 UTC with a trailing `Z`, formatted by hand so
//! the crate carries no date dependency and the exact stored shape is visible
//! in one place.

use std::time::{SystemTime, UNIX_EPOCH};

/// The current time as an ISO-8601 UTC string.
pub fn now_utc() -> String {
    from_system_time(SystemTime::now())
}

/// Format a `SystemTime` as ISO-8601 UTC.
///
/// Times before the Unix epoch clamp to the epoch rather than panicking: a file
/// with a nonsense mtime is a thing that exists in the wild, and it must not
/// take down a scan.
pub fn from_system_time(time: SystemTime) -> String {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    from_unix_secs(secs)
}

/// Format seconds since the Unix epoch as ISO-8601 UTC.
pub fn from_unix_secs(secs: u64) -> String {
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let (hour, minute, second) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let (year, month, day) = civil_from_days(days as i64);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Howard Hinnant's `civil_from_days`, the standard branch-free calendar
/// conversion. Correct for the proleptic Gregorian calendar.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_the_epoch() {
        assert_eq!(from_unix_secs(0), "1970-01-01T00:00:00Z");
    }

    #[test]
    fn formats_a_known_instant() {
        // 2026-08-24T00:00:00Z
        assert_eq!(from_unix_secs(1_787_529_600), "2026-08-24T00:00:00Z");
    }

    #[test]
    fn handles_a_leap_day() {
        // 2024-02-29T12:24:56Z (verified against `date -u -r 1709209496`)
        assert_eq!(from_unix_secs(1_709_209_496), "2024-02-29T12:24:56Z");
    }

    #[test]
    fn pre_epoch_times_clamp_instead_of_panicking() {
        let before = UNIX_EPOCH - std::time::Duration::from_secs(10_000);
        assert_eq!(from_system_time(before), "1970-01-01T00:00:00Z");
    }
}
