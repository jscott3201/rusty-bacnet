//! A durable log's start: open its storage, read it, and put it in order
//! before the log takes a record.
//!
//! # Order
//!
//! 1. Open the storage, which takes its lock and makes whatever part is
//!    missing; read both slots and the journal, each whole and under its
//!    limit.
//! 2. Choose the image and replay the journal onto it
//!    ([`recover`]). A sound image or journal of
//!    another object, or of a version this build does not read, refuses
//!    the start.
//! 3. Fit the state to the configured Buffer_Size, and hand it to the log
//!    object, which may refuse it. Up to here nothing is written but what
//!    opening made, so a refused start leaves the slots and the journal
//!    as they were found ([`read`]).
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
//!      A copy that cannot be kept is a second warning and no more, for
//!      these three logs;
//!    - a new log, a 0.16 image, a journal lost beside its image, a
//!      Buffer_Size that changed, a journal the medium could not cut:
//!      write the log as it now stands in memory as an image under the
//!      next number of the counter into the spare slot, and empty the
//!      journal behind it.
//!
//! An error from storage in any of this refuses the start; the next one
//! finds the files as this one left them and does the same again.

use alloc::sync::Arc;

use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;

use super::replay::{Finding, SlotRead, recover};
use super::writer::{Journal, Opened, read_part};
use super::{LogState, fit_to_buffer_size};
use crate::log_persistence::LogSnapshot;
use crate::log_persistence::codec::{MAX_SNAPSHOT_BYTES, SnapshotRecord};
use crate::log_persistence::storage::{LogLimits, LogPart, LogStorage};
use crate::prelude::*;
use crate::snapshot::journal::{self, Mark, TRANSACTIONS_OFFSET, ZERO_MARK};

/// A log's storage, opened and in order.
pub(super) struct Started<R: SnapshotRecord> {
    /// The writer's state.
    pub(super) journal: Journal<R>,
    /// The state storage holds.
    pub(super) handed: LogState,
}

/// A log's storage, opened and read, with nothing done yet about what
/// was found.
pub(super) struct Starting<R: SnapshotRecord> {
    oid: ObjectIdentifier,
    storage: Arc<dyn LogStorage>,
    journal: Journal<R>,
    finding: Finding,
    /// The state read, fitted to the configured Buffer_Size.
    handed: LogState,
    /// The fit changed the state, so it goes into an image.
    resized: bool,
    journal_len: usize,
    image_generation: u64,
    image_total_record_count: u32,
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

/// Read one part whole, or say it is too long to read.
fn read_whole(
    storage: &dyn LogStorage,
    part: LogPart,
    length: u64,
) -> Result<Option<Vec<u8>>, Error> {
    if length > MAX_SNAPSHOT_BYTES as u64 {
        return Ok(None);
    }
    read_part(storage, part, MAX_SNAPSHOT_BYTES, &|| false)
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

/// Steps 1 to 3 of the [module](self)'s order. `initial` is the log as
/// configured. Returns the state for the log to take, `None` for a log
/// that starts as configured.
pub(super) fn read<R: SnapshotRecord>(
    oid: ObjectIdentifier,
    buffer_size: u32,
    storage: Arc<dyn LogStorage>,
    initial: &LogState,
) -> Result<(Starting<R>, Option<LogSnapshot<R>>), Error> {
    let limits = LogLimits::new(MAX_SNAPSHOT_BYTES, MAX_SNAPSHOT_BYTES)?;
    let lengths = storage.open(&journal::new_journal(oid), limits)?;
    let opened = CloseUnlessStarted(Some(Arc::clone(&storage)));
    let mut slots = [None, None];
    for (index, (octets, length)) in slots.iter_mut().zip(lengths.slots).enumerate() {
        if length > 0
            && let Some(part) = LogPart::slot(index)
        {
            *octets = Some(read_whole(&*storage, part, length)?);
        }
    }
    let journal_octets = read_whole(&*storage, LogPart::Journal, lengths.journal)?;
    let [first, second] = &slots;
    let recovered = recover::<R>(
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
    let reopened = recovered.snapshot.is_some() || matches!(finding, Finding::Damaged(_));
    let mut snapshot = match recovered.snapshot {
        Some(snapshot) => snapshot,
        None => {
            let mut snapshot = initial.snapshot(oid, Vec::new());
            snapshot.total_record_count = recovered.total_record_count;
            snapshot
        }
    };
    // The configured Buffer_Size wins; a changed one goes into an image,
    // so no replay evicts at the old size.
    let resized = fit_to_buffer_size(&mut snapshot, buffer_size);
    let starting = Starting {
        oid,
        storage,
        journal,
        finding,
        handed: LogState::of_snapshot(&snapshot),
        resized,
        journal_len,
        image_generation,
        image_total_record_count,
        skipped: recovered.skipped,
        numbers_ahead: recovered.highest_number > recovered.last_number,
        nothing_applied: recovered.last_number == image_generation,
        opened,
    };
    Ok((starting, reopened.then_some(snapshot)))
}

impl<R: SnapshotRecord> Starting<R> {
    /// Step 4 of the [module](self)'s order. `live` is the log as it
    /// stands once it has taken the state read, asked for only when an
    /// image is written.
    pub(super) fn finish(self, live: impl FnOnce() -> LogSnapshot<R>) -> Result<Started<R>, Error> {
        let Self {
            oid,
            storage,
            mut journal,
            finding,
            handed,
            resized,
            journal_len,
            image_generation,
            image_total_record_count,
            skipped,
            numbers_ahead,
            nothing_applied,
            mut opened,
        } = self;
        let mut write_image = resized;
        // The image's mark, written again over a journal the image holds
        // all of.
        let empty_behind_image = |journal: &mut Journal<R>| -> Result<(), Error> {
            let mark = Mark {
                generation: image_generation,
                total_record_count: u64::from(image_total_record_count),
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
                log_debug!(
                    log = %oid,
                    at,
                    dropped = journal_len.saturating_sub(at),
                    "Cutting off the end of a log journal that was never synchronized whole"
                );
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
                // The copy first: if it cannot be kept, the files are
                // still as they were found.
                let kept = storage.keep_damaged(MAX_SNAPSHOT_BYTES);
                if let Err(error) = &kept {
                    log_warn!(
                        log = %oid,
                        %error,
                        "A damaged log journal could not be copied aside"
                    );
                }
                log_warn!(
                    log = %oid,
                    cause = cause.detail(),
                    copied = kept.is_ok(),
                    skipped_record_numbers = skipped,
                    "A log's journal is damaged: the log starts from what verified before the \
                     damage, and Total_Record_Count moves past every record number the journal \
                     shows was given out"
                );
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
            return Ok(Started { journal, handed });
        }
        let mut snapshot = live();
        journal.write_resync(&mut snapshot)?;
        opened.0 = None;
        Ok(Started {
            journal,
            handed: LogState::of_snapshot(&snapshot),
        })
    }
}
