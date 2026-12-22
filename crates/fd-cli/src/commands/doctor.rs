//! `firedrill doctor`: one screen that says whether FireDrill can work here.

use super::{app_support, heading};
use fd_io::human;

pub fn run() -> Result<(), String> {
    heading("FireDrill");
    println!("engine            {}", fd_core::engine_identity());
    println!("platform          {}", fd_platform::host().name());
    println!("arch              {}", std::env::consts::ARCH);

    let dir = match app_support() {
        Ok(d) => {
            println!("support dir       {}", d.display());
            d
        }
        Err(e) => {
            println!("support dir       \x1b[31munavailable\x1b[0m ({e})");
            return Err(e);
        }
    };

    heading("Database");
    match fd_store::open(&dir) {
        Ok(db) => {
            println!(
                "schema            v{} at {}",
                fd_store::applied_version(db.conn()).unwrap_or(0),
                db.path()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            );
        }
        Err(e) => println!("schema            \x1b[31mfailed\x1b[0m ({e})"),
    }

    heading("Restore sandbox");
    match fd_io::Sandbox::create(&dir, fd_io::SandboxConfig::default()) {
        Ok(sandbox) => {
            println!("path              {}", sandbox.display());
            println!("in use            {}", human(sandbox.usage().unwrap_or(0)));
            let leftover = sandbox.leftover_files();
            println!("leftover files    {leftover}");
            if leftover > 0 {
                println!("                  run `firedrill sandbox purge` to delete them");
            }
            match sandbox.free_space() {
                Ok(free) => println!("volume free       {}", human(free)),
                Err(e) => println!("volume free       unknown ({e})"),
            }
            println!("cap               {}", human(sandbox.config().cap_bytes));
            println!(
                "free-space floor  {}",
                human(sandbox.config().free_space_floor_bytes)
            );
        }
        Err(e) => println!("sandbox           \x1b[31mfailed\x1b[0m ({e})"),
    }

    heading("External tools");
    for status in fd_tools::probe_all() {
        let mark = if status.available {
            "\x1b[32m✓\x1b[0m"
        } else {
            "\x1b[33m○\x1b[0m"
        };
        println!("{mark} {}", status.summary());
    }

    heading("Guarantee");
    println!("FireDrill is read-only on every source and every backup destination.");
    println!("Restores land only in the sandbox above, are size-capped, and self-delete.");
    println!("Run `firedrill selftest <DIR>` to prove it against your own data.");
    Ok(())
}
