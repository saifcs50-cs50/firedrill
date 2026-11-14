//! `firedrill coverage [DIR]` — what on this machine is not backed up.

use super::{app_support, heading};
use fd_core::coverage::CoverageOptions;
use fd_core::coverage_run::RunProgress;
use fd_io::{human, CancelToken};
use std::io::Write;
use std::path::Path;

pub fn run(target: Option<&str>) -> Result<(), String> {
    let dir = app_support()?;
    let mut db = fd_store::open(&dir).map_err(|e| e.to_string())?;
    let platform = fd_platform::host();
    let cancel = CancelToken::new();

    // A scan left `running` by a previous crash is not running now.
    let reaped = fd_store::repo::scans::reap_orphans(&db).map_err(|e| e.to_string())?;
    if reaped > 0 {
        println!("note: marked {reaped} interrupted scan(s) as failed");
    }

    let progress = |stage: RunProgress| match stage {
        RunProgress::Discovering => heading("Discovering destinations"),
        RunProgress::Walking { files, folders } => {
            print!("\r  {files} files, {folders} folders…    ");
            let _ = std::io::stdout().flush();
        }
    };

    let run = fd_core::coverage_run::run(
        &mut db,
        platform.as_ref(),
        target.map(Path::new),
        CoverageOptions::default(),
        &cancel,
        &progress,
    )
    .map_err(|e| e.to_string())?;
    let (discovery, stored, context) = (&run.discovery, &run.stored, &run.context);

    println!(
        "\r  {} files, {} folders. Scan #{}.          ",
        stored.map.files_walked, stored.map.dirs_walked, stored.scan_id
    );
    println!(
        "{} destination(s) across {} independent location(s).",
        discovery.detection.destinations.len(),
        discovery.independent_locations
    );
    if discovery.detection.destinations.is_empty() {
        println!("\n\x1b[33mNo destinations found, so everything below reads as uncovered.\x1b[0m");
        println!("That is a true statement about what FireDrill can see, not proof you have");
        println!("no backups. Check `firedrill destinations` for what could not be inspected.");
    }
    // "Could not look" must travel with the map, or "uncovered" overstates it.
    for blocked in &context.blocked {
        println!(
            "\x1b[33mnot inspected\x1b[0m     {} — anything backed up there reads as uncovered",
            blocked.path.display()
        );
    }

    heading("Scanned");
    println!("root              {}", stored.map.root.display());
    println!("volume            {}", context.volume_mount_point.display());
    println!("exclusions        {} in effect", context.exclusions.len());
    if stored.map.unreadable > 0 {
        println!(
            "unreadable        {} entries could not be read",
            stored.map.unreadable
        );
    }

    let totals = stored.totals;
    heading("Coverage");
    println!("covered           {}", human(totals.covered_bytes as u64));
    println!("partial           {}", human(totals.partial_bytes as u64));
    println!("uncovered         {}", human(totals.uncovered_bytes as u64));
    println!("excluded          {}", human(totals.excluded_bytes as u64));
    // A scan that judged nothing has no coverage percentage. Printing 100% and
    // a green tick for it once told a user an external drive had no gaps, when
    // every byte had been excluded by the `/Volumes` rule.
    let considered = totals.covered_bytes + totals.partial_bytes + totals.uncovered_bytes;
    if considered == 0 {
        println!("\n\x1b[33mNothing was classified, so there is no coverage verdict.\x1b[0m");
        println!("Everything scanned was excluded, unreadable, or under the size threshold.");
        return Ok(());
    }
    println!(
        "\n{:.0}% of considered data is covered. Excluded data is not counted against you.",
        totals.covered_fraction() * 100.0
    );

    let gaps = stored.map.gaps();
    if gaps.is_empty() {
        println!("\n\x1b[32m✓ No coverage gaps found above the reporting threshold.\x1b[0m");
    } else {
        heading("Gaps, worst first");
        println!("{:>10}  {:<9} {:<12} PATH", "SIZE", "STATUS", "NEWEST");
        for entry in gaps.iter().take(20) {
            println!(
                "{:>10}  {:<9} {:<12} {}",
                human(entry.size_bytes),
                entry.status.as_str(),
                entry
                    .newest_mtime_utc
                    .as_deref()
                    .unwrap_or("-")
                    .get(0..10)
                    .unwrap_or("-"),
                entry.path.display()
            );
            if let Some(note) = &entry.note {
                println!("{:>10}  {note}", "");
            }
        }
        println!(
            "\n{} at risk across {} location(s).",
            human(totals.at_risk_bytes() as u64),
            gaps.len()
        );
        println!("FireDrill reports gaps. It does not back anything up.");
    }
    Ok(())
}
