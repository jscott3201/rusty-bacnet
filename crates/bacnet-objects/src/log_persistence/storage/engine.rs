//! The one engine behind every backend: which steps a storage call takes,
//! in which order, and what a failed call leaves. A backend supplies the
//! steps themselves as a [`Medium`] (files, memory, or memory that fails
//! and crashes on request), so the crash tests run the order that ships.

use crate::prelude::*;
use bacnet_types::error::Error;

use super::{LogStorage, MAX_DAMAGED_COPIES, StoredLog};
use crate::snapshot::backend_failed;
use crate::snapshot::journal::{MARK_LEN, MARK_OFFSET, TRANSACTIONS_OFFSET};
use crate::sync::Mutex;

/// One of the three things a log keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    /// Image slot 0.
    Slot0,
    /// Image slot 1.
    Slot1,
    /// The journal.
    Journal,
}

impl Part {
    /// Every part, in [`index`](Self::index) order.
    pub(super) const ALL: [Self; 3] = [Self::Slot0, Self::Slot1, Self::Journal];

    /// Image slot `index`, for 0 and 1.
    pub(super) const fn slot(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Slot0),
            1 => Some(Self::Slot1),
            _ => None,
        }
    }

    /// The part's place in an array of the three.
    pub(super) const fn index(self) -> usize {
        match self {
            Self::Slot0 => 0,
            Self::Slot1 => 1,
            Self::Journal => 2,
        }
    }

    /// The part's name in a trace of steps.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Slot0 => "slot0",
            Self::Slot1 => "slot1",
            Self::Journal => "journal",
        }
    }
}

/// A damaged journal copy a medium holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DamagedCopy {
    /// Its number.
    pub(super) number: u32,
    /// Whether it is a regular file: anything else under such a name
    /// keeps its number taken, and is neither counted nor removed.
    pub(super) is_file: bool,
}

/// Something a medium may want to log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Event {
    /// The log opened with this many damaged journal copies kept.
    DamagedCopies(usize),
    /// A damaged journal copy was kept under this number.
    Kept(u32),
    /// A damaged journal copy could not be removed; it stays.
    NotRemoved(u32),
}

/// The steps a storage is made of. Each one does a single thing to one
/// part; the engine alone decides their order.
pub(super) trait Medium: Send {
    /// Take the log's exclusive lock, or say who holds it.
    fn take_lock(&mut self) -> Result<(), Error>;
    /// Let the lock go.
    fn release_lock(&mut self);
    /// The part's octets, at most `max` of them; `None` when the part does
    /// not exist.
    fn read(&mut self, part: Part, max: usize) -> Result<Option<Vec<u8>>, Error>;
    /// Create the part, empty. Fails if it exists.
    fn create(&mut self, part: Part) -> Result<(), Error>;
    /// Write `octets` at `offset` of a part that exists.
    fn write_at(&mut self, part: Part, offset: usize, octets: &[u8]) -> Result<(), Error>;
    /// Write `octets` at the end of a part that exists.
    fn append(&mut self, part: Part, octets: &[u8]) -> Result<(), Error>;
    /// Cut a part that exists to `len` octets.
    fn set_len(&mut self, part: Part, len: usize) -> Result<(), Error>;
    /// Make the part's octets and length durable.
    fn sync(&mut self, part: Part) -> Result<(), Error>;
    /// Make the names of the parts created so far durable, where the
    /// medium can.
    fn sync_names(&mut self) -> Result<(), Error>;
    /// Let go of whatever the medium holds open for the part.
    fn close(&mut self, part: Part);
    /// The damaged journal copies kept.
    fn damaged(&mut self) -> Result<Vec<DamagedCopy>, Error>;
    /// Keep `octets` as damaged copy `number`, whole and durable or not at
    /// all. `false` when something has that number already: nothing is
    /// replaced.
    fn keep_damaged(&mut self, number: u32, octets: &[u8]) -> Result<bool, Error>;
    /// Remove damaged copy `number`.
    fn remove_damaged(&mut self, number: u32) -> Result<(), Error>;
    /// `error`, saying which log it is about.
    fn located(&self, error: Error) -> Error {
        error
    }
    /// Log `event`, if the medium logs.
    fn report(&self, event: Event) {
        let _ = event;
    }
}

/// Whether the storage takes appends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gate {
    /// It does.
    Open,
    /// A call failed: no append, no sync and no empty until an image is
    /// written.
    Failed,
    /// An image was written since the failure: the journal may be emptied,
    /// which opens the gate.
    ImageWritten,
}

/// What a call needs of the storage before it takes a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Needs {
    /// A load that succeeded.
    Loaded,
    /// That, and no failure since the last checkpoint.
    Healthy,
    /// That, or an image written since the failure.
    ImageSinceFailure,
}

/// What the first load found and fixed.
#[derive(Debug)]
struct Open {
    /// The journal's header and a zero mark.
    blank: [u8; TRANSACTIONS_OFFSET],
    /// The most octets a slot or the journal may hold.
    max_len: usize,
    /// The journal's length, as far as the engine has seen it.
    journal_len: usize,
    /// The journal does not exist: it went missing beside an image, and
    /// the next empty creates it.
    journal_missing: bool,
}

#[derive(Debug)]
struct State<M> {
    medium: M,
    open: Option<Open>,
    gate: Gate,
    /// The journal holds an append no sync has covered.
    unsynced: bool,
    /// A part was created and the names are not yet synchronized.
    names_unsynced: bool,
}

/// A storage over the medium `M`.
#[derive(Debug)]
pub(super) struct Engine<M>(Mutex<State<M>>);

const NOT_LOADED: &str = "has not been loaded";
const REFUSING: &str =
    "failed earlier and takes no append until an image is written and the journal emptied";
const IMAGE_FIRST: &str = "failed earlier and empties its journal only after an image is written";
const NO_HEADER: &str =
    "holds a journal without its header and mark, which is emptied before it takes an append";
/// What an engine's own refusals are led by.
const WHAT: &str = "log storage";

fn refusal(detail: &'static str) -> Error {
    Error::Persistence(backend_failed(detail).in_format(WHAT))
}

impl<M: Medium> Engine<M> {
    /// A storage over `medium`, not yet loaded.
    pub(super) const fn new(medium: M) -> Self {
        Self(Mutex::new(State {
            medium,
            open: None,
            gate: Gate::Open,
            unsynced: false,
            names_unsynced: false,
        }))
    }

    /// Run `call` on the medium itself, past the engine: for a test of
    /// one step. std: only the file backend's tests use it.
    #[cfg(all(test, feature = "std"))]
    pub(super) fn with_medium<T>(&self, call: impl FnOnce(&mut M) -> T) -> T {
        call(&mut self.0.lock().medium)
    }

    /// Run `call` if the storage is fit for it. A call that fails closes
    /// the gate; one refused for the gate's sake leaves it as it was.
    fn call<T>(
        &self,
        needs: Needs,
        call: impl FnOnce(&mut State<M>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut state = self.0.lock();
        if let Err(refused) = state.ready(needs) {
            return Err(state.medium.located(refused));
        }
        match call(&mut state) {
            Ok(value) => Ok(value),
            Err(error) => {
                state.fail();
                Err(state.medium.located(error))
            }
        }
    }
}

impl<M: Medium> LogStorage for Engine<M> {
    fn load(
        &self,
        blank_journal: &[u8; TRANSACTIONS_OFFSET],
        max_len: usize,
    ) -> Result<StoredLog, Error> {
        let mut state = self.0.lock();
        let first = state.open.is_none();
        match state.load(blank_journal, max_len) {
            Ok(stored) => Ok(stored),
            Err(error) => {
                state.fail();
                if first {
                    // Nothing is open: the next load starts over, and
                    // another opener is not kept out meanwhile.
                    state.open = None;
                    state.medium.release_lock();
                }
                Err(state.medium.located(error))
            }
        }
    }

    fn append(&self, transactions: &[u8]) -> Result<(), Error> {
        self.call(Needs::Healthy, |state| state.append(transactions))
    }

    fn sync(&self) -> Result<(), Error> {
        self.call(Needs::Healthy, State::sync)
    }

    fn cut_journal(&self, len: usize) -> Result<(), Error> {
        self.call(Needs::Healthy, |state| state.cut_journal(len))
    }

    fn write_image(&self, spare: usize, image: &[u8]) -> Result<(), Error> {
        self.call(Needs::Loaded, |state| state.write_image(spare, image))
    }

    fn empty_journal(&self, mark: &[u8; MARK_LEN]) -> Result<(), Error> {
        self.call(Needs::ImageSinceFailure, |state| state.empty_journal(mark))
    }

    fn keep_damaged(&self) -> Result<(), Error> {
        self.call(Needs::Loaded, State::keep_damaged)
    }
}

impl<M: Medium> State<M> {
    fn ready(&self, needs: Needs) -> Result<(), Error> {
        if self.open.is_none() {
            return Err(refusal(NOT_LOADED));
        }
        match (needs, self.gate) {
            (Needs::Healthy, Gate::Failed | Gate::ImageWritten) => Err(refusal(REFUSING)),
            (Needs::ImageSinceFailure, Gate::Failed) => Err(refusal(IMAGE_FIRST)),
            _ => Ok(()),
        }
    }

    /// A call failed: what the parts hold is no longer known.
    fn fail(&mut self) {
        self.gate = Gate::Failed;
        self.unsynced = false;
        for part in Part::ALL {
            self.medium.close(part);
        }
    }

    fn load(
        &mut self,
        blank: &[u8; TRANSACTIONS_OFFSET],
        max_len: usize,
    ) -> Result<StoredLog, Error> {
        let first = self.open.is_none();
        if first {
            self.medium.take_lock()?;
        }
        // One octet past the cap shows a part is too long without reading
        // all of it.
        let read_max = max_len.saturating_add(1);
        let slots = [
            self.medium.read(Part::Slot0, read_max)?,
            self.medium.read(Part::Slot1, read_max)?,
        ];
        let journal = self.medium.read(Part::Journal, read_max)?;
        let mut journal_len = journal.as_ref().map_or(0, Vec::len);
        let mut journal_missing = journal.is_none();
        if first {
            for (part, found) in [Part::Slot0, Part::Slot1].into_iter().zip(&slots) {
                if found.is_none() {
                    self.medium.create(part)?;
                    self.names_unsynced = true;
                    self.medium.sync(part)?;
                    self.medium.close(part);
                }
            }
            // A journal that is missing or empty gets its header only
            // while no slot holds anything: beside an image it means
            // changes were lost, and it must still read so at the next
            // start if this one never gets to deal with it.
            let image = slots.iter().flatten().any(|slot| !slot.is_empty());
            if !image && journal_len == 0 {
                if journal_missing {
                    self.medium.create(Part::Journal)?;
                    self.names_unsynced = true;
                    journal_missing = false;
                }
                self.medium.write_at(Part::Journal, 0, blank)?;
                self.medium.sync(Part::Journal)?;
                self.medium.close(Part::Journal);
                journal_len = blank.len();
            }
            self.medium.sync_names()?;
            self.names_unsynced = false;
            let kept = self.medium.damaged()?;
            let kept = kept.iter().filter(|copy| copy.is_file).count();
            if kept > 0 {
                self.medium.report(Event::DamagedCopies(kept));
            }
            self.gate = Gate::Open;
            self.unsynced = false;
            self.open = Some(Open {
                blank: *blank,
                max_len,
                journal_len,
                journal_missing,
            });
        } else if let Some(open) = &mut self.open {
            open.journal_len = journal_len;
            open.journal_missing = journal_missing;
        }
        let [slot0, slot1] = slots;
        let holds = |octets: Option<Vec<u8>>| octets.filter(|octets| !octets.is_empty());
        Ok(StoredLog {
            slots: [holds(slot0), holds(slot1)],
            journal: holds(journal),
        })
    }

    fn append(&mut self, transactions: &[u8]) -> Result<(), Error> {
        let Some(open) = &mut self.open else {
            return Err(refusal(NOT_LOADED));
        };
        if transactions.is_empty() {
            return Ok(());
        }
        if open.journal_len < TRANSACTIONS_OFFSET {
            // Missing, empty or cut short as it was first made: an empty
            // gives it its header and mark first.
            return Err(refusal(NO_HEADER));
        }
        // The journal must stay something a load reads whole.
        let len = open
            .journal_len
            .checked_add(transactions.len())
            .filter(|len| *len <= open.max_len)
            .ok_or(Error::limit_reached(
                "log journal would pass the most octets a load reads",
            ))?;
        // Before the step: a write that fails part way is not covered by
        // any sync either.
        self.unsynced = true;
        self.medium.append(Part::Journal, transactions)?;
        open.journal_len = len;
        Ok(())
    }

    fn sync(&mut self) -> Result<(), Error> {
        if self.unsynced {
            self.medium.sync(Part::Journal)?;
            self.unsynced = false;
        }
        // The journal stays open from an append to the sync that covers
        // it, and no longer.
        self.medium.close(Part::Journal);
        Ok(())
    }

    fn cut_journal(&mut self, len: usize) -> Result<(), Error> {
        let Some(open) = &mut self.open else {
            return Err(refusal(NOT_LOADED));
        };
        if len < TRANSACTIONS_OFFSET || len > open.journal_len {
            return Err(Error::invalid_argument(
                "log journal is cut between its mark and its end",
            ));
        }
        if len < open.journal_len {
            self.medium.set_len(Part::Journal, len)?;
            self.medium.sync(Part::Journal)?;
            open.journal_len = len;
            self.unsynced = false;
        }
        self.medium.close(Part::Journal);
        Ok(())
    }

    fn write_image(&mut self, spare: usize, image: &[u8]) -> Result<(), Error> {
        let Some(open) = &self.open else {
            return Err(refusal(NOT_LOADED));
        };
        let Some(part) = Part::slot(spare) else {
            return Err(Error::invalid_argument("log image slot is 0 or 1"));
        };
        if image.is_empty() {
            return Err(Error::invalid_argument("log image holds no octets"));
        }
        if image.len() > open.max_len {
            return Err(Error::limit_reached(
                "log image would pass the most octets a load reads",
            ));
        }
        let written = self
            .medium
            .set_len(part, 0)
            .and_then(|()| self.medium.write_at(part, 0, image))
            .and_then(|()| self.medium.sync(part));
        if written.is_err() {
            // Best effort: a slot holding part of an image reads as
            // damage at every start; an empty one reads as no image.
            let _ = self.medium.set_len(part, 0);
            let _ = self.medium.sync(part);
        }
        self.medium.close(part);
        written?;
        if self.gate == Gate::Failed {
            self.gate = Gate::ImageWritten;
        }
        Ok(())
    }

    fn empty_journal(&mut self, mark: &[u8; MARK_LEN]) -> Result<(), Error> {
        let Some(open) = &mut self.open else {
            return Err(refusal(NOT_LOADED));
        };
        // The header goes down with the mark: the same octets as before on
        // a sound journal, and the repair of one whose header was lost.
        let mut start = open.blank;
        match start.get_mut(MARK_OFFSET..) {
            Some(room) if room.len() == mark.len() => room.copy_from_slice(mark),
            _ => return Err(refusal("journal layout does not hold its mark")),
        }
        if open.journal_missing {
            self.medium.create(Part::Journal)?;
            open.journal_missing = false;
            self.names_unsynced = true;
        }
        self.medium.write_at(Part::Journal, 0, &start)?;
        self.medium.set_len(Part::Journal, start.len())?;
        self.medium.sync(Part::Journal)?;
        if self.names_unsynced {
            self.medium.sync_names()?;
            self.names_unsynced = false;
        }
        self.medium.close(Part::Journal);
        open.journal_len = start.len();
        self.unsynced = false;
        if self.gate == Gate::ImageWritten {
            self.gate = Gate::Open;
        }
        Ok(())
    }

    fn keep_damaged(&mut self) -> Result<(), Error> {
        /// How many numbers a copy tries before it gives up: each is one
        /// no copy listed has, so only a name taken since the listing can
        /// be in the way.
        const NUMBERS_TRIED: usize = 8;
        let Some(open) = &self.open else {
            return Err(refusal(NOT_LOADED));
        };
        let Some(octets) = self.medium.read(Part::Journal, open.max_len)? else {
            return Ok(());
        };
        if octets.is_empty() {
            return Ok(());
        }
        let copies = self.medium.damaged()?;
        // Above every number in use, whatever holds it, so no copy ever
        // takes a number another had.
        let mut number = copies.iter().map(|copy| copy.number).max().unwrap_or(0);
        let mut kept = false;
        for _ in 0..NUMBERS_TRIED {
            number = number.checked_add(1).ok_or(Error::limit_reached(
                "damaged log journal copies have run out of numbers",
            ))?;
            if self.medium.keep_damaged(number, &octets)? {
                kept = true;
                break;
            }
        }
        if !kept {
            return Err(refusal("found no free number for a damaged journal copy"));
        }
        self.medium.report(Event::Kept(number));
        // The first copy ever made stays, with the most recent ones: the
        // oldest of those goes. The new copy is in place before anything
        // is removed, and a copy that will not go is left for next time.
        let mut numbers: Vec<u32> = copies
            .iter()
            .filter(|copy| copy.is_file)
            .map(|copy| copy.number)
            .collect();
        numbers.push(number);
        numbers.sort_unstable();
        let mut recent = numbers.into_iter().skip(1);
        let mut excess = recent
            .len()
            .saturating_add(1)
            .saturating_sub(MAX_DAMAGED_COPIES);
        while excess > 0 {
            let Some(oldest) = recent.next() else { break };
            if self.medium.remove_damaged(oldest).is_err() {
                self.medium.report(Event::NotRemoved(oldest));
            }
            excess = excess.saturating_sub(1);
        }
        Ok(())
    }
}

/// [`LogStorage`] for a backend that is an [`Engine`] in a public wrapper.
macro_rules! engine_storage {
    ($storage:ty) => {
        impl $crate::log_persistence::storage::LogStorage for $storage {
            fn load(
                &self,
                blank_journal: &[u8; $crate::snapshot::journal::TRANSACTIONS_OFFSET],
                max_len: usize,
            ) -> Result<$crate::log_persistence::storage::StoredLog, bacnet_types::error::Error>
            {
                self.0.load(blank_journal, max_len)
            }

            fn append(&self, transactions: &[u8]) -> Result<(), bacnet_types::error::Error> {
                self.0.append(transactions)
            }

            fn sync(&self) -> Result<(), bacnet_types::error::Error> {
                self.0.sync()
            }

            fn cut_journal(&self, len: usize) -> Result<(), bacnet_types::error::Error> {
                self.0.cut_journal(len)
            }

            fn write_image(
                &self,
                spare: usize,
                image: &[u8],
            ) -> Result<(), bacnet_types::error::Error> {
                self.0.write_image(spare, image)
            }

            fn empty_journal(
                &self,
                mark: &[u8; $crate::snapshot::journal::MARK_LEN],
            ) -> Result<(), bacnet_types::error::Error> {
                self.0.empty_journal(mark)
            }

            fn keep_damaged(&self) -> Result<(), bacnet_types::error::Error> {
                self.0.keep_damaged()
            }
        }
    };
}
pub(super) use engine_storage;
