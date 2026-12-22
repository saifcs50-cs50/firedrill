//! `firedrill sandbox [purge]`: sandbox state and headroom.

use super::{app_support, heading};
use fd_io::{human, Sandbox, SandboxConfig};

pub fn run(subcommand: Option<&str>) -> Result<(), String> {
    let dir = app_support()?;
    let db = fd_store::open(&dir).map_err(|e| e.to_string())?;

    // Limits come from the database so they are configurable, per the safety
    // rules, falling back to the compiled defaults if unset.
    let config = SandboxConfig {
        cap_bytes: fd_store::repo::settings::get_u64(&db, "sandbox_cap_bytes")
            .map_err(|e| e.to_string())?
            .unwrap_or(fd_io::DEFAULT_SANDBOX_CAP_BYTES),
        free_space_floor_bytes: fd_store::repo::settings::get_u64(&db, "free_space_floor_bytes")
            .map_err(|e| e.to_string())?
            .unwrap_or(fd_io::DEFAULT_FREE_SPACE_FLOOR_BYTES),
    };

    let sandbox = Sandbox::create(&dir, config).map_err(|e| e.to_string())?;

    match subcommand {
        None => report(&sandbox, config),
        Some("purge") => purge(&sandbox),
        Some(other) => Err(format!("unknown subcommand `{other}`; expected `purge`")),
    }
}

fn report(sandbox: &Sandbox, config: SandboxConfig) -> Result<(), String> {
    let usage = sandbox.usage().map_err(|e| e.to_string())?;
    let free = sandbox.free_space().map_err(|e| e.to_string())?;

    heading("Restore sandbox");
    println!("path              {}", sandbox.display());
    println!("in use            {}", human(usage));
    let leftover = sandbox.leftover_files();
    println!("leftover files    {leftover}");
    println!("cap               {}", human(config.cap_bytes));
    println!("volume free       {}", human(free));
    println!("free-space floor  {}", human(config.free_space_floor_bytes));

    let allowance = free
        .saturating_sub(config.free_space_floor_bytes)
        .min(config.cap_bytes.saturating_sub(usage));
    println!(
        "\nA drill may restore up to {} right now.",
        human(allowance)
    );
    if allowance == 0 {
        println!("Drills will abort until space is freed or the floor is lowered.");
    }
    if leftover > 0 {
        println!("\nRun `firedrill sandbox purge` to empty it.");
    }
    Ok(())
}

fn purge(sandbox: &Sandbox) -> Result<(), String> {
    heading("Purging restore sandbox");
    println!("path              {}", sandbox.display());

    let report = sandbox.purge().map_err(|e| e.to_string())?;
    println!("files deleted     {}", report.files_deleted);
    println!("dirs deleted      {}", report.dirs_deleted);
    println!("freed             {}", human(report.bytes_freed));
    println!("errors            {}", report.errors);

    if report.errors > 0 {
        return Err(format!("{} entries could not be removed", report.errors));
    }
    Ok(())
}
