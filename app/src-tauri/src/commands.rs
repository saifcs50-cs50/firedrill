//! Typed commands exposed to the frontend.
//!
//! Errors are returned as strings because they are destined for a user
//! interface. Every message names what failed and, where one exists, what the
//! user can do about it.

use crate::AppState;
use fd_core::selftest::{self, SelftestLimits, SelftestReport};
use fd_io::{human, PurgeReport};
use fd_store::repo::tool_probes::{self, ToolProbeRow};
use serde::Serialize;
use std::path::Path;
use tauri::State;

/// Environment summary for the header.
#[derive(Debug, Serialize)]
pub struct Status {
    pub engine: String,
    pub platform: String,
    pub arch: String,
    pub support_dir: String,
    pub database_path: String,
    pub schema_version: usize,
}

#[tauri::command]
pub fn status(state: State<'_, AppState>) -> Result<Status, String> {
    let db = state.db.lock().map_err(|_| "application state is poisoned".to_string())?;
    Ok(Status {
        engine: fd_core::engine_identity(),
        platform: fd_platform::host().name().to_string(),
        arch: std::env::consts::ARCH.to_string(),
        support_dir: state.support_dir.display().to_string(),
        database_path: db.path().map(|p| p.display().to_string()).unwrap_or_default(),
        schema_version: fd_store::applied_version(db.conn()).map_err(|e| e.to_string())?,
    })
}

/// One external tool, as the UI needs it.
#[derive(Debug, Serialize)]
pub struct Tool {
    pub name: String,
    pub available: bool,
    pub summary: String,
    pub capability: String,
    pub install_hint: String,
    pub needs_elevation: bool,
}

#[tauri::command]
pub fn tools(state: State<'_, AppState>) -> Result<Vec<Tool>, String> {
    let db = state.db.lock().map_err(|_| "application state is poisoned".to_string())?;
    let mut out = Vec::new();

    for probed in fd_tools::probe_all() {
        // Persisted so a report can later state which checks were even possible
        // when it ran. A report that cannot distinguish "decode check passed"
        // from "decode check could not run" is worse than no report.
        tool_probes::upsert(
            &db,
            &ToolProbeRow {
                name: probed.name.binary().to_string(),
                path: probed.path.clone(),
                version: probed.version.clone(),
                available: probed.available,
                needs_elevation: probed.needs_elevation,
                capability: probed.capability.to_string(),
                install_hint: probed.install_hint.to_string(),
                probed_utc: fd_store::time::now_utc(),
            },
        )
        .map_err(|e| e.to_string())?;

        out.push(Tool {
            name: probed.name.binary().to_string(),
            available: probed.available,
            summary: probed.summary(),
            capability: probed.capability.to_string(),
            install_hint: probed.install_hint.to_string(),
            needs_elevation: probed.needs_elevation,
        });
    }
    Ok(out)
}

/// Sandbox occupancy and how much a drill may move right now.
#[derive(Debug, Serialize)]
pub struct SandboxState {
    pub path: String,
    pub in_use_bytes: u64,
    pub in_use_human: String,
    pub cap_bytes: u64,
    pub cap_human: String,
    pub free_bytes: u64,
    pub free_human: String,
    pub floor_bytes: u64,
    pub floor_human: String,
    /// Bytes a drill could restore before hitting either limit.
    pub allowance_bytes: u64,
    pub allowance_human: String,
}

#[tauri::command]
pub fn sandbox_state(state: State<'_, AppState>) -> Result<SandboxState, String> {
    let sandbox = &state.sandbox;
    let config = sandbox.config();
    let in_use = sandbox.usage().map_err(|e| e.to_string())?;
    let free = sandbox.free_space().map_err(|e| e.to_string())?;

    let allowance = free
        .saturating_sub(config.free_space_floor_bytes)
        .min(config.cap_bytes.saturating_sub(in_use));

    Ok(SandboxState {
        path: sandbox.display(),
        in_use_bytes: in_use,
        in_use_human: human(in_use),
        cap_bytes: config.cap_bytes,
        cap_human: human(config.cap_bytes),
        free_bytes: free,
        free_human: human(free),
        floor_bytes: config.free_space_floor_bytes,
        floor_human: human(config.free_space_floor_bytes),
        allowance_bytes: allowance,
        allowance_human: human(allowance),
    })
}

/// What a purge did.
#[derive(Debug, Serialize)]
pub struct Purged {
    pub files_deleted: u64,
    pub dirs_deleted: u64,
    pub bytes_freed: u64,
    pub bytes_freed_human: String,
    pub errors: u64,
}

impl From<PurgeReport> for Purged {
    fn from(report: PurgeReport) -> Self {
        Self {
            files_deleted: report.files_deleted,
            dirs_deleted: report.dirs_deleted,
            bytes_freed: report.bytes_freed,
            bytes_freed_human: human(report.bytes_freed),
            errors: report.errors,
        }
    }
}

#[tauri::command]
pub fn purge_sandbox(state: State<'_, AppState>) -> Result<Purged, String> {
    state.sandbox.purge().map(Purged::from).map_err(|e| e.to_string())
}

/// A selftest result plus the presentation flags the UI needs.
#[derive(Debug, Serialize)]
pub struct SelftestOutcome {
    #[serde(flatten)]
    pub report: SelftestReport,
    pub passed: bool,
    pub partial: bool,
    pub bytes_moved_human: String,
    pub throughput_human: String,
}

/// Run the read-only proof.
///
/// The work happens on a blocking thread rather than on the async runtime. A
/// selftest over a large folder takes minutes, and running it inline would stall
/// every other command — including `cancel_running_work`, which would leave the
/// Cancel button doing nothing. Any operation that takes significant I/O must
/// stay cancellable, so it must not be the thing holding the runtime.
#[tauri::command]
pub async fn run_selftest(
    state: State<'_, AppState>,
    path: String,
) -> Result<SelftestOutcome, String> {
    let target = path.trim().to_string();
    if target.is_empty() {
        return Err("choose a folder to verify".into());
    }

    let cancel = state.begin_operation();
    let sandbox = state.sandbox.clone();

    let report = tauri::async_runtime::spawn_blocking(move || {
        selftest::run(Path::new(&target), &sandbox, SelftestLimits::default(), &cancel)
    })
    .await
    .map_err(|e| format!("the selftest task did not complete: {e}"))?
    .map_err(|e| e.to_string())?;

    Ok(SelftestOutcome {
        passed: report.passed(),
        partial: report.is_partial(),
        bytes_moved_human: human(report.bytes_moved),
        throughput_human: format!("{}/s", human(report.throughput_bytes_per_sec)),
        report,
    })
}

#[tauri::command]
pub fn cancel_running_work(state: State<'_, AppState>) -> Result<(), String> {
    state
        .cancel
        .lock()
        .map_err(|_| "application state is poisoned".to_string())?
        .cancel();
    Ok(())
}
