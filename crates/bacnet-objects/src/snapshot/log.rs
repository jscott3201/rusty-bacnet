//! The Trend Log, Trend Log Multiple and Event Log image (`RBLOGS01`): the
//! octets of each of a durable log's two image slots.
//!
//! A slot is a 26-octet header (the magic tag, the schema version, the
//! object identifier, the generation and the payload length), the payload,
//! and a CRC-32 of everything before it. [`encode`] writes schema version
//! 4 ([`VERSION`], #2921), the image of a log kept as an image and a
//! journal ([`journal`](super::journal)); 0.16 and earlier refuse it as an
//! unknown version. [`decode`] also reads what those builds wrote:
//! version 1, version 2 (the written reporting settings) and version 3
//! ([`NEWEST_VERSION_OF_0_16`], a written Description, #2364).
//! [`decode`] checks everything [`encode`] does, so a slot that loads
//! always saves again.
//!
//! A log writes a new image only to the slot that does not hold its newest
//! one, so an image cut off part way leaves the other to load. An image's
//! generation is the number of the last journal transaction folded into
//! it, so the slots are not told apart by parity: hand both slots' octets
//! to [`newest`], which picks the one to load, or, for a log with a
//! journal, both slots and the journal to [`recover`].

use crate::prelude::*;
use bacnet_types::constructed::{BACnetEventLogRecord, BACnetLogMultipleRecord, BACnetLogRecord};
use bacnet_types::primitives::ObjectIdentifier;

use super::PersistenceError;
use crate::log_persistence::LogSnapshot;
use crate::log_persistence::codec;

/// The magic tag every slot starts with.
pub const MAGIC: [u8; 8] = *codec::MAGIC;
/// The schema version [`encode`] writes, and the newest [`decode`] reads.
pub const VERSION: u16 = codec::SCHEMA_VERSION;
/// The newest schema version 0.16 wrote and reads: it refuses a slot of
/// any later one, [`VERSION`] included.
pub const NEWEST_VERSION_OF_0_16: u16 = codec::SCHEMA_VERSION_DESCRIBED;
/// The oldest schema version [`decode`] still reads.
pub const OLDEST_VERSION: u16 = codec::SCHEMA_VERSION_1;
/// The most octets a slot may take.
pub const MAX_LEN: usize = codec::MAX_SNAPSHOT_BYTES;

/// A log record family a slot can hold: [`BACnetLogRecord`] for a Trend Log,
/// [`BACnetLogMultipleRecord`] for a Trend Log Multiple and
/// [`BACnetEventLogRecord`] for an Event Log. Sealed: these three are all.
pub trait LogRecord: sealed::Sealed + PartialEq {}

mod sealed {
    use super::*;

    pub trait Sealed: Sized {
        fn encode(snapshot: &LogSnapshot<Self>) -> Result<Vec<u8>, PersistenceError>;
        fn decode(
            octets: &[u8],
            object: ObjectIdentifier,
        ) -> Result<LogSnapshot<Self>, PersistenceError>;
        fn recover(
            object: ObjectIdentifier,
            slots: [Option<&[u8]>; 2],
            journal: &[u8],
        ) -> Result<Recovery<Self>, PersistenceError>;
    }
}

macro_rules! log_record {
    ($($record:ty),*) => {$(
        impl sealed::Sealed for $record {
            fn encode(snapshot: &LogSnapshot<Self>) -> Result<Vec<u8>, PersistenceError> {
                codec::encode(snapshot)
            }

            fn decode(
                octets: &[u8],
                object: ObjectIdentifier,
            ) -> Result<LogSnapshot<Self>, PersistenceError> {
                codec::decode(octets, object)
            }

            fn recover(
                object: ObjectIdentifier,
                slots: [Option<&[u8]>; 2],
                journal: &[u8],
            ) -> Result<Recovery<Self>, PersistenceError> {
                recover_with(object, slots, journal)
            }
        }

        impl LogRecord for $record {}
    )*};
}

log_record!(
    BACnetLogRecord,
    BACnetEventLogRecord,
    BACnetLogMultipleRecord
);

/// The slot octets for `snapshot`.
///
/// Refuses ([`OutOfRange`](super::PersistenceErrorKind::RefusedOnEncode)) a snapshot
/// past [`MAX_LEN`] or holding an element of more than 1 MiB, and one that
/// doesn't hold together, as [`decode`] would refuse it: a zero
/// generation, more records than Buffer_Size, settings its object type
/// lacks, and the like.
pub fn encode<R: LogRecord>(snapshot: &LogSnapshot<R>) -> Result<Vec<u8>, PersistenceError> {
    R::encode(snapshot)
}

/// The snapshot one slot's `octets` hold for `object`.
///
/// Refuses damage (a slot cut short or past [`MAX_LEN`], a bad magic tag,
/// length or checksum, or contents that don't decode or don't hold
/// together), and a sound slot of another object or of a schema version
/// this build doesn't read (any but [`OLDEST_VERSION`] to [`VERSION`]).
pub fn decode<R: LogRecord>(
    object: ObjectIdentifier,
    octets: &[u8],
) -> Result<LogSnapshot<R>, PersistenceError> {
    R::decode(octets, object)
}

/// The slot to load, as [`newest`] picks it.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct NewestSlot<R> {
    /// The slot it came from, 0 or 1.
    pub slot: usize,
    /// Its generation. The next image goes to the other slot.
    pub generation: u64,
    /// The snapshot.
    pub snapshot: LogSnapshot<R>,
    /// Each damaged slot passed over, by slot, for the backend to report.
    pub passed_over: [Option<PersistenceError>; 2],
}

/// Pick the image to load for `object` from a log's two slots, `None` for
/// a slot that holds nothing, as a durable log picks it when it opens.
///
/// The image is not the whole of a log that keeps a journal: the log then
/// replays the journal's transactions that follow on from it. Read such a
/// log with [`recover`]. This function cannot tell and refuses nothing for
/// it, since [`encode`] writes version 4 with or without a journal.
///
/// The slot of the higher generation that decodes wins, and a damaged slot
/// is passed over for the other. `Ok(None)` when neither slot holds
/// anything. Refused:
///
/// - a slot that decodes to a sound snapshot this log must not take
///   (another object's, or an unknown schema version), without falling
///   back to the other;
/// - both slots damaged, or one damaged and the other empty: the damage;
/// - two slots of one generation that encode, in today's schema, to
///   different octets ([`Damaged`](super::PersistenceErrorKind::Damaged)):
///   a record holding a NaN matches itself, and -0.0 differs from +0.0,
///   as [`audit_log::newest`](super::audit_log::newest) decides.
///
/// Of two slots of one generation, one whose snapshot decodes but does
/// not encode in today's schema is damaged, and is passed over for the
/// other as a slot that does not decode is, with that error, of kind
/// [`Damaged`](super::PersistenceErrorKind::Damaged).
pub fn newest<R: LogRecord>(
    object: ObjectIdentifier,
    slots: [Option<&[u8]>; 2],
) -> Result<Option<NewestSlot<R>>, PersistenceError> {
    let mut newest: Option<NewestSlot<R>> = None;
    let mut passed_over = [None, None];
    let mut damage = None;
    for (slot, octets) in slots.into_iter().enumerate() {
        let Some(octets) = octets else {
            continue;
        };
        let snapshot = match decode::<R>(object, octets) {
            Err(error) if !error.is_damage() => return Err(error),
            Err(error) => {
                damage = Some(error.clone());
                passed_over[slot] = Some(error);
                continue;
            }
            Ok(snapshot) => snapshot,
        };
        let tie = match &newest {
            Some(current) if current.generation > snapshot.generation => continue,
            Some(current) if current.generation == snapshot.generation => {
                super::tie(encode(&current.snapshot), encode(&snapshot), codec::WHAT)?
            }
            _ => [None, None],
        };
        let [held, found] = tie;
        if let Some(error) = held {
            // The slot held so far does not encode: passed over for this.
            if let Some(current) = newest.take() {
                passed_over[current.slot] = Some(error.clone());
            }
            damage = Some(error);
        }
        if let Some(error) = found {
            damage = Some(error.clone());
            passed_over[slot] = Some(error);
        } else if newest
            .as_ref()
            .is_none_or(|current| current.generation < snapshot.generation)
        {
            newest = Some(NewestSlot {
                slot,
                generation: snapshot.generation,
                snapshot,
                passed_over: [None, None],
            });
        }
    }
    match (newest, damage) {
        (Some(mut newest), _) => {
            newest.passed_over = passed_over;
            Ok(Some(newest))
        }
        (None, Some(error)) => Err(error),
        (None, None) => Ok(None),
    }
}

/// What a durable log's start serves from its stored octets; see
/// [`recover`].
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Recovery<R> {
    /// The newer image that loads with the journal's transactions that
    /// follow on from it applied, before it is fitted to the configured
    /// Buffer_Size; `None` when no image loads, and the log starts as
    /// configured. Its generation is the image's.
    pub snapshot: Option<LogSnapshot<R>>,
    /// Total_Record_Count the log goes on from: the snapshot's, moved
    /// past every record number the journal shows was given out when
    /// there is damage.
    pub total_record_count: u32,
    /// The start reports damage: it keeps a copy of the journal, warns,
    /// and writes what it recovered as a new image.
    pub damaged: bool,
}

/// Read a log's stored octets as a durable log's start does, changing
/// nothing: choose the image as [`newest`] does, replay the journal's
/// transactions that follow on from it, and say what the log would
/// serve. A slot or journal that holds nothing is `None` or empty.
///
/// A torn tail, and a failed transaction no sync is known to have
/// covered, end the replay without damage, as a start cuts them off.
/// Refused: a sound image or journal of another object or of a version
/// this build does not read; and slots that hold octets and do not load
/// beside a journal with no header, which is a 0.16 log's damage.
pub fn recover<R: LogRecord>(
    object: ObjectIdentifier,
    slots: [Option<&[u8]>; 2],
    journal: &[u8],
) -> Result<Recovery<R>, PersistenceError> {
    R::recover(object, slots, journal)
}

fn recover_with<R: codec::SnapshotRecord>(
    object: ObjectIdentifier,
    slots: [Option<&[u8]>; 2],
    journal: &[u8],
) -> Result<Recovery<R>, PersistenceError> {
    use crate::log_persistence::store::logs::{self, Logs};
    use crate::log_persistence::store::replay::{self, Finding, SlotRead};
    let [first, second] = slots.map(|slot| SlotRead::of(slot, MAX_LEN));
    let journal = (journal.len() <= MAX_LEN).then_some(journal);
    let recovered = replay::recover::<Logs<R>>(object, [first, second], journal)?;
    Ok(Recovery {
        total_record_count: logs::count(recovered.total_record_count),
        damaged: matches!(recovered.finding, Finding::Damaged(_)),
        snapshot: recovered.snapshot,
    })
}
