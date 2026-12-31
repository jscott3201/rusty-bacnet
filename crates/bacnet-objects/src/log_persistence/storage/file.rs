//! The file backend: a log's two slots, its journal and its lock file
//! beside one base path.

use crate::prelude::*;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

use bacnet_types::durable::{self, Durability};
use bacnet_types::error::Error;
use bacnet_types::host;

use super::engine::Engine;
use super::lock::{self, HeldLock, OsLock};
use super::medium::{CopyKind, DamagedCopy, Event, Medium, engine_storage};
use super::{LockPolicy, LogPart, WriterExclusion};
use crate::durable::log_directory_sync;

/// The files of one [`FileLogStorage`], for backup and diagnostics. Back
/// the slots and the journal up together, with the log closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileLogPaths {
    /// The two image slots, `<path>.slot0` and `<path>.slot1`.
    pub slots: [PathBuf; 2],
    /// The journal, `<path>.journal`. A copy of one found damaged is kept
    /// beside it as `<path>.journal.damaged.<n>`.
    pub journal: PathBuf,
    /// The lock file, `<path>.lock`: empty, and locked while the log is
    /// open.
    pub lock: PathBuf,
}

/// File storage for one log: `<path>.slot0` and `<path>.slot1` for its
/// image, `<path>.journal` for the changes since, and `<path>.lock`.
///
/// **One opener.** [`open`](super::LogStorage::open) takes an exclusive
/// lock on the lock file (`flock` on Unix, `LockFileEx` on Windows) and
/// holds it until the storage is dropped. A second opener, in this
/// process or another, is refused with [`Error::InvalidConfig`], and the
/// open reports [`WriterExclusion::Locked`]. The lock is the operating
/// system's, not the file: one left behind by a process that was killed
/// keeps nobody out. On a file system without such locks the
/// [`LockPolicy`] decides: the open is refused, or goes on with no
/// protection against another process and reports
/// [`WriterExclusion::None`], which the log opening it warns of.
///
/// **Names.** All four files exist once the open returns, each
/// synchronized and their directory too, along with every directory the
/// open had to make. From then on the storage writes inside them: an image
/// goes into its slot, and the journal is emptied where it is (its first
/// octets rewritten, then truncated and synchronized), never by putting a
/// new file under its name. So nothing a log has synchronized depends on a
/// directory entry written later. Windows documents no flush of a
/// directory, so there the names the open makes are not known to survive
/// a power loss soon after it: each file's own flush may carry its name,
/// but Microsoft doesn't say so. A damaged copy is published by a move
/// written through ([`bacnet_types::durable`]), so its name is.
///
/// **Its own files only.** Every file is opened as itself, never through
/// a link: a symbolic link, a directory or a device under one of the
/// log's names is refused, and what a link names is neither read nor
/// written. The directories on the way to the files are the
/// application's to keep.
///
/// **Damaged copies.** [`keep_damaged`](super::LogStorage::keep_damaged)
/// publishes the journal as `<path>.journal.damaged.<n>`, `n` counting
/// from 1 and never reused while its copy is kept, and keeps the first
/// copy and the seven most recent. An error is logged at every open while
/// any exist.
///
/// **Descriptors.** One while the log is open (the lock file); a second
/// from an append until the sync that covers it; one more while an image
/// is written, and while parts are read.
///
/// Every error names the base path and the step that failed.
#[derive(Debug)]
pub struct FileLogStorage(Engine<FileMedium>, FileLogPaths);

impl FileLogStorage {
    /// Storage beside `base_path`: `base_path.slot0`, `base_path.slot1`,
    /// `base_path.journal` and `base_path.lock`, locked as `lock` says.
    /// Nothing is opened until [`open`](super::LogStorage::open). An empty
    /// path is refused with [`Error::InvalidConfig`].
    pub fn new(base_path: impl AsRef<Path>, lock: LockPolicy) -> Result<Self, Error> {
        let base = base_path.as_ref().as_os_str();
        if base.is_empty() {
            return Err(Error::invalid_config(
                "log storage base path must not be empty",
            ));
        }
        let beside = |suffix: &str| {
            let mut path = base.to_os_string();
            path.push(suffix);
            PathBuf::from(path)
        };
        let paths = FileLogPaths {
            slots: [beside(".slot0"), beside(".slot1")],
            journal: beside(".journal"),
            lock: beside(".lock"),
        };
        // The journal's own name, then a number: a copy's name is built
        // from these alone, so it lies in the journal's directory.
        let Some(journal_name) = paths.journal.file_name() else {
            return Err(Error::invalid_config("log storage base path names no file"));
        };
        let mut damaged_prefix = journal_name.to_os_string();
        damaged_prefix.push(".damaged.");
        let [slot0, slot1] = paths.slots.clone();
        let hooks = Hooks::default();
        #[cfg(test)]
        let hooks = Hooks {
            os_lock: OS_LOCK.with(core::cell::Cell::get),
            ..hooks
        };
        let medium = FileMedium {
            base: base_path.as_ref().display().to_string(),
            slot0: (slot0, None),
            slot1: (slot1, None),
            journal: (paths.journal.clone(), None),
            reader: None,
            lock_path: paths.lock.clone(),
            lock_policy: lock,
            lock: None,
            damaged_prefix,
            hooks,
        };
        Ok(Self(Engine::new(medium), paths))
    }

    /// The files this storage keeps.
    pub fn paths(&self) -> &FileLogPaths {
        &self.1
    }
}

engine_storage!(FileLogStorage);

#[cfg(test)]
impl FileLogStorage {
    /// The one step that keeps a damaged copy under `number`, past the
    /// engine's choice of number.
    pub(super) fn keep_copy_as(&self, number: u32, most: usize) -> Result<bool, Error> {
        self.0
            .with_medium(|medium| medium.keep_damaged(number, most))
    }

    /// Change what the tests stand in for.
    pub(super) fn hooks(&self, change: impl FnOnce(&mut Hooks)) {
        self.0.with_medium(|medium| change(&mut medium.hooks));
    }
}

#[cfg(test)]
std::thread_local! {
    /// The operating-system lock storages made on this thread take, for a
    /// test of a log that makes its own storage.
    static OS_LOCK: core::cell::Cell<OsLock> = const { core::cell::Cell::new(OsLock::Real) };
}

/// Run `make` with every storage it makes on this thread finding a file
/// system that has no locks.
#[cfg(test)]
pub(crate) fn without_os_locks<T>(make: impl FnOnce() -> T) -> T {
    OS_LOCK.with(|lock| lock.set(OsLock::Unsupported));
    let made = make();
    OS_LOCK.with(|lock| lock.set(OsLock::Real));
    made
}

/// What a test stands in for the file system. Nothing else sets these.
#[derive(Debug, Default)]
pub(super) struct Hooks {
    /// How the operating system's lock is taken.
    pub(super) os_lock: OsLock,
    /// The directory sync, in place of [`durable::sync_parent`].
    pub(super) sync_directory: Option<fn(&Path) -> io::Result<Durability>>,
    /// Hard links are reported as unsupported.
    pub(super) no_links: bool,
    /// A copy made without a hard link stops after its octets are written.
    pub(super) stop_copy: bool,
}

/// The steps of a storage, on files. Each is one call into the file
/// system; their order is the engine's.
#[derive(Debug)]
pub(super) struct FileMedium {
    /// The base path, as errors and log lines name the log.
    base: String,
    /// Each part's path, and its file while an image, or an append no
    /// sync has covered, has it open for writing.
    slot0: (PathBuf, Option<File>),
    slot1: (PathBuf, Option<File>),
    journal: (PathBuf, Option<File>),
    /// The part being read, and its file.
    reader: Option<(LogPart, File)>,
    lock_path: PathBuf,
    lock_policy: LockPolicy,
    /// The lock, while the log is open.
    lock: Option<HeldLock>,
    /// What a damaged copy's file name starts with, before its number.
    damaged_prefix: OsString,
    hooks: Hooks,
}

/// The I/O failure `error` of `step` on `path`.
pub(super) fn failed(step: &'static str, path: &Path, error: io::Error) -> Error {
    Error::Transport(io::Error::new(
        error.kind(),
        format!("{step} {}: {error}", path.display()),
    ))
}

/// What is said of a name that holds something other than a file.
fn not_a_file() -> io::Error {
    io::Error::new(
        ErrorKind::InvalidInput,
        "not a regular file (a link, a directory or a device): \
         a log reads and writes only files of its own, never through a link",
    )
}

/// The file at `path`, opened as `options` say and as itself: never
/// through a link, and only if it is a regular file.
pub(super) fn open_regular(options: &mut OpenOptions, path: &Path) -> io::Result<File> {
    let file = match host::open_as_itself(options, path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Err(error),
        // Refused as a link (or a FIFO nobody reads, a directory): say so
        // rather than what the platform calls it.
        Err(error) => {
            let other = fs::symlink_metadata(path).is_ok_and(|found| !found.is_file());
            return Err(if other { not_a_file() } else { error });
        }
    };
    // Windows opens a link as the link: what was opened decides.
    if !file.metadata()?.is_file() {
        return Err(not_a_file());
    }
    Ok(file)
}

/// The number a damaged copy's name ends in: decimal digits as this
/// module writes them (no sign, no leading zero), from 1 up.
fn copy_number(digits: &[u8]) -> Option<u32> {
    if digits.first().is_none_or(|first| *first == b'0') || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    core::str::from_utf8(digits).ok()?.parse().ok()
}

/// What the name of a copy still being written ends in.
const PARTIAL: &str = ".partial";

/// The directory holding `path`.
fn directory_of(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

impl FileMedium {
    fn part(&mut self, part: LogPart) -> &mut (PathBuf, Option<File>) {
        match part {
            LogPart::Slot0 => &mut self.slot0,
            LogPart::Slot1 => &mut self.slot1,
            LogPart::Journal => &mut self.journal,
        }
    }

    /// The part's file, open for writing: the one held, or opened now.
    /// Never created here: a name is made only by [`Medium::create`].
    fn writing(&mut self, part: LogPart) -> Result<(&Path, &mut File), Error> {
        let (path, held) = self.part(part);
        let file = match held {
            Some(file) => file,
            None => {
                let file = open_regular(OpenOptions::new().write(true), path)
                    .map_err(|error| failed("opening", path, error))?;
                held.insert(file)
            }
        };
        Ok((path, file))
    }

    /// The path of damaged copy `number`, in the journal's directory.
    fn damaged_path(&self, copy: DamagedCopy) -> PathBuf {
        let mut name = self.damaged_prefix.clone();
        name.push(copy.number.to_string());
        if copy.kind == CopyKind::Partial {
            name.push(PARTIAL);
        }
        self.journal.0.with_file_name(name)
    }

    /// Synchronize the directory holding `path`. One that cannot be (the
    /// file system, or on Windows, which has no such step) is logged as the
    /// other backends log it; a real error is the caller's.
    fn sync_directory(&self, path: &Path) -> Result<(), Error> {
        let sync = self.hooks.sync_directory.unwrap_or(durable::sync_parent);
        match sync(path) {
            Ok(synced) => {
                log_directory_sync(path, Ok(synced));
                Ok(())
            }
            Err(error) => Err(failed("synchronizing the directory of", path, error)),
        }
    }

    /// Make `directory` and every directory missing above it, each one's
    /// own entry synchronized before the next is made.
    fn create_directories(&self, directory: &Path) -> Result<(), Error> {
        let mut missing = Vec::new();
        let mut level = Some(directory);
        while let Some(found) = level.filter(|level| !level.as_os_str().is_empty()) {
            if found.exists() {
                break;
            }
            missing.push(found);
            level = found.parent();
        }
        for made in missing.into_iter().rev() {
            match fs::create_dir(made) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(failed("creating the directory", made, error)),
            }
            self.sync_directory(made)?;
        }
        Ok(())
    }

    /// Keep `octets` as the copy at `path` where a hard link cannot put
    /// it there: written under a name that marks it unfinished, then
    /// given its own. `false` when something holds either name.
    fn keep_without_links(&self, number: u32, octets: &[u8]) -> Result<bool, Error> {
        let copy = |kind| DamagedCopy { number, kind };
        let path = self.damaged_path(copy(CopyKind::Copy));
        let partial = self.damaged_path(copy(CopyKind::Partial));
        if fs::symlink_metadata(&path).is_ok() {
            return Ok(false);
        }
        // The handle closes with this block, before the rename below.
        let written = {
            let mut file =
                match open_regular(OpenOptions::new().write(true).create_new(true), &partial) {
                    Ok(file) => file,
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => return Ok(false),
                    Err(error) => return Err(failed("creating", &partial, error)),
                };
            file.write_all(octets).and_then(|()| file.sync_all())
        };
        if self.hooks.stop_copy {
            return Err(failed("writing", &partial, io::Error::other("stopped")));
        }
        // Under the lock nothing of this log's takes the name meanwhile.
        if let Err(error) = written.and_then(|()| fs::rename(&partial, &path)) {
            let _ = fs::remove_file(&partial);
            return Err(failed("keeping a copy as", &path, error));
        }
        // The copy is in place; only its name may not survive a power
        // loss, which is logged.
        if let Err(error) = durable::sync_parent(&path) {
            log_directory_sync(&path, Err(error));
        }
        Ok(true)
    }
}

impl Medium for FileMedium {
    fn take_lock(&mut self) -> Result<WriterExclusion, Error> {
        self.create_directories(directory_of(&self.lock_path))?;
        let (held, exclusion) = lock::take(&self.lock_path, self.lock_policy, self.hooks.os_lock)?;
        self.lock = Some(held);
        Ok(exclusion)
    }

    fn release_lock(&mut self) {
        // Closing the file lets the lock go.
        self.lock = None;
    }

    fn len(&mut self, part: LogPart) -> Result<Option<u64>, Error> {
        let (path, _) = self.part(part);
        match fs::symlink_metadata(&*path) {
            Ok(found) if found.is_file() => Ok(Some(found.len())),
            Ok(_) => Err(failed("measuring", path, not_a_file())),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(failed("measuring", path, error)),
        }
    }

    fn read(&mut self, part: LogPart, offset: usize, buffer: &mut [u8]) -> Result<usize, Error> {
        if self.reader.as_ref().is_none_or(|(held, _)| *held != part) {
            self.reader = None;
            let path = &self.part(part).0;
            let file = match open_regular(OpenOptions::new().read(true), path) {
                Ok(file) => file,
                Err(error) if error.kind() == ErrorKind::NotFound => return Ok(0),
                Err(error) => return Err(failed("opening", path, error)),
            };
            self.reader = Some((part, file));
        }
        let Some((_, file)) = &mut self.reader else {
            return Ok(0);
        };
        let offset = u64::try_from(offset).unwrap_or(u64::MAX);
        let mut read = 0_usize;
        let mut filled = file.seek(SeekFrom::Start(offset)).map(|_| ());
        while filled.is_ok() {
            let Some(room) = buffer.get_mut(read..).filter(|room| !room.is_empty()) else {
                break;
            };
            match file.read(room) {
                Ok(0) => break,
                Ok(count) => read = read.saturating_add(count),
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => filled = Err(error),
            }
        }
        match filled {
            Ok(()) => Ok(read),
            Err(error) => {
                self.reader = None;
                Err(failed("reading", &self.part(part).0, error))
            }
        }
    }

    fn done_reading(&mut self) {
        self.reader = None;
    }

    fn create(&mut self, part: LogPart) -> Result<(), Error> {
        let (path, held) = self.part(part);
        let file = open_regular(OpenOptions::new().write(true).create_new(true), path)
            .map_err(|error| failed("creating", path, error))?;
        *held = Some(file);
        Ok(())
    }

    fn write_at(&mut self, part: LogPart, offset: usize, octets: &[u8]) -> Result<(), Error> {
        let (path, file) = self.writing(part)?;
        let offset = u64::try_from(offset).unwrap_or(u64::MAX);
        file.seek(SeekFrom::Start(offset))
            .and_then(|_| file.write_all(octets))
            .map_err(|error| failed("writing", path, error))
    }

    fn append(&mut self, part: LogPart, octets: &[u8]) -> Result<(), Error> {
        let (path, file) = self.writing(part)?;
        file.seek(SeekFrom::End(0))
            .and_then(|_| file.write_all(octets))
            .map_err(|error| failed("appending to", path, error))
    }

    fn set_len(&mut self, part: LogPart, len: usize) -> Result<(), Error> {
        let (path, file) = self.writing(part)?;
        file.set_len(u64::try_from(len).unwrap_or(u64::MAX))
            .map_err(|error| failed("truncating", path, error))
    }

    fn sync(&mut self, part: LogPart) -> Result<(), Error> {
        let (path, file) = self.writing(part)?;
        file.sync_all()
            .map_err(|error| failed("synchronizing", path, error))
    }

    fn sync_names(&mut self) -> Result<(), Error> {
        self.sync_directory(&self.journal.0)
    }

    fn close(&mut self, part: LogPart) {
        self.part(part).1 = None;
    }

    fn damaged(&mut self) -> Result<Vec<DamagedCopy>, Error> {
        let directory = directory_of(&self.journal.0);
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(failed("listing", directory, error)),
        };
        let prefix = self.damaged_prefix.as_encoded_bytes();
        let mut copies = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| failed("listing", directory, error))?;
            let name = entry.file_name();
            let Some(ending) = name.as_encoded_bytes().strip_prefix(prefix) else {
                continue;
            };
            let (digits, partial) = match ending.strip_suffix(PARTIAL.as_bytes()) {
                Some(digits) => (digits, true),
                None => (ending, false),
            };
            let Some(number) = copy_number(digits) else {
                continue;
            };
            // The entry's own type, not what a link there names: only a
            // regular file is a copy, or what is left of one.
            let kind = match (entry.file_type().is_ok_and(|kind| kind.is_file()), partial) {
                (true, false) => CopyKind::Copy,
                (true, true) => CopyKind::Partial,
                (false, _) => CopyKind::Other,
            };
            copies.push(DamagedCopy { number, kind });
        }
        Ok(copies)
    }

    fn keep_damaged(&mut self, number: u32, most: usize) -> Result<bool, Error> {
        let journal = &self.journal.0;
        let mut octets = Vec::new();
        // No more than the caller's bound, and no more than there is.
        open_regular(OpenOptions::new().read(true), journal)
            .and_then(|file| {
                file.take(u64::try_from(most).unwrap_or(u64::MAX))
                    .read_to_end(&mut octets)
            })
            .map_err(|error| failed("reading", journal, error))?;
        let path = self.damaged_path(DamagedCopy {
            number,
            kind: CopyKind::Copy,
        });
        if self.hooks.no_links {
            return self.keep_without_links(number, &octets);
        }
        match durable::publish(&path, &octets, durable::Options::create_new()) {
            Ok(synced) => log_directory_sync(&path, Ok(synced)),
            // The copy is in place; only its directory entry may not
            // survive a power loss.
            Err(error) if error.in_place() => log_directory_sync(&path, Err(error.into_io_error())),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => return Ok(false),
            Err(error) => {
                let error = error.into_io_error();
                // On Unix, FAT, exFAT and their like have no hard links;
                // a creation on Windows needs none, so never comes here.
                if host::link_unsupported(&error) {
                    return self.keep_without_links(number, &octets);
                }
                return Err(failed("keeping a copy as", &path, error));
            }
        }
        Ok(true)
    }

    fn remove_damaged(&mut self, copy: DamagedCopy) -> Result<(), Error> {
        let path = self.damaged_path(copy);
        fs::remove_file(&path).map_err(|error| failed("removing", &path, error))
    }

    fn located(&self, error: Error) -> Error {
        // An I/O failure names its file already; a refusal of the
        // engine's own names the log here.
        error.with_context(&self.base)
    }

    fn report(&self, event: Event) {
        let copy = |number| {
            self.damaged_path(DamagedCopy {
                number,
                kind: CopyKind::Copy,
            })
        };
        match event {
            Event::DamagedCopies(copies) => tracing::error!(
                log = %self.base,
                copies,
                "Copies of a damaged log journal are kept beside this log (.journal.damaged.<n>): records were lost; look into them, then remove them"
            ),
            Event::Kept(number) => log_warn!(
                copy = %copy(number).display(),
                "Kept a copy of a damaged log journal"
            ),
            Event::NotRemoved(number) => log_warn!(
                copy = %copy(number).display(),
                "Could not remove an old copy of a damaged log journal; it stays"
            ),
            Event::NumbersSpent => tracing::error!(
                copy = %copy(u32::MAX).display(),
                "A damaged log journal copy holds the highest number there is: no further copy can be kept until it is moved away"
            ),
        }
    }
}
