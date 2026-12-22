# Architecture

## Crates

| Crate | Responsibility |
|---|---|
| `fd-io` | The read-only I/O layer, the restore sandbox, and the only code that writes files. See [SAFETY.md](SAFETY.md). |
| `fd-platform` | `trait Platform` with a macOS implementation and a stub. |
| `fd-tools` | Wrappers for `ffmpeg`, `ffprobe`, `smartctl`, `qlmanage`, `tmutil` and `diskutil`. A missing tool is data, not an error. |
| `fd-store` | SQLite, forward-only migrations, typed repositories. SQL stays here. |
| `fd-core` | The selftest, destination discovery and the coverage map. |
| `fd-cli` | The `firedrill` binary. |
| `app/src-tauri` | The Tauri v2 app, outside the engine workspace. |

```
   app/src-tauri        fd-cli
          \              /
           \            /
              fd-core
     ┌──────────┼───────────┬───────────┐
   fd-io   fd-platform   fd-tools    fd-store
```

Directory listings and existence checks in discovery and coverage call `std::fs` directly. Writing is what goes
through `fd-io`. The CLI and the app also use the lower crates directly.

## Two decisions

### The CLI came first

A headless binary gives repeatable output for each feature, and the engine never waits on UI
work. The app is a view over code that already runs.

### The app is outside the workspace

`tauri::generate_context!` needs a built frontend at compile time. If
`app/src-tauri` were a member, `cargo test` on the engine would depend on building the UI first. So it has its own
`[workspace]` table and reaches the engine through path dependencies. `cargo clippy --workspace` doesn't cover it, so
`scripts/check.sh` lints it separately with the same rules.

## Frontend

Plain TypeScript and Vite. The app is one screen and doesn't need a framework.

Its only Tauri permission is `core:default`: no filesystem, shell or HTTP plugin. Every privileged action is a typed
Rust command, so web content reaches the disk only through the engine.

## Portability

Only macOS works. A port would start with `fd-platform`, and would also need `fd-io/src/space.rs` and the tool
wrappers, which assume macOS.
