//! A durable log's start: open its storage, read it, and put it in order
//! before the log takes a record. One start for every image family
//! ([`ImageFamily`]); what a family does with the state it is handed
//! (step 3) is its own.
//!
//! # Order
//!
//! 1. Open the storage, which takes its lock and makes whatever part is
//!    missing. A storage that keeps no second writer out
//!    ([`WriterExclusion::None`]) is refused under [`LockPolicy::Require`]
//!    and warned of otherwise. Read both slots and the journal, each
//!    whole and under its limit.
//! 2. Choose the image and replay the journal onto it
//!    ([`recover`]). A sound image or journal of
//!    another object, or of a version this build does not read, refuses
//!    the start.
//! 3. Hand the state to the family's side, which fits it to the log as
//!    configured (the three logs: to the configured Buffer_Size) and
//!    hands it to the log object, which may refuse it. Up to here nothing
//!    is written but what opening made, so a refused start leaves the
//!    slots and the journal as they were found ([`read`]).
//! 4. Deal with what was found, by its [`Finding`] ([`Starting::finish`]):
//!    - a torn tail, or a failed transaction no sync is known to have
//!      covered: cut the journal there. No copy, no warning. When a
//!      transaction verifies after the failed one (a hole), its number is
//!      spent and nothing appended here could follow on, so the log is
//!      written as an image instead, as below;
//!    - an image with every transaction in it: empty the journal with
//!      that image's mark, which a checkpoint cut short had not;
//!    - damage: keep a numbered copy of the journal *first*, then warn,
//!      then write the recovered state as an image and empty the journal.
//!      A copy that cannot be kept is a second warning and no more,
//!      unless the family's policy says otherwise: then the start is
//!      handed back unfinished ([`Unfinished::CopyOwed`]), the files as
//!      they were found and the storage still open under its lock, and
//!      the family's side finishes it again later;
//!    - a new log, a 0.16 image, a journal lost beside its image, a
//!      state the family's side changed as it fitted it (a Buffer_Size
//!      that changed), a journal the medium could not cut:
//!      write the log as it now stands in memory as an image under the
//!      next number of the counter into the spare slot, and empty the
//!      journal behind it.
//!
//! An error from storage in any of this refuses the start; the next one
//! finds the files as this one left them and does the same again.

use alloc::sync::Arc;

use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;

use super::family::ImageFamily;
use super::replay::{Finding, SlotRead, recover};
use super::writer::{Journal, Opened, read_part};
use crate::log_persistence::storage::{
    LockPolicy, LogLimits, LogPart, LogStorage, WriterExclusion,
};
use crate::prelude::*;
use crate::snapshot::journal::{self, Mark, TRANSACTIONS_OFFSET, ZERO_MARK};

/// A log's storage, opened and in order.
pub(super) struct Started<F: ImageFamily> {
    /// The writer's state.
    pub(super) journal: Journal<F>,
    /// The image the start wrote, which is then the state storage holds;
    /// `None` when it wrote none, and storage holds the state read.
    pub(super) written: Option<F::Snapshot>,
}

/// A start that did not finish.
pub(super) enum Unfinished<F: ImageFamily> {
    /// The damaged journal's copy could not be kept, and the family's
    /// policy does not go on without it. Nothing was written. The start
    /// is whole, its storage open and locked: finish it again, or drop
    /// it, which closes the storage. The Audit Log's writer keeps it and
    /// finishes it again in place of each image from memory
    /// ([`WriterSide::owing`](super::writer::WriterSide::owing)).
    CopyOwed(Box<Starting<F>>, Error),
    /// The image the start owed failed (#3088). The storage is still open
    /// and locked, its journal refusing until an image from memory lands:
    /// keep it ([`Refusing::keep`]) to try again with such an image, as a
    /// writer does after any failure, or drop it, which closes the
    /// storage.
    ImageFailed(Box<Refusing<F>>, Error),
    /// Any other storage call failed. The storage is closed.
    Failed(Error),
}

impl<F: ImageFamily> From<Error> for Unfinished<F> {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

impl<F: ImageFamily> core::fmt::Debug for Unfinished<F> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::CopyOwed(_, error) => f.debug_tuple("CopyOwed").field(error).finish(),
            Self::ImageFailed(_, error) => f.debug_tuple("ImageFailed").field(error).finish(),
            Self::Failed(error) => f.debug_tuple("Failed").field(error).finish(),
        }
    }
}

impl<F: ImageFamily> Unfinished<F> {
    /// The error, letting go of a start that could be tried again, which
    /// closes its storage.
    pub(super) fn into_error(self) -> Error {
        match self {
            Self::CopyOwed(_, error) | Self::ImageFailed(_, error) | Self::Failed(error) => error,
        }
    }
}

/// A start whose image failed, with its storage still open under the lock
/// it took ([`Unfinished::ImageFailed`]).
pub(super) struct Refusing<F: ImageFamily> {
    journal: Journal<F>,
    opened: CloseUnlessStarted,
}

impl<F: ImageFamily> Refusing<F> {
    /// Keep the storage open: the journal, refusing, for a writer that
    /// goes on with it. Its next image from memory does what the start's
    /// image did not (writes the log whole and empties the journal behind
    /// it), so nothing has to be opened again, and no other writer can
    /// take the files meanwhile.
    pub(super) fn keep(self) -> Journal<F> {
        let Self {
            journal,
            mut opened,
        } = self;
        opened.0 = None;
        journal
    }
}

/// What [`read`] found: the start to finish, and the state for the
/// family's side to take.
pub(super) struct Read<F: ImageFamily> {
    pub(super) starting: Starting<F>,
    /// The state storage held; `None` for a log that starts as
    /// configured.
    pub(super) snapshot: Option<F::Snapshot>,
    /// Total_Record_Count to go on from. With a snapshot it is the
    /// snapshot's; without one it is past every number a damaged journal
    /// shows was given out.
    pub(super) total_record_count: u64,
    /// The start reports damage.
    pub(super) damaged: bool,
    /// The octets the state read takes as an image, when the family's
    /// applier measured it ([`super::family::Apply::image_octets`]).
    pub(super) image_octets: Option<usize>,
}

/// A log's storage, opened and read, with nothing done yet about what
/// was found.
pub(super) struct Starting<F: ImageFamily> {
    oid: ObjectIdentifier,
    storage: Arc<dyn LogStorage>,
    journal: Journal<F>,
    finding: Finding,
    /// The family's side changed the state read as it fitted it, so it
    /// goes into an image.
    image_owed: bool,
    journal_len: usize,
    image_generation: u64,
    image_total_record_count: u64,
    skipped: u64,
    /// A transaction verifies past the last one applied, so the counter
    /// stands above the number replay expects next: nothing may be
    /// appended to this journal, only an image written.
    numbers_ahead: bool,
    /// No transaction of the journal follows on from the image: whatever
    /// it holds after its mark, the image holds already.
    nothing_applied: bool,
    /// Closes the storage unless the start comes through.
    opened: CloseUnlessStarted,
}

/// A storage that was opened for a start. Dropped before the start has
/// come through (the image or journal is refused, the log object refuses
/// the state, a storage call fails), it closes the storage: the lock the
/// open took is given up, whoever else holds the storage, and the files
/// can be opened again through a new one.
struct CloseUnlessStarted(Option<Arc<dyn LogStorage>>);

impl Drop for CloseUnlessStarted {
    fn drop(&mut self) {
        if let Some(storage) = self.0.take() {
            storage.close();
        }
    }
}

/// Read one part whole, or say it is too long to read: longer than
/// `most`.
fn read_whole(
    storage: &dyn LogStorage,
    part: LogPart,
    length: u64,
    most: usize,
) -> Result<Option<Vec<u8>>, Error> {
    if length > most as u64 {
        return Ok(None);
    }
    read_part(storage, part, most, &|| false)
}

/// A slot as it was read: nothing, too long to read, or its octets.
fn slot_read(slot: &Option<Option<Vec<u8>>>) -> SlotRead<'_> {
    match slot {
        None => SlotRead::Empty,
        Some(None) => SlotRead::TooLong,
        Some(Some(octets)) if octets.is_empty() => SlotRead::Empty,
        Some(Some(octets)) => SlotRead::Held(octets),
    }
}

const UNEXCLUDED: &str = "log storage keeps no second writer out, and the log requires it to: \
     open it under LockPolicy::WarnIfUnsupported only where nothing else writes it";

/// Steps 1 and 2 of the [module](self)'s order. Returns the start to
/// finish and the state for the family's side to take (step 3). `lock`
/// is what the log does with storage that keeps no second writer out.
pub(super) fn read<F: ImageFamily>(
    oid: ObjectIdentifier,
    storage: Arc<dyn LogStorage>,
    lock: LockPolicy,
) -> Result<Read<F>, Error> {
    let most = F::MAX_IMAGE_OCTETS;
    let limits = LogLimits::new(most, most)?;
    let found = storage.open(&journal::new_journal(oid), limits)?;
    let opened = CloseUnlessStarted(Some(Arc::clone(&storage)));
    if found.exclusion == WriterExclusion::None {
        if lock == LockPolicy::Require {
            // Nothing is read; dropping `opened` closes the storage.
            return Err(Error::invalid_config(UNEXCLUDED));
        }
        log_warn!(
            log = %oid,
            "A log's storage keeps no second writer out (on files: the file system has no file \
             locks). A second process writing the same log would make its journal read as damage"
        );
    }
    let lengths = found.lengths;
    let mut slots = [None, None];
    for (index, (octets, length)) in slots.iter_mut().zip(lengths.slots).enumerate() {
        if length > 0
            && let Some(part) = LogPart::slot(index)
        {
            *octets = Some(read_whole(&*storage, part, length, most)?);
        }
    }
    let journal_octets = read_whole(&*storage, LogPart::Journal, lengths.journal, most)?;
    let [first, second] = &slots;
    let recovered = recover::<F>(
        oid,
        [slot_read(first), slot_read(second)],
        journal_octets.as_deref(),
    )?;
    for (_slot, _error) in recovered.passed_over.iter().enumerate() {
        if let Some(_error) = _error {
            log_warn!(log = %oid, slot = _slot, error = %_error, "Passing over a damaged log image slot");
        }
    }
    let journal_len = journal_octets.as_ref().map_or(0, Vec::len);
    drop(journal_octets);
    drop(slots);

    let (image_generation, image_total_record_count, image_len) =
        recovered.image.unwrap_or((0, 0, 0));
    let journal = Journal::new(
        oid,
        Arc::clone(&storage),
        Opened {
            counter: recovered.highest_number,
            last_number: recovered.last_number,
            total_record_count: recovered.total_record_count,
            valid: recovered.slot,
            image_generation,
            image_total_record_count,
            image_len,
            journal_len,
        },
    );
    let finding = recovered.finding;
    let starting = Starting {
        oid,
        storage,
        journal,
        finding,
        image_owed: false,
        journal_len,
        image_generation,
        image_total_record_count,
        skipped: recovered.skipped,
        numbers_ahead: recovered.highest_number > recovered.last_number,
        nothing_applied: recovered.last_number == image_generation,
        opened,
    };
    Ok(Read {
        starting,
        snapshot: recovered.snapshot,
        total_record_count: recovered.total_record_count,
        damaged: matches!(finding, Finding::Damaged(_)),
        image_octets: recovered.image_octets,
    })
}

impl<F: ImageFamily> Starting<F> {
    /// The writer's state as read.
    pub(super) fn journal(&self) -> &Journal<F> {
        &self.journal
    }

    /// The family's side changed the state read as it fitted it to the
    /// log as configured: the finish writes the log as an image, so that
    /// no replay applies the journal to the state as it was.
    pub(super) fn owe_image(&mut self) {
        self.image_owed = true;
    }

    /// Step 4 of the [module](self)'s order. `live` is the log as it
    /// stands once it has taken the state read, asked for only when an
    /// image is written.
    pub(super) fn finish(
        self,
        live: impl FnOnce() -> F::Snapshot,
    ) -> Result<Started<F>, Unfinished<F>> {
        // The copy first: if it cannot be kept, the files are still as
        // they were found.
        let mut kept = None;
        if matches!(self.finding, Finding::Damaged(_)) {
            match self.storage.keep_damaged(F::MAX_IMAGE_OCTETS) {
                // And they stay so, under the lock.
                Err(error) if F::POLICY.copy_failure_refuses => {
                    return Err(Unfinished::CopyOwed(Box::new(self), error));
                }
                copied => kept = Some(copied),
            }
        }
        self.finish_copied(kept, live)
    }

    /// The rest of [`finish`](Self::finish), `kept` being how the copy
    /// of a damaged journal went.
    fn finish_copied(
        self,
        kept: Option<Result<(), Error>>,
        live: impl FnOnce() -> F::Snapshot,
    ) -> Result<Started<F>, Unfinished<F>> {
        let Self {
            oid,
            storage,
            mut journal,
            finding,
            image_owed,
            journal_len,
            image_generation,
            image_total_record_count,
            skipped,
            numbers_ahead,
            nothing_applied,
            mut opened,
        } = self;
        let mut write_image = image_owed;
        // The image's mark, written again over a journal the image holds
        // all of.
        let empty_behind_image = |journal: &mut Journal<F>| -> Result<(), Error> {
            let mark = Mark {
                generation: image_generation,
                total_record_count: image_total_record_count,
            }
            .encode()?;
            storage.empty_journal(&mark)?;
            journal.journal_len = TRANSACTIONS_OFFSET;
            Ok(())
        };
        match finding {
            // The mark is the image's and transactions lie after it that
            // the image holds: a checkpoint's mark reached storage and its
            // truncate did not. They would count against the journal's
            // room until the next image, and a journal full of them would
            // refuse the first change that came, so they go now.
            Finding::Sound if nothing_applied && journal_len > TRANSACTIONS_OFFSET => {
                if !write_image && !numbers_ahead {
                    empty_behind_image(&mut journal)?;
                }
            }
            Finding::Sound => {}
            Finding::FirstOpen => write_image = true,
            Finding::Upgrade => {
                if journal_len < TRANSACTIONS_OFFSET {
                    // A 0.16 log has no journal. Make it, with a zero
                    // mark, before the image: a start cut short after the
                    // image then reads a checkpoint to finish, not a lost
                    // journal.
                    storage.empty_journal(&ZERO_MARK)?;
                }
                write_image = true;
            }
            Finding::Cut(at) => {
                let _dropped = journal_len.saturating_sub(at);
                if F::POLICY.torn_write_is_damage {
                    // What is left to cut for such a family is shorter
                    // than a transaction's header, or a header naming
                    // more than was written: nothing a sync covered. It
                    // is said aloud all the same.
                    log_info!(
                        log = %oid,
                        at,
                        dropped = _dropped,
                        "Cutting off the end of a log journal: a transaction that was never \
                         written whole"
                    );
                } else {
                    log_debug!(
                        log = %oid,
                        at,
                        dropped = _dropped,
                        "Cutting off the end of a log journal that was never synchronized whole"
                    );
                }
                if numbers_ahead {
                    // A hole: a transaction verifies after the cut, and
                    // its number is spent. The next transaction must
                    // follow the last one applied by one, so it cannot
                    // go into this journal: an image under the next
                    // number takes its place, and the journal is emptied
                    // behind it. The journal is not cut first, so the
                    // files stay as found until that image is whole.
                    write_image = true;
                } else if nothing_applied && !write_image && at > TRANSACTIONS_OFFSET {
                    // Everything before the cut is in the image: the
                    // journal is emptied, as for a sound one above.
                    empty_behind_image(&mut journal)?;
                } else {
                    match storage.cut_journal(at) {
                        Ok(()) => journal.journal_len = at,
                        // A medium that cannot shorten its journal.
                        Err(_) => write_image = true,
                    }
                }
            }
            Finding::FinishEmpty => {
                if !write_image {
                    empty_behind_image(&mut journal)?;
                }
            }
            Finding::LostJournal => {
                log_warn!(
                    log = %oid,
                    "A log's journal is blank beside its image: records since that image, if \
                     any, are lost"
                );
                write_image = true;
            }
            Finding::Damaged(cause) => {
                let kept = kept.unwrap_or(Ok(()));
                if let Err(error) = &kept {
                    log_warn!(
                        log = %oid,
                        %error,
                        "A damaged log journal could not be copied aside"
                    );
                }
                if cause == crate::snapshot::journal::DamageCause::Blank {
                    // Nothing to copy, and nothing to read a number
                    // from.
                    log_warn!(
                        log = %oid,
                        skipped_record_numbers = skipped,
                        "A log's journal is gone from beside its image: every record since \
                         that image is lost. The log starts from the image, and \
                         Total_Record_Count moves past every record number a journal of this \
                         log could have given out"
                    );
                } else if skipped == 0 {
                    // Nothing after the damage named a later number, or
                    // what did was no count to go on from (more than half
                    // the cycle on).
                    log_warn!(
                        log = %oid,
                        cause = cause.detail(),
                        copied = kept.is_ok(),
                        "A log's journal is damaged: the log starts from what verified before \
                         the damage. Total_Record_Count stays where it was: the journal showed \
                         no later record number that could be taken"
                    );
                } else {
                    log_warn!(
                        log = %oid,
                        cause = cause.detail(),
                        copied = kept.is_ok(),
                        skipped_record_numbers = skipped,
                        "A log's journal is damaged: the log starts from what verified before \
                         the damage, and Total_Record_Count moves past every record number the \
                         journal shows was given out"
                    );
                }
                write_image = true;
            }
        }
        // The rule every arm above keeps: a journal that will take
        // appends has its counter at the last number applied, since replay
        // takes a transaction only when it follows on by one. Anything
        // else gets an image, whose number is above every one seen.
        write_image |= numbers_ahead;
        if !write_image {
            opened.0 = None;
            return Ok(Started {
                journal,
                written: None,
            });
        }
        let mut snapshot = live();
        if let Err(error) = journal.write_resync(&mut snapshot) {
            journal.refuse_until_image();
            let refusing = Refusing { journal, opened };
            return Err(Unfinished::ImageFailed(Box::new(refusing), error));
        }
        opened.0 = None;
        Ok(Started {
            journal,
            written: Some(snapshot),
        })
    }
}
