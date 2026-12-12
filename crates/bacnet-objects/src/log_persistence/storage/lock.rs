//! The file backend's lock: one opener per log, in this process and
//! across processes.
//!
//! Two things hold a log. The operating system's exclusive lock on the
//! lock file (`flock` on Unix, `LockFileEx` on Windows) keeps other
//! processes out, and goes when its holder ends, however it ends. A
//! registry of the lock files this process holds keeps a second storage in
//! the same process out. The registry is needed where the system's lock
//! is per process: Linux carries `flock` to an NFS server as a POSIX
//! byte-range lock, which a second handle in one process is simply
//! granted, and which closing either handle then lets go for both.

use alloc::collections::BTreeSet;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;

use bacnet_types::durable;
use bacnet_types::error::{Error, Refusal};

use super::file::{failed, open_regular};
use crate::sync::Mutex;

/// What a file storage does on a file system that has no file locks
/// (some network and FUSE mounts), where nothing can stop a second
/// process opening the log and writing into its journal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockPolicy {
    /// Refuse to open the log there, with [`Error::InvalidConfig`].
    Require,
    /// Open it, with a warning: a second storage in this process is still
    /// refused, another process is not.
    WarnIfUnsupported,
}

/// Which file a lock file is, whatever path led to it: its device and
/// inode on Unix, and its canonical path elsewhere, since std gives no
/// file identity there.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct LockKey(
    #[cfg(unix)] (u64, u64),
    #[cfg(not(unix))] std::path::PathBuf,
);

/// The lock files this process holds.
static HELD: Mutex<BTreeSet<LockKey>> = Mutex::new(BTreeSet::new());

fn key(file: &File, path: &Path) -> io::Result<LockKey> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let _ = path;
        let metadata = file.metadata()?;
        Ok(LockKey((metadata.dev(), metadata.ino())))
    }
    #[cfg(not(unix))]
    {
        let _ = file;
        std::fs::canonicalize(path).map(LockKey)
    }
}

/// How the operating system's lock is taken. Only tests choose anything
/// but [`Real`](Self::Real).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum OsLock {
    /// By [`File::try_lock`].
    #[default]
    Real,
    /// Granted without asking: what a file system with per-process locks
    /// gives a second handle.
    #[cfg(test)]
    Granted,
    /// Reported as something this file system does not have.
    #[cfg(test)]
    Unsupported,
}

/// A log's lock, held until it is dropped.
#[derive(Debug)]
pub(super) struct HeldLock {
    file: Option<File>,
    key: LockKey,
}

impl Drop for HeldLock {
    fn drop(&mut self) {
        // The system's lock first, so nobody who then finds the registry
        // free meets a lock still held.
        self.file = None;
        HELD.lock().remove(&self.key);
    }
}

const ALREADY_OPEN: &str =
    "log storage is already open, in this process or another: its lock file is held";
const NO_LOCKS: &str = "log storage requires a file lock, and this file system has none";

/// Take the lock on the lock file at `path`, creating the file if it is
/// missing.
pub(super) fn take(path: &Path, policy: LockPolicy, os: OsLock) -> Result<HeldLock, Error> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    let file = open_regular(&mut options, path)
        .map_err(|error| failed("opening the lock file", path, error))?;
    let key = key(&file, path).map_err(|error| failed("identifying", path, error))?;
    if !HELD.lock().insert(key.clone()) {
        return Err(Error::InvalidConfig(Refusal::text(ALREADY_OPEN)));
    }
    // From here the registry entry goes with this value, whatever happens.
    let held = HeldLock {
        file: Some(file),
        key,
    };
    let locked = match (os, &held.file) {
        (OsLock::Real, Some(file)) => file.try_lock(),
        (OsLock::Real, None) => Ok(()),
        #[cfg(test)]
        (OsLock::Granted, _) => Ok(()),
        #[cfg(test)]
        (OsLock::Unsupported, _) => Err(TryLockError::Error(io::Error::from(
            io::ErrorKind::Unsupported,
        ))),
    };
    match locked {
        Ok(()) => Ok(held),
        Err(TryLockError::WouldBlock) => Err(Error::InvalidConfig(Refusal::text(ALREADY_OPEN))),
        Err(TryLockError::Error(error)) if durable::lock_unsupported(&error) => match policy {
            LockPolicy::Require => Err(Error::InvalidConfig(Refusal::text(NO_LOCKS))),
            LockPolicy::WarnIfUnsupported => {
                log_warn!(
                    lock = %path.display(),
                    %error,
                    "This filesystem has no file locks: nothing stops a second process opening the log"
                );
                Ok(held)
            }
        },
        Err(TryLockError::Error(error)) => Err(failed("locking", path, error)),
    }
}
