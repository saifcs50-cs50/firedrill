//! `firedrill volumes` and `firedrill destinations`.

use super::{app_support, heading};
use fd_io::{human, CancelToken};

pub fn volumes() -> Result<(), String> {
    let dir = app_support()?;
    let db = fd_store::open(&dir).map_err(|e| e.to_string())?;
    let platform = fd_platform::host();

    let report =
        fd_core::discovery::volumes::refresh(&db, platform.as_ref()).map_err(|e| e.to_string())?;

    heading("Volumes");
    println!(
        "{:<22} {:<11} {:>10} {:>10}  {:<8} MOUNT POINT",
        "NAME", "CONNECTION", "CAPACITY", "FREE", "DISK"
    );
    for volume in &report.volumes {
        let mount = volume.mount_point.as_deref().unwrap_or("(not mounted)");
        println!(
            "{:<22} {:<11} {:>10} {:>10}  {:<8} {}",
            truncate(&volume.name, 22),
            volume.connection,
            volume
                .capacity_bytes
                .map(|b| human(b as u64))
                .unwrap_or_else(|| "-".into()),
            volume
                .free_bytes
                .map(|b| human(b as u64))
                .unwrap_or_else(|| "-".into()),
            volume.physical_disk.as_deref().unwrap_or("-"),
            mount
        );
    }

    println!(
        "\n{} mounted, {} previously seen.",
        report.mounted,
        report.volumes.len()
    );

    // Two volumes on one physical disk are not two copies. Saying so here, at
    // the point the user can see both, is worth more than saying it in a report.
    let groups = fd_store::repo::volumes::by_physical_disk(&db).map_err(|e| e.to_string())?;
    let shared: Vec<_> = groups
        .iter()
        .filter(|(_, members)| members.len() > 1)
        .collect();
    if !shared.is_empty() {
        heading("Shared physical disks");
        for (disk, members) in shared {
            let names: Vec<&str> = members.iter().map(|v| v.name.as_str()).collect();
            println!("{disk}: {}", names.join(", "));
        }
        println!("\nVolumes sharing a disk are one copy, not several. They fail together.");
    }

    for (path, reason) in &report.degraded {
        println!("\nnote: hardware detail unavailable for {path} — {reason}");
    }
    Ok(())
}

pub fn destinations() -> Result<(), String> {
    let dir = app_support()?;
    let db = fd_store::open(&dir).map_err(|e| e.to_string())?;
    let platform = fd_platform::host();
    let cancel = CancelToken::new();

    let report =
        fd_core::discovery::run::run(&db, platform.as_ref(), &cancel).map_err(|e| e.to_string())?;

    heading("Backup destinations");
    if report.detection.destinations.is_empty() {
        println!("None found.");
    }

    for (found, id) in report
        .detection
        .destinations
        .iter()
        .zip(&report.destination_ids)
    {
        // Certainty is shown, never implied. Only tmutil yields 1.0.
        let certainty = if found.confidence >= 1.0 {
            "\x1b[32mconfirmed\x1b[0m".to_string()
        } else {
            format!("\x1b[33m{:.0}% likely\x1b[0m", found.confidence * 100.0)
        };
        println!("\n[{id}] {} — {certainty}", found.label);
        println!("     path      {}", found.root_path.display());
        println!(
            "     kind      {} via {}",
            found.kind.as_str(),
            found.method.as_str()
        );
        println!(
            "     offsite   {}",
            if found.is_offsite {
                "yes"
            } else {
                "no — same building as the original"
            }
        );
        if let Some(stamp) = &found.last_backup_utc {
            println!("     newest    {stamp}");
        }
        for line in &found.evidence {
            println!("     evidence  {line}");
        }
        if let Some(caveat) = found.kind.caveat() {
            println!("     \x1b[33mcaveat    {caveat}\x1b[0m");
        }
    }

    heading("3-2-1");
    println!(
        "{} independent location(s) hold backups.",
        report.independent_locations
    );
    let offsite = report
        .detection
        .destinations
        .iter()
        .filter(|d| d.is_offsite)
        .count();
    println!("{offsite} of them are offsite.");
    if report.independent_locations < 3 {
        println!(
            "\nThe 3-2-1 rule wants 3 copies on 2 kinds of media with 1 offsite. \
             This is a finding, not an instruction — FireDrill will not change anything."
        );
    }

    // "Could not look" and "found nothing" are opposite results.
    if !report.detection.blocked.is_empty() {
        heading("Could not be inspected");
        for blocked in &report.detection.blocked {
            println!("{}", blocked.path.display());
            println!("     {}", blocked.reason);
            if blocked.needs_full_disk_access {
                println!(
                    "     \x1b[33mThis is not 'no backup here' — it is 'not allowed to look'.\x1b[0m"
                );
                println!("     Grant Full Disk Access in System Settings > Privacy & Security.");
            }
        }
    }

    if let Some(reason) = &report.detection.tmutil_unavailable {
        println!("\nnote: Time Machine could not be queried — {reason}");
        println!("      An empty result above does NOT mean Time Machine is unconfigured.");
    }
    Ok(())
}

fn truncate(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    let mut out: String = text.chars().take(width.saturating_sub(1)).collect();
    out.push('…');
    out
}
