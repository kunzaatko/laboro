//! The advisory lock serialising writing `index` commands.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub(crate) enum LockError {
    #[error("another index command is running")]
    Held,
    #[error("cannot open the index lock: {0}")]
    Io(#[from] std::io::Error),
}

/// An exclusive OS lock on `<cache_dir>/index.lock`, released when dropped.
#[derive(Debug)]
pub(crate) struct IndexLock {
    _file: File,
}

impl IndexLock {
    /// Takes the lock without waiting.
    pub(crate) fn acquire(cache_dir: &Path) -> Result<Self, LockError> {
        std::fs::create_dir_all(cache_dir)?;
        let file = OpenOptions::new().create(true).truncate(false).write(true).open(cache_dir.join("index.lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(Self {
                _file: file,
            }),
            Err(TryLockError::WouldBlock) => Err(LockError::Held),
            Err(TryLockError::Error(error)) => Err(error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_holder_fails_immediately_until_the_first_is_dropped() {
        let dir = tempfile::tempdir().expect("dir");
        let first = IndexLock::acquire(dir.path()).expect("first");
        let error = IndexLock::acquire(dir.path()).expect_err("second");
        assert_eq!(error.to_string(), "another index command is running");
        drop(first);
        IndexLock::acquire(dir.path()).expect("free again");
    }
}
