//! Storage for a log kept as an image and a journal (#2921): the
//! [`LogStorage`] trait, the file backend (`FileLogStorage`, with std)
//! and a backend that keeps everything in memory ([`MemoryLogStorage`]).
//! The Trend Log, Trend Log Multiple and Event Log keep themselves in it
//! (see [`log_persistence`](super)). The design is
//! `docs/design/log-append-persistence.md`; its §9 is this trait, its
//! "As built (PR 3)" section holds each choice made here and its "As
//! built (PR 4)" section how the logs use it.
//!
//! # What a log keeps
//!
//! Two image slots and a journal, all octets to the storage: the image's
//! format belongs to the log, the journal's to
//! [`snapshot::journal`](crate::snapshot::journal). The log writes a new
//! image only to the slot that does not hold its newest valid one, and
//! appends its changes to the journal in between. Folding the journal into
//! a new image (a checkpoint) is an image written in parts
//! ([`begin_image`](LogStorage::begin_image),
//! [`write_image`](LogStorage::write_image),
//! [`finish_image`](LogStorage::finish_image)) and then
//! [`empty_journal`](LogStorage::empty_journal), in that order: the journal
//! is emptied only once the image that replaces it is durable. An image
//! given up part way ([`abandon_image`](LogStorage::abandon_image)) leaves
//! its slot empty.
//!
//! # Bounds
//!
//! No call returns a part whole: [`read`](LogStorage::read) fills the
//! caller's buffer from an offset, so a device never holds two slots and a
//! journal at once and the storage allocates nothing a file's length
//! decides. [`LogLimits`] caps what a slot and the journal may hold; a
//! part found longer than its cap is not read at all.
//!
//! # A refusal and a failure
//!
//! A call can stop in two ways. It is **refused** when it asks for
//! something the storage will not do: an argument out of range, an append
//! or an image past its cap, a call out of order. A refusal touches
//! nothing and changes nothing: the storage is as usable as before. It
//! **fails** when a step on the medium returned an error. Nothing can undo
//! a failed sync or a write that stopped part way, so a storage that has
//! failed takes no [`append`](LogStorage::append),
//! [`sync`](LogStorage::sync) or [`cut_journal`](LogStorage::cut_journal)
//! until an image has been begun and finished after the failure and the
//! journal emptied after it, in that order; until that image is finished it
//! will not empty the journal either, since that would drop changes no
//! image holds. An image in progress when a call fails is given up.
//! [`read`](LogStorage::read) and [`keep_damaged`](LogStorage::keep_damaged)
//! change neither a slot nor the journal, so their errors are the caller's
//! to weigh and never count as a failure. The backends here keep these
//! rules themselves; an application's own backend must too.
//!
//! # Order, and what a crash leaves
//!
//! Every backend here runs one engine, so they take the same steps in the
//! same order:
//!
//! | Call | Steps |
//! | --- | --- |
//! | [`open`](LogStorage::open) | take the lock, and say how it keeps other writers out; measure the three parts; create each slot that is missing, empty, and synchronize it; for a log with no image, create the journal with its header and a zero mark and synchronize it; synchronize the directory |
//! | [`append`](LogStorage::append) | write at the journal's end |
//! | [`sync`](LogStorage::sync) | synchronize the journal |
//! | [`cut_journal`](LogStorage::cut_journal) | truncate the journal; synchronize it |
//! | [`begin_image`](LogStorage::begin_image) | truncate the slot |
//! | [`write_image`](LogStorage::write_image) | write the part after the last |
//! | [`finish_image`](LogStorage::finish_image) | synchronize the slot |
//! | [`abandon_image`](LogStorage::abandon_image) | truncate the slot; synchronize it |
//! | [`empty_journal`](LogStorage::empty_journal) | write the header and the mark at the journal's start; truncate after them; synchronize the journal |
//! | [`keep_damaged`](LogStorage::keep_damaged) | copy the journal under the next free number, whole or not at all; remove the oldest but the first while more than eight are kept |
//! | [`close`](LogStorage::close) | empty the slot of an image in progress, let go of every file held open, then of the lock |
//!
//! No name the log writes under is made after it is opened, with two
//! exceptions that each end in a directory sync of their own: a damaged
//! copy, and a journal that went missing beside an image, which
//! `empty_journal` makes again. The journal is never renamed. Nothing the
//! storage holds open for writing is let go with octets no sync has
//! covered, except when a call fails, after which only a new image and an
//! emptied journal count.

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

use bacnet_types::error::Error;

use crate::snapshot::journal::{MARK_LEN, TRANSACTIONS_OFFSET};

mod engine;
#[cfg(any(test, feature = "test-support"))]
mod fault;
#[cfg(feature = "std")]
mod file;
#[cfg(feature = "std")]
mod lock;
mod medium;
mod memory;

#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub use fault::{CrashState, Faults, FaultyLogStorage};
#[cfg(all(test, feature = "std"))]
pub(crate) use file::without_os_locks;
#[cfg(feature = "std")]
pub use file::{FileLogPaths, FileLogStorage};
pub use memory::{MemoryLogFiles, MemoryLogStorage};

/// The most damaged journal copies a storage keeps: the first ever made
/// and the seven most recent.
pub const MAX_DAMAGED_COPIES: usize = 8;

/// The most octets any [`LogLimits`] allows a slot or a journal: the
/// largest image a log of this crate writes.
pub const MAX_PART_LEN: usize = super::codec::MAX_SNAPSHOT_BYTES;

/// One of the three things a log keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogPart {
    /// Image slot 0.
    Slot0,
    /// Image slot 1.
    Slot1,
    /// The journal.
    Journal,
}

impl LogPart {
    /// Every part, in [`index`](Self::index) order.
    pub(crate) const ALL: [Self; 3] = [Self::Slot0, Self::Slot1, Self::Journal];

    /// Image slot `index`, for 0 and 1.
    pub const fn slot(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Slot0),
            1 => Some(Self::Slot1),
            _ => None,
        }
    }

    /// The part's place in an array of the three.
    pub(crate) const fn index(self) -> usize {
        match self {
            Self::Slot0 => 0,
            Self::Slot1 => 1,
            Self::Journal => 2,
        }
    }

    /// The part's name in a trace of steps.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Slot0 => "slot0",
            Self::Slot1 => "slot1",
            Self::Journal => "journal",
        }
    }
}

/// The most octets a log lets a slot and its journal hold. A storage
/// writes nothing past them and reads no part that is longer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogLimits {
    slot: usize,
    journal: usize,
}

impl LogLimits {
    /// Limits of `slot` octets for an image and `journal` for the journal.
    /// Each is at most [`MAX_PART_LEN`], so no value means "anything"; a
    /// slot holds at least one octet and a journal at least its header
    /// and mark. Anything else is [`Error::InvalidConfig`].
    pub fn new(slot: usize, journal: usize) -> Result<Self, Error> {
        if !(1..=MAX_PART_LEN).contains(&slot) {
            return Err(Error::invalid_config(
                "log storage slot limit is from 1 octet to the largest image",
            ));
        }
        if !(TRANSACTIONS_OFFSET..=MAX_PART_LEN).contains(&journal) {
            return Err(Error::invalid_config(
                "log storage journal limit is from the header and mark to the largest image",
            ));
        }
        Ok(Self { slot, journal })
    }

    /// The most octets an image slot holds.
    pub const fn slot(&self) -> usize {
        self.slot
    }

    /// The most octets the journal holds.
    pub const fn journal(&self) -> usize {
        self.journal
    }

    /// The limit of `part`.
    pub const fn of(&self, part: LogPart) -> usize {
        match part {
            LogPart::Slot0 | LogPart::Slot1 => self.slot,
            LogPart::Journal => self.journal,
        }
    }
}

/// How many octets each part held when the log was opened, before the
/// open created anything: zero for a part that was missing or empty. A
/// length above its limit means a part that will not be read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LogLengths {
    /// The two image slots.
    pub slots: [u64; 2],
    /// The journal.
    pub journal: u64,
}

/// How a storage keeps a second writer out of the log it opened, as
/// [`open`](LogStorage::open) reports it. Every backend says which; there
/// is no default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriterExclusion {
    /// The storage holds a lock that refuses any second opener, in this
    /// process or another, for as long as it is open: the file backend
    /// on a file system with file locks.
    Locked,
    /// Nothing but this storage can write the medium, by the device's
    /// design: a flash region only this firmware programs, say.
    SingleWriter,
    /// Nothing keeps a second writer out: the file backend on a file
    /// system without file locks, opened under
    /// [`LockPolicy::WarnIfUnsupported`]. Two writers would interleave
    /// their changes in the journal, and a start would read that as
    /// damage.
    None,
}

/// What a log does with storage that cannot keep a second writer out
/// ([`WriterExclusion::None`]): the file backend on a file system that
/// has no file locks (some network and FUSE mounts), or an application's
/// own backend that says so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockPolicy {
    /// Refuse to open it, with [`Error::InvalidConfig`]. The file backend
    /// refuses as it opens; the Audit Log refuses any other backend that
    /// reports [`WriterExclusion::None`].
    Require,
    /// Open it, with a warning: the file backend still refuses a second
    /// storage in this process, but not another process.
    WarnIfUnsupported,
}

/// What [`open`](LogStorage::open) found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogOpened {
    /// The parts' lengths before the open created anything.
    pub lengths: LogLengths,
    /// How the storage keeps a second writer out while it is open.
    pub exclusion: WriterExclusion,
}

/// Application-owned storage for one log: two image slots and a journal.
///
/// The log calls [`open`](Self::open) once, on the thread that builds it,
/// and one call at a time from then on: the reads and repairs of its
/// start on that same thread, and every later call from its writer. See the [module](self) for the order of the
/// steps each call takes, and for the difference between a call that is
/// refused and one that fails.
///
/// On a device with flash, `append` programs the next free octets of a
/// journal region, an image is erased by `begin_image` and programmed part
/// by part, and `empty_journal` erases the journal's region and programs
/// its first octets again. Erased flash reads as the journal's end.
///
/// An implementation must not own the log it serves, or the database
/// holding it: the log's writer thread calls it, and dropping the log
/// there would wait for that same thread to end, forever.
pub trait LogStorage: Send + Sync {
    /// Open the log's storage, once, say what it holds, and say how it
    /// keeps other writers out.
    ///
    /// The call takes the storage's lock, so that no second opener (in
    /// this process or another) can write the same log, and creates what
    /// is missing: each slot, empty, and for a log that has no image a
    /// journal holding `blank_journal`, the header and zero mark of
    /// [`new_journal`](crate::snapshot::journal::new_journal). The lengths
    /// it returns are those it found before creating anything. A call that
    /// fails holds no lock afterwards and may be made again; a second call
    /// after one that succeeded is refused.
    ///
    /// The [`WriterExclusion`] it returns is the storage's own statement:
    /// a backend that cannot keep a second writer out says
    /// [`WriterExclusion::None`], and the log decides what to do with that
    /// ([`LockPolicy`]): the Trend Log, Trend Log Multiple and Event Log
    /// warn and open, and the Audit Log refuses unless the application
    /// allowed it.
    fn open(
        &self,
        blank_journal: &[u8; TRANSACTIONS_OFFSET],
        limits: LogLimits,
    ) -> Result<LogOpened, Error>;

    /// Fill `buffer` with `part`'s octets from `offset` on, and say how
    /// many there were: fewer than the buffer holds only at the part's
    /// end, and none past it or for a part that does not exist. A part
    /// longer than its limit is refused, by its length, before any octet
    /// is read. An error here is not a failed call.
    fn read(&self, part: LogPart, offset: usize, buffer: &mut [u8]) -> Result<usize, Error>;

    /// Write `transactions` at the journal's end. They are durable only
    /// after [`sync`](Self::sync). Refused when the journal would pass its
    /// limit, and after a failed call.
    fn append(&self, transactions: &[u8]) -> Result<(), Error>;

    /// Make every append so far durable. Refused after a failed call.
    fn sync(&self) -> Result<(), Error>;

    /// Drop the journal's octets from `len` on and make that, and every
    /// append before it, durable: how a start cuts off a transaction that
    /// was never written whole. `len` lies between the end of the mark and
    /// the journal's length. A medium that cannot shorten its journal
    /// (flash) returns an error; the log then writes an image and empties
    /// the journal, as after any failed call.
    fn cut_journal(&self, len: usize) -> Result<(), Error>;

    /// Start an image in slot `spare` (0 or 1), which is emptied first.
    /// The log names the slot that does not hold its newest valid image:
    /// the other is never touched. Refused while an image is in progress,
    /// for the slot of the last image this storage finished (the newest),
    /// and after a failed call once its image is finished, until the
    /// journal has been emptied.
    fn begin_image(&self, spare: usize) -> Result<(), Error>;

    /// Write the next part of the image begun. Appends and syncs may come
    /// between the parts. A part that would take the image past the slot's
    /// limit is refused and the image is given up, as by
    /// [`abandon_image`](Self::abandon_image): it cannot be finished.
    fn write_image(&self, chunk: &[u8]) -> Result<(), Error>;

    /// Make the image begun durable. Until this returns the slot holds no
    /// image: the log's own checksum fails on part of one. An image with
    /// no octets is refused.
    fn finish_image(&self) -> Result<(), Error>;

    /// Give up the image begun, leaving its slot empty, and make that
    /// durable. With no image in progress it does nothing.
    fn abandon_image(&self) -> Result<(), Error>;

    /// Put `mark` after the journal's header, drop everything after it,
    /// and make that durable, without giving the journal a new name: the
    /// octets are rewritten where they are. Refused while an image is in
    /// progress, and after a failed call until an image has been finished.
    fn empty_journal(&self, mark: &[u8; MARK_LEN]) -> Result<(), Error>;

    /// Keep a copy of the journal's first `most` octets as it stands,
    /// under a number no copy kept has had, for whoever looks into the
    /// damage; a journal with no octets is not copied, and one longer
    /// than the journal's limit is refused by its length. A copy is kept
    /// whole or not at all. At most [`MAX_DAMAGED_COPIES`] stay: the first
    /// ever made and the seven most recent. An error here is not a failed
    /// call: the journal and the slots are as they were, and what a log
    /// does without its copy is the log's choice.
    fn keep_damaged(&self, most: usize) -> Result<(), Error>;

    /// Let go of the storage for good: give up its lock and whatever it
    /// holds open, so that another storage can open the same log at once,
    /// whoever still holds a handle on this one. An image in progress is
    /// given up, its slot emptied as far as the medium allows, so that
    /// the next start finds no part of an image there. Every later call,
    /// [`open`](Self::open) included, is refused. Calling it again does
    /// nothing. A log calls it when it lets go of its storage (at its
    /// server's stop, or when it is dropped), after the last call it
    /// makes; an append no sync has covered by then was promised nothing.
    fn close(&self);
}

#[cfg(test)]
mod bound_tests;
#[cfg(test)]
mod close_tests;
#[cfg(test)]
mod crash_tests;
#[cfg(test)]
mod damaged_tests;
// std: these open real files.
#[cfg(all(test, feature = "std"))]
mod file_tests;
#[cfg(test)]
mod gate_tests;
// std: these make links and directories.
#[cfg(all(test, feature = "std"))]
mod link_tests;
// std: these start a second process.
#[cfg(all(test, feature = "std"))]
mod lock_tests;
#[cfg(test)]
mod model_tests;
#[cfg(test)]
mod tests;
