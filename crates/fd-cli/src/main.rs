//! `firedrill` — the headless engine.
//!
//! Everything the GUI can do, the CLI can do first. This exists so each phase
//! can be demonstrated against real data with reproducible terminal output,
//! and so the engine is never blocked on UI work.

mod commands;

use std::process::ExitCode;

const USAGE: &str = "\
firedrill — prove your backups are actually restorable

USAGE:
    firedrill <COMMAND>

COMMANDS:
    doctor              Environment report: tools, database, sandbox, disk space
    tools               Probe external tools and record what is available
    db                  Show database location and applied schema version
    sandbox             Show sandbox location, usage, cap, and free-space headroom
    sandbox purge       Empty the restore sandbox
    volumes             List every volume, and which share a physical disk
    destinations        Detect backup destinations, with confidence and evidence
    coverage [DIR]      Map what is backed up and what is not (default: home)
    selftest <DIR>      Prove the read-only guarantee against a real directory
    help                Print this message
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().map(String::as_str).unwrap_or("help");

    let result = match command {
        "doctor" => commands::doctor::run(),
        "tools" => commands::tools::run(),
        "db" => commands::db::run(),
        "sandbox" => commands::sandbox::run(args.get(1).map(String::as_str)),
        "volumes" => commands::discover::volumes(),
        "destinations" => commands::discover::destinations(),
        "coverage" => commands::coverage::run(args.get(1).map(String::as_str)),
        "selftest" => commands::selftest::run(args.get(1).map(String::as_str)),
        "help" | "--help" | "-h" => {
            print!("{USAGE}");
            Ok(())
        }
        other => {
            eprintln!("unknown command: {other}\n");
            print!("{USAGE}");
            return ExitCode::from(2);
        }
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}
