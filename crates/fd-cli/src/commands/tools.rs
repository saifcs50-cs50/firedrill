//! `firedrill tools` — probe external tools and persist the result.

use super::{app_support, heading};
use fd_store::repo::tool_probes::{self, ToolProbeRow};

pub fn run() -> Result<(), String> {
    let dir = app_support()?;
    let db = fd_store::open(&dir).map_err(|e| e.to_string())?;

    heading("External tools");
    let statuses = fd_tools::probe_all();
    let mut missing = 0;

    for status in &statuses {
        let mark = if status.available {
            "\x1b[32m✓\x1b[0m"
        } else {
            "\x1b[33m○\x1b[0m"
        };
        println!("{mark} {}", status.summary());
        if status.available && status.needs_elevation {
            println!("    note: usually needs root to read a device; FireDrill will not escalate");
        }
        if !status.available {
            missing += 1;
        }

        tool_probes::upsert(
            &db,
            &ToolProbeRow {
                name: status.name.binary().to_string(),
                path: status.path.clone(),
                version: status.version.clone(),
                available: status.available,
                needs_elevation: status.needs_elevation,
                capability: status.capability.to_string(),
                install_hint: status.install_hint.to_string(),
                probed_utc: fd_store::time::now_utc(),
            },
        )
        .map_err(|e| e.to_string())?;
    }

    println!(
        "\n{} of {} tools available. Missing tools disable features; they never cause a crash.",
        statuses.len() - missing,
        statuses.len()
    );
    Ok(())
}
