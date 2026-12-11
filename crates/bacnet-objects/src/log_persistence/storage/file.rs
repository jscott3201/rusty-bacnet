//! The file backend: a log's two slots, its journal and its lock file
//! beside one base path.

use crate::prelude::*;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

use bacnet_types::durable;
use bacnet_types::error::{Error, Refusal};

use super::engine::{DamagedCopy, Engine, Event, Medium, Part, engine_storage};
use crate::durable::{log_directory_sync, sync_parent_dir};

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
/// **One opener.** The first [`load`](super::LogStorage::load) takes an
/// exclusive lock on the lock file (`flock` on Unix, `LockFileEx` on
/// Windows) and holds it until the storage is dropped. A second opener,
/// in this process or another, is refused with
/// [`Error::InvalidConfig`]. The lock is the operating system's, not the
/// file: one left behind by a process that was killed keeps nobody out.
/// A filesystem without such locks gets a warning and no protection.
///
/// **Names.** All four files exist once the first load returns, each
/// synchronized and their directory too (where the platform can: Windows
/// has no directory sync). From then on the storage writes inside them:
/// an image goes whole into its slot, and the journal is emptied where it
/// is (its first octets rewritten, then truncated and synchronized),
/// never by putting a new file under its name. So nothing a log has
/// synchronized depends on a directory entry written later.
///
/// **Damaged copies.** [`keep_damaged`](super::LogStorage::keep_damaged)
/// publishes the journal as `<path>.journal.damaged.<n>`, `n` counting
/// from 1 and never reused, and keeps the first copy and the seven most
/// recent. An error is logged at every open while any exist.
///
/// **Descriptors.** One while the log is open (the lock file), and a
/// second from an append until the sync that covers it.
///
/// Every error names the base path and the step that failed.
#[derive(Debug)]
pub struct FileLogStorage(Engine<FileMedium>, FileLogPaths);

impl FileLogStorage {
    /// Storage beside `base_path`: `base_path.slot0`, `base_path.slot1`,
    /// `base_path.journal` and `base_path.lock`. Nothing is opened until
    /// the first load. An empty path is refused with
    /// [`Error::InvalidConfig`].
    pub fn new(base_path: impl AsRef<Path>) -> Result<Self, Error> {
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
        let medium = FileMedium {
            base: base_path.as_ref().display().to_string(),
            slot0: (slot0, None),
            slot1: (slot1, None),
            journal: (paths.journal.clone(), None),
            lock_path: paths.lock.clone(),
            lock: None,
            damaged_prefix,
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
    pub(super) fn keep_copy_as(&self, number: u32, octets: &[u8]) -> Result<bool, Error> {
        self.0
            .with_medium(|medium| medium.keep_damaged(number, octets))
    }
}

/// The steps of a storage, on files. Each is one call into the file
/// system; their order is the engine's.
#[derive(Debug)]
pub(super) struct FileMedium {
    /// The base path, as errors and log lines name the log.
    base: String,
    /// Each part's path, and its file while a call or an unsynchronized
    /// append has it open for writing.
    slot0: (PathBuf, Option<File>),
    slot1: (PathBuf, Option<File>),
    journal: (PathBuf, Option<File>),
    lock_path: PathBuf,
    /// The lock file, locked, while the log is open.
    lock: Option<File>,
    /// What a damaged copy's file name starts with, before its number.
    damaged_prefix: OsString,
}

/// The I/O failure `error` of `step` on `path`.
fn failed(step: &'static str, path: &Path, error: io::Error) -> Error {
    Error::Transport(io::Error::new(
        error.kind(),
        format!("{step} {}: {error}", path.display()),
    ))
}

/// The number a damaged copy's name ends in: decimal digits as this
/// module writes them (no sign, no leading zero), from 1 up.
fn copy_number(digits: &[u8]) -> Option<u32> {
    if digits.first().is_none_or(|first| *first == b'0') || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    core::str::from_utf8(digits).ok()?.parse().ok()
}

impl FileMedium {
    fn part(&mut self, part: Part) -> &mut (PathBuf, Option<File>) {
        match part {
            Part::Slot0 => &mut self.slot0,
            Part::Slot1 => &mut self.slot1,
            Part::Journal => &mut self.journal,
        }
    }

    /// The part's file, open for writing: the one held, or opened now.
    /// Never created here: a name is made only by [`Medium::create`].
    fn writing(&mut self, part: Part) -> Result<(&Path, &mut File), Error> {
        let (path, held) = self.part(part);
        let file = match held {
            Some(file) => file,
            None => {
                let file = OpenOptions::new()
                    .write(true)
                    .open(&*path)
                    .map_err(|error| failed("opening", path, error))?;
                held.insert(file)
            }
        };
        Ok((path, file))
    }

    /// The path of damaged copy `number`, in the journal's directory.
    fn damaged_path(&self, number: u32) -> PathBuf {
        let mut name = self.damaged_prefix.clone();
        name.push(number.to_string());
        self.journal.0.with_file_name(name)
    }
}

impl Medium for FileMedium {
    fn take_lock(&mut self) -> Result<(), Error> {
        let path = &self.lock_path;
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            && !parent.exists()
        {
            fs::create_dir_all(parent)
                .map_err(|error| failed("creating the directory", parent, error))?;
            // The new directory's own entry has to be durable too.
            sync_parent_dir(parent);
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map_err(|error| failed("opening the lock file", path, error))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(Error::InvalidConfig(Refusal::text(
                    "log storage is already open, in this process or another: its lock file is held",
                )));
            }
            Err(TryLockError::Error(error)) if durable::lock_unsupported(&error) => {
                log_warn!(
                    lock = %path.display(),
                    %error,
                    "This filesystem has no file locks: nothing stops a second process opening the log"
                );
            }
            Err(TryLockError::Error(error)) => return Err(failed("locking", path, error)),
        }
        self.lock = Some(file);
        Ok(())
    }

    fn release_lock(&mut self) {
        // Closing the file lets the lock go.
        self.lock = None;
    }

    fn read(&mut self, part: Part, max: usize) -> Result<Option<Vec<u8>>, Error> {
        let (path, _) = self.part(part);
        let file = match File::open(&*path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(failed("opening", path, error)),
        };
        let mut octets = Vec::new();
        file.take(u64::try_from(max).unwrap_or(u64::MAX))
            .read_to_end(&mut octets)
            .map_err(|error| failed("reading", path, error))?;
        Ok(Some(octets))
    }

    fn create(&mut self, part: Part) -> Result<(), Error> {
        let (path, held) = self.part(part);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&*path)
            .map_err(|error| failed("creating", path, error))?;
        *held = Some(file);
        Ok(())
    }

    fn write_at(&mut self, part: Part, offset: usize, octets: &[u8]) -> Result<(), Error> {
        let (path, file) = self.writing(part)?;
        let offset = u64::try_from(offset).unwrap_or(u64::MAX);
        file.seek(SeekFrom::Start(offset))
            .and_then(|_| file.write_all(octets))
            .map_err(|error| failed("writing", path, error))
    }

    fn append(&mut self, part: Part, octets: &[u8]) -> Result<(), Error> {
        let (path, file) = self.writing(part)?;
        file.seek(SeekFrom::End(0))
            .and_then(|_| file.write_all(octets))
            .map_err(|error| failed("appending to", path, error))
    }

    fn set_len(&mut self, part: Part, len: usize) -> Result<(), Error> {
        let (path, file) = self.writing(part)?;
        file.set_len(u64::try_from(len).unwrap_or(u64::MAX))
            .map_err(|error| failed("truncating", path, error))
    }

    fn sync(&mut self, part: Part) -> Result<(), Error> {
        let (path, file) = self.writing(part)?;
        file.sync_all()
            .map_err(|error| failed("synchronizing", path, error))
    }

    fn sync_names(&mut self) -> Result<(), Error> {
        let path = &self.journal.0;
        match durable::sync_parent(path) {
            // A filesystem that can't, and Windows, where nothing can:
            // logged as the other backends log it, and not a failure.
            Ok(synced) => {
                log_directory_sync(path, Ok(synced));
                Ok(())
            }
            Err(error) => Err(failed("synchronizing the directory of", path, error)),
        }
    }

    fn close(&mut self, part: Part) {
        self.part(part).1 = None;
    }

    fn damaged(&mut self) -> Result<Vec<DamagedCopy>, Error> {
        let directory = self
            .journal
            .0
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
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
            let Some(number) = name
                .as_encoded_bytes()
                .strip_prefix(prefix)
                .and_then(copy_number)
            else {
                continue;
            };
            // The entry's own type: a link under such a name is not a
            // copy, and is neither counted nor removed.
            let is_file = entry.file_type().is_ok_and(|kind| kind.is_file());
            copies.push(DamagedCopy { number, is_file });
        }
        Ok(copies)
    }

    fn keep_damaged(&mut self, number: u32, octets: &[u8]) -> Result<bool, Error> {
        let path = self.damaged_path(number);
        match durable::publish(&path, octets, durable::Options::create_new()) {
            Ok(synced) => log_directory_sync(&path, Ok(synced)),
            // The copy is in place; only its directory entry may not
            // survive a power loss.
            Err(error) if error.in_place() => log_directory_sync(&path, Err(error.into_io_error())),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => return Ok(false),
            Err(error) => return Err(failed("keeping a copy as", &path, error.into_io_error())),
        }
        Ok(true)
    }

    fn remove_damaged(&mut self, number: u32) -> Result<(), Error> {
        let path = self.damaged_path(number);
        fs::remove_file(&path).map_err(|error| failed("removing", &path, error))
    }

    fn located(&self, error: Error) -> Error {
        // An I/O failure names its file already; a refusal of the
        // engine's own names the log here.
        error.with_context(&self.base)
    }

    fn report(&self, event: Event) {
        match event {
            Event::DamagedCopies(copies) => tracing::error!(
                log = %self.base,
                copies,
                "Copies of a damaged log journal are kept beside this log (.journal.damaged.<n>): records were lost; look into them, then remove them"
            ),
            Event::Kept(number) => log_warn!(
                copy = %self.damaged_path(number).display(),
                "Kept a copy of a damaged log journal"
            ),
            Event::NotRemoved(number) => log_warn!(
                copy = %self.damaged_path(number).display(),
                "Could not remove an old copy of a damaged log journal; it stays"
            ),
        }
    }
}
