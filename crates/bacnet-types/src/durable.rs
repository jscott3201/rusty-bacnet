//! Replacing a file whole, so that a crash or a power loss leaves the old
//! file or the new one, never part of either (#2921).
//!
//! [`publish`] writes the new contents to a temporary file beside the
//! target and synchronizes it, puts it in place in one step (a rename, or a
//! hard link that never replaces anything), and then synchronizes the
//! directory, so the new name survives a power loss too. [`sync_parent`] is
//! that last step alone, for a file put in place some other way.
//!
//! The files the stack and its tools keep whole (object state, the
//! persisted BDT and multicast group, the tools' ledger, profiles and
//! secrets) all go through here, so they share one set of rules:
//!
//! - **The temporary file** is created new in the target's directory
//!   (`O_EXCL` on Unix), so it never follows a link or reuses a file that is
//!   there already. Its name is the target's behind a dot, then the process
//!   ID and a count kept per process: `.state.4242.7.tmp` for `state`. A
//!   name that is taken (a file left by a process that crashed, under an ID
//!   since reused) is passed over for the next count. Any failure before
//!   the new file is in place removes the temporary file.
//! - **A filesystem that can't synchronize a directory** (some network and
//!   FUSE mounts) answers the sync with `EINVAL`, `ENOTSUP`, `EOPNOTSUPP`,
//!   `ENOSYS` or `EBADF`. That is [`DirectorySync::Unsupported`], not an
//!   error: the file is in place, but a power loss right after may bring
//!   back the old one. Any other failure of the sync is an error.
//! - **Windows.** std can't open a directory to synchronize it there, so
//!   the directory step does nothing ([`DirectorySync::NotOnThisPlatform`]):
//!   NTFS journals the rename, but a power loss right after it may still
//!   bring back the old file.
//!
//! Each caller decides what a failed directory sync means for it: the new
//! file is in place by then ([`PublishError::in_place`]).
//!
//! ```
//! use bacnet_types::durable::{self, Options};
//!
//! let dir = std::env::temp_dir().join(format!("durable-doc-{}", std::process::id()));
//! std::fs::create_dir_all(&dir)?;
//! let path = dir.join("state");
//! durable::publish(&path, b"one", Options::replace())?;
//! durable::publish(&path, b"two", Options::replace())?;
//! assert_eq!(std::fs::read(&path)?, b"two");
//! // A creation never replaces a file that is there.
//! let error = durable::publish(&path, b"three", Options::create_new()).unwrap_err();
//! assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
//! assert!(!error.in_place());
//! assert_eq!(std::fs::read(&path)?, b"two");
//! std::fs::remove_dir_all(&dir)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use std::ffi::OsString;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// How [`publish`] creates its temporary file and puts it in place.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    place: Place,
    owner_only: bool,
    create: Option<fn(&Path) -> io::Result<File>>,
}

/// How the new file takes the target's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// A rename, over whatever file is there.
    Replace,
    /// A hard link, which fails if anything is there.
    CreateNew,
}

impl Options {
    /// Rename the new file over the target, replacing the file there, if
    /// any.
    pub const fn replace() -> Self {
        Self {
            place: Place::Replace,
            owner_only: false,
            create: None,
        }
    }

    /// Link the new file to the target's name, which fails with
    /// [`io::ErrorKind::AlreadyExists`] if anything has that name: of
    /// several processes creating one file, one wins and none replaces
    /// another's.
    pub const fn create_new() -> Self {
        Self {
            place: Place::CreateNew,
            ..Self::replace()
        }
    }

    /// On Unix, create the temporary file with mode 0600, so the new file
    /// is its owner's alone from its creation, never only after a change of
    /// mode. Elsewhere it changes nothing: the file takes its directory's
    /// inherited permissions, and a caller that needs more passes its own
    /// creation to [`created_by`](Self::created_by).
    pub const fn owner_only(self) -> Self {
        Self {
            owner_only: true,
            ..self
        }
    }

    /// Create the temporary file with `create` instead, given its path: for
    /// a file that needs what std's options can't give, such as an
    /// owner-only security descriptor on Windows. `create` must create the
    /// file new, failing with [`io::ErrorKind::AlreadyExists`] when anything
    /// is at the path and never following a link there, and open it for
    /// writing. [`owner_only`](Self::owner_only) has no effect then.
    pub const fn created_by(self, create: fn(&Path) -> io::Result<File>) -> Self {
        Self {
            create: Some(create),
            ..self
        }
    }

    /// The temporary file at `path`, created new as these options say.
    fn create(&self, path: &Path) -> io::Result<File> {
        if let Some(create) = self.create {
            return create(path);
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        if self.owner_only {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        // Elsewhere std sets no mode: see `owner_only`.
        #[cfg(not(unix))]
        let _ = self.owner_only;
        options.open(path)
    }
}

/// What synchronizing a directory came to.
#[derive(Debug)]
pub enum DirectorySync {
    /// The directory is synchronized: the names in it survive a power loss.
    Synced,
    /// The filesystem can't synchronize a directory (the error it gave): a
    /// file put in place there is atomic, but a power loss right after may
    /// bring back the old one.
    Unsupported(io::Error),
    /// The platform has no directory sync that std can reach (Windows):
    /// nothing was done.
    NotOnThisPlatform,
}

/// Why [`publish`] failed, and whether the new file was in place first.
#[derive(Debug)]
pub struct PublishError {
    error: io::Error,
    in_place: bool,
}

impl PublishError {
    /// True when the new file is in place and only the directory sync
    /// failed: readers find the new contents, but a power loss may bring
    /// back the old file. False for every earlier failure, which leaves
    /// the old file as it was.
    pub fn in_place(&self) -> bool {
        self.in_place
    }

    /// The failure's kind.
    pub fn kind(&self) -> io::ErrorKind {
        self.error.kind()
    }

    /// The I/O error the failing step gave.
    pub fn into_io_error(self) -> io::Error {
        self.error
    }
}

impl fmt::Display for PublishError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.in_place {
            write!(
                f,
                "the new file is in place, but its directory could not be synced, so it may \
                 not survive a power loss: {}",
                self.error
            )
        } else {
            self.error.fmt(f)
        }
    }
}

impl std::error::Error for PublishError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

/// Replace the file at `path` with `bytes`, atomically and durably.
///
/// A temporary file beside `path` (see the [module](self) for its name) is
/// created as `options` say, written, synchronized and closed, then put in
/// place by a rename ([`Options::replace`]) or a hard link
/// ([`Options::create_new`]), and the directory is synchronized
/// ([`sync_parent`]). On success it says what that sync came to.
///
/// Every failure before the new file is in place removes the temporary
/// file and leaves the old file as it was. A link's temporary name goes
/// once the link is made, or fails. Only the directory sync can fail after
/// the new file is in place ([`PublishError::in_place`]). The target's
/// directory must exist: nothing here creates it.
pub fn publish(path: &Path, bytes: &[u8], options: Options) -> Result<DirectorySync, PublishError> {
    let names = temporary_names(path).map_err(before_in_place)?;
    publish_with(path, bytes, options, names, sync_parent)
}

/// [`publish`], trying the temporary names `names` gives, and synchronizing
/// the directory with `sync`.
fn publish_with(
    path: &Path,
    bytes: &[u8],
    options: Options,
    mut names: impl FnMut() -> PathBuf,
    sync: impl FnOnce(&Path) -> io::Result<DirectorySync>,
) -> Result<DirectorySync, PublishError> {
    let (temporary, file) = create_temporary(&options, &mut names).map_err(before_in_place)?;
    let placed = write_and_place(file, &temporary, path, bytes, options.place);
    // A rename that succeeded took the temporary name with it; a link
    // leaves it to remove either way.
    if placed.is_err() || options.place == Place::CreateNew {
        let _ = fs::remove_file(&temporary);
    }
    placed.map_err(before_in_place)?;
    sync(path).map_err(|error| PublishError {
        error,
        in_place: true,
    })
}

/// A failure that left the old file as it was.
fn before_in_place(error: io::Error) -> PublishError {
    PublishError {
        error,
        in_place: false,
    }
}

/// How many temporary names [`publish`] tries, passing over each one that
/// is taken, before it gives up with the last one's
/// [`io::ErrorKind::AlreadyExists`].
const TEMPORARY_NAMES: usize = 8;

/// The first of `names`' paths that `options` can create new, and the open
/// file.
fn create_temporary(
    options: &Options,
    names: &mut impl FnMut() -> PathBuf,
) -> io::Result<(PathBuf, File)> {
    let mut tries = 1;
    loop {
        let temporary = names();
        match options.create(&temporary) {
            Ok(file) => return Ok((temporary, file)),
            Err(error)
                if error.kind() == io::ErrorKind::AlreadyExists && tries < TEMPORARY_NAMES =>
            {
                tries += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

/// Write and synchronize `bytes` to `file`, at `temporary`, close it, and
/// put it in place at `path`.
fn write_and_place(
    file: File,
    temporary: &Path,
    path: &Path,
    bytes: &[u8],
    place: Place,
) -> io::Result<()> {
    // The file closes at the end of this block, before it is put in place
    // (Windows renames and links only a closed file). A block, not drop():
    // on wasm32-unknown-unknown `File` has no Drop, and clippy refuses a
    // drop() of it there.
    {
        let mut file = file;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    match place {
        Place::Replace => fs::rename(temporary, path),
        Place::CreateNew => fs::hard_link(temporary, path),
    }
}

/// The temporary names for `path`, one per call: `.NAME.PID.COUNT.tmp`
/// beside it. Refuses a path that names no file.
fn temporary_names(path: &Path) -> io::Result<impl FnMut() -> PathBuf + '_> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the path names no file"))?;
    let process = process_id();
    Ok(move || {
        let mut temporary = OsString::from(".");
        temporary.push(name);
        temporary.push(format!(
            ".{process}.{}.tmp",
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        path.with_file_name(temporary)
    })
}

/// This process's ID, for temporary names. Where std has none (it panics
/// on wasm32-unknown-unknown, whose files all fail anyway) it is 0, and
/// the count alone tells names apart.
fn process_id() -> u32 {
    #[cfg(any(unix, windows))]
    {
        std::process::id()
    }
    #[cfg(not(any(unix, windows)))]
    {
        0
    }
}

/// Synchronize the directory holding `path` (the working directory for a
/// bare file name), so a rename, link or new file there survives a power
/// loss. A filesystem that can't is [`DirectorySync::Unsupported`]; any
/// other failure, opening the directory included, is an error. Windows has
/// no directory handle to synchronize this way, so there it does nothing
/// ([`DirectorySync::NotOnThisPlatform`]).
pub fn sync_parent(path: &Path) -> io::Result<DirectorySync> {
    #[cfg(unix)]
    {
        let directory = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        match File::open(directory).and_then(|directory| directory.sync_all()) {
            Ok(()) => Ok(DirectorySync::Synced),
            Err(error) if sync_unsupported(&error) => Ok(DirectorySync::Unsupported(error)),
            Err(error) => Err(error),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(DirectorySync::NotOnThisPlatform)
    }
}

/// Whether a directory sync failed only because the filesystem can't
/// synchronize a directory. Matched on the errno, since std's `ErrorKind`
/// leaves most of these uncategorized (macOS's `ENOTSUP`, for one).
/// `ENOTSUP` and `EOPNOTSUPP` are one value on Linux, two on macOS.
#[cfg(unix)]
fn sync_unsupported(error: &io::Error) -> bool {
    const UNSUPPORTED: [i32; 5] = [
        libc::EINVAL,
        libc::ENOTSUP,
        libc::EOPNOTSUPP,
        libc::ENOSYS,
        libc::EBADF,
    ];
    error
        .raw_os_error()
        .is_some_and(|errno| UNSUPPORTED.contains(&errno))
}

#[cfg(test)]
#[path = "durable_tests.rs"]
mod tests;
