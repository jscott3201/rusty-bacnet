//! A log's storage kept in memory: for tests, and for trying a log out
//! with nothing on disk.

use crate::prelude::*;
use alloc::collections::BTreeMap;
use alloc::sync::Arc;

use bacnet_types::error::Error;

use super::engine::{DamagedCopy, Engine, Medium, Part, engine_storage};
use crate::snapshot::backend_failed;
use crate::sync::Mutex;

/// What a [`MemoryLogStorage`] keeps, where a file backend keeps files:
/// the two slots, the journal and the damaged journal copies. Clones share
/// the octets, so a test holds one to look at what its log stored, to
/// change it, and to open a storage on it again as a restart would.
#[derive(Clone, Debug, Default)]
pub struct MemoryLogFiles(Arc<Mutex<Disk>>);

#[derive(Clone, Debug, Default)]
pub(super) struct Disk {
    /// The parts, by [`Part::index`]; `None` for one that does not exist.
    pub(super) parts: [Option<Vec<u8>>; 3],
    /// The damaged journal copies, by number.
    pub(super) damaged: BTreeMap<u32, Vec<u8>>,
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
        self.part(Part::slot(slot)?)
    }

    /// The journal's octets; `None` when it does not exist.
    pub fn journal(&self) -> Option<Vec<u8>> {
        self.part(Part::Journal)
    }

    /// Replace slot `slot` (0 or 1) with `octets`, or remove it.
    pub fn set_slot(&self, slot: usize, octets: Option<Vec<u8>>) {
        if let Some(part) = Part::slot(slot) {
            self.set_part(part, octets);
        }
    }

    /// Replace the journal with `octets`, or remove it.
    pub fn set_journal(&self, octets: Option<Vec<u8>>) {
        self.set_part(Part::Journal, octets);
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

    /// Files holding `parts`, by [`Part::index`], and `damaged`.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn holding(parts: [Option<Vec<u8>>; 3], damaged: BTreeMap<u32, Vec<u8>>) -> Self {
        Self(Arc::new(Mutex::new(Disk {
            parts,
            damaged,
            locked: false,
        })))
    }

    /// The parts and the damaged copies, as they stand.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn contents(&self) -> Disk {
        self.0.lock().clone()
    }

    fn part(&self, part: Part) -> Option<Vec<u8>> {
        self.0.lock().parts.get(part.index()).cloned().flatten()
    }

    fn set_part(&self, part: Part, octets: Option<Vec<u8>>) {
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

    /// The part's length; zero when it does not exist.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn len(&self, part: Part) -> usize {
        let disk = self.files.0.lock();
        disk.parts
            .get(part.index())
            .and_then(Option::as_ref)
            .map_or(0, Vec::len)
    }

    /// The part's octets, as they stand.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn contents(&self, part: Part) -> Option<Vec<u8>> {
        self.files.part(part)
    }

    /// Run `change` on a part that exists.
    fn change(&mut self, part: Part, change: impl FnOnce(&mut Vec<u8>)) -> Result<(), Error> {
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
    fn take_lock(&mut self) -> Result<(), Error> {
        let mut disk = self.files.0.lock();
        if disk.locked {
            return Err(Error::invalid_config(
                "log storage is already open: one storage per log",
            ));
        }
        disk.locked = true;
        self.locked = true;
        Ok(())
    }

    fn release_lock(&mut self) {
        if self.locked {
            self.files.0.lock().locked = false;
            self.locked = false;
        }
    }

    fn read(&mut self, part: Part, max: usize) -> Result<Option<Vec<u8>>, Error> {
        let disk = self.files.0.lock();
        let held = disk.parts.get(part.index()).and_then(Option::as_ref);
        Ok(held.map(|octets| octets.iter().take(max).copied().collect()))
    }

    fn create(&mut self, part: Part) -> Result<(), Error> {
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

    fn write_at(&mut self, part: Part, offset: usize, octets: &[u8]) -> Result<(), Error> {
        self.change(part, |held| write_into(held, offset, octets))
    }

    fn append(&mut self, part: Part, octets: &[u8]) -> Result<(), Error> {
        self.change(part, |held| held.extend_from_slice(octets))
    }

    fn set_len(&mut self, part: Part, len: usize) -> Result<(), Error> {
        self.change(part, |held| held.resize(len, 0))
    }

    fn sync(&mut self, part: Part) -> Result<(), Error> {
        self.change(part, |_| {})
    }

    fn sync_names(&mut self) -> Result<(), Error> {
        Ok(())
    }

    fn close(&mut self, _: Part) {}

    fn damaged(&mut self) -> Result<Vec<DamagedCopy>, Error> {
        let disk = self.files.0.lock();
        Ok(disk
            .damaged
            .keys()
            .map(|number| DamagedCopy {
                number: *number,
                is_file: true,
            })
            .collect())
    }

    fn keep_damaged(&mut self, number: u32, octets: &[u8]) -> Result<bool, Error> {
        let mut disk = self.files.0.lock();
        if disk.damaged.contains_key(&number) {
            return Ok(false);
        }
        disk.damaged.insert(number, octets.to_vec());
        Ok(true)
    }

    fn remove_damaged(&mut self, number: u32) -> Result<(), Error> {
        self.files.0.lock().damaged.remove(&number);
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
/// `FileLogStorage` takes on files. Nothing
/// outlives the process: it is for tests, and for running a log with
/// nothing on disk.
///
/// ```
/// use bacnet_objects::log_persistence::{LogStorage, MemoryLogFiles, MemoryLogStorage};
/// use bacnet_objects::snapshot::journal::{self, TransactionBuilder, Entry};
/// use bacnet_types::enums::ObjectType;
/// use bacnet_types::primitives::ObjectIdentifier;
///
/// let log = ObjectIdentifier::new(ObjectType::TREND_LOG, 1)?;
/// let files = MemoryLogFiles::new();
/// let storage = MemoryLogStorage::new(files.clone());
/// // A new log: nothing stored, and the journal is made with its header.
/// let stored = storage.load(&journal::new_journal(log), 1 << 20)?;
/// assert_eq!((stored.slots, stored.journal), ([None, None], None));
///
/// let mut transaction = TransactionBuilder::new(2);
/// transaction.push(&Entry::Append { sequence_number: 1, record: &[0x0e, 0x0f] })?;
/// storage.append(&transaction.finish()?)?;
/// storage.sync()?;
///
/// // A second storage on the same files is refused while this one lives.
/// let second = MemoryLogStorage::new(files.clone());
/// assert!(second.load(&journal::new_journal(log), 1 << 20).is_err());
/// drop(storage);
/// let stored = second.load(&journal::new_journal(log), 1 << 20)?;
/// assert_eq!(stored.journal, files.journal());
/// # Ok::<(), bacnet_types::error::Error>(())
/// ```
#[derive(Debug)]
pub struct MemoryLogStorage(Engine<MemoryMedium>);

impl MemoryLogStorage {
    /// A storage on `files`. Its first load takes their lock, which it
    /// holds until it is dropped.
    pub fn new(files: MemoryLogFiles) -> Self {
        Self(Engine::new(MemoryMedium::new(files)))
    }
}

engine_storage!(MemoryLogStorage);
