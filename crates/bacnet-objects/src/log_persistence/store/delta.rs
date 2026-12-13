//! What a log hands its writer: the entries of journal transactions,
//! queued in order ([`Pending`]), and for the Trend Log, the Trend Log
//! Multiple and the Event Log the function that makes them ([`push`]):
//! the difference between the log as it is and the state it last handed
//! over, as the entries of one transaction.
//!
//! There is one queue for every image family, as there is one journal
//! entry type: it holds whichever of the journal's entries a family's
//! side queues, record numbers in 64 bits. An Audit Log's side builds
//! its transactions an entry at a time ([`Pending::transaction`]), since
//! it knows each change as it makes it.
//!
//! The buffer keeps no list of its changes, so the difference is read off
//! the log itself. The records it took since the last hand-over are the
//! newest ones it holds, as many as Total_Record_Count moved. A purge
//! shows in the number of records held: without one a log holds what it
//! held and what it took, up to Buffer_Size. A change this cannot tell
//! (more records taken than are still held, since their contents are gone;
//! a count that did not move by records) is not guessed at: the caller
//! writes an image from memory instead. Every transaction therefore takes
//! storage from one state the log served to another.

use core::ops::Range;

use bytes::BytesMut;

use super::LogState;
use crate::log_buffer::LogRecordBuffer;
use crate::log_persistence::codec::{self, SnapshotRecord};
use crate::log_reporting::records_between;
use crate::prelude::*;
use crate::snapshot::journal::{self, Entry};

/// One entry queued for the writer; its octets are in the queue's arena.
#[derive(Clone, Debug)]
enum Queued {
    Append {
        sequence_number: u64,
        record: Range<usize>,
    },
    Replace {
        sequence_number: u64,
        record: Range<usize>,
    },
    Purge,
    State(journal::LogState),
    Settings(Range<usize>),
    Receipt {
        completed_at_unix_millis: u64,
        key: Range<usize>,
    },
}

/// The transactions queued for the writer, in order: entries, the octets
/// they borrow, and where each transaction ends.
#[derive(Debug, Default)]
pub(crate) struct Pending {
    arena: Vec<u8>,
    entries: Vec<Queued>,
    /// For each transaction, the index one past its last entry, and the
    /// octets of every transaction up to and with it.
    ends: Vec<(usize, usize)>,
    /// The octets the transactions take in a journal, each framed alone.
    octets: usize,
}

/// The most octets of space an emptied queue keeps for its next use.
const KEPT_OCTETS: usize = 16 * 1024;
/// The most entries, and transactions, it keeps space for.
const KEPT_ENTRIES: usize = 256;

/// A transaction's header and trailer.
const FRAMING: usize = journal::TRANSACTION_HEADER_LEN + journal::TRANSACTION_TRAILER_LEN;

/// The octets of a State entry: its kind and payload.
const STATE_ENTRY_LEN: usize = 1 + 4 + 1 + 8 + 8 + 8 + 4;

impl Pending {
    pub(crate) fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// How many transactions are queued.
    pub(crate) fn transactions(&self) -> usize {
        self.ends.len()
    }

    /// The octets they would take in the journal, each framed alone.
    pub(crate) fn octets(&self) -> usize {
        self.octets
    }

    pub(crate) fn clear(&mut self) {
        self.arena.clear();
        self.entries.clear();
        self.ends.clear();
        self.octets = 0;
    }

    /// Empty the buffers for their next use, keeping their space: what a
    /// log queues from one pass of its writer to the next is about the
    /// same each time. Space a writer that ran behind left, more than
    /// [`KEPT_OCTETS`] or [`KEPT_ENTRIES`], is given back.
    pub(crate) fn recycle(&mut self) {
        self.clear();
        self.arena.shrink_to(KEPT_OCTETS);
        self.entries.shrink_to(KEPT_ENTRIES);
        self.ends.shrink_to(KEPT_ENTRIES);
    }

    fn open_entries(&self) -> usize {
        self.entries.len() - self.first_entry(self.ends.len())
    }

    fn keep(&mut self, octets: &[u8]) -> Range<usize> {
        let start = self.arena.len();
        self.arena.extend_from_slice(octets);
        start..self.arena.len()
    }

    fn push(&mut self, entry: Queued, octets: usize) {
        self.entries.push(entry);
        self.octets += octets;
    }

    /// End the transaction the entries pushed since the last one make.
    fn end_transaction(&mut self) {
        self.octets += FRAMING;
        self.ends.push((self.entries.len(), self.octets));
    }

    /// Drop the entries pushed since the last transaction ended.
    fn give_up(&mut self, arena: usize, octets: usize) {
        self.entries.truncate(self.first_entry(self.ends.len()));
        self.arena.truncate(arena);
        self.octets = octets;
    }

    /// The index of queued transaction `transaction`'s first entry, or
    /// of the entry after the last transaction's.
    fn first_entry(&self, transaction: usize) -> usize {
        transaction
            .checked_sub(1)
            .and_then(|before| self.ends.get(before))
            .map_or(0, |end| end.0)
    }

    /// The octets queued before transaction `transaction`.
    fn octets_before(&self, transaction: usize) -> usize {
        transaction
            .checked_sub(1)
            .and_then(|before| self.ends.get(before))
            .map_or(0, |end| end.1)
    }

    /// The octets queued transactions `run` take in the journal as one
    /// transaction: their entries under one framing.
    pub(crate) fn run_octets(&self, run: Range<usize>) -> usize {
        let alone = self
            .octets_before(run.end)
            .saturating_sub(self.octets_before(run.start));
        alone.saturating_sub(FRAMING * run.len().saturating_sub(1))
    }

    /// The longest run of queued transactions from `from` that takes at
    /// most `room` octets as one transaction: where it ends, which is
    /// `from` when not even the first fits.
    pub(crate) fn fitting(&self, from: usize, room: usize) -> usize {
        let mut to = from;
        while to < self.ends.len() && self.run_octets(from..to + 1) <= room {
            to += 1;
        }
        to
    }

    /// The entries of queued transactions `run`, in order, as the
    /// journal's codec takes them. The writer puts a run in one
    /// transaction: each queued transaction ends at a state the log
    /// served, so a run of them does too.
    pub(crate) fn entries(&self, run: Range<usize>) -> impl Iterator<Item = Entry<'_>> {
        self.queued(run).iter().map(|entry| match entry {
            Queued::Append {
                sequence_number,
                record,
            } => Entry::Append {
                sequence_number: *sequence_number,
                record: self.arena.get(record.clone()).unwrap_or_default(),
            },
            Queued::Replace {
                sequence_number,
                record,
            } => Entry::Replace {
                sequence_number: *sequence_number,
                record: self.arena.get(record.clone()).unwrap_or_default(),
            },
            Queued::Receipt {
                completed_at_unix_millis,
                key,
            } => Entry::Receipt {
                completed_at_unix_millis: *completed_at_unix_millis,
                key: self.arena.get(key.clone()).unwrap_or_default(),
            },
            Queued::Purge => Entry::Purge,
            Queued::State(state) => Entry::State(*state),
            Queued::Settings(settings) => {
                Entry::Settings(self.arena.get(settings.clone()).unwrap_or_default())
            }
        })
    }

    /// What is queued for transactions `run`.
    fn queued(&self, run: Range<usize>) -> &[Queued] {
        self.entries
            .get(self.first_entry(run.start)..self.first_entry(run.end))
            .unwrap_or_default()
    }

    /// Total_Record_Count after the last record queued in transactions
    /// `run`, if they hold one.
    pub(crate) fn last_sequence_number(&self, run: Range<usize>) -> Option<u64> {
        self.queued(run).iter().rev().find_map(|entry| match entry {
            Queued::Append {
                sequence_number, ..
            } => Some(*sequence_number),
            _ => None,
        })
    }

    /// Queue every transaction `other` holds as one transaction, as the
    /// Audit Log hands a request's changes to its writer. `other` was
    /// built through [`transaction`](Self::transaction), so its entries
    /// fit; together they are held to the cap of one transaction by the
    /// log before it queues them.
    pub(crate) fn queue_as_one(&mut self, other: &Pending) {
        let mut building = self.transaction();
        for entry in other.entries(0..other.transactions()) {
            building.push(entry);
        }
        let _ = building.end();
    }

    /// Start a transaction to queue an entry at a time.
    pub(crate) fn transaction(&mut self) -> Building<'_> {
        let (arena, octets) = (self.arena.len(), self.octets);
        Building {
            pending: self,
            arena,
            octets,
            unfit: false,
        }
    }
}

/// One transaction being queued an entry at a time. Dropped before
/// [`end`](Self::end), it queues nothing.
pub(crate) struct Building<'a> {
    pending: &'a mut Pending,
    /// The queue's arena and octets before this transaction.
    arena: usize,
    octets: usize,
    /// An entry was pushed that the journal cannot keep.
    unfit: bool,
}

/// A transaction longer than the journal takes in one
/// ([`journal::MAX_TRANSACTION_LEN`]), or one with no entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotQueued {
    /// No entry was pushed.
    Empty,
    /// Its octets pass the transaction cap.
    TooLong,
    /// One of its entries is one the journal cannot keep: a record or
    /// settings past their cap, a record numbered 0, a receipt key that
    /// is empty or past its cap.
    Entry,
}

impl Building<'_> {
    /// Queue `entry` as it stands.
    pub(crate) fn push(&mut self, entry: Entry<'_>) {
        match entry {
            Entry::Append {
                sequence_number,
                record,
            } => self.append(sequence_number, record),
            Entry::Replace {
                sequence_number,
                record,
            } => self.replace(sequence_number, record),
            Entry::Purge => self.purge(),
            Entry::State(state) => self.state(state),
            Entry::Settings(settings) => self.settings(settings),
            Entry::Receipt {
                completed_at_unix_millis,
                key,
            } => self.receipt(completed_at_unix_millis, key),
        }
    }

    /// Queue `entry`, or mark the transaction as one the journal cannot
    /// keep: each entry is held to its own caps here, as the codec holds
    /// it when the writer builds the transaction.
    fn entry(&mut self, entry: Queued, checked: &Entry<'_>) {
        match checked.checked_len() {
            Ok(length) => self.pending.push(entry, length),
            Err(_) => self.unfit = true,
        }
    }

    /// A record added under `sequence_number`; `record` is its encoding.
    pub(crate) fn append(&mut self, sequence_number: u64, record: &[u8]) {
        let checked = Entry::Append {
            sequence_number,
            record,
        };
        let record = self.pending.keep(record);
        self.entry(
            Queued::Append {
                sequence_number,
                record,
            },
            &checked,
        );
    }

    /// The record held under `sequence_number` replaced by `record`.
    pub(crate) fn replace(&mut self, sequence_number: u64, record: &[u8]) {
        let checked = Entry::Replace {
            sequence_number,
            record,
        };
        let record = self.pending.keep(record);
        self.entry(
            Queued::Replace {
                sequence_number,
                record,
            },
            &checked,
        );
    }

    /// Every held record dropped.
    pub(crate) fn purge(&mut self) {
        self.entry(Queued::Purge, &Entry::Purge);
    }

    /// The counts and switches after a change to any of them.
    pub(crate) fn state(&mut self, state: journal::LogState) {
        self.entry(Queued::State(state), &Entry::State(state));
    }

    /// The family's settings, encoded as its applier reads them.
    pub(crate) fn settings(&mut self, settings: &[u8]) {
        let checked = Entry::Settings(settings);
        let settings = self.pending.keep(settings);
        self.entry(Queued::Settings(settings), &checked);
    }

    /// A completed confirmed receipt.
    pub(crate) fn receipt(&mut self, completed_at_unix_millis: u64, key: &[u8]) {
        let checked = Entry::Receipt {
            completed_at_unix_millis,
            key,
        };
        let key = self.pending.keep(key);
        self.entry(
            Queued::Receipt {
                completed_at_unix_millis,
                key,
            },
            &checked,
        );
    }

    /// The octets the transaction takes in the journal so far, framed.
    pub(crate) fn octets(&self) -> usize {
        (self.pending.octets - self.octets).saturating_add(FRAMING)
    }

    /// Queue the transaction, and return the octets it takes in the
    /// journal; or queue nothing, when one of its entries is one the
    /// journal cannot keep, when it holds no entry, or when it is longer
    /// than one transaction may be. A family that refuses such a change
    /// refuses it here, before its writer sees it: what this queues, the
    /// codec builds.
    pub(crate) fn end(self) -> Result<usize, NotQueued> {
        if self.unfit {
            return Err(NotQueued::Entry);
        }
        if self.pending.open_entries() == 0 {
            return Err(NotQueued::Empty);
        }
        let octets = self.octets();
        if octets > journal::MAX_TRANSACTION_LEN {
            return Err(NotQueued::TooLong);
        }
        self.pending.end_transaction();
        // Nothing for the drop to take back.
        let mut ended = self;
        ended.arena = ended.pending.arena.len();
        ended.octets = ended.pending.octets;
        Ok(octets)
    }
}

impl Drop for Building<'_> {
    fn drop(&mut self) {
        // An entry that was not queued may have left its octets.
        if self.pending.octets != self.octets || self.pending.arena.len() != self.arena {
            self.pending.give_up(self.arena, self.octets);
        }
    }
}

/// What [`push`] made of a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Delta {
    /// The log is as it was handed over.
    Nothing,
    /// One transaction was queued, holding this many records.
    Pushed { records: u32 },
    /// The change is one no transaction can carry: nothing was queued,
    /// and only an image from memory brings storage up to the log.
    Unexpressible,
}

/// The number after `sequence_number`: 1 after 2^32 - 1, never 0.
fn next_sequence(sequence_number: u64) -> u64 {
    if sequence_number >= u64::from(u32::MAX) {
        1
    } else {
        sequence_number + 1
    }
}

/// Queue on `pending` the transaction that takes storage from `handed`,
/// the state last handed over, to `state`, the log as it is with the
/// records in `buffer`. `scratch` is space to encode a record in.
pub(crate) fn push<R: SnapshotRecord>(
    handed: &LogState,
    state: &LogState,
    buffer: &LogRecordBuffer<R>,
    pending: &mut Pending,
    scratch: &mut BytesMut,
) -> Delta {
    if state.buffer_size != handed.buffer_size {
        // A running log's Buffer_Size is fixed; a start journals a resize.
        return Delta::Unexpressible;
    }
    let taken = records_between(handed.total_record_count, state.total_record_count);
    let held = state.record_count;
    let Ok(new) = usize::try_from(taken) else {
        return Delta::Unexpressible;
    };
    if new > held {
        // Records came and went between two hooks: their contents are gone.
        return Delta::Unexpressible;
    }
    let unpurged = handed
        .record_count
        .saturating_add(new)
        .min(state.buffer_size as usize);
    let purged = held != unpurged;
    if purged && held != new {
        // After a purge a log holds only what it took since. Anything else
        // is a buffer replaced under the store.
        return Delta::Unexpressible;
    }
    let (arena, octets) = (pending.arena.len(), pending.octets);
    if purged {
        pending.push(Queued::Purge, 1);
    }
    let mut sequence_number = u64::from(handed.total_record_count);
    for record in buffer.records().range(held - new..) {
        sequence_number = next_sequence(sequence_number);
        scratch.clear();
        if record.encode(scratch).is_err() || scratch.len() > journal::MAX_RECORD_LEN {
            pending.give_up(arena, octets);
            return Delta::Unexpressible;
        }
        let record = pending.keep(scratch);
        let length = 1 + 8 + 4 + record.len();
        pending.push(
            Queued::Append {
                sequence_number,
                record,
            },
            length,
        );
    }
    if !state.same_counts(handed) {
        pending.push(Queued::State(state.counts()), STATE_ENTRY_LEN);
    }
    if !state.same_settings(handed) {
        let Ok(settings) = codec::encode_settings(&state.settings()) else {
            pending.give_up(arena, octets);
            return Delta::Unexpressible;
        };
        if settings.len() > journal::MAX_RECORD_LEN {
            pending.give_up(arena, octets);
            return Delta::Unexpressible;
        }
        let settings = pending.keep(&settings);
        let length = 1 + 4 + settings.len();
        pending.push(Queued::Settings(settings), length);
    }
    if pending.open_entries() == 0 {
        return Delta::Nothing;
    }
    pending.end_transaction();
    Delta::Pushed { records: taken }
}
