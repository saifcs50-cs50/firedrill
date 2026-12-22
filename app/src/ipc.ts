import { invoke } from "@tauri-apps/api/core";

export interface Status {
  engine: string;
  platform: string;
  arch: string;
  support_dir: string;
  database_path: string;
  schema_version: number;
}

export interface Tool {
  name: string;
  available: boolean;
  summary: string;
  capability: string;
  install_hint: string;
  needs_elevation: boolean;
}

export interface SandboxState {
  path: string;
  in_use_human: string;
  cap_human: string;
  free_human: string;
  floor_human: string;
  allowance_bytes: number;
  allowance_human: string;
}

export interface Purged {
  files_deleted: number;
  dirs_deleted: number;
  bytes_freed_human: string;
  errors: number;
}

export interface Skipped {
  denied: number;
  other: number;
}

export interface SelftestOutcome {
  target: string;
  files_fingerprinted: number;
  files_restored: number;
  files_verified: number;
  files_mismatched: number;
  duration_ms: number;
  skipped: Skipped;
  files_too_large: number;
  file_limit_reached: boolean;
  restores_failed: number;
  source_unchanged: boolean;
  differences: string[];
  sandbox_residue: number;
  stopped_early: string | null;
  engine: string;
  passed: boolean;
  partial: boolean;
  bytes_moved_human: string;
  throughput_human: string;
}

export const api = {
  status: () => invoke<Status>("status"),
  tools: () => invoke<Tool[]>("tools"),
  sandboxState: () => invoke<SandboxState>("sandbox_state"),
  purgeSandbox: () => invoke<Purged>("purge_sandbox"),
  runSelftest: (path: string) => invoke<SelftestOutcome>("run_selftest", { path }),
  cancel: () => invoke<void>("cancel_running_work"),
};
