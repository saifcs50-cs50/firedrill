//! Shared application state.

use fd_io::{CancelToken, Sandbox, SandboxConfig};
use fd_store::Db;
use std::path::PathBuf;
use std::sync::Mutex;

/// Everything the commands need, prepared once at startup.
#[derive(Debug)]
pub struct AppState {
    pub support_dir: PathBuf,
    pub db: Mutex<Db>,
    pub sandbox: Sandbox,
    /// Cancels whatever long operation is currently running.
    pub cancel: Mutex<CancelToken>,
}

impl AppState {
    /// Prepare the support directory, database, and sandbox.
    pub fn initialise() -> Result<Self, Box<dyn std::error::Error>> {
        let platform = fd_platform::host();
        let support_dir = platform.app_support_dir()?;
        let db = fd_store::open(&support_dir)?;

        // Limits come from the database so they are user-configurable, per the
        // safety rules, falling back to the compiled defaults if unset.
        let config = SandboxConfig {
            cap_bytes: fd_store::repo::settings::get_u64(&db, "sandbox_cap_bytes")?
                .unwrap_or(fd_io::DEFAULT_SANDBOX_CAP_BYTES),
            free_space_floor_bytes: fd_store::repo::settings::get_u64(
                &db,
                "free_space_floor_bytes",
            )?
            .unwrap_or(fd_io::DEFAULT_FREE_SPACE_FLOOR_BYTES),
        };
        let sandbox = Sandbox::create(&support_dir, config)?;

        // Clear anything a previous run left behind before doing anything else.
        // A failure must not stop the app opening, so it is printed instead.
        match sandbox.purge() {
            Ok(report) if report.errors > 0 => {
                eprintln!("firedrill: {} sandbox entries could not be removed", report.errors);
            }
            Ok(_) => {}
            Err(error) => eprintln!("firedrill: sandbox purge failed: {error}"),
        }

        Ok(Self {
            support_dir,
            db: Mutex::new(db),
            sandbox,
            cancel: Mutex::new(CancelToken::new()),
        })
    }

    /// Replace the cancellation token and hand back a fresh one for a new
    /// operation, so cancelling one drill cannot poison the next.
    pub fn begin_operation(&self) -> CancelToken {
        let token = CancelToken::new();
        if let Ok(mut slot) = self.cancel.lock() {
            *slot = token.clone();
        }
        token
    }
}
