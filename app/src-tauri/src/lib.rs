//! FireDrill's Tauri application.
//!
//! The UI is a thin view over the engine. Every privileged action is a typed
//! command here that delegates to `fd-core` and `fd-io`; the frontend has no
//! filesystem, shell, or HTTP plugin at all (see `capabilities/default.json`),
//! so there is no path from web content to the disk except through code that
//! enforces the read-only guarantee.

mod commands;
mod state;

pub use state::AppState;

/// Build and run the application.
///
/// Returns nothing because there is no caller to report to, but it does not
/// panic: a startup failure prints what went wrong and exits non-zero, so the
/// reason is visible in Console.app rather than being a silent quit.
pub fn run() {
    let result = tauri::Builder::default()
        .setup(|app| {
            // Failing to prepare the support directory, database, or sandbox is
            // fatal and must be visible. A FireDrill that silently starts
            // without a sandbox would be a FireDrill that cannot prove anything.
            let state = AppState::initialise()?;
            tauri::Manager::manage(app, state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::status,
            commands::tools,
            commands::sandbox_state,
            commands::purge_sandbox,
            commands::run_selftest,
            commands::cancel_running_work,
        ])
        .run(tauri::generate_context!());

    if let Err(error) = result {
        eprintln!("FireDrill could not start: {error}");
        std::process::exit(1);
    }
}
