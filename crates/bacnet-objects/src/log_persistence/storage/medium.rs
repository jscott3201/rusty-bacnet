//! What a backend supplies to the [engine](super::engine): the single
//! steps a storage is made of, on files, on memory, or on memory that
//! fails and crashes on request.

use crate::prelude::*;
use bacnet_types::error::Error;

use super::{LogPart, WriterExclusion};

/// What holds a damaged copy's name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CopyKind {
    /// A copy: a regular file under a copy's name.
    Copy,
    /// A copy that was being written when the storage stopped: never a
    /// copy, and removed before the next one is kept.
    Partial,
    /// Anything else under a copy's name (a directory, a link): its number
    /// is passed over, and it is neither counted nor removed. Only a
    /// directory can hold one, so only the file backend makes it.
    #[cfg_attr(not(any(test, feature = "std")), allow(dead_code))]
    Other,
}

/// A damaged journal copy a medium holds, or what stands in one's place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DamagedCopy {
    /// Its number.
    pub(super) number: u32,
    /// What it is.
    pub(super) kind: CopyKind,
}

/// Something a medium may want to log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Event {
    /// The log opened with this many damaged journal copies kept.
    DamagedCopies(usize),
    /// A damaged journal copy was kept under this number.
    Kept(u32),
    /// A damaged journal copy, or the leftover of one, could not be
    /// removed; it stays.
    NotRemoved(u32),
    /// A copy holds the highest number there is, so no further copy can
    /// be kept until it is taken away.
    NumbersSpent,
}

/// The steps a storage is made of. Each one does a single thing to one
/// part; the engine alone decides their order.
pub(super) trait Medium: Send {
    /// Take the log's exclusive lock, or say who holds it; and say how
    /// the medium keeps a second writer out while it holds it.
    fn take_lock(&mut self) -> Result<WriterExclusion, Error>;
    /// Let the lock go.
    fn release_lock(&mut self);
    /// The part's length, without reading it; `None` when the part does
    /// not exist. Something that is no part (a link, a directory) under
    /// its name is an error.
    fn len(&mut self, part: LogPart) -> Result<Option<u64>, Error>;
    /// Fill `buffer` from `offset` of the part: how many octets there
    /// were, none for a part that does not exist.
    fn read(&mut self, part: LogPart, offset: usize, buffer: &mut [u8]) -> Result<usize, Error>;
    /// Let go of whatever the medium holds open for reading.
    fn done_reading(&mut self) {}
    /// Create the part, empty. Fails if it exists.
    fn create(&mut self, part: LogPart) -> Result<(), Error>;
    /// Write `octets` at `offset` of a part that exists.
    fn write_at(&mut self, part: LogPart, offset: usize, octets: &[u8]) -> Result<(), Error>;
    /// Write `octets` at the end of a part that exists.
    fn append(&mut self, part: LogPart, octets: &[u8]) -> Result<(), Error>;
    /// Cut a part that exists to `len` octets.
    fn set_len(&mut self, part: LogPart, len: usize) -> Result<(), Error>;
    /// Make the part's octets and length durable.
    fn sync(&mut self, part: LogPart) -> Result<(), Error>;
    /// Make the names of the parts created so far durable, where the
    /// medium can.
    fn sync_names(&mut self) -> Result<(), Error>;
    /// Let go of whatever the medium holds open for writing the part. The
    /// engine calls it only once a sync has covered what was written, or
    /// after a failure.
    fn close(&mut self, part: LogPart);
    /// The damaged journal copies kept, and what else holds such a name.
    fn damaged(&mut self) -> Result<Vec<DamagedCopy>, Error>;
    /// Keep the journal's first `most` octets as damaged copy `number`,
    /// whole and durable or not at all. `false` when something has that
    /// number already: nothing is replaced.
    fn keep_damaged(&mut self, number: u32, most: usize) -> Result<bool, Error>;
    /// Remove the damaged copy, or the leftover, `copy`.
    fn remove_damaged(&mut self, copy: DamagedCopy) -> Result<(), Error>;
    /// `error`, saying which log it is about.
    fn located(&self, error: Error) -> Error {
        error
    }
    /// Log `event`, if the medium logs.
    fn report(&self, event: Event) {
        let _ = event;
    }
}

/// [`LogStorage`](super::LogStorage) for a backend that is an
/// [`Engine`](super::engine::Engine) in a public wrapper.
macro_rules! engine_storage {
    ($storage:ty) => {
        impl $crate::log_persistence::storage::LogStorage for $storage {
            fn open(
                &self,
                blank_journal: &[u8; $crate::snapshot::journal::TRANSACTIONS_OFFSET],
                limits: $crate::log_persistence::storage::LogLimits,
            ) -> Result<$crate::log_persistence::storage::LogOpened, bacnet_types::error::Error>
            {
                self.0.open(blank_journal, limits)
            }

            fn read(
                &self,
                part: $crate::log_persistence::storage::LogPart,
                offset: usize,
                buffer: &mut [u8],
            ) -> Result<usize, bacnet_types::error::Error> {
                self.0.read(part, offset, buffer)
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

            fn begin_image(&self, spare: usize) -> Result<(), bacnet_types::error::Error> {
                self.0.begin_image(spare)
            }

            fn write_image(&self, chunk: &[u8]) -> Result<(), bacnet_types::error::Error> {
                self.0.write_image(chunk)
            }

            fn finish_image(&self) -> Result<(), bacnet_types::error::Error> {
                self.0.finish_image()
            }

            fn abandon_image(&self) -> Result<(), bacnet_types::error::Error> {
                self.0.abandon_image()
            }

            fn empty_journal(
                &self,
                mark: &[u8; $crate::snapshot::journal::MARK_LEN],
            ) -> Result<(), bacnet_types::error::Error> {
                self.0.empty_journal(mark)
            }

            fn keep_damaged(&self, most: usize) -> Result<(), bacnet_types::error::Error> {
                self.0.keep_damaged(most)
            }

            fn close(&self) {
                self.0.close();
            }
        }
    };
}
pub(super) use engine_storage;
