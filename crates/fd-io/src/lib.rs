//! # fd-io — FireDrill's read-only I/O layer
//!
//! FireDrill is strictly read-only on every source and every backup
//! destination. This crate is where that guarantee lives. Every other crate in
//! the workspace reaches the filesystem through here.
//!
//! ## The four layers
//!
//! 1. **Types.** [`SourcePath`] is the only way to name a file on a source or
//!    backup, and it implements neither `AsRef<Path>` nor `Deref<Target=Path>`
//!    nor `Into<PathBuf>` — so `fs::remove_file(&src)` does not compile.
//!    [`ReadOnlyFile`] implements `Read + Seek` and not `Write`. No function
//!    anywhere takes a `SourcePath` and writes. This makes source mutation
//!    impossible *by accident*.
//!
//! 2. **Lints.** `clippy.toml` at the workspace root bans the mutating
//!    `std::fs` API and `OpenOptions` outside this crate, promoted to a hard
//!    error by `-D warnings`. Inside this crate, all four writing functions
//!    live in [`raw`] and carry an explicit allow.
//!
//! 3. **Gates.** `scripts/check-write-calls.sh` greps for the escape hatches
//!    Clippy cannot see (`libc`, `nix`, raw `unsafe`), and
//!    `tests/no_write_api.rs` asserts that no crate but this one depends on
//!    `libc`, and that the allow-attribute count is exactly four.
//!
//! 4. **A canary.** `tests/readonly_canary.rs` fingerprints a fixture tree,
//!    runs every read operation plus a full simulated drill, and asserts the
//!    tree is byte-for-byte and metadata-for-metadata unchanged. This is the
//!    layer that catches a bug *inside* this crate, where the other three are
//!    blind.
//!
//! ## What this does not claim
//!
//! Reading a file causes macOS to update its access time; that is the kernel's
//! doing and there is no `O_NOATIME` here. Full Disk Access grants read *and*
//! write, so macOS does not enforce this promise — these four layers do. See
//! the README.

#![forbid(unsafe_op_in_unsafe_fn)]
#![warn(missing_debug_implementations)]

pub mod appdir;
pub mod cancel;
pub mod error;
pub mod hash;
mod raw;
pub mod sandbox;
pub mod source;
pub mod space;

pub use cancel::{no_progress, CancelToken, Progress};
pub use error::{human, IoError, SpaceError};
pub use hash::{sha256, sha256_bytes, Digest};
pub use sandbox::{
    PurgeReport, Reservation, Sandbox, SandboxConfig, SandboxFile, SandboxPath,
    DEFAULT_FREE_SPACE_FLOOR_BYTES, DEFAULT_SANDBOX_CAP_BYTES,
};
pub use source::{
    open_read, stat, DisplayPath, Entry, Meta, ReadOnlyFile, ReadOnlyRoot, SourcePath, WalkOptions,
};
pub use space::{mounts, volume_space, MountPoint, VolumeSpace};
