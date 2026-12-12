//! The log journal (`RBLOGJ01`, #2921): the octets of the file a durable
//! log will append its changes to between two images, and their replay.
//! Nothing writes or reads one yet; the storage and the logs that do
//! follow. The design is `docs/design/log-append-persistence.md`, whose
//! "As built" section holds every octet-level choice made here.
//!
//! This module works on octets alone: it opens no file, and replay
//! allocates nothing. It needs only `alloc`, for the buffer a transaction
//! is built in.
//!
//! # Layout
//!
//! Every integer is big-endian. A journal is a header, a checkpoint mark
//! and then transactions, end to end.
//!
//! | Part | Octets | Fields |
//! | --- | --- | --- |
//! | Header | 18, at 0 | [`MAGIC`] (8), [`VERSION`] (2), the object identifier (4), a CRC-32 of those 14 (4). Written once |
//! | Mark | 24, at [`MARK_OFFSET`] | the generation of the image the journal follows (8), that image's Total_Record_Count (8), a CRC-32 of those 16 (4), four octets of zero. All zero until the first image; rewritten each time the journal is emptied |
//! | Transaction | 20 and its body, from [`TRANSACTIONS_OFFSET`] | body length (4), transaction number (8), a CRC-32 of those 12 (4), the body, a CRC-32 of everything before it in the transaction (4) |
//!
//! A body is one or more entries, each a kind octet and its payload:
//!
//! | Kind | Entry | Payload |
//! | --- | --- | --- |
//! | 1 | [`Entry::Append`] | sequence number (8), record length (4), the record |
//! | 2 | [`Entry::Replace`] | sequence number (8), record length (4), the record |
//! | 3 | [`Entry::Purge`] | none |
//! | 4 | [`Entry::State`] | Buffer_Size (4), flags (1: bit 0 Enable, bit 1 Stop_When_Full), Total_Record_Count (8), Last_Notify_Record (8), the Records_Since_Notification base (8), Notification_Threshold (4) |
//! | 5 | [`Entry::Settings`] | length (4), the settings as the log's image encodes them |
//! | 6 | [`Entry::Receipt`] | completion time in Unix milliseconds (8), key length (4), the key |
//!
//! A record or settings payload is at most [`MAX_RECORD_LEN`] and a whole
//! transaction at most [`MAX_TRANSACTION_LEN`]. The checksum is the slots'
//! CRC-32: it finds accidents, not tampering.
//!
//! # Writing
//!
//! [`new_journal`] is the file a first open creates, [`Mark::encode`] the
//! mark an emptied journal gets, and [`TransactionBuilder`] the octets of
//! each transaction to append.
//!
//! # Replay
//!
//! [`LenientReplay`] is a start's: it steps over the transactions the
//! image already holds, hands out each one that follows on from it, and
//! stops at the journal's end, at a torn tail or at damage. Its
//! [`finish`](LenientReplay::finish) says which, where to cut, what else
//! in the file still verifies and where Total_Record_Count goes so that no
//! lost number is given to another record. [`StrictReplay`] is a
//! checkpoint's: the same walk, where anything but a sound journal ending
//! at the expected transaction and count is refused.
//!
//! Both keep the count, Buffer_Size and how many records are held, so they
//! refuse an Append out of sequence, a Replace of a record no longer held
//! and a State that moves the count. What needs the records themselves
//! (decoding one, the settings, a receipt's key against those held) is the
//! caller's, which reports an entry that doesn't fit with `refuse`.

// The journal is a file read back after a crash, or one somebody else
// wrote: nothing in it may make this module panic. No unchecked index or
// slice, no unwrap, expect, panic! or unreachable!, and no arithmetic that
// can overflow. Tests may do all of these.
#![deny(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unreachable,
    clippy::arithmetic_side_effects
)]
#![cfg_attr(
    test,
    allow(
        clippy::indexing_slicing,
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unreachable,
        clippy::arithmetic_side_effects
    )
)]

use crate::prelude::*;
use bacnet_types::primitives::ObjectIdentifier;

use super::PersistenceError;
use crate::durable::crc32;

mod entry;
mod frame;
mod replay;
mod search;

pub use entry::{Entries, Entry, LogState};
pub use replay::{
    Damage, DamageCause, Head, Image, LenientReplay, MarkState, Replayed, StrictReplay, Tail,
    Transaction,
};
pub use search::{TransactionsAfter, transactions_after};

/// The tag every journal starts with, whatever its version.
pub const MAGIC: [u8; 8] = *b"RBLOGJ01";
/// The format version this build writes and reads. Version 2 is reserved
/// for a keyed digest per transaction (#3061).
pub const VERSION: u16 = 1;
/// The octets of the header.
pub const HEADER_LEN: usize = 8 + 2 + 4 + 4;
/// Where the checkpoint mark starts.
pub const MARK_OFFSET: usize = HEADER_LEN;
/// The octets of the checkpoint mark.
pub const MARK_LEN: usize = 8 + 8 + 4 + 4;
/// Where the first transaction starts, and the length of an empty journal.
pub const TRANSACTIONS_OFFSET: usize = MARK_OFFSET + MARK_LEN;
// The mark is rewritten in place, and is taken as written whole or not at
// all: it must lie inside the first sector of any medium.
const _: () = assert!(TRANSACTIONS_OFFSET <= 512);
/// The octets of a transaction before its body: the body's length, the
/// transaction's number and their checksum.
pub const TRANSACTION_HEADER_LEN: usize = 4 + 8 + 4;
/// The octets of a transaction after its body: the whole checksum.
pub const TRANSACTION_TRAILER_LEN: usize = 4;
/// The most octets one record, or one settings payload, may take.
pub const MAX_RECORD_LEN: usize = 1024 * 1024;
/// The most octets one transaction may take, header and trailer included.
pub const MAX_TRANSACTION_LEN: usize = 4 * 1024 * 1024;
/// The most octets a transaction's body may take.
pub(crate) const MAX_BODY_LEN: usize =
    MAX_TRANSACTION_LEN - TRANSACTION_HEADER_LEN - TRANSACTION_TRAILER_LEN;
/// What a journal's error text is led by.
pub(crate) const WHAT: &str = "log journal";

/// The numbers a log gives its records: 1 up to the largest value of
/// Total_Record_Count, then 1 again, never 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SequenceCycle {
    /// The Trend Log, Trend Log Multiple and Event Log: up to 2^32 - 1.
    Unsigned32,
    /// The Audit Log: up to 2^64 - 1.
    Unsigned64,
}

impl SequenceCycle {
    /// The largest number, after which the next is 1.
    pub const fn last(self) -> u64 {
        match self {
            Self::Unsigned32 => u32::MAX as u64,
            Self::Unsigned64 => u64::MAX,
        }
    }

    /// Whether `number` is one a record can carry: 1 to [`last`](Self::last).
    pub const fn holds(self, number: u64) -> bool {
        number != 0 && number <= self.last()
    }

    /// The number after `count`: 1 after the largest, and after 0, the
    /// count of a log that has taken no record. `None` for a count past
    /// the largest, which no log holds.
    pub const fn next(self, count: u64) -> Option<u64> {
        if count > self.last() {
            None
        } else if count == self.last() {
            Some(1)
        } else {
            count.checked_add(1)
        }
    }

    /// How many numbers after `from` the number `to` comes, going forward
    /// round the cycle; from 0, how many records reach `to`. Zero when
    /// they are equal, and for a `to` no record can carry.
    pub const fn distance(self, from: u64, to: u64) -> u64 {
        if !self.holds(to) || from > self.last() {
            0
        } else if to >= from {
            to.wrapping_sub(from)
        } else {
            // `from` is above `to`, so neither subtraction wraps, and the
            // sum is below the cycle's length.
            self.last().wrapping_sub(from).wrapping_add(to)
        }
    }
}

/// The checkpoint mark: which image the journal follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    /// The generation of the image: the number of the last transaction
    /// folded into it. Never zero.
    pub generation: u64,
    /// That image's Total_Record_Count.
    pub total_record_count: u64,
}

impl Mark {
    /// The mark's 24 octets, as an emptied journal holds them after its
    /// header. Refuses a zero generation, which no image has.
    pub fn encode(&self) -> Result<[u8; MARK_LEN], PersistenceError> {
        if self.generation == 0 {
            return Err(refused("mark names generation 0"));
        }
        let mut mark = [0; MARK_LEN];
        let mut at = 0;
        put(&mut mark, &mut at, &self.generation.to_be_bytes());
        put(&mut mark, &mut at, &self.total_record_count.to_be_bytes());
        let checksum = crc32(mark.get(..at).unwrap_or_default());
        put(&mut mark, &mut at, &checksum.to_be_bytes());
        Ok(mark)
    }
}

/// The mark of a journal no image has been written for yet: all zero.
pub const ZERO_MARK: [u8; MARK_LEN] = [0; MARK_LEN];

/// The header of `object`'s journal.
pub fn header(object: ObjectIdentifier) -> [u8; HEADER_LEN] {
    let mut header = [0; HEADER_LEN];
    let mut at = 0;
    put(&mut header, &mut at, &MAGIC);
    put(&mut header, &mut at, &VERSION.to_be_bytes());
    put(&mut header, &mut at, &object.encode());
    let checksum = crc32(header.get(..at).unwrap_or_default());
    put(&mut header, &mut at, &checksum.to_be_bytes());
    header
}

/// The journal a first open creates for `object`: its header and a zero
/// mark, with no transaction.
pub fn new_journal(object: ObjectIdentifier) -> [u8; TRANSACTIONS_OFFSET] {
    let mut journal = [0; TRANSACTIONS_OFFSET];
    let mut at = 0;
    put(&mut journal, &mut at, &header(object));
    journal
}

/// Copy `field` into `octets` at `*at` and move `*at` past it. A field
/// that doesn't fit is left out: every caller's array is sized for its
/// fields, which the layout tests pin.
fn put(octets: &mut [u8], at: &mut usize, field: &[u8]) {
    let end = at.saturating_add(field.len());
    if let Some(room) = octets.get_mut(*at..end) {
        room.copy_from_slice(field);
    }
    *at = end;
}

/// An encode refusal, led by the format's name.
fn refused(detail: &'static str) -> PersistenceError {
    crate::snapshot::refused_on_encode(detail).in_format(WHAT)
}

/// The octets of one transaction, built entry by entry.
///
/// ```
/// use bacnet_objects::snapshot::journal::{Entry, TransactionBuilder};
///
/// let mut transaction = TransactionBuilder::new(7);
/// transaction.push(&Entry::Append { sequence_number: 41, record: &[0x0e, 0x0f] })?;
/// let octets = transaction.finish()?;
/// assert_eq!(octets.len(), 16 + 1 + 8 + 4 + 2 + 4);
/// # Ok::<(), bacnet_types::error::PersistenceError>(())
/// ```
#[derive(Debug)]
pub struct TransactionBuilder {
    octets: Vec<u8>,
    start: usize,
    number: u64,
    entries: usize,
}

impl TransactionBuilder {
    /// A transaction numbered `number`, in a buffer of its own.
    pub fn new(number: u64) -> Self {
        Self::after(Vec::new(), number)
    }

    /// A transaction numbered `number`, written after what `octets` holds:
    /// several transactions built this way make one append.
    pub fn after(mut octets: Vec<u8>, number: u64) -> Self {
        let start = octets.len();
        octets.extend_from_slice(&[0; TRANSACTION_HEADER_LEN]);
        Self {
            octets,
            start,
            number,
            entries: 0,
        }
    }

    /// Add `entry`. Refuses, adding nothing, an entry the format can't
    /// keep (a record or settings past [`MAX_RECORD_LEN`], a sequence
    /// number of 0, a receipt key that is empty or past its cap) and one
    /// that would take the transaction past [`MAX_TRANSACTION_LEN`].
    pub fn push(&mut self, entry: &Entry<'_>) -> Result<(), PersistenceError> {
        let length = entry.checked_len()?;
        let body = self
            .octets
            .len()
            .saturating_sub(self.start)
            .saturating_sub(TRANSACTION_HEADER_LEN);
        if body.saturating_add(length) > MAX_BODY_LEN {
            return Err(refused("transaction exceeds the transaction cap"));
        }
        entry.put(&mut self.octets);
        self.entries = self.entries.saturating_add(1);
        Ok(())
    }

    /// The octets to append: what the buffer held before, then this
    /// transaction. Refuses a transaction with no entry and the number 0,
    /// which no transaction carries.
    pub fn finish(self) -> Result<Vec<u8>, PersistenceError> {
        let Self {
            mut octets,
            start,
            number,
            entries,
        } = self;
        if entries == 0 {
            return Err(refused("transaction holds no entry"));
        }
        if number == 0 {
            return Err(refused("transaction is numbered 0"));
        }
        let body = octets
            .len()
            .saturating_sub(start)
            .saturating_sub(TRANSACTION_HEADER_LEN);
        // `push` kept the body under the cap, which fits 32 bits.
        let length =
            u32::try_from(body).map_err(|_| refused("transaction exceeds the transaction cap"))?;
        let mut header = [0; TRANSACTION_HEADER_LEN];
        let mut at = 0;
        put(&mut header, &mut at, &length.to_be_bytes());
        put(&mut header, &mut at, &number.to_be_bytes());
        let checksum = crc32(header.get(..at).unwrap_or_default());
        put(&mut header, &mut at, &checksum.to_be_bytes());
        let end = start.saturating_add(TRANSACTION_HEADER_LEN);
        if let Some(room) = octets.get_mut(start..end) {
            room.copy_from_slice(&header);
        }
        let whole = crc32(octets.get(start..).unwrap_or_default());
        octets.extend_from_slice(&whole.to_be_bytes());
        Ok(octets)
    }
}

#[cfg(test)]
mod damage_tests;
#[cfg(test)]
mod edge_tests;
#[cfg(test)]
mod replay_tests;
#[cfg(test)]
mod sequence_tests;
#[cfg(test)]
mod tests;
