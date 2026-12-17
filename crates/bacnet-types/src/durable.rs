//! Replacing a file whole, so that a crash or a power loss leaves the old
//! file or the new one, never part of either (#2921).
//!
//! [`publish`] writes the new contents to a temporary file beside the
//! target and synchronizes it, then puts it in place in one step: a rename,
//! or, where nothing may be replaced, a step that fails if anything has the
//! name (a hard link on Unix, a move on Windows). The new name then
//! survives a power loss too: on Unix the directory is synchronized after
//! the step, and on Windows the step itself is written through to the disk
//! before it returns. [`sync_parent`] is the Unix directory step alone, for
//! a file put in place some other way.
//!
//! The files the stack and its tools keep whole (object state, the
//! persisted BDT and multicast group, the tools' ledger, profiles and
//! secrets) all go through here, so they share one set of rules:
//!
//! - **The temporary file** is created new in the target's directory
//!   (`O_EXCL` on Unix), so it never follows a link or reuses a file that is
//!   there already. Its name is the target's behind a dot (only the first 64
//!   bytes of a longer one, so it fits wherever the target's name does), then
//!   the process ID and a count kept per process: `.state.4242.7.tmp` for
//!   `state`. Any failure before the new file is in place removes it.
//! - **A leftover temporary file**, from a crash or power loss between its
//!   creation and the rename, is cleared when its name comes up again, so a
//!   device whose program gets the same ID at every start never runs out of
//!   names. A writer holds an exclusive advisory lock on its temporary file
//!   (`flock`, or `LockFileEx` on Windows) from just after creating it
//!   until the file is in place. A taken name that holds this process's ID
//!   is probed: opened as itself (a link, FIFO, device or directory there is
//!   passed over) and its lock tried. Held, the file is a live writer's and
//!   the name is passed over. Free, and still the file at the name, it is a
//!   leftover: removed while the probe holds the lock, and the name tried
//!   once more. A probe whose lock fails for any reason but a filesystem
//!   without locks passes the name over; a writer whose lock fails so never
//!   writes an unlocked file: it removes its new file and the publish fails
//!   with that error. A creation refused as access denied (Windows answers
//!   so at a directory or a file pending deletion) counts as taken only
//!   when something holds the name; in a directory this process can't
//!   write to, the publish fails with that error. A name still taken is
//!   passed over for the next count; after a few, the publish fails with an
//!   error that says so, never [`io::ErrorKind::AlreadyExists`], which means
//!   only that a creation found its target there.
//! - **What the lock covers.** Live writers that share one ID and count on
//!   their own: programs in separate PID namespaces (two containers, each
//!   its process 1) on one volume, or two copies of this crate linked into
//!   one program. A writer probed in the moment between creating its file
//!   and locking it finds, once it holds the lock, the file locked or gone
//!   from its name, and leaves the name; a probe whose file another probe
//!   removed in the moment between opening and locking it finds the name
//!   holding another file, and leaves it. On Windows, where std offers no
//!   check of which file a name holds, both moments stay open. So does a
//!   third there, between closing the written file (one opened shared
//!   with nobody, as MCP's are, moves only once closed) and opening and
//!   locking it again for the move; a writer then checks that the file it
//!   opened again holds what it wrote, so it never moves another writer's
//!   file, though another writer may take its name and fail it. On a
//!   network share, two hosts can run writers with one
//!   ID. Linux carries these locks to an NFS server as byte-range locks, so
//!   they hold across hosts there, but an NFS mount with `local_lock=flock`
//!   (or `all`) keeps them to one host, and between hosts the ID alone then
//!   decides, as it does on a filesystem with no advisory locks at all: one
//!   writer may remove another's temporary file while it is written. Give
//!   writers on such shares directories of their own.
//! - **A filesystem that can't synchronize a directory** (some network and
//!   FUSE mounts) answers the sync with `EINVAL`, `ENOTSUP`, `EOPNOTSUPP`,
//!   `ENOSYS` or `EBADF`. That is [`Durability::Unsupported`], not an
//!   error: the file is in place, but a power loss right after may bring
//!   back the old one. Any other failure of the sync is an error.
//! - **Windows** (#3078). The file goes in place by `MoveFileExW` with
//!   `MOVEFILE_WRITE_THROUGH`, plus `MOVEFILE_REPLACE_EXISTING` for a
//!   replace; a creation leaves that flag off, so the move fails if
//!   anything has the name, and needs no hard links (FAT and exFAT have
//!   none). `MOVEFILE_COPY_ALLOWED` is never set, so the move never
//!   crosses volumes and never copies: the temporary file is beside the
//!   target, and the move renames it there or fails. Microsoft's page for
//!   the call says that with write-through it does not return until the
//!   file is moved on the disk; its page for `FlushFileBuffers`, which
//!   [`File::sync_all`] calls, says that call writes all of a file's
//!   buffered data to the device, so the contents are there first. A
//!   publish that returns is therefore durable
//!   ([`Durability::WrittenThrough`]) with no directory step, which Windows
//!   would not offer: Microsoft documents opening a directory (with backup
//!   semantics) but no flush of one, so [`sync_parent`] does nothing there
//!   ([`Durability::NotOnThisPlatform`]) and a name put in place any other
//!   way is not known to survive a power loss. The call's page speaks of
//!   files on the local computer: on a network share or redirector the
//!   guarantee is the server's, as it is on NFS. A power loss itself can't
//!   be tested: this rests on that documentation, and, as everywhere, on a
//!   disk that honours a flush. Before the move the writer opens its file
//!   again, sharing deletion so that it can still be renamed, locks it, and
//!   checks it holds the bytes written; that lock is held until the move
//!   has returned. A move refused because another handle has the target or
//!   the temporary file open (access denied, or a sharing violation: a
//!   reader, a scanner or an indexer) is tried again, with growing waits,
//!   for about a second, the file locked all the while, so no probe takes
//!   it. A target that is a directory or read-only is not waited for. If
//!   the move is still refused, the publish fails and leaves the old file.
//!   std's own rename replaces a target that others hold open with delete
//!   sharing, but nothing it does is written through, so it isn't used.
//!   What stays open: the moment between closing the written file and
//!   locking it again (see the lock above), and the moment between the
//!   move and the unlock, in which a reader of the new file at the target
//!   may find it locked (Windows' locks are mandatory). Microsoft doesn't
//!   say whether a failed call can have moved the
//!   file: one that leaves the temporary name empty, didn't fail for want
//!   of the file, and leaves the target holding the new contents, counts
//!   as in place ([`PublishError::in_place`]). A path at or past Windows'
//!   legacy length limit is made absolute and given the `\\?\` prefix,
//!   which names the same file and lifts the limit.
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
use std::fs::{self, File, OpenOptions, TryLockError};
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
    /// A hard link (Unix) or a move (Windows), which fails if anything is
    /// there.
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

    /// Give the new file the target's name only if nothing has it: by a
    /// hard link on Unix and a move that never replaces on Windows, either
    /// failing with [`io::ErrorKind::AlreadyExists`] if anything has that
    /// name. Of several processes creating one file, one wins and none
    /// replaces another's.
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
    /// writing, which also lets the publish lock it. On Windows the publish
    /// opens the written file again, to read it back and lock it, so the
    /// file must let its own user read it.
    /// [`owner_only`](Self::owner_only) has no effect then.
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

/// Whether a file put in place is known to survive a power loss, and by
/// what: what [`publish`] and [`sync_parent`] answer.
#[derive(Debug)]
pub enum Durability {
    /// The directory holding it is synchronized (Unix): the names in it
    /// survive a power loss.
    DirectorySynced,
    /// The move that put it in place was written through to the disk before
    /// it returned ([`publish`] on Windows): its name survives a power loss,
    /// and needs no directory step.
    WrittenThrough,
    /// The filesystem can't synchronize a directory (the error it gave): a
    /// file put in place there is atomic, but a power loss right after may
    /// bring back the old one.
    Unsupported(io::Error),
    /// This platform has no step here that makes a name durable: nothing was
    /// done. [`sync_parent`] answers this on Windows, which documents no
    /// flush of a directory, and both functions on a platform that is
    /// neither Unix nor Windows.
    NotOnThisPlatform,
}

/// Why [`publish`] failed, and whether the new file was in place first.
#[derive(Debug)]
pub struct PublishError {
    error: io::Error,
    in_place: bool,
}

impl PublishError {
    /// True when the new file is in place but the step that makes its name
    /// durable failed (the directory sync, or on Windows a move that failed
    /// once it had moved the file): readers find the new contents, but a
    /// power loss may bring back the old file. False for every earlier
    /// failure, which leaves the old file as it was.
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
                "the new file is in place, but it may not survive a power loss: {}",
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

/// The count the temporary names of this process take, one for every
/// publish, so no two writers here try one name.
static COUNT: AtomicU64 = AtomicU64::new(0);

/// Replace the file at `path` with `bytes`, atomically and durably.
///
/// A temporary file beside `path` (see the [module](self) for its name) is
/// created as `options` say, written, synchronized and closed, then put in
/// place by a rename ([`Options::replace`]), or by a step that never
/// replaces ([`Options::create_new`]: a hard link, or on Windows a move).
/// On Unix the directory is then synchronized ([`sync_parent`]); on
/// Windows the move was written through (see the [module](self)). On
/// success it says which, and what a directory sync came to.
///
/// Every failure before the new file is in place removes the temporary
/// file and leaves the old file as it was. A link's temporary name goes
/// once the link is made, or fails. Only the directory sync, or on Windows
/// a move that failed once it had moved the file, can fail after the new
/// file is in place ([`PublishError::in_place`]). The target's directory
/// must exist: nothing here creates it. Finding no free temporary name
/// (see the [module](self)) fails with [`io::ErrorKind::Other`], an error
/// naming the target.
pub fn publish(path: &Path, bytes: &[u8], options: Options) -> Result<Durability, PublishError> {
    let names = temporary_names(path, &COUNT).map_err(before_in_place)?;
    publish_with(path, bytes, options, names, settle)
}

/// [`publish`], with `sync` in place of the step after the new file is in
/// place: [`sync_parent`] on Unix, and on Windows, where the move was
/// written through, a step that only answers
/// [`Durability::WrittenThrough`]. Not a stable API: public so that the
/// test of a caller that fails its save on a lost directory sync (the
/// BACnet/SC port's certificate storage, #2852) can lose one, on every
/// platform.
#[doc(hidden)]
pub fn publish_synced_by(
    path: &Path,
    bytes: &[u8],
    options: Options,
    sync: impl FnOnce(&Path) -> io::Result<Durability>,
) -> Result<Durability, PublishError> {
    let names = temporary_names(path, &COUNT).map_err(before_in_place)?;
    publish_with(path, bytes, options, names, sync)
}

/// What makes the name [`publish`] put in place durable: on Windows the
/// move did, so there is nothing more to do; elsewhere the directory sync.
fn settle(path: &Path) -> io::Result<Durability> {
    #[cfg(windows)]
    {
        let _ = path;
        Ok(Durability::WrittenThrough)
    }
    #[cfg(not(windows))]
    sync_parent(path)
}

/// [`publish`], trying the temporary names `names` gives, and making the
/// name durable with `sync` once the file is in place.
fn publish_with(
    path: &Path,
    bytes: &[u8],
    options: Options,
    mut names: impl FnMut() -> Candidate,
    sync: impl FnOnce(&Path) -> io::Result<Durability>,
) -> Result<Durability, PublishError> {
    let (temporary, file) =
        create_temporary(&options, path, &mut names).map_err(before_in_place)?;
    write_and_place(file, &temporary, path, bytes, options.place)?;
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
/// stays taken, before it gives up.
const TEMPORARY_NAMES: usize = 8;

/// One temporary name for [`publish`] to try.
struct Candidate {
    path: PathBuf,
    /// The name holds this process's ID and a count it hasn't used before,
    /// so a file already there that no writer has locked is a leftover of a
    /// process that has ended: removed, and the name tried once more (see
    /// the [module](self)).
    leftover_if_taken: bool,
}

/// The first of `names`' paths that `options` can create new, beside the
/// target `path`, and the open file, locked.
fn create_temporary(
    options: &Options,
    path: &Path,
    names: &mut impl FnMut() -> Candidate,
) -> io::Result<(PathBuf, File)> {
    for _ in 0..TEMPORARY_NAMES {
        let candidate = names();
        let created = match create_locked(options, &candidate.path, path) {
            Err(taken) if taken.kind() == io::ErrorKind::AlreadyExists => {
                if candidate.leftover_if_taken && clear_leftover(&candidate.path) {
                    // Once more. A failed lock fails the publish; any other
                    // failure passes the name over: another writer took it
                    // again, or on Windows the leftover is still pending
                    // deletion behind a scanner's handle.
                    match create_locked(options, &candidate.path, path) {
                        Err(error) if lock_failed(&error) => return Err(error),
                        created => created.ok().flatten(),
                    }
                } else {
                    None
                }
            }
            // Windows refuses a creation at a name that holds a directory, or
            // a file pending deletion, with ERROR_ACCESS_DENIED rather than
            // ERROR_FILE_EXISTS. Such a name is taken too, and never probed.
            // (std's metadata falls back to a directory listing when the open
            // is refused, so a file pending deletion still shows.) A refusal
            // where nothing has the name (a directory this process can't
            // write to) keeps its own error.
            Err(denied)
                if denied.kind() == io::ErrorKind::PermissionDenied
                    && fs::symlink_metadata(&candidate.path).is_ok() =>
            {
                None
            }
            created => created?,
        };
        if let Some(file) = created {
            return Ok((candidate.path, file));
        }
    }
    Err(io::Error::other(format!(
        "no free name for a temporary file beside {}: {TEMPORARY_NAMES} names tried were taken",
        path.display()
    )))
}

/// Create the temporary file `path` new as `options` say, beside `target`,
/// and lock it, so that a probe ([`clear_leftover`]) takes it for a live
/// writer's. `None` leaves the name to a probe that got in between the
/// creation and the lock (it may remove the file and take the name). A lock
/// that fails for any other reason than a filesystem without locks fails
/// the publish with that error, never writing an unlocked file: the file
/// goes first if it is still the one at the name, so a fault that lasts (a
/// lock daemon that stays down) leaves nothing behind. On a filesystem
/// without locks the file goes unlocked.
fn create_locked(options: &Options, path: &Path, target: &Path) -> io::Result<Option<File>> {
    let file = options.create(path)?;
    let locked = file.try_lock();
    #[cfg(test)]
    let locked = if WRITER_LOCK_FAILS.take() {
        Err(TryLockError::Error(io::Error::other(
            "injected lock failure",
        )))
    } else {
        locked
    };
    let error = match locked {
        Err(TryLockError::WouldBlock) => return Ok(None),
        Err(TryLockError::Error(error)) if !lock_unsupported(&error) => error,
        Ok(()) | Err(TryLockError::Error(_)) => return Ok(still_at(&file, path).then_some(file)),
    };
    if still_at(&file, path) {
        let _ = fs::remove_file(path);
    }
    Err(io::Error::new(
        error.kind(),
        LockFailed(format!(
            "cannot lock a temporary file beside {}, so nothing was written: {error}",
            target.display()
        )),
    ))
}

/// A writer's lock that failed for another reason than a filesystem
/// without locks.
#[derive(Debug)]
struct LockFailed(String);

impl fmt::Display for LockFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LockFailed {}

/// Whether `error` is a writer's failed lock ([`LockFailed`]).
fn lock_failed(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|inner| inner.is::<LockFailed>())
}

/// Whether a lock ([`File::try_lock`]) failed only because the filesystem
/// has no advisory locks (`ENOTSUP`, `EOPNOTSUPP`, `ENOSYS`, or what std
/// calls unsupported). Any other failure, such as `ENOLCK` from a lock
/// daemon that is down, or `EBADF` from a lock NFS won't take, says nothing
/// about the file. Not a stable API: public for the stack's other lock
/// file (a durable log's, #2921), so both read a failed lock by one rule.
#[doc(hidden)]
pub fn lock_unsupported(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::Unsupported || errno_in(error, UNSUPPORTED_ERRNOS)
}

/// Whether a hard link ([`Options::create_new`]'s last step on Unix)
/// failed only because the filesystem has none: FAT and exFAT answer
/// `EPERM` on Linux, and an unsupported errno elsewhere on Unix. Never
/// elsewhere: on Windows that step is a move, which needs no links, so no
/// failure of a creation there means the filesystem lacks them. Not a
/// stable API (#2921).
#[doc(hidden)]
pub fn link_unsupported(error: &io::Error) -> bool {
    #[cfg(unix)]
    return lock_unsupported(error) || errno_in(error, &[libc::EPERM]);
    #[cfg(not(unix))]
    {
        let _ = error;
        false
    }
}

/// The errnos that say a filesystem can't do what was asked.
#[cfg(unix)]
const UNSUPPORTED_ERRNOS: &[i32] = &[libc::ENOTSUP, libc::EOPNOTSUPP, libc::ENOSYS];
#[cfg(not(unix))]
const UNSUPPORTED_ERRNOS: &[i32] = &[];

fn errno_in(error: &io::Error, errnos: &[i32]) -> bool {
    error
        .raw_os_error()
        .is_some_and(|errno| errnos.contains(&errno))
}

/// Whether `file` is still the one at `path`: a probe that took the lock
/// before this writer did removes the file before letting the lock go.
/// Unix only; std offers no file identity on Windows.
fn still_at(file: &File, path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        match (file.metadata(), fs::symlink_metadata(path)) {
            (Ok(open), Ok(named)) => (open.dev(), open.ino()) == (named.dev(), named.ino()),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (file, path);
        true
    }
}

/// Probe the taken temporary name `path` and remove the file there if no
/// writer holds its lock: true when the name is free now. The file is
/// opened as itself, never through a link, and only a regular file can be
/// a writer's: a link, FIFO, device or directory there is passed over. It
/// is removed only while the probe holds its lock and the name still holds
/// it ([`still_at`]): another probe may have removed it and a writer taken
/// the name since this one opened it. A writer that locks it after the
/// removal finds it gone from its name. A filesystem without locks can't
/// tell, so there the file goes as a leftover; any other lock failure
/// leaves it.
fn clear_leftover(path: &Path) -> bool {
    let probe = match open_probe(path) {
        Ok(probe) => probe,
        Err(error) => return error.kind() == io::ErrorKind::NotFound,
    };
    if !probe.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return false;
    }
    #[cfg(test)]
    if let Some(between) = PROBE_OPENED.take() {
        between(path);
    }
    match probe.try_lock() {
        Ok(()) => {}
        Err(TryLockError::Error(error)) if lock_unsupported(&error) => {}
        Err(_) => return false,
    }
    if !still_at(&probe, path) {
        return false;
    }
    // The probe, and its lock, go only after this, as the function returns.
    match fs::remove_file(path) {
        Ok(()) => true,
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    }
}

/// What a test runs in place of a wait between a held move's tries.
#[cfg(all(test, windows))]
type StandIn = Box<dyn FnMut(std::time::Duration)>;

#[cfg(test)]
thread_local! {
    /// A test's step between a probe's open and its lock, run once.
    static PROBE_OPENED: std::cell::Cell<Option<fn(&Path)>> = const { std::cell::Cell::new(None) };
    /// Fail a writer's next lock, as a lock daemon that is down would.
    static WRITER_LOCK_FAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Fail the next move once it has moved the file, as a move whose
    /// write-through failed might.
    #[cfg(windows)]
    static MOVED_THEN_FAILED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// A test's step just before a writer takes its temporary file back on
    /// Windows, run once.
    #[cfg(windows)]
    static BEFORE_HOLD: std::cell::Cell<Option<fn(&Path)>> = const { std::cell::Cell::new(None) };
    /// Run in place of each wait between a held move's tries, given the
    /// wait, while set.
    #[cfg(windows)]
    static ON_PAUSE: std::cell::RefCell<Option<StandIn>> = const { std::cell::RefCell::new(None) };
}

/// The file at `path` for a lock probe, opened as itself: for reading and
/// writing (NFS takes an exclusive lock only on a file open for writing),
/// never created, not through a link, without waiting on a FIFO, and never
/// as a controlling terminal.
fn open_probe(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    no_follow(options.read(true).write(true)).open(path)
}

/// Make `options` open the file at a path as itself: not through a link,
/// without waiting on a FIFO, and never as a controlling terminal. On
/// Windows a link then opens as the link, so the caller checks that what
/// it got is a regular file.
fn no_follow(options: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        // FILE_FLAG_OPEN_REPARSE_POINT: a link opens as itself.
        options.custom_flags(0x0020_0000);
    }
    options
}

/// The file at `path`, opened as `options` say and as itself, for reading
/// and writing its contents: never through a link, which opens as the link
/// (Windows) or not at all (Unix), so the caller checks that what it got
/// is a regular file. On Windows a file can be a reparse point without
/// being a link (deduplicated, compressed by the system, a cloud file's
/// placeholder), and opened as itself it would be its stub: such a file is
/// opened again the ordinary way. Between the two opens the name could be
/// given to a link, which std has no means to rule out. `options` must not
/// truncate. Not a stable API: public for the durable log's files (#2921).
#[doc(hidden)]
pub fn open_as_itself(options: &mut OpenOptions, path: &Path) -> io::Result<File> {
    let file = no_follow(options).open(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
        /// FILE_ATTRIBUTE_REPARSE_POINT.
        const REPARSE_POINT: u32 = 0x0400;
        let found = file.metadata()?;
        // std calls symbolic links and junctions links; any other
        // reparse point is a file with its data somewhere else.
        if !found.file_type().is_symlink() && found.file_attributes() & REPARSE_POINT != 0 {
            drop(file);
            return options.custom_flags(0).open(path);
        }
    }
    Ok(file)
}

/// Write and synchronize `bytes` to `file`, at `temporary`, and put it in
/// place at `path`; the temporary name goes when the place step didn't
/// take it. The file stays open, and locked, until all that is done, so no
/// probe takes it for a leftover. On Windows the creator's handle closes
/// once the file is written (a file opened shared with nobody, as MCP's
/// are, moves only once closed), and the move opens and locks it again at
/// once (`hold_again`, on Windows only).
fn write_and_place(
    file: File,
    temporary: &Path,
    path: &Path,
    bytes: &[u8],
    place: Place,
) -> Result<(), PublishError> {
    let mut file = file;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    #[cfg(windows)]
    drop(file);
    if let Err(error) = written {
        let _ = fs::remove_file(temporary);
        return Err(before_in_place(error));
    }
    #[cfg(windows)]
    return put_in_place(temporary, path, bytes, place);
    #[cfg(not(windows))]
    put_in_place(temporary, path, place)
}

/// Put the written file at `temporary` in place at `path`: a rename or a
/// hard link. The temporary name goes unless a rename took it.
#[cfg(not(windows))]
fn put_in_place(temporary: &Path, path: &Path, place: Place) -> Result<(), PublishError> {
    let placed = match place {
        Place::Replace => fs::rename(temporary, path),
        Place::CreateNew => fs::hard_link(temporary, path),
    };
    if placed.is_err() || place == Place::CreateNew {
        let _ = fs::remove_file(temporary);
    }
    placed.map_err(before_in_place)
}

/// The waits between tries of a move that another handle refused
/// ([`held_open`]): doubling, about a second in all (945 ms).
#[cfg(windows)]
const HELD_RETRY_WAITS: [std::time::Duration; 6] = [
    std::time::Duration::from_millis(15),
    std::time::Duration::from_millis(30),
    std::time::Duration::from_millis(60),
    std::time::Duration::from_millis(120),
    std::time::Duration::from_millis(240),
    std::time::Duration::from_millis(480),
];

/// Put the written file at `temporary`, holding `bytes`, in place at
/// `path` by a move that is written through, replacing a file there only
/// for [`Place::Replace`]. The file is first taken back, locked, and
/// checked to be the one written ([`hold_again`]); the lock stays across
/// every wait and the move, so no probe takes the file meanwhile. A move
/// another handle refuses is tried again after each of
/// [`HELD_RETRY_WAITS`], unless the refusal can't clear
/// ([`refusal_lasts`]); nothing falls back to a move that is not written
/// through. A failed move removes the temporary file, under the lock,
/// unless it had moved it (see [`moved_anyway`]). A file at the temporary
/// name that is not this writer's is left alone.
#[cfg(windows)]
fn put_in_place(
    temporary: &Path,
    path: &Path,
    bytes: &[u8],
    place: Place,
) -> Result<(), PublishError> {
    let replace = place == Place::Replace;
    let mut waits = HELD_RETRY_WAITS.iter();
    let held = loop {
        match hold_again(temporary, bytes) {
            Ok(held) => break held,
            Err(error) => match waits.next() {
                Some(&wait) if held_open(&error) => pause(wait),
                // Not known to be this writer's file any more: left alone.
                _ => return Err(before_in_place(error)),
            },
        }
    };
    let error = loop {
        // The lock goes as `held` drops, once the file is in place.
        let Err(error) = move_once(temporary, path, replace) else {
            return Ok(());
        };
        match waits.next() {
            Some(&wait) if held_open(&error) && !refusal_lasts(path) => pause(wait),
            _ => break error,
        }
    };
    if fs::symlink_metadata(temporary).is_ok() {
        // Still this writer's, under its lock: removed before the lock goes.
        let _ = fs::remove_file(temporary);
        drop(held);
        return Err(before_in_place(error));
    }
    // The lock goes before the target is read back: it would refuse the
    // read.
    drop(held);
    if moved_anyway(&error, temporary, path, bytes) {
        return Err(PublishError {
            error,
            in_place: true,
        });
    }
    Err(before_in_place(error))
}

/// The written file at `temporary` opened again, as itself, and locked as
/// a writer's, once its creator's handle has closed: it must still be a
/// regular file holding `bytes`. In the moment between that close and this
/// open, another writer with this process's ID (see the module) may have
/// removed it as a leftover and put its own file at the name; then that
/// writer's lock is held, or the contents differ, and this fails without
/// touching it. The handle shares reading, writing and deletion (std's
/// default), so the move can rename the file while it is open and locked.
#[cfg(windows)]
fn hold_again(temporary: &Path, bytes: &[u8]) -> io::Result<File> {
    use std::io::Read as _;
    #[cfg(test)]
    if let Some(between) = BEFORE_HOLD.take() {
        between(temporary);
    }
    let file = no_follow(OpenOptions::new().read(true)).open(temporary)?;
    let taken = || {
        io::Error::other(format!(
            "another writer took the temporary file {} before it was moved, so nothing was put \
             in place",
            temporary.display()
        ))
    };
    if !file.metadata()?.is_file() {
        return Err(taken());
    }
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::Error(error)) if lock_unsupported(&error) => {}
        Err(TryLockError::WouldBlock) => return Err(taken()),
        Err(TryLockError::Error(error)) => return Err(error),
    }
    let mut there = Vec::with_capacity(bytes.len());
    (&file)
        .take(bytes.len() as u64 + 1)
        .read_to_end(&mut there)?;
    if there != bytes {
        return Err(taken());
    }
    Ok(file)
}

/// Whether a replacing move's refusal would last however long it waited:
/// the target is a directory, or read-only. A refusal for want of access
/// (an access control list) can't be told from a held file, and waits.
#[cfg(windows)]
fn refusal_lasts(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|there| there.is_dir() || there.permissions().readonly())
}

/// One try of the written-through move. A test may fail it once it has
/// moved the file.
#[cfg(windows)]
fn move_once(temporary: &Path, path: &Path, replace: bool) -> io::Result<()> {
    let moved = crate::sys::move_written_through(temporary, path, replace);
    #[cfg(test)]
    if MOVED_THEN_FAILED.take() {
        return moved.and(Err(io::Error::other("injected failure after the move")));
    }
    moved
}

/// Whether a move failed because a file it needs is open elsewhere or
/// read-only: access denied (what a replacing move answers for a target
/// another handle has open, delete sharing or not, and for a read-only
/// one) or a sharing violation.
#[cfg(windows)]
fn held_open(error: &io::Error) -> bool {
    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION};
    let code = error.raw_os_error();
    [ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION]
        .into_iter()
        .any(|refused| code == i32::try_from(refused).ok())
}

/// Wait `wait` before the move's next try. A test may stand in for the
/// wait (`ON_PAUSE`).
#[cfg(windows)]
fn pause(wait: std::time::Duration) {
    #[cfg(test)]
    if ON_PAUSE
        .with_borrow_mut(|stand_in| stand_in.as_mut().map(|stand_in| stand_in(wait)))
        .is_some()
    {
        return;
    }
    std::thread::sleep(wait);
}

/// Whether a move that failed with `error` had moved the file at
/// `temporary` to `path` all the same: the temporary name holds nothing
/// now, the move did not fail for want of a file there, and the target
/// holds `bytes`. Microsoft doesn't say that a failed `MoveFileExW` never
/// has moved the file, so such a file counts as in place, not known to be
/// durable. The target is read back, no further than one octet past
/// `bytes`, because something other than this move may have taken the
/// file; then the target holds something else, and the move failed.
#[cfg(windows)]
fn moved_anyway(error: &io::Error, temporary: &Path, path: &Path, bytes: &[u8]) -> bool {
    use std::io::Read as _;
    error.kind() != io::ErrorKind::NotFound
        && fs::symlink_metadata(temporary).is_err_and(|gone| gone.kind() == io::ErrorKind::NotFound)
        && File::open(path).is_ok_and(|there| {
            let mut read = Vec::with_capacity(bytes.len());
            there
                .take(bytes.len() as u64 + 1)
                .read_to_end(&mut read)
                .is_ok_and(|_| read == bytes)
        })
}

/// The most of the target's name a temporary name repeats, in bytes: the
/// rest of the temporary name is at most 37 more, so it stays within the
/// usual 255-byte limit on a name wherever the target's own name does.
const NAME_KEPT: usize = 64;

/// The temporary names for `path`, one per call, each taking the next
/// value of the process-wide `count`: `.NAME.PID.COUNT.tmp` beside it.
/// Refuses a path that names no file.
fn temporary_names<'a>(
    path: &'a Path,
    count: &'a AtomicU64,
) -> io::Result<impl FnMut() -> Candidate + 'a> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the path names no file"))?;
    let name = if name.len() <= NAME_KEPT {
        name.to_owned()
    } else {
        // Only a person reads this part, so a name that isn't Unicode may
        // lose its odd bytes here.
        let name = name.to_string_lossy();
        let mut end = NAME_KEPT.min(name.len());
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        OsString::from(&name[..end])
    };
    let (process, real) = process_id();
    Ok(move || {
        let mut temporary = OsString::from(".");
        temporary.push(&name);
        temporary.push(format!(
            ".{process}.{}.tmp",
            count.fetch_add(1, Ordering::Relaxed)
        ));
        Candidate {
            path: path.with_file_name(temporary),
            leftover_if_taken: real,
        }
    })
}

/// This process's ID, for temporary names, and whether it is a real one.
/// Where std has none (it panics on wasm32-unknown-unknown, whose files all
/// fail anyway) it is 0, the count alone tells names apart, and a taken
/// name is never taken for a leftover.
fn process_id() -> (u32, bool) {
    #[cfg(any(unix, windows))]
    {
        (std::process::id(), true)
    }
    #[cfg(not(any(unix, windows)))]
    {
        (0, false)
    }
}

/// Synchronize the directory holding `path` (the working directory for a
/// bare file name), so a rename, link or new file there survives a power
/// loss. A filesystem that can't is [`Durability::Unsupported`]; any other
/// failure, opening the directory included, is an error. Microsoft
/// documents no flush of a directory on Windows, so there it does nothing
/// ([`Durability::NotOnThisPlatform`]): a name put in place there other
/// than by [`publish`], whose move is written through, is not known to
/// survive a power loss.
pub fn sync_parent(path: &Path) -> io::Result<Durability> {
    #[cfg(unix)]
    {
        let directory = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        match File::open(directory).and_then(|directory| directory.sync_all()) {
            Ok(()) => Ok(Durability::DirectorySynced),
            Err(error) if sync_unsupported(&error) => Ok(Durability::Unsupported(error)),
            Err(error) => Err(error),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(Durability::NotOnThisPlatform)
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

#[cfg(all(test, windows))]
#[path = "durable_windows_tests.rs"]
mod windows_tests;
