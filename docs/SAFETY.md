# The read-only guarantee

FireDrill reads data you may not be able to replace. This page says what it promises, how the promise is enforced and
what it does not promise.

## The promise

FireDrill never writes to, moves, renames or deletes anything on a source or a backup destination.

It writes to two places, both inside `~/Library/Application Support/com.firedrill.app/`:

| Location | What goes there |
|---|---|
| `firedrill.sqlite3` (and SQLite's side files) | The database |
| `restore-sandbox/` | Test copies, deleted after verification |

## How it is enforced

Four layers, because none of them is enough alone.

### 1. Types

`SourcePath` names a file on a source or a backup and comes from a `ReadOnlyRoot`. It implements none of
`AsRef<Path>`, `Deref<Target = Path>` or `Into<PathBuf>`, because with any of them `fs::remove_file(&source)` would
compile.

`ReadOnlyFile` implements `Read + Seek` and not `Write`, and never exposes the `File` it wraps. Files are opened with
`File::open`, which is read-only, so the kernel rejects a write on the descriptor anyway.

The sandbox reads from a `SourcePath` and writes to a new file of its own. Nothing writes to a `SourcePath`, and there
is no conversion between `SourcePath` and `SandboxPath`.

### 2. Lints

`clippy.toml` bans the mutating `std::fs` calls and `OpenOptions` across the workspace. `scripts/check.sh` runs Clippy
with `-D warnings`, so naming `std::fs::remove_file` fails the build.

Exactly four functions write files, all in `crates/fd-io/src/raw.rs`, a short file with no logic in it. They are the
only non-test code allowed past the ban. (SQLite writes the database through its own library.)

### 3. Audits

Clippy can't see `libc::unlink`, so:

- `crates/fd-io/tests/no_write_api.rs` checks that there are exactly four allow attributes, all in `raw.rs`; that no
  crate but `fd-io` names a mutating filesystem call or reaches `libc` or `nix`; and that `unsafe` appears only in
  `fd-io/src/space.rs`, which asks macOS about mounts and free space. It runs under `cargo test`.
- `scripts/check-write-calls.sh` is the same audit as a shell script, for reviewers who would rather not read Rust.
  `scripts/check.sh` runs it.

### 4. A canary test

The first three layers can't see a bug inside `fd-io`. `crates/fd-io/tests/readonly_canary.rs` fingerprints a
directory tree (size, mtime, inode, mode and SHA-256 of every entry), runs the read operations and a simulated drill
over it, then fingerprints again and requires an exact match.

`firedrill selftest <DIR>` runs the same kind of check on your own folder.

## Sandbox rules

- Copies only go into the sandbox, never over an original.
- Files are created with `O_CREAT | O_EXCL`, so the kernel refuses to overwrite.
- After creating a file, its resolved path is checked to be inside the sandbox, which catches a planted symlink.
- Before any byte moves, a size cap (8 GB by default) and a free-space floor (10 GB by default) are checked.
- A copy is deleted when it goes out of scope, including on cancel or panic. A killed process or a failed delete can
  leave copies behind. `firedrill doctor` and `firedrill sandbox` count them, and `firedrill sandbox purge` removes
  them.
- There is no recursive delete. Purge removes one entry at a time, checks that each is inside the sandbox, and unlinks
  symlinks without following them.

## What FireDrill does not promise

- Access times change. Reading a file makes macOS update its `atime`. FireDrill doesn't change content, size, mtime,
  permissions or folder structure.
- macOS does not enforce any of this. Full Disk Access grants read and write together, so the only protection is the
  four layers above.
- The guarantee covers builds of this repository, not a modified binary.
- Detecting an Arq or Carbon Copy Cloner destination from marker files is a guess, so every destination carries a
  confidence and the evidence behind it.

FireDrill reports problems and does not fix them. It won't repair a backup, delete a damaged file, rerun a backup or
free up space.

## Full Disk Access

Many destinations need it. macOS ties the grant to the app's code signature, so an ad-hoc signed rebuild loses it. See the
[App section of the README](../README.md#app) for the signing scripts.

Without the grant, macOS can block the whole volume of a Time Machine destination, not just the backup folder.
FireDrill lists such a volume as not inspected. It can't check anything there, so data backed up only on that volume
reads as uncovered.
