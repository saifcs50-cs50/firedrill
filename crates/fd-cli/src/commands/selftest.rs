//! `firedrill selftest <DIR>`: prove the read-only guarantee against real data.
//!
//! A thin printer over [`fd_core::selftest`]. The proof itself lives in the
//! engine so the terminal and the UI run the same one.

use super::{app_support, heading};
use fd_core::selftest::{self, SelftestLimits};
use fd_io::{human, CancelToken, Sandbox, SandboxConfig};
use std::path::Path;

pub fn run(target: Option<&str>) -> Result<(), String> {
    let Some(target) = target else {
        return Err("usage: firedrill selftest <DIR>".into());
    };

    let dir = app_support()?;
    let sandbox = Sandbox::create(&dir, SandboxConfig::default()).map_err(|e| e.to_string())?;
    let cancel = CancelToken::new();

    heading("FireDrill read-only selftest");
    println!("target            {target}");
    println!("sandbox           {}", sandbox.display());

    let report = selftest::run(
        Path::new(target),
        &sandbox,
        SelftestLimits::default(),
        &cancel,
    )
    .map_err(|e| e.to_string())?;

    heading("Simulated drill");
    println!("fingerprinted     {} files", report.files_fingerprinted);
    if report.skipped.denied > 0 {
        println!(
            "unreadable        {} entries (permission denied)",
            report.skipped.denied
        );
    }
    if report.skipped.other > 0 {
        println!("errored           {} entries", report.skipped.other);
    }
    if report.files_too_large > 0 {
        println!(
            "too large         {} files over {}, not verified",
            report.files_too_large,
            human(selftest::DEFAULT_MAX_FILE_BYTES)
        );
    }
    if report.file_limit_reached {
        println!(
            "file limit        stopped at {}; the rest were not checked",
            selftest::DEFAULT_MAX_FILES
        );
    }
    println!("restored          {}", report.files_restored);
    if report.restores_failed > 0 {
        println!("restore failed    {}", report.restores_failed);
    }
    println!("hash verified     {}", report.files_verified);
    println!("hash mismatched   {}", report.files_mismatched);
    println!("bytes moved       {}", human(report.bytes_moved));
    println!(
        "throughput        {}/s",
        human(report.throughput_bytes_per_sec)
    );
    if let Some(reason) = &report.stopped_early {
        println!("stopped early     {reason}");
    }

    heading("Read-only verification");
    if report.source_unchanged {
        println!(
            "\x1b[32m✓ {} files byte-for-byte identical.\x1b[0m",
            report.files_fingerprinted
        );
        println!("  size, mtime, inode, mode and SHA-256 all unchanged.");
        println!("  No files added. No files removed.");
    } else {
        println!(
            "\x1b[31m✗ {} entries changed:\x1b[0m",
            report.differences.len()
        );
        for line in report.differences.iter().take(20) {
            println!("  {line}");
        }
        return Err("the source directory was modified — this is a critical defect".into());
    }

    if report.is_partial() {
        // A partial proof must announce that it is partial.
        println!(
            "\x1b[33m  Note: partial proof. {} files were restored and verified, not the \
             whole folder.\x1b[0m",
            report.files_verified
        );
    }

    if report.sandbox_residue == 0 {
        println!("\x1b[32m✓ sandbox empty\x1b[0m — every restored copy was deleted.");
    } else {
        println!(
            "\x1b[33m! sandbox still holds {}\x1b[0m",
            human(report.sandbox_residue)
        );
        let purge = sandbox.purge().map_err(|e| e.to_string())?;
        println!(
            "  purged {} files, {} freed",
            purge.files_deleted,
            human(purge.bytes_freed)
        );
    }

    if report.restores_failed > 0 {
        return Err(format!(
            "{} files could not be restored",
            report.restores_failed
        ));
    }
    if report.files_mismatched > 0 {
        return Err(format!(
            "{} files did not survive a restore intact",
            report.files_mismatched
        ));
    }
    Ok(())
}
