//! Exclusive OS file lock that ends when its owner drops it.
use std::fs::{File, TryLockError};

/// Unlocks explicitly on drop instead of only closing the descriptor.
///
/// On Unix the lock belongs to the open file description. A child process that
/// another thread is spawning holds a copy of the descriptor between fork and
/// exec (close-on-exec only acts at exec), so after a plain close the lock can
/// outlive its owner and the next `try_lock` reports a phantom holder.
/// A crash never runs this drop; the OS then releases the lock as usual.
#[derive(Debug)]
pub struct FileLock(File);

impl FileLock {
    pub fn try_acquire(file: File) -> Result<Self, TryLockError> {
        file.try_lock()?;
        Ok(Self(file))
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

#[cfg(all(test, unix))]
#[path = "file_lock_tests.rs"]
mod tests;
