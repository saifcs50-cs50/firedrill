# FireDrill

[![test](https://github.com/saifcs50-cs50/firedrill/actions/workflows/test.yml/badge.svg)](https://github.com/saifcs50-cs50/firedrill/actions/workflows/test.yml)

FireDrill is an experimental macOS tool for checking your backups without writing to them. Today it does two things:

- `coverage` finds likely backup destinations and spot-checks which of your folders show up in them.
- `selftest` copies files from a folder into a sandbox, checks the copies byte for byte, deletes them and confirms
  the folder didn't change.

The goal is restore drills that pull files back out of a backup. Those aren't written yet, so FireDrill can't tell
you that a backup restores.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/app-dark.png">
  <img src="docs/img/app-light.png" alt="The FireDrill app after a selftest: 400 files verified, source unchanged, next to the restore sandbox and external tool status">
</picture>

The app after a selftest, shown with sample data.

## Limits

- `selftest` compares each copy with the file it was just read from, not with an older original or a backup. It
  shows that FireDrill can read, copy and hash your files without changing them.
- `selftest` takes up to 400 files and skips any over 64 MB. It marks the result partial when something was left out,
  and a file that can't be restored means it did not pass.
- `coverage` is a spot check. It looks for a few files (6 by default) from each folder of 16 MB or more, up to four
  levels deep, and only tests that they exist. It doesn't compare their contents.
- A location FireDrill can't read (for example, without Full Disk Access) is listed as not inspected. Anything backed
  up only there still reads as uncovered.
- It never makes a backup or repairs anything, and it isn't a file recovery or undelete tool.
- The coverage map is CLI only. The app runs the selftest and shows the sandbox and external tools, and it has no
  automated UI tests.
- I've only built and run it on an Intel Mac. Apple Silicon is untested.

## How a selftest works

1. Fingerprint each file in scope: size, mtime, inode, mode and SHA-256.
2. Reserve space in the sandbox, a size-capped folder in FireDrill's Application Support directory, and copy one file
   into it. It won't copy if that would take the disk below a free-space floor.
3. Hash the copy and compare it with the fingerprint.
4. Delete the copy, then move to the next file.
5. Fingerprint the folder again and report any difference, plus anything left in the sandbox.

A run on a small folder of made-up files (paths shortened):

```text
$ firedrill selftest ~/demo/sample-photos

FireDrill read-only selftest
────────────────────────────
target            ~/demo/sample-photos
sandbox           ~/Library/Application Support/com.firedrill.app/restore-sandbox

Simulated drill
───────────────
fingerprinted     9 files
restored          9
hash verified     9
hash mismatched   0
bytes moved       4.0 MB
throughput        89.3 MB/s

Read-only verification
──────────────────────
✓ 9 files byte-for-byte identical.
  size, mtime, inode, mode and SHA-256 all unchanged.
  No files added. No files removed.
✓ sandbox empty — every restored copy was deleted.
```

## Discovery and coverage

`firedrill volumes` lists mounted volumes and flags any that share a physical disk, since two volumes on one disk are
one copy. `firedrill destinations` finds likely backup destinations (Time Machine as reported by `tmutil`, Carbon
Copy Cloner, SuperDuper!, Arq, plain folder copies and cloud-sync folders), each with a confidence and the evidence
for it. `firedrill coverage [DIR]` then reports covered, partial and uncovered data, leaving out Time Machine's own
exclusions.

The external tools (`ffmpeg`, `smartctl`, `qlmanage`, `tmutil`, `diskutil`) are optional. A missing tool turns its
check off and prints how to install it, and that check is never reported as a pass.

## The read-only guarantee

FireDrill runs locally with no cloud, telemetry or account, and the app code makes no network calls. Four layers keep
it from writing to your sources and backups:

1. Files to be read are named by `SourcePath`. It doesn't implement `AsRef<Path>`, `Deref<Target = Path>` or
   `Into<PathBuf>`, and its file handle implements `Read + Seek` but not `Write`, so code that mutates a source doesn't
   compile by accident.
2. `clippy.toml` bans the mutating `std::fs` calls and `OpenOptions` across the workspace, and `-D warnings` makes
   those build errors.
3. `scripts/check-write-calls.sh` and `crates/fd-io/tests/no_write_api.rs` grep for the escape hatches Clippy can't
   see (`libc`, `nix`, `unsafe`) and assert that exactly four write functions exist, all in `crates/fd-io/src/raw.rs`.
4. A canary test, `crates/fd-io/tests/readonly_canary.rs`, fingerprints a fixture tree, runs the read operations and
   a full simulated drill, and asserts that nothing moved.

Reading a file still updates its access time. Full Disk Access grants write access along with read, so macOS itself
doesn't enforce read-only, and the four layers are only as good as the code review behind them.
[docs/SAFETY.md](docs/SAFETY.md) has the details.

## The `/private/var` bug

At one point the coverage map reported everything as uncovered, and it looked believable. The scanned folder was
symlink-resolved but the volume and home paths weren't, and on macOS `/var` resolves to `/private/var`, so every
`strip_prefix` between them quietly failed. `coverage::scan` now resolves the volume, home folder, destination roots
and exclusion paths once, before the scan starts.

## Requirements

- macOS 11 or newer. Only macOS is implemented; a stub platform lets parts of the engine compile elsewhere.
- Rust 1.97.1, pinned in `rust-toolchain.toml`.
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

`scripts/package-cli.sh` builds a tarball of the CLI for Intel Macs in `out/`.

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
cargo test --workspace      # 105 engine and CLI tests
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
  fd-io/          the read-only I/O layer and the only code that writes files (apart from SQLite)
  fd-platform/    Platform trait, macOS implementation and a stub
  fd-tools/       ffmpeg, smartctl, qlmanage, tmutil, diskutil wrappers
  fd-store/       SQLite, forward-only migrations, typed repositories
  fd-core/        selftest, discovery and the coverage map
  fd-cli/         the `firedrill` command-line binary
app/              Tauri v2 + plain TypeScript + Vite (its own Cargo workspace)
```

[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) explains how they fit together.

## Next

None of this is written yet: restore drills with three verification levels, integrity monitoring (bit rot, stale
backups, drift), a recoverability score with a dated report, and a menu bar with alerts.

## License

MIT, see [LICENSE](LICENSE).

Built with Rust, Tauri, SQLite, Vite and TypeScript. Backup and cloud product names are trademarks of their owners;
FireDrill only detects them.
