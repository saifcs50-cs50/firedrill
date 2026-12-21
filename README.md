# FireDrill

[![test](https://github.com/saifcs50-cs50/firedrill/actions/workflows/test.yml/badge.svg)](https://github.com/saifcs50-cs50/firedrill/actions/workflows/test.yml)

FireDrill is an experimental macOS tool that checks whether your backups can actually be restored. It reads the
backups you already have and reports what it finds, with any recommendation as plain text. It never makes a backup
or repairs anything, and it isn't a file recovery or undelete tool.

It is meant to be strictly read-only on your sources and backups (see
[The read-only guarantee](#the-read-only-guarantee)). It runs locally with no cloud, telemetry or account, and the
app has no network entitlement (see `app/src-tauri/entitlements.plist`).

It is early work in progress. The parts below are built and tested. The restore drills, integrity monitoring,
scoring and reports in the [Roadmap](#roadmap) are not written yet.

## What works today

Restores only ever go into a sandbox: a size-capped folder in FireDrill's own Application Support directory.
Restored copies never overwrite an existing file, are hashed, then deleted. A drill won't start if it would drop the
disk below a free-space floor.

`firedrill selftest <DIR>` fingerprints a folder (size, mtime, inode, mode, SHA-256), restores up to 400 files into
the sandbox, checks them byte for byte, deletes the copies, fingerprints the folder again and reports whether anything
changed. It skips files over 64 MB and says when a proof covers only part of the folder.

Discovery lists mounted volumes and flags any that share a physical disk, since two volumes on one disk are one
copy. It also finds likely backup destinations: Time Machine (asked from `tmutil`), Carbon Copy Cloner, SuperDuper!,
Arq, plain folder copies and cloud-sync folders, each with a confidence and the evidence for it.

`firedrill coverage [DIR]` spot-checks a sample of files from each large directory against the detected
destinations and reports covered, partial and uncovered data, honouring Time Machine's own exclusions. A location it
can't inspect (for example, without Full Disk Access) is reported as such and never counted as uncovered.

A small Tauri app has a "prove it" button for the selftest and shows the sandbox state and the external tool check.
The coverage map is CLI-only for now.

The external tools (`ffmpeg`, `smartctl`, `qlmanage`, `tmutil`, `diskutil`) are optional. A missing tool turns its
check off and prints how to install it, and that check is never reported as a pass.

## The read-only guarantee

All reads of a source or backup go through `fd-io`, and four layers keep them read-only:

1. `SourcePath` is the only way to name a file on a source or backup. It doesn't implement `AsRef<Path>`,
   `Deref<Target = Path>` or `Into<PathBuf>`, and its file handle implements `Read + Seek` but not `Write`, so code
   that mutates a source doesn't compile by accident.
2. `clippy.toml` bans the mutating `std::fs` calls and `OpenOptions`, and `-D warnings` makes those build errors.
3. `scripts/check-write-calls.sh` and `crates/fd-io/tests/no_write_api.rs` grep for the escape hatches Clippy can't
   see (`libc`, `nix`, `unsafe`) and assert that exactly four write functions exist, all in `crates/fd-io/src/raw.rs`.
4. A canary test, `crates/fd-io/tests/readonly_canary.rs`, fingerprints a fixture tree, runs every read operation
   and a full simulated drill, and asserts that nothing moved.

Reading a file still updates its access time. Full Disk Access grants write access along with read, so macOS itself
doesn't enforce read-only, and the four layers are only as good as the code review behind them. The only other thing
FireDrill writes is its SQLite database (`fd-store`, with forward-only migrations), in its own Application Support
folder.

## The `/private/var` bug

At one point the coverage map reported everything as uncovered, and it looked believable. The scanned folder was
symlink-resolved but the volume and home paths weren't, and on macOS `/var` resolves to `/private/var`, so every
`strip_prefix` between them quietly failed. `coverage::scan` now resolves the volume, home folder, destination roots
and exclusion paths once, before the scan starts.

## Requirements

- macOS 11 or newer. Only macOS is implemented for now; a stub platform lets the engine compile elsewhere.
- Rust 1.97.1, pinned in `rust-toolchain.toml` with `x86_64-apple-darwin` as the only target. I've only tested on an
  Intel Mac, so on Apple Silicon you may need to edit `targets`.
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

Some folders, such as Time Machine volumes, need Full Disk Access for your terminal or the app (System Settings >
Privacy & Security).

### App

```bash
cargo install tauri-cli --version "^2.0.0" --locked
npm install --prefix app
cd app/src-tauri && cargo tauri dev
```

macOS ties a Full Disk Access grant to the binary's code signature, and an ad-hoc signature changes on every build.
`scripts/make-signing-cert.sh` creates a stable self-signed identity in your login keychain so the grant survives
rebuilds. It asks for your password, so run it yourself. `scripts/sign.sh` signs a build with it:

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

`./fixtures/make-fixtures.sh` builds a realistic source tree and two mounted 3 GB sparse disk images under
`/Volumes` with Time Machine and Carbon Copy Cloner style backups, damaged on purpose: a byte-flipped video, a
truncated PNG and a file whose bytes changed while its mtime didn't.
`./fixtures/make-fixtures.sh clean` unmounts and deletes them. The script needs macOS (`hdiutil`, `ditto`) and uses
`ffmpeg` if it's installed. The fixtures are for manual runs; `cargo test` doesn't need them.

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

The Tauri app is kept out of the engine workspace because its build needs a built frontend, and `cargo test` on the
engine should never depend on the UI.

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
Time Machine, Carbon Copy Cloner, SuperDuper!, Arq, iCloud Drive, Dropbox, Google Drive and OneDrive are trademarks
of their owners; FireDrill only detects them.
