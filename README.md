# FireDrill

**A backup that ran is not the same as a backup you can restore.** FireDrill is an
experimental macOS tool that checks the read side: can the data actually come
back?

It is **early work in progress**. The foundation is built and tested: a
read-only I/O layer, a restore sandbox, backup-destination discovery and a
coverage map. The restore drills, integrity monitoring, scoring and reports
described under [Roadmap](#roadmap) are not written yet.

## What works today

- **Read-only I/O layer** (`fd-io`). Every read of a source or backup goes through
  types that cannot write. See [The read-only guarantee](#the-read-only-guarantee).
- **Restore sandbox.** Copies are restored only into a size-capped folder
  inside FireDrill's own Application Support directory, are never written over an
  existing file, are hashed, and are deleted again. A drill refuses to start if
  it would drop the disk below a free-space floor.
- **`firedrill selftest <DIR>`.** Fingerprints a folder (size, mtime, inode, mode,
  SHA-256), restores up to 400 files into the sandbox, verifies each byte for
  byte, deletes the copies, fingerprints the folder again and reports whether
  anything changed. Files over 64 MB are skipped, and the report says when a
  proof only covers part of the folder.
- **Volume and destination discovery.** Lists mounted volumes (including which
  ones share a physical disk, since two volumes on one disk are one copy) and
  detects likely backup destinations: Time Machine (asked from `tmutil`),
  Carbon Copy Cloner, SuperDuper!, Arq, plain folder copies and cloud-sync
  folders. Every guess carries a confidence and the evidence behind it.
- **Coverage map** (`firedrill coverage [DIR]`). Walks a folder, and for each large
  directory spot-checks whether a sample of its files exists in a detected
  destination. Reports covered, partial and uncovered data, honours Time
  Machine's own exclusions, and says so when a location could not be inspected
  (for example, no Full Disk Access) instead of calling it "uncovered".
- **SQLite storage** with forward-only migrations (`fd-store`).
- **A small Tauri app** with a "prove it" button for the selftest, the sandbox
  state and the external tool check. The coverage map is CLI-only for now.

External tools (`ffmpeg`, `smartctl`, `qlmanage`, `tmutil`, `diskutil`) are all
optional. A missing tool turns a check off, prints how to install it, and is
never reported as a pass.

## The read-only guarantee

FireDrill is meant to be strictly read-only on every source and every backup
destination. Four layers back that up:

1. **Types.** `SourcePath` is the only way to name a file on a source or backup.
   It does not implement `AsRef<Path>`, `Deref<Target = Path>` or
   `Into<PathBuf>`, and its file handle implements `Read + Seek` but not
   `Write`, so mutating a source does not compile by accident.
2. **Lints.** `clippy.toml` bans the mutating `std::fs` calls and `OpenOptions`,
   and `-D warnings` turns those into build errors.
3. **Gates.** `scripts/check-write-calls.sh` and `crates/fd-io/tests/no_write_api.rs`
   grep for the escape hatches Clippy cannot see (`libc`, `nix`, `unsafe`) and
   assert that exactly four write functions exist, all in
   `crates/fd-io/src/raw.rs`.
4. **A canary test.** `crates/fd-io/tests/readonly_canary.rs` fingerprints a fixture
   tree, runs every read operation plus a full simulated drill, and asserts that
   nothing moved.

What this does **not** promise: macOS updates a file's access time when it is
read, and Full Disk Access grants write access as well as read access, so the
operating system does not enforce this. These four layers do, and they are only
as good as the code review behind them. The one other thing FireDrill writes is
its SQLite database, inside its own Application Support folder.

## Requirements

- macOS 11 or newer. The code is macOS-only for now. A stub platform exists so
  the engine still compiles elsewhere, but nothing else is implemented.
- Rust 1.97.1 (pinned in `rust-toolchain.toml`, which also lists
  `x86_64-apple-darwin` as the only target; it was developed and tested on an
  Intel Mac, and Apple Silicon is untested, so you may need to edit `targets`).
- Node 20 or newer and [`tauri-cli`](https://tauri.app) 2.x, only for the app.
- Optional: `brew install ffmpeg smartmontools`.

## Build and run

```bash
git clone https://github.com/saifcs50-cs50/firedrill
cd firedrill

cargo build --release
./target/release/firedrill doctor
```

### CLI

```bash
firedrill doctor                # tools, database, sandbox, disk space
firedrill tools                 # probe external tools and record what is available
firedrill db                    # database location and schema version
firedrill sandbox               # sandbox usage, cap and headroom
firedrill sandbox purge         # empty the restore sandbox
firedrill volumes               # mounted volumes and which share a physical disk
firedrill destinations          # detected backup destinations, with evidence
firedrill coverage [DIR]        # what is backed up and what is not (default: home)
firedrill selftest <DIR>        # prove the read-only guarantee against a folder
```

Reading some folders (Time Machine volumes, for instance) needs Full Disk Access
for your terminal or for the app, under System Settings > Privacy & Security.

### App

```bash
cargo install tauri-cli --version "^2.0.0" --locked
npm install --prefix app
cd app/src-tauri && cargo tauri dev
```

macOS ties a Full Disk Access grant to the binary's code signature, and an
ad-hoc signature changes on every build. `scripts/make-signing-cert.sh` creates
a stable self-signed identity in your login keychain so the grant survives
rebuilds (run it yourself: it asks for your password), and `scripts/sign.sh`
signs a build with it:

```bash
cd app/src-tauri
cargo tauri build --bundles app --target x86_64-apple-darwin
../../scripts/sign.sh target/x86_64-apple-darwin/release/bundle/macos/FireDrill.app
```

## Tests

```bash
cargo test --workspace      # engine tests
./scripts/check.sh          # fmt, clippy -D warnings, TypeScript build, tests, write audit
```

`./fixtures/make-fixtures.sh` builds a realistic source tree and two mounted
sparse disk images (3 GB each, under `/Volumes`) that hold Time Machine and Carbon
Copy Cloner style backups, with some damage planted on purpose (a byte-flipped
video, a truncated PNG, a file whose bytes changed while its mtime did not).
`./fixtures/make-fixtures.sh clean` unmounts and deletes them. It needs macOS
(`hdiutil`, `ditto`) and uses `ffmpeg` if it is installed. These fixtures are for
manual runs; `cargo test` does not need them.

## Layout

```
crates/
  fd-io/          the read-only I/O layer, the only filesystem access
  fd-platform/    Platform trait, macOS implementation and a stub
  fd-tools/       ffmpeg, smartctl, qlmanage, tmutil, diskutil: absence is data
  fd-store/       SQLite, forward-only migrations, typed repositories
  fd-core/        selftest, discovery and the coverage map
  fd-cli/         the `firedrill` command-line binary
app/              Tauri v2 + plain TypeScript + Vite (its own Cargo workspace)
```

The Tauri app is deliberately outside the engine workspace: its build needs a
built frontend, and `cargo test` on the engine must never depend on the UI.

## What FireDrill is not

- **Not a backup tool.** It never makes backups. It checks what already exists.
- **Not auto-remediating.** It reports problems. Recommendations are text, not actions.
- **No cloud, no telemetry, no account.** It runs locally, and the app has no
  network entitlement (see `app/src-tauri/entitlements.plist`).
- **Not file recovery or undelete.**
- **macOS only** for now.

## Roadmap

| Phase | What | State |
|---|---|---|
| 0 | Engine, storage, read-only I/O layer, selftest | done |
| 1 | Volume and destination discovery, coverage map | engine and CLI done, not in the app |
| 2 | Restore drills: sampling, three verification levels, full-restore ETA | planned |
| 3 | Integrity monitoring: bit rot, stale backups, drift | planned |
| 4 | Recoverability score, 3-2-1 audit, drive health, dated report | planned |
| 5 | Projects, menu bar, alerting | planned |

## License

MIT, see [LICENSE](LICENSE).

## Credits

Built with [Rust](https://www.rust-lang.org), [Tauri](https://tauri.app),
[rusqlite](https://github.com/rusqlite/rusqlite) (SQLite), [sha2](https://crates.io/crates/sha2),
[walkdir](https://crates.io/crates/walkdir), [plist](https://crates.io/crates/plist),
[serde](https://serde.rs), [Vite](https://vitejs.dev) and [TypeScript](https://www.typescriptlang.org).
Time Machine, Carbon Copy Cloner, SuperDuper!, Arq, iCloud Drive, Dropbox, Google
Drive and OneDrive are trademarks of their owners; FireDrill only detects them.
