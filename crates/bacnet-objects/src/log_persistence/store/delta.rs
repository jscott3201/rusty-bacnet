//! What a log hands its writer: the difference between the log as it is
//! and the state it last handed over, as the entries of one journal
//! transaction.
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
        sequence_number: u32,
        record: Range<usize>,
    },
    Purge,
    State(journal::LogState),
    Settings(Range<usize>),
}

/// The transactions queued for the writer, in order: entries, the octets
/// they borrow, and where each transaction ends.
#[derive(Debug, Default)]
pub(crate) struct Pending {
    arena: Vec<u8>,
    entries: Vec<Queued>,
    /// For each transaction, the index one past its last entry.
    ends: Vec<usize>,
    /// The octets the transactions take in a journal, each framed alone.
    octets: usize,
}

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

    fn open_entries(&self) -> usize {
        self.entries.len() - self.ends.last().copied().unwrap_or(0)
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
        self.octets += journal::TRANSACTION_HEADER_LEN + journal::TRANSACTION_TRAILER_LEN;
        self.ends.push(self.entries.len());
    }

    /// Drop the entries pushed since the last transaction ended.
    fn give_up(&mut self, arena: usize, octets: usize) {
        self.entries
            .truncate(self.ends.last().copied().unwrap_or(0));
        self.arena.truncate(arena);
        self.octets = octets;
    }

    /// Every queued entry, in order, as the journal's codec takes it. The
    /// writer puts them all in one transaction: each queued transaction
    /// ends at a state the log served, so their run does too.
    pub(crate) fn entries(&self) -> impl Iterator<Item = Entry<'_>> {
        self.entries.iter().map(|entry| match entry {
            Queued::Append {
                sequence_number,
                record,
            } => Entry::Append {
                sequence_number: u64::from(*sequence_number),
                record: self.arena.get(record.clone()).unwrap_or_default(),
            },
            Queued::Purge => Entry::Purge,
            Queued::State(state) => Entry::State(*state),
            Queued::Settings(settings) => {
                Entry::Settings(self.arena.get(settings.clone()).unwrap_or_default())
            }
        })
    }

    /// Total_Record_Count after the last queued record, if any is queued.
    pub(crate) fn last_sequence_number(&self) -> Option<u32> {
        self.entries.iter().rev().find_map(|entry| match entry {
            Queued::Append {
                sequence_number, ..
            } => Some(*sequence_number),
            _ => None,
        })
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
fn next_sequence(sequence_number: u32) -> u32 {
    if sequence_number == u32::MAX {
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
    let mut sequence_number = handed.total_record_count;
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
