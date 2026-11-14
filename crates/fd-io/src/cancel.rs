//! Cooperative cancellation.
//!
//! Every operation in this crate that can take meaningful time or I/O accepts a
//! [`CancelToken`] and checks it at chunk boundaries, per the safety rule that
//! long operations must be cancellable.

use crate::error::IoError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// A shared cancellation flag. Cloning shares the same flag.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    /// A token that has not been cancelled.
    pub fn new() -> Self {
        Self(Arc::new(AtomicBool::new(false)))
    }

    /// Request cancellation. Idempotent, and safe from any thread.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// Whether cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// `Err(IoError::Cancelled)` once cancelled, so loops can use `?`.
    pub fn check(&self) -> Result<(), IoError> {
        if self.is_cancelled() {
            Err(IoError::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// Progress callback: invoked with the cumulative byte count for the current
/// operation. Implementations must be cheap; this is called once per chunk.
pub type Progress<'a> = &'a dyn Fn(u64);

/// A progress callback that does nothing, for callers that do not care.
pub fn no_progress(_: u64) {}
