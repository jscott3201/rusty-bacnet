//! The one engine behind every backend: which steps a storage call takes,
//! in which order, and what a refused and a failed call leave. A backend
//! supplies the steps themselves as a [`Medium`] (files, memory, or memory
//! that fails and crashes on request), so the crash tests run the order
//! that ships.

use crate::prelude::*;
use bacnet_types::error::Error;

use super::medium::{CopyKind, Event, Medium};
use super::{LogLengths, LogLimits, LogOpened, LogPart, LogStorage, MAX_DAMAGED_COPIES};
use crate::snapshot::backend_failed;
use crate::snapshot::journal::{MARK_LEN, MARK_OFFSET, TRANSACTIONS_OFFSET};
use crate::sync::Mutex;

/// Whether the storage takes appends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gate {
    /// It does.
    Open,
    /// A call failed: no append, no sync, no cut and no empty until an
    /// image is finished.
    Failed,
    /// An image was begun and finished since the failure: the journal may
    /// be emptied, which opens the gate.
    ImageWritten,
}

/// What a call needs of the storage before it takes a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Needs {
    /// An open that succeeded.
    Opened,
    /// That, and no failure since the last checkpoint.
    Healthy,
    /// That, or an image finished since the failure.
    ImageSinceFailure,
}

/// Why a call stopped.
enum Stop {
    /// It asked for something the storage will not do. Nothing was
    /// touched, and the storage is as it was.
    Refused(Error),
    /// A step failed: what the parts hold is no longer known.
    Failed(Error),
}

/// A step's own error is a failure.
impl From<Error> for Stop {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

/// What the open found and fixed.
#[derive(Debug)]
struct Open {
    /// The journal's header and a zero mark.
    blank: [u8; TRANSACTIONS_OFFSET],
    /// The most octets a slot and the journal may hold.
    limits: LogLimits,
    /// The journal's length, as far as the engine has seen it.
    journal_len: usize,
    /// The journal does not exist: it went missing beside an image, and
    /// the next empty creates it.
    journal_missing: bool,
}

/// An image being written.
#[derive(Clone, Copy, Debug)]
struct ImageWrite {
    /// Its slot.
    part: LogPart,
    /// The octets written so far.
    len: usize,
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
    image: Option<ImageWrite>,
    /// The slot of the last image this storage finished: the newest one,
    /// which the next image is not written over.
    finished: Option<LogPart>,
    /// The log let go of the storage: its lock is given up, and every
    /// call is refused from then on.
    closed: bool,
}

/// A storage over the medium `M`.
#[derive(Debug)]
pub(super) struct Engine<M>(Mutex<State<M>>);

const NOT_OPENED: &str = "has not been opened";
const OPENED: &str = "is open already: a storage is opened once";
const CLOSED: &str = "was closed by its log: open the log's files through a new storage";
const REFUSING: &str =
    "failed earlier and takes no append until an image is written and the journal emptied";
const IMAGE_FIRST: &str = "failed earlier and empties its journal only after an image is written";
const NO_HEADER: &str =
    "holds a journal without its header and mark, which is emptied before it takes an append";
const IMAGE_BEGUN: &str = "has an image in progress, which is finished or abandoned first";
const NO_IMAGE: &str = "has no image in progress";
const NEWEST_IMAGE: &str = "finished its last image in that slot, and the next goes in the other";
const EMPTY_FIRST: &str = "has an image written since it failed, and its journal is emptied next";
/// What an engine's own refusals are led by.
const WHAT: &str = "log storage";

fn refusal(detail: &'static str) -> Error {
    Error::Persistence(backend_failed(detail).in_format(WHAT))
}

fn refused(detail: &'static str) -> Stop {
    Stop::Refused(refusal(detail))
}

impl<M: Medium> Engine<M> {
    /// A storage over `medium`, not yet opened.
    pub(super) const fn new(medium: M) -> Self {
        Self(Mutex::new(State {
            medium,
            open: None,
            gate: Gate::Open,
            unsynced: false,
            names_unsynced: false,
            image: None,
            finished: None,
            closed: false,
        }))
    }

    /// Run `call` on the medium itself, past the engine: for a test of
    /// one step. std: only the file backend's tests use it.
    #[cfg(all(test, feature = "std"))]
    pub(super) fn with_medium<T>(&self, call: impl FnOnce(&mut M) -> T) -> T {
        call(&mut self.0.lock().medium)
    }

    /// Run a call that changes a slot or the journal, if the storage is
    /// fit for it. One that fails closes the gate; one that is refused,
    /// for the gate's sake or its own arguments', leaves everything as it
    /// was.
    fn change<T>(
        &self,
        needs: Needs,
        call: impl FnOnce(&mut State<M>) -> Result<T, Stop>,
    ) -> Result<T, Error> {
        let mut state = self.0.lock();
        if let Err(refused) = state.ready(needs) {
            return Err(state.medium.located(refused));
        }
        state.medium.done_reading();
        match call(&mut state) {
            Ok(value) => Ok(value),
            Err(Stop::Refused(error)) => Err(state.medium.located(error)),
            Err(Stop::Failed(error)) => {
                state.fail();
                Err(state.medium.located(error))
            }
        }
    }

    /// Run a call that changes neither a slot nor the journal: its error
    /// is reported and the gate stays as it is.
    fn look<T>(&self, call: impl FnOnce(&mut State<M>) -> Result<T, Error>) -> Result<T, Error> {
        let mut state = self.0.lock();
        if let Err(refused) = state.ready(Needs::Opened) {
            return Err(state.medium.located(refused));
        }
        call(&mut state).map_err(|error| state.medium.located(error))
    }
}

impl<M: Medium> LogStorage for Engine<M> {
    fn open(
        &self,
        blank_journal: &[u8; TRANSACTIONS_OFFSET],
        limits: LogLimits,
    ) -> Result<LogOpened, Error> {
        let mut state = self.0.lock();
        if state.closed {
            return Err(state.medium.located(refusal(CLOSED)));
        }
        if state.open.is_some() {
            return Err(state.medium.located(refusal(OPENED)));
        }
        match state.open(blank_journal, limits) {
            Ok(found) => Ok(found),
            Err(error) => {
                // Nothing is open: the next try starts over, and another
                // opener is not kept out meanwhile.
                state.fail();
                state.medium.release_lock();
                Err(state.medium.located(error))
            }
        }
    }

    fn read(&self, part: LogPart, offset: usize, buffer: &mut [u8]) -> Result<usize, Error> {
        self.look(|state| state.read(part, offset, buffer))
    }

    fn append(&self, transactions: &[u8]) -> Result<(), Error> {
        self.change(Needs::Healthy, |state| state.append(transactions))
    }

    fn sync(&self) -> Result<(), Error> {
        self.change(Needs::Healthy, State::sync)
    }

    fn cut_journal(&self, len: usize) -> Result<(), Error> {
        self.change(Needs::Healthy, |state| state.cut_journal(len))
    }

    fn begin_image(&self, spare: usize) -> Result<(), Error> {
        self.change(Needs::Opened, |state| state.begin_image(spare))
    }

    fn write_image(&self, chunk: &[u8]) -> Result<(), Error> {
        self.change(Needs::Opened, |state| state.write_image(chunk))
    }

    fn finish_image(&self) -> Result<(), Error> {
        self.change(Needs::Opened, State::finish_image)
    }

    fn abandon_image(&self) -> Result<(), Error> {
        self.change(Needs::Opened, State::abandon_image)
    }

    fn empty_journal(&self, mark: &[u8; MARK_LEN]) -> Result<(), Error> {
        self.change(Needs::ImageSinceFailure, |state| state.empty_journal(mark))
    }

    fn keep_damaged(&self, most: usize) -> Result<(), Error> {
        self.look(|state| state.keep_damaged(most))
    }

    fn close(&self) {
        let mut state = self.0.lock();
        if core::mem::replace(&mut state.closed, true) {
            return;
        }
        // An image in progress is given up as a failure gives one up: its
        // slot, the spare one, is emptied, best effort. Part of an image
        // is no image to any start, but it reads as a damaged slot and
        // costs a warning; an empty slot reads as none.
        if let Some(image) = state.image.take() {
            let _ = state.medium.set_len(image.part, 0);
            let _ = state.medium.sync(image.part);
        }
        // Whatever is open goes next, the lock last: nobody else is let
        // in while this storage still holds a file.
        state.medium.done_reading();
        for part in LogPart::ALL {
            state.medium.close(part);
        }
        state.medium.release_lock();
    }
}

impl<M: Medium> State<M> {
    fn ready(&self, needs: Needs) -> Result<(), Error> {
        if self.closed {
            return Err(refusal(CLOSED));
        }
        if self.open.is_none() {
            return Err(refusal(NOT_OPENED));
        }
        match (needs, self.gate) {
            (Needs::Healthy, Gate::Failed | Gate::ImageWritten) => Err(refusal(REFUSING)),
            (Needs::ImageSinceFailure, Gate::Failed) => Err(refusal(IMAGE_FIRST)),
            _ => Ok(()),
        }
    }

    /// A call failed: what the parts hold is no longer known. This is the
    /// one place a part is let go with octets no sync has covered, and
    /// nothing counts on them afterwards: the gate keeps every append,
    /// sync and cut out until a new image is whole and the journal has
    /// been emptied behind it.
    fn fail(&mut self) {
        self.gate = Gate::Failed;
        self.unsynced = false;
        if let Some(image) = self.image.take() {
            // Best effort: a slot holding part of an image reads as
            // damage at every start; an empty one reads as no image. The
            // image that opens the gate again is one begun after this.
            let _ = self.medium.set_len(image.part, 0);
            let _ = self.medium.sync(image.part);
        }
        self.medium.done_reading();
        for part in LogPart::ALL {
            self.medium.close(part);
        }
    }

    fn open(
        &mut self,
        blank: &[u8; TRANSACTIONS_OFFSET],
        limits: LogLimits,
    ) -> Result<LogOpened, Error> {
        let exclusion = self.medium.take_lock()?;
        let slots = [
            self.medium.len(LogPart::Slot0)?,
            self.medium.len(LogPart::Slot1)?,
        ];
        let journal = self.medium.len(LogPart::Journal)?;
        for (part, found) in [LogPart::Slot0, LogPart::Slot1].into_iter().zip(slots) {
            if found.is_none() {
                self.medium.create(part)?;
                self.names_unsynced = true;
                self.medium.sync(part)?;
                self.medium.close(part);
            }
        }
        let found = LogLengths {
            slots: slots.map(|len| len.unwrap_or(0)),
            journal: journal.unwrap_or(0),
        };
        let mut journal_len = usize::try_from(found.journal).unwrap_or(usize::MAX);
        let mut journal_missing = journal.is_none();
        // A journal that is missing or empty gets its header only while
        // no slot holds anything: beside an image it means changes were
        // lost, and it must still read so at the next start if this one
        // never gets to deal with it.
        let image = found.slots.iter().any(|len| *len > 0);
        if !image && journal_len == 0 {
            if journal_missing {
                self.medium.create(LogPart::Journal)?;
                self.names_unsynced = true;
                journal_missing = false;
            }
            self.medium.write_at(LogPart::Journal, 0, blank)?;
            self.medium.sync(LogPart::Journal)?;
            self.medium.close(LogPart::Journal);
            journal_len = blank.len();
        }
        self.medium.sync_names()?;
        self.names_unsynced = false;
        let kept = self.medium.damaged()?;
        let kept = kept
            .iter()
            .filter(|copy| copy.kind == CopyKind::Copy)
            .count();
        if kept > 0 {
            self.medium.report(Event::DamagedCopies(kept));
        }
        self.gate = Gate::Open;
        self.unsynced = false;
        self.image = None;
        self.finished = None;
        self.open = Some(Open {
            blank: *blank,
            limits,
            journal_len,
            journal_missing,
        });
        Ok(LogOpened {
            lengths: found,
            exclusion,
        })
    }

    fn read(&mut self, part: LogPart, offset: usize, buffer: &mut [u8]) -> Result<usize, Error> {
        let Some(open) = &self.open else {
            return Err(refusal(NOT_OPENED));
        };
        let limit = u64::try_from(open.limits.of(part)).unwrap_or(u64::MAX);
        let Some(len) = self.medium.len(part)? else {
            return Ok(0);
        };
        // By its length alone: a part someone put there to be read is not.
        if len > limit {
            return Err(Error::limit_reached(
                "log part is longer than its limit and is not read",
            ));
        }
        if buffer.is_empty() || u64::try_from(offset).unwrap_or(u64::MAX) >= len {
            return Ok(0);
        }
        self.medium.read(part, offset, buffer)
    }

    fn append(&mut self, transactions: &[u8]) -> Result<(), Stop> {
        let Some(open) = &mut self.open else {
            return Err(refused(NOT_OPENED));
        };
        if transactions.is_empty() {
            return Ok(());
        }
        if open.journal_len < TRANSACTIONS_OFFSET {
            // Missing, empty or cut short as it was first made: an empty
            // gives it its header and mark first.
            return Err(refused(NO_HEADER));
        }
        let Some(len) = open
            .journal_len
            .checked_add(transactions.len())
            .filter(|len| *len <= open.limits.journal())
        else {
            return Err(Stop::Refused(Error::limit_reached(
                "log journal would pass its limit",
            )));
        };
        // Before the step: a write that fails part way is not covered by
        // any sync either.
        self.unsynced = true;
        self.medium.append(LogPart::Journal, transactions)?;
        open.journal_len = len;
        Ok(())
    }

    fn sync(&mut self) -> Result<(), Stop> {
        if self.unsynced {
            self.medium.sync(LogPart::Journal)?;
            self.unsynced = false;
        }
        // The journal stays open from an append to the sync that covers
        // it, and no longer.
        self.medium.close(LogPart::Journal);
        Ok(())
    }

    fn cut_journal(&mut self, len: usize) -> Result<(), Stop> {
        let Some(open) = &mut self.open else {
            return Err(refused(NOT_OPENED));
        };
        if len < TRANSACTIONS_OFFSET || len > open.journal_len {
            return Err(Stop::Refused(Error::invalid_argument(
                "log journal is cut between its mark and its end",
            )));
        }
        let cut = len < open.journal_len;
        if cut {
            self.medium.set_len(LogPart::Journal, len)?;
        }
        // An append no sync has covered is covered here even when there
        // is nothing to cut: the journal is not let go before.
        if cut || self.unsynced {
            self.medium.sync(LogPart::Journal)?;
            open.journal_len = len;
            self.unsynced = false;
        }
        self.medium.close(LogPart::Journal);
        Ok(())
    }

    fn begin_image(&mut self, spare: usize) -> Result<(), Stop> {
        let Some(part) = LogPart::slot(spare) else {
            return Err(Stop::Refused(Error::invalid_argument(
                "log image slot is 0 or 1",
            )));
        };
        if self.image.is_some() {
            return Err(refused(IMAGE_BEGUN));
        }
        if self.gate == Gate::ImageWritten {
            return Err(refused(EMPTY_FIRST));
        }
        if self.finished == Some(part) {
            return Err(refused(NEWEST_IMAGE));
        }
        // From here the slot is the image's: a failure empties it.
        self.image = Some(ImageWrite { part, len: 0 });
        self.medium.set_len(part, 0)?;
        Ok(())
    }

    fn write_image(&mut self, chunk: &[u8]) -> Result<(), Stop> {
        let (Some(open), Some(image)) = (&self.open, self.image) else {
            return Err(refused(NO_IMAGE));
        };
        let Some(len) = image
            .len
            .checked_add(chunk.len())
            .filter(|len| *len <= open.limits.slot())
        else {
            // The image cannot be whole any more, so it is given up here:
            // what is left of it must not be finished as one.
            self.abandon_image()?;
            return Err(Stop::Refused(Error::limit_reached(
                "log image would pass its slot's limit and is given up",
            )));
        };
        if chunk.is_empty() {
            return Ok(());
        }
        self.medium.write_at(image.part, image.len, chunk)?;
        self.image = Some(ImageWrite { len, ..image });
        Ok(())
    }

    fn finish_image(&mut self) -> Result<(), Stop> {
        let Some(image) = self.image else {
            return Err(refused(NO_IMAGE));
        };
        if image.len == 0 {
            return Err(Stop::Refused(Error::invalid_argument(
                "log image holds no octets",
            )));
        }
        self.medium.sync(image.part)?;
        self.medium.close(image.part);
        self.image = None;
        self.finished = Some(image.part);
        if self.gate == Gate::Failed {
            self.gate = Gate::ImageWritten;
        }
        Ok(())
    }

    fn abandon_image(&mut self) -> Result<(), Stop> {
        let Some(image) = self.image else {
            return Ok(());
        };
        // Synchronized before the slot is let go, like everything else:
        // part of an image must not be what a later error went unseen on.
        self.medium.set_len(image.part, 0)?;
        self.medium.sync(image.part)?;
        self.medium.close(image.part);
        self.image = None;
        Ok(())
    }

    fn empty_journal(&mut self, mark: &[u8; MARK_LEN]) -> Result<(), Stop> {
        let Some(open) = &mut self.open else {
            return Err(refused(NOT_OPENED));
        };
        if self.image.is_some() {
            return Err(refused(IMAGE_BEGUN));
        }
        // The header goes down with the mark: the same octets as before on
        // a sound journal, and the repair of one whose header was lost.
        let mut start = open.blank;
        match start.get_mut(MARK_OFFSET..) {
            Some(room) if room.len() == mark.len() => room.copy_from_slice(mark),
            _ => return Err(refused("journal layout does not hold its mark")),
        }
        if open.journal_missing {
            self.medium.create(LogPart::Journal)?;
            open.journal_missing = false;
            self.names_unsynced = true;
        }
        self.medium.write_at(LogPart::Journal, 0, &start)?;
        self.medium.set_len(LogPart::Journal, start.len())?;
        self.medium.sync(LogPart::Journal)?;
        if self.names_unsynced {
            self.medium.sync_names()?;
            self.names_unsynced = false;
        }
        self.medium.close(LogPart::Journal);
        open.journal_len = start.len();
        self.unsynced = false;
        if self.gate == Gate::ImageWritten {
            self.gate = Gate::Open;
        }
        Ok(())
    }

    fn keep_damaged(&mut self, most: usize) -> Result<(), Error> {
        /// How many numbers a copy tries before it gives up: each is one
        /// nothing listed has, so only a name taken since the listing can
        /// be in the way.
        const NUMBERS_TRIED: usize = 8;
        self.medium.done_reading();
        let Some(open) = &self.open else {
            return Err(refusal(NOT_OPENED));
        };
        // Never more than a journal may hold, whatever the caller allows.
        let limit = open.limits.journal();
        let most = most.min(limit);
        let listed = self.medium.damaged()?;
        // What a copy cut short left goes first; a number something else
        // holds is passed over.
        let mut taken = Vec::new();
        let mut numbers = Vec::new();
        for copy in &listed {
            match copy.kind {
                CopyKind::Copy => numbers.push(copy.number),
                CopyKind::Other => taken.push(copy.number),
                CopyKind::Partial => {
                    if self.medium.remove_damaged(*copy).is_err() {
                        self.medium.report(Event::NotRemoved(copy.number));
                        taken.push(copy.number);
                    }
                }
            }
        }
        let len = self.medium.len(LogPart::Journal)?.unwrap_or(0);
        if most == 0 || len == 0 {
            return Ok(());
        }
        // By its length alone, as a read: a journal someone put there to
        // be copied is not.
        if len > u64::try_from(limit).unwrap_or(u64::MAX) {
            return Err(Error::limit_reached(
                "damaged log journal is longer than its limit and is not copied",
            ));
        }
        // Above the number of every copy kept, so no copy ever takes a
        // number another has or had while it was kept.
        numbers.sort_unstable();
        let mut number = numbers.last().copied().unwrap_or(0);
        let mut kept = false;
        for _ in 0..NUMBERS_TRIED {
            loop {
                let Some(next) = number.checked_add(1) else {
                    // Numbers do not wrap: that would reuse one.
                    self.medium.report(Event::NumbersSpent);
                    return Err(Error::limit_reached(
                        "damaged log journal copies have run out of numbers: \
                         the copy with the highest one has to be taken away",
                    ));
                };
                number = next;
                if !taken.contains(&number) {
                    break;
                }
            }
            if self.medium.keep_damaged(number, most)? {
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
        numbers.push(number);
        let mut recent = numbers.into_iter().skip(1);
        let mut excess = recent
            .len()
            .saturating_add(1)
            .saturating_sub(MAX_DAMAGED_COPIES);
        while excess > 0 {
            let Some(oldest) = recent.next() else { break };
            let copy = super::medium::DamagedCopy {
                number: oldest,
                kind: CopyKind::Copy,
            };
            if self.medium.remove_damaged(copy).is_err() {
                self.medium.report(Event::NotRemoved(oldest));
            }
            excess = excess.saturating_sub(1);
        }
        Ok(())
    }
}
