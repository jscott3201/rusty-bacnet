//! Storage for a log kept as an image and a journal (#2921): the
//! [`LogStorage`] trait, the file backend (`FileLogStorage`, with std)
//! and a backend that keeps everything in memory ([`MemoryLogStorage`]).
//! Nothing calls it yet: the logs still save through
//! [`LogPersistence`](super::LogPersistence). The design is
//! `docs/design/log-append-persistence.md`; its "As built (PR 3)" section
//! holds each choice made here.
//!
//! # What a log keeps
//!
//! Two image slots and a journal, all octets to the storage: the image's
//! format belongs to the log, the journal's to
//! [`snapshot::journal`](crate::snapshot::journal). The log writes a new
//! image only to the slot that does not hold its newest valid one, and
//! appends its changes to the journal in between. Folding the journal into
//! a new image (a checkpoint) is [`write_image`](LogStorage::write_image)
//! and then [`empty_journal`](LogStorage::empty_journal), in that order:
//! the journal is emptied only once the image that replaces it is durable.
//!
//! # After a failed call
//!
//! Nothing can undo a failed sync or a write that stopped part way, so a
//! storage that has returned an error takes no [`append`](LogStorage::append)
//! and no [`sync`](LogStorage::sync) until an image has been written and
//! the journal emptied after it, in that order. Until an image has been
//! written it will not empty the journal either, since that would drop
//! changes no image holds. The backends here keep this rule themselves; an
//! application's own backend must too.
//!
//! # Order, and what a crash leaves
//!
//! Every backend here runs one engine, so they take the same steps in the
//! same order:
//!
//! | Call | Steps |
//! | --- | --- |
//! | first [`load`](LogStorage::load) | take the lock; read the three parts; create each slot that is missing, empty, and synchronize it; for a log with no image, create the journal with its header and a zero mark and synchronize it; synchronize the directory |
//! | [`append`](LogStorage::append) | write at the journal's end |
//! | [`sync`](LogStorage::sync) | synchronize the journal |
//! | [`cut_journal`](LogStorage::cut_journal) | truncate the journal; synchronize it |
//! | [`write_image`](LogStorage::write_image) | truncate the slot; write the image; synchronize the slot |
//! | [`empty_journal`](LogStorage::empty_journal) | write the header and the mark at the journal's start; truncate after them; synchronize the journal |
//! | [`keep_damaged`](LogStorage::keep_damaged) | read the journal; publish the copy under the next free number; remove the oldest but the first while more than eight are kept |
//!
//! No name the log writes under is made after the first load, with two
//! exceptions that each end in a directory sync of their own: a damaged
//! copy, and a journal that went missing beside an image, which
//! `empty_journal` makes again. The journal is never renamed.

// Storage is what a start reads after a crash, and its paths and octets
// are not this module's to trust: nothing here may panic. No unchecked
// index or slice, no unwrap, expect, panic! or unreachable!, and no
// arithmetic that can overflow. Tests may do all of these.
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
use bacnet_types::error::Error;

use crate::snapshot::journal::{MARK_LEN, TRANSACTIONS_OFFSET};

mod engine;
#[cfg(any(test, feature = "test-support"))]
mod fault;
#[cfg(feature = "std")]
mod file;
mod memory;

#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub use fault::{CrashState, Faults, FaultyLogStorage};
#[cfg(feature = "std")]
pub use file::{FileLogPaths, FileLogStorage};
pub use memory::{MemoryLogFiles, MemoryLogStorage};

/// The most damaged journal copies a storage keeps: the first ever made
/// and the seven most recent.
pub const MAX_DAMAGED_COPIES: usize = 8;

/// What a storage holds for one log, as stored: nothing is decoded or
/// checked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StoredLog {
    /// The two image slots; `None` for one that is missing or empty. A slot
    /// longer than the load's cap holds one octet more than the cap, so it
    /// fails the image's own length check.
    pub slots: [Option<Vec<u8>>; 2],
    /// The journal; `None` for one that is missing or empty. One longer
    /// than the cap is cut the same way.
    pub journal: Option<Vec<u8>>,
}

/// Application-owned storage for one log: two image slots and a journal.
///
/// The log calls [`load`](Self::load) once as it opens, and then every
/// method from its writer, one call at a time. See the
/// [module](self) for the order of the steps each call takes and for what
/// a failed call means.
///
/// On a device with flash, `append` programs the next free octets of a
/// journal region, `write_image` erases and programs an image region, and
/// `empty_journal` erases the journal's region and programs its first
/// octets again. Erased flash reads as the journal's end.
///
/// An implementation must not own the log it serves, or the database
/// holding it: the log's writer thread calls it, and dropping the log
/// there would wait for that same thread to end, forever.
pub trait LogStorage: Send + Sync {
    /// Both slots and the journal, as stored.
    ///
    /// The first call takes the storage's lock, so that no second opener
    /// (in this process or another) can write the same log, and creates
    /// what is missing: each slot, empty, and for a log that has no image
    /// a journal holding `blank_journal`, the header and zero mark of
    /// [`new_journal`](crate::snapshot::journal::new_journal). What it
    /// returns is what it found before creating anything. A call that
    /// fails holds no lock afterwards. Later calls read again, for a
    /// checkpoint.
    ///
    /// `max_len` is the most octets the log will accept in a slot or in
    /// the journal: no part is read past one octet more.
    fn load(
        &self,
        blank_journal: &[u8; TRANSACTIONS_OFFSET],
        max_len: usize,
    ) -> Result<StoredLog, Error>;

    /// Write `transactions` at the journal's end. They are durable only
    /// after [`sync`](Self::sync). Refused after a failed call, and when
    /// the journal would pass the load's `max_len`.
    fn append(&self, transactions: &[u8]) -> Result<(), Error>;

    /// Make every append so far durable. Refused after a failed call.
    fn sync(&self) -> Result<(), Error>;

    /// Drop the journal's octets from `len` on and make that durable: how
    /// a start cuts off a transaction that was never written whole. `len`
    /// lies between the end of the mark and the journal's length. A medium
    /// that cannot shorten its journal (flash) returns an error; the log
    /// then writes an image and empties the journal, as after any failed
    /// call.
    fn cut_journal(&self, len: usize) -> Result<(), Error>;

    /// Write `image` whole to slot `spare` (0 or 1) and make it durable.
    /// The log names the slot that does not hold its newest valid image; a
    /// call that fails may leave that slot holding no image, and never
    /// touches the other.
    fn write_image(&self, spare: usize, image: &[u8]) -> Result<(), Error>;

    /// Put `mark` after the journal's header, drop everything after it,
    /// and make that durable, without giving the journal a new name: the
    /// octets are rewritten where they are. Refused after a failed call
    /// until an image has been written.
    fn empty_journal(&self, mark: &[u8; MARK_LEN]) -> Result<(), Error>;

    /// Keep a copy of the journal as it stands, under a number no copy
    /// has had, for whoever looks into the damage; a journal with no
    /// octets is not copied. At most [`MAX_DAMAGED_COPIES`] stay: the
    /// first ever made and the seven most recent.
    fn keep_damaged(&self) -> Result<(), Error>;
}

#[cfg(test)]
mod crash_tests;
#[cfg(test)]
mod damaged_tests;
// std: these open real files.
#[cfg(all(test, feature = "std"))]
mod file_tests;
// std: these start a second process.
#[cfg(all(test, feature = "std"))]
mod lock_tests;
#[cfg(test)]
mod tests;
