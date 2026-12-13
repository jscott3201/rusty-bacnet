//! The family of the Trend Log, the Trend Log Multiple and the Event Log
//! ([`ImageFamily`]): their image, and the one function that applies a
//! journal's entries to it.
//!
//! A start's replay and a checkpoint's both go through
//! [`Replaying::apply`], and the tests hold the live log's buffer to it:
//! what a log serves and what its journal replays to are the same state.
//!
//! These logs promise an append at their cadence, not when it is made, so
//! they take the sync markers and the hole rule, cut a torn tail, and
//! start with a warning when a damaged journal's copy cannot be kept
//! ([`Policy::AT_CADENCE`]).

use alloc::collections::VecDeque;
use core::marker::PhantomData;

use bacnet_types::error::PersistenceError;
use bacnet_types::primitives::ObjectIdentifier;

use super::family::{Apply, ImageFamily, Policy};
use crate::log_persistence::LogSnapshot;
use crate::log_persistence::codec::{self, LogSettings, SnapshotRecord};
use crate::prelude::*;
use crate::snapshot::journal::{self, Entry, Image, SequenceCycle};

/// The family of the logs whose records are `R`.
pub(crate) struct Logs<R>(PhantomData<fn() -> R>);

/// A count of the journal's, as these logs hold one: the codec holds it
/// to the cycle, which is 32 bits wide.
pub(crate) fn count(number: u64) -> u32 {
    u32::try_from(number).unwrap_or(u32::MAX)
}

impl<R: SnapshotRecord> ImageFamily for Logs<R> {
    type Snapshot = LogSnapshot<R>;
    type Replaying = Replaying<R>;

    const WHAT: &'static str = codec::WHAT;
    const SCHEMA_VERSION: u16 = codec::SCHEMA_VERSION;
    const MAX_IMAGE_OCTETS: usize = codec::MAX_SNAPSHOT_BYTES;
    const CYCLE: SequenceCycle = SequenceCycle::Unsigned32;
    // No floor of its own: a change too long for the journal goes into an
    // image from memory.
    const MIN_HARD_CAP: usize = 0;
    const POLICY: Policy = Policy::AT_CADENCE;

    fn encode(snapshot: &LogSnapshot<R>) -> Result<Vec<u8>, PersistenceError> {
        codec::encode(snapshot)
    }

    fn decode(octets: &[u8], object: ObjectIdentifier) -> Result<LogSnapshot<R>, PersistenceError> {
        codec::decode(octets, object)
    }

    fn generation(snapshot: &LogSnapshot<R>) -> u64 {
        snapshot.generation
    }

    fn set_generation(snapshot: &mut LogSnapshot<R>, generation: u64) {
        snapshot.generation = generation;
    }

    fn total_record_count(snapshot: &LogSnapshot<R>) -> u64 {
        u64::from(snapshot.total_record_count)
    }

    fn set_total_record_count(snapshot: &mut LogSnapshot<R>, total: u64) {
        snapshot.total_record_count = count(total);
    }

    fn replaying(image: LogSnapshot<R>) -> Replaying<R> {
        Replaying::of(image)
    }
}

/// One entry, decoded and checked, waiting for the rest of its
/// transaction.
enum Step<R> {
    Append(R),
    Purge,
    State(journal::LogState),
    Settings(LogSettings),
}

/// A log's state with a journal's transactions being applied to it.
pub(crate) struct Replaying<R> {
    /// Everything but the records.
    head: LogSnapshot<R>,
    /// The resident records, oldest first.
    records: VecDeque<R>,
    /// The steps of the transaction in hand; kept for its allocation.
    steps: Vec<Step<R>>,
}

/// The number after `sequence_number`: 1 after 2^32 - 1, never 0.
fn next_sequence(sequence_number: u32) -> u32 {
    if sequence_number == u32::MAX {
        1
    } else {
        sequence_number + 1
    }
}

impl<R: SnapshotRecord> Replaying<R> {
    /// Start from `image`, as its slot held it.
    fn of(mut image: LogSnapshot<R>) -> Self {
        let records = VecDeque::from(core::mem::take(&mut image.records));
        Self {
            head: image,
            records,
            steps: Vec::new(),
        }
    }
}

impl<R: SnapshotRecord> Apply for Replaying<R> {
    type Snapshot = LogSnapshot<R>;

    /// What the journal's codec needs to know of the image.
    fn image(&self) -> Image {
        Image {
            generation: self.head.generation,
            total_record_count: u64::from(self.head.total_record_count),
            buffer_size: self.head.buffer_size,
            held: u32::try_from(self.records.len()).unwrap_or(u32::MAX),
        }
    }

    /// Apply one transaction's `entries`, all of them or, when one does
    /// not fit a log, none: the label says why.
    ///
    /// The codec has checked the entries against the counts: each Append
    /// carries the next number, and a State the count as it stands. Here
    /// a record must decode, the settings too, and the state the
    /// transaction leaves must be one an image could hold. A log's
    /// journal holds no Replace and no Receipt, and never changes
    /// Buffer_Size: a start does that with an image. A Settings entry
    /// with no octets is a sync marker and changes nothing.
    fn apply<'a>(&mut self, entries: impl Iterator<Item = Entry<'a>>) -> Result<(), &'static str> {
        self.steps.clear();
        let mut changes_head = false;
        for entry in entries {
            let step = match entry {
                Entry::Append { record, .. } => match R::decode_at(record, 0) {
                    Ok((decoded, end)) if end == record.len() => Step::Append(decoded),
                    Ok(_) => return Err("record has octets after its end"),
                    Err(_) => return Err("record does not decode"),
                },
                Entry::Purge => Step::Purge,
                Entry::State(state) => {
                    if state.buffer_size != self.head.buffer_size {
                        return Err("State entry changes Buffer_Size");
                    }
                    changes_head = true;
                    Step::State(state)
                }
                Entry::Settings([]) => continue,
                Entry::Settings(octets) => match codec::decode_settings(octets) {
                    Ok(settings) => {
                        changes_head = true;
                        Step::Settings(settings)
                    }
                    Err(_) => return Err("settings do not decode"),
                },
                Entry::Replace { .. } | Entry::Receipt { .. } => {
                    return Err("entry is not one a log's journal holds");
                }
            };
            self.steps.push(step);
        }
        // What the transaction leaves, worked out before anything changes.
        let capacity = self.head.buffer_size as usize;
        let mut held = self.records.len();
        let mut total = self.head.total_record_count;
        let mut next = changes_head.then(|| self.head.clone());
        for step in &self.steps {
            match step {
                Step::Append(_) => {
                    total = next_sequence(total);
                    held = held.saturating_add(1).min(capacity);
                }
                Step::Purge => held = 0,
                Step::State(state) => {
                    if let Some(next) = &mut next {
                        set_counts(next, state);
                    }
                }
                Step::Settings(settings) => {
                    if let Some(next) = &mut next {
                        set_settings(next, settings);
                    }
                }
            }
        }
        let before = self.head.total_record_count;
        let sound = match &mut next {
            Some(next) => {
                next.total_record_count = total;
                codec::validate_holding(next, held).is_ok()
            }
            None => {
                self.head.total_record_count = total;
                codec::validate_holding(&self.head, held).is_ok()
            }
        };
        if !sound {
            self.head.total_record_count = before;
            return Err("leaves a state no image holds");
        }
        for step in self.steps.drain(..) {
            match step {
                // As the buffer takes a record: a full one drops its
                // oldest, and one of no size only counts.
                Step::Append(record) if capacity > 0 => {
                    if self.records.len() >= capacity {
                        self.records.pop_front();
                    }
                    self.records.push_back(record);
                }
                Step::Purge => self.records.clear(),
                Step::Append(_) | Step::State(_) | Step::Settings(_) => {}
            }
        }
        if let Some(next) = next {
            self.head = next;
        }
        Ok(())
    }

    /// The state as a snapshot, its generation still the image's.
    fn into_snapshot(self) -> LogSnapshot<R> {
        let mut snapshot = self.head;
        snapshot.records = self.records.into();
        snapshot
    }
}

fn set_counts<R>(snapshot: &mut LogSnapshot<R>, state: &journal::LogState) {
    snapshot.log_enable = state.log_enable;
    snapshot.stop_when_full = state.stop_when_full;
    snapshot.last_notify_record = count(state.last_notify_record);
    snapshot.records_since_notification_from = count(state.records_since_notification_from);
    snapshot.notification_threshold = state.notification_threshold;
}

fn set_settings<R>(snapshot: &mut LogSnapshot<R>, settings: &LogSettings) {
    snapshot.start_time = settings.start_time;
    snapshot.stop_time = settings.stop_time;
    snapshot.acquisition = settings.acquisition;
    snapshot
        .log_device_object_property
        .clone_from(&settings.log_device_object_property);
    snapshot.reporting.clone_from(&settings.reporting);
}
