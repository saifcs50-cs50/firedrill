//! Streaming SHA-256.
//!
//! Hashing is the primitive underneath both the integrity index and the level-1
//! drill verification, so it reads in bounded chunks, reports progress, and
//! honours cancellation — a 400 GB footage folder must never be an
//! uninterruptible operation.

use crate::cancel::{CancelToken, Progress};
use crate::error::IoError;
use crate::source::{open_read, SourcePath};
use sha2::{Digest as _, Sha256};
use std::fmt;
use std::io::Read;
use std::path::Path;

/// Chunk size for streaming reads. Large enough to keep syscall overhead low on
/// spinning disks and network mounts, small enough that cancellation is prompt.
const CHUNK_BYTES: usize = 1024 * 1024;

/// A SHA-256 digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Digest([u8; 32]);

impl Digest {
    /// The raw 32 bytes.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Lowercase hex, the form stored in the database and printed in reports.
    pub fn hex(&self) -> String {
        let mut out = String::with_capacity(64);
        for byte in self.0 {
            out.push_str(&format!("{byte:02x}"));
        }
        out
    }

    /// Parse a lowercase or uppercase hex digest. Returns `None` if malformed,
    /// so a corrupt database row degrades to "unknown" instead of panicking.
    pub fn from_hex(s: &str) -> Option<Self> {
        if s.len() != 64 {
            return None;
        }
        let mut out = [0u8; 32];
        for (i, byte) in out.iter_mut().enumerate() {
            let pair = s.get(i * 2..i * 2 + 2)?;
            *byte = u8::from_str_radix(pair, 16).ok()?;
        }
        Some(Self(out))
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.hex())
    }
}

/// Hash a source file. Read-only.
pub fn sha256(
    path: &SourcePath,
    cancel: &CancelToken,
    progress: Progress<'_>,
) -> Result<Digest, IoError> {
    let mut file = open_read(path)?;
    hash_reader(&mut file, path.as_path(), cancel, progress)
}

/// Hash arbitrary bytes. Used for report and drill-record digests.
pub fn sha256_bytes(bytes: &[u8]) -> Digest {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    Digest(hasher.finalize().into())
}

/// Hash a file by path. Crate-internal: the public entry points are [`sha256`]
/// for sources and [`crate::sandbox::Sandbox::sha256_of`] for restored copies,
/// so no caller can hash a path it did not obtain through a checked handle.
pub(crate) fn sha256_at(
    path: &Path,
    cancel: &CancelToken,
    progress: Progress<'_>,
) -> Result<Digest, IoError> {
    let mut file = std::fs::File::open(path).map_err(|e| IoError::from_os(path, e))?;
    hash_reader(&mut file, path, cancel, progress)
}

fn hash_reader<R: Read>(
    reader: &mut R,
    path: &Path,
    cancel: &CancelToken,
    progress: Progress<'_>,
) -> Result<Digest, IoError> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; CHUNK_BYTES];
    let mut total: u64 = 0;

    loop {
        cancel.check()?;
        let read = reader
            .read(&mut buffer)
            .map_err(|e| IoError::from_os(path, e))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        total = total.saturating_add(read as u64);
        progress(total);
    }

    Ok(Digest(hasher.finalize().into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_known_sha256_of_the_empty_input() {
        assert_eq!(
            sha256_bytes(b"").hex(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn matches_the_known_sha256_of_abc() {
        assert_eq!(
            sha256_bytes(b"abc").hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn hex_round_trips() {
        let digest = sha256_bytes(b"firedrill");
        let parsed = Digest::from_hex(&digest.hex()).expect("parse");
        assert_eq!(parsed, digest);
    }

    #[test]
    fn malformed_hex_is_none_rather_than_a_panic() {
        // A corrupt database row must degrade to "unknown", never take down a
        // scan.
        assert!(Digest::from_hex("").is_none());
        assert!(Digest::from_hex("zz").is_none());
        assert!(Digest::from_hex(&"z".repeat(64)).is_none());
        assert!(Digest::from_hex(&"a".repeat(63)).is_none());
        assert!(Digest::from_hex(&"a".repeat(65)).is_none());
    }

    #[test]
    fn hashing_is_chunked_and_reports_cumulative_progress() {
        // Two chunks plus a remainder, so the streaming path is exercised
        // rather than a single read.
        let data = vec![0xABu8; CHUNK_BYTES * 2 + 7];
        let mut reader = std::io::Cursor::new(data.clone());
        let seen = std::cell::RefCell::new(Vec::new());

        let digest = hash_reader(
            &mut reader,
            Path::new("<memory>"),
            &CancelToken::new(),
            &|bytes| seen.borrow_mut().push(bytes),
        )
        .expect("hash");

        assert_eq!(digest, sha256_bytes(&data));
        let seen = seen.into_inner();
        assert_eq!(seen.len(), 3, "expected three chunks, got {seen:?}");
        assert_eq!(seen.last().copied(), Some(data.len() as u64));
        assert!(
            seen.windows(2).all(|w| w[0] < w[1]),
            "progress must be cumulative"
        );
    }

    #[test]
    fn hashing_stops_when_cancelled() {
        let data = vec![0u8; CHUNK_BYTES * 4];
        let mut reader = std::io::Cursor::new(data);
        let cancel = CancelToken::new();
        cancel.cancel();

        let result = hash_reader(
            &mut reader,
            Path::new("<memory>"),
            &cancel,
            &crate::cancel::no_progress,
        );
        assert!(matches!(result, Err(IoError::Cancelled)), "got {result:?}");
    }
}
