//! A log's storage kept in memory: for tests, and for trying a log out
//! with nothing on disk.

use crate::prelude::*;
use alloc::collections::BTreeMap;
use alloc::sync::Arc;

use bacnet_types::error::Error;

use super::engine::Engine;
use super::medium::{CopyKind, DamagedCopy, Medium, engine_storage};
use super::{LogPart, WriterExclusion};
use crate::snapshot::backend_failed;
use crate::sync::Mutex;

/// What a [`MemoryLogStorage`] keeps, where a file backend keeps files:
/// the two slots, the journal and the damaged journal copies. Clones share
/// the octets, so a test of a log holds one to look at what the log
/// stored, and to open a storage on it again as a restart would.
#[derive(Clone, Debug, Default)]
pub struct MemoryLogFiles(Arc<Mutex<Disk>>);

#[derive(Clone, Debug, Default)]
pub(super) struct Disk {
    /// The parts, by `LogPart::index`; `None` for one that does not exist.
    pub(super) parts: [Option<Vec<u8>>; 3],
    /// The damaged journal copies, by number.
    pub(super) damaged: BTreeMap<u32, Vec<u8>>,
    /// What copies cut short left, by number: never read as copies.
    pub(super) partials: BTreeMap<u32, Vec<u8>>,
    /// A storage holds the lock.
    locked: bool,
}

impl MemoryLogFiles {
    /// Storage holding nothing: a log that was never opened.
    pub fn new() -> Self {
        Self::default()
    }

    /// Slot `slot`'s octets; `None` when it does not exist, or for a slot
    /// other than 0 and 1.
    pub fn slot(&self, slot: usize) -> Option<Vec<u8>> {
        self.part(LogPart::slot(slot)?)
    }

    /// The journal's octets; `None` when it does not exist.
    pub fn journal(&self) -> Option<Vec<u8>> {
        self.part(LogPart::Journal)
    }

    /// Replace slot `slot` (0 or 1) with `octets`, or remove it. Test
    /// support, not a stable API.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_slot(&self, slot: usize, octets: Option<Vec<u8>>) {
        if let Some(part) = LogPart::slot(slot) {
            self.set_part(part, octets);
        }
    }

    /// Replace the journal with `octets`, or remove it. Test support, not
    /// a stable API.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_journal(&self, octets: Option<Vec<u8>>) {
        self.set_part(LogPart::Journal, octets);
    }

    /// Put a damaged journal copy under `number`, or take it away, as an
    /// operator would. Test support, not a stable API.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn set_damaged(&self, number: u32, octets: Option<Vec<u8>>) {
        let mut disk = self.0.lock();
        match octets {
            Some(octets) => disk.damaged.insert(number, octets),
            None => disk.damaged.remove(&number),
        };
    }

    /// The damaged journal copies kept, by number.
    pub fn damaged(&self) -> Vec<(u32, Vec<u8>)> {
        let disk = self.0.lock();
        disk.damaged
            .iter()
            .map(|(number, octets)| (*number, octets.clone()))
            .collect()
    }

    /// Whether a storage has these files open.
    pub fn is_locked(&self) -> bool {
        self.0.lock().locked
    }

    /// A copy of the octets as they stand, sharing nothing and unlocked:
    /// what a restart finds if everything written so far reached storage.
    pub fn detached(&self) -> Self {
        let mut disk = self.0.lock().clone();
        disk.locked = false;
        Self(Arc::new(Mutex::new(disk)))
    }

    /// Files holding `parts`, by `LogPart::index`, and `damaged`.
    #[cfg(test)]
    pub(super) fn holding(parts: [Option<Vec<u8>>; 3], damaged: BTreeMap<u32, Vec<u8>>) -> Self {
        Self::holding_all(parts, damaged, BTreeMap::new())
    }

    /// Files holding `parts`, `damaged` and what copies cut short left.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn holding_all(
        parts: [Option<Vec<u8>>; 3],
        damaged: BTreeMap<u32, Vec<u8>>,
        partials: BTreeMap<u32, Vec<u8>>,
    ) -> Self {
        Self(Arc::new(Mutex::new(Disk {
            parts,
            damaged,
            partials,
            locked: false,
        })))
    }

    /// Run `change` on what the files hold.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn change<T>(&self, change: impl FnOnce(&mut Disk) -> T) -> T {
        change(&mut self.0.lock())
    }

    /// The parts and the damaged copies, as they stand.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn contents(&self) -> Disk {
        self.0.lock().clone()
    }

    fn part(&self, part: LogPart) -> Option<Vec<u8>> {
        self.0.lock().parts.get(part.index()).cloned().flatten()
    }

    #[cfg(any(test, feature = "test-support"))]
    fn set_part(&self, part: LogPart, octets: Option<Vec<u8>>) {
        if let Some(held) = self.0.lock().parts.get_mut(part.index()) {
            *held = octets;
        }
    }
}

/// The steps of a storage, on [`MemoryLogFiles`].
#[derive(Debug)]
pub(super) struct MemoryMedium {
    files: MemoryLogFiles,
    /// This medium holds the files' lock.
    locked: bool,
}

impl MemoryMedium {
    pub(super) const fn new(files: MemoryLogFiles) -> Self {
        Self {
            files,
            locked: false,
        }
    }

    /// Where the part ends; zero when it does not exist.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn end(&self, part: LogPart) -> usize {
        let disk = self.files.0.lock();
        disk.parts
            .get(part.index())
            .and_then(Option::as_ref)
            .map_or(0, Vec::len)
    }

    /// The part's octets, as they stand.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn contents(&self, part: LogPart) -> Option<Vec<u8>> {
        self.files.part(part)
    }

    /// Run `change` on a part that exists.
    fn change(&mut self, part: LogPart, change: impl FnOnce(&mut Vec<u8>)) -> Result<(), Error> {
        let mut disk = self.files.0.lock();
        match disk.parts.get_mut(part.index()).and_then(Option::as_mut) {
            Some(octets) => {
                change(octets);
                Ok(())
            }
            None => Err(missing()),
        }
    }
}

fn missing() -> Error {
    Error::Persistence(backend_failed("part does not exist").in_format("log storage"))
}

/// Write `octets` into `held` at `offset`, zero-filling any gap before
/// it, as a file does.
pub(super) fn write_into(held: &mut Vec<u8>, offset: usize, octets: &[u8]) {
    let end = offset.saturating_add(octets.len());
    if held.len() < end {
        held.resize(end, 0);
    }
    if let Some(room) = held.get_mut(offset..end) {
        room.copy_from_slice(octets);
    }
}

impl Medium for MemoryMedium {
    /// The files' own lock refuses a second storage on them, and nothing
    /// outside this process can reach memory.
    fn take_lock(&mut self) -> Result<WriterExclusion, Error> {
        let mut disk = self.files.0.lock();
        if disk.locked {
            return Err(Error::invalid_config(
                "log storage is already open: one storage per log",
            ));
        }
        disk.locked = true;
        self.locked = true;
        Ok(WriterExclusion::Locked)
    }

    fn release_lock(&mut self) {
        if self.locked {
            self.files.0.lock().locked = false;
            self.locked = false;
        }
    }

    fn len(&mut self, part: LogPart) -> Result<Option<u64>, Error> {
        let disk = self.files.0.lock();
        let held = disk.parts.get(part.index()).and_then(Option::as_ref);
        Ok(held.map(|octets| u64::try_from(octets.len()).unwrap_or(u64::MAX)))
    }

    fn read(&mut self, part: LogPart, offset: usize, buffer: &mut [u8]) -> Result<usize, Error> {
        let disk = self.files.0.lock();
        let held = disk.parts.get(part.index()).and_then(Option::as_ref);
        let Some(from) = held.and_then(|octets| octets.get(offset..)) else {
            return Ok(0);
        };
        let mut read = 0_usize;
        for (to, octet) in buffer.iter_mut().zip(from) {
            *to = *octet;
            read = read.saturating_add(1);
        }
        Ok(read)
    }

    fn create(&mut self, part: LogPart) -> Result<(), Error> {
        let mut disk = self.files.0.lock();
        match disk.parts.get_mut(part.index()) {
            Some(held @ None) => {
                *held = Some(Vec::new());
                Ok(())
            }
            _ => Err(Error::Persistence(
                backend_failed("part exists already").in_format("log storage"),
            )),
        }
    }

    fn write_at(&mut self, part: LogPart, offset: usize, octets: &[u8]) -> Result<(), Error> {
        self.change(part, |held| write_into(held, offset, octets))
    }

    fn append(&mut self, part: LogPart, octets: &[u8]) -> Result<(), Error> {
        self.change(part, |held| held.extend_from_slice(octets))
    }

    fn set_len(&mut self, part: LogPart, len: usize) -> Result<(), Error> {
        self.change(part, |held| held.resize(len, 0))
    }

    fn sync(&mut self, part: LogPart) -> Result<(), Error> {
        self.change(part, |_| {})
    }

    fn sync_names(&mut self) -> Result<(), Error> {
        Ok(())
    }

    fn close(&mut self, _: LogPart) {}

    fn damaged(&mut self) -> Result<Vec<DamagedCopy>, Error> {
        let disk = self.files.0.lock();
        let listed = |numbers: &BTreeMap<u32, Vec<u8>>, kind| {
            numbers
                .keys()
                .map(move |number| DamagedCopy {
                    number: *number,
                    kind,
                })
                .collect::<Vec<_>>()
        };
        let mut copies = listed(&disk.damaged, CopyKind::Copy);
        copies.extend(listed(&disk.partials, CopyKind::Partial));
        Ok(copies)
    }

    fn keep_damaged(&mut self, number: u32, most: usize) -> Result<bool, Error> {
        let mut disk = self.files.0.lock();
        if disk.damaged.contains_key(&number) {
            return Ok(false);
        }
        let journal = disk.parts.get(LogPart::Journal.index());
        let copy: Vec<u8> = journal
            .and_then(Option::as_ref)
            .map(|octets| octets.iter().take(most).copied().collect())
            .unwrap_or_default();
        disk.damaged.insert(number, copy);
        Ok(true)
    }

    fn remove_damaged(&mut self, copy: DamagedCopy) -> Result<(), Error> {
        let mut disk = self.files.0.lock();
        match copy.kind {
            CopyKind::Copy => disk.damaged.remove(&copy.number),
            CopyKind::Partial => disk.partials.remove(&copy.number),
            CopyKind::Other => None,
        };
        Ok(())
    }
}

impl Drop for MemoryMedium {
    fn drop(&mut self) {
        self.release_lock();
    }
}

/// A [`LogStorage`](super::LogStorage) that keeps everything in memory, in
/// [`MemoryLogFiles`], taking the same steps in the same order as
/// `FileLogStorage` takes on files. Nothing outlives the process: it is
/// for testing a log, or a store built on the trait, with nothing on disk.
///
/// ```
/// use bacnet_objects::log_persistence::{
///     LogLimits, LogPart, LogStorage, MemoryLogFiles, MemoryLogStorage, WriterExclusion,
/// };
/// use bacnet_objects::snapshot::journal::{self, TransactionBuilder, Entry};
/// use bacnet_types::enums::ObjectType;
/// use bacnet_types::primitives::ObjectIdentifier;
///
/// let log = ObjectIdentifier::new(ObjectType::TREND_LOG, 1)?;
/// let limits = LogLimits::new(1 << 20, 1 << 20)?;
/// let files = MemoryLogFiles::new();
/// let storage = MemoryLogStorage::new(files.clone());
/// // A new log: nothing stored, and the journal is made with its header.
/// let found = storage.open(&journal::new_journal(log), limits)?;
/// assert_eq!((found.lengths.slots, found.lengths.journal), ([0, 0], 0));
/// // Its files' lock keeps a second storage out.
/// assert_eq!(found.exclusion, WriterExclusion::Locked);
///
/// let mut transaction = TransactionBuilder::new(2);
/// transaction.push(&Entry::Append { sequence_number: 1, record: &[0x0e, 0x0f] })?;
/// let transaction = transaction.finish()?;
/// storage.append(&transaction)?;
/// storage.sync()?;
///
/// // Read back in parts, into the caller's buffer.
/// let mut start = [0; journal::TRANSACTIONS_OFFSET];
/// assert_eq!(storage.read(LogPart::Journal, 0, &mut start)?, start.len());
/// assert_eq!(start, journal::new_journal(log));
/// let mut rest = [0; 64];
/// let read = storage.read(LogPart::Journal, start.len(), &mut rest)?;
/// assert_eq!(rest[..read], transaction[..]);
///
/// // A second storage on the same files is refused while this one lives.
/// let second = MemoryLogStorage::new(files.clone());
/// assert!(second.open(&journal::new_journal(log), limits).is_err());
/// drop(storage);
/// let found = second.open(&journal::new_journal(log), limits)?;
/// assert_eq!(found.lengths.journal as usize, files.journal().unwrap().len());
/// # Ok::<(), bacnet_types::error::Error>(())
/// ```
#[derive(Debug)]
pub struct MemoryLogStorage(Engine<MemoryMedium>);

impl MemoryLogStorage {
    /// A storage on `files`. Opening it takes their lock, which it
    /// holds until it is dropped.
    pub fn new(files: MemoryLogFiles) -> Self {
        Self(Engine::new(MemoryMedium::new(files)))
    }
}

engine_storage!(MemoryLogStorage);
