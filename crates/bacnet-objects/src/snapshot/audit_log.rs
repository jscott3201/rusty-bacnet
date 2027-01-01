//! The Audit Log snapshot slot (`RBALOG01`): each of the two image slots
//! an Audit Log keeps beside its journal.
//!
//! A slot is a 26-octet header (the magic tag, the schema version, the
//! object identifier, the generation and the payload length), the payload,
//! and a CRC-32 of everything before it. The payload holds the capacity, an
//! Enable octet, Total_Record_Count and the records, each with its sequence
//! number and length; from version 2 the completed receipts follow. Version
//! 3 stores log-status records bit 0 first, as every BACnet bit string is;
//! versions 1 and 2, from releases up to 0.11.0, stored them reversed, and
//! [`decode`] puts them right. Version 4 ([`VERSION_WITH_DESCRIPTION`],
//! #2407) ends the payload with a written Description; [`encode`] writes it
//! only for a snapshot holding one, and version 3 for any other, so a slot
//! without one keeps version 3's octets.
//!
//! Version 5 ([`VERSION_JOURNALED`], #2921) is the image of an Audit Log
//! that keeps a journal beside its two slots; [`recover`] reads the
//! three together. Its record numbers rise without having to be
//! consecutive: a log that found its journal damaged skips the numbers
//! it cannot account for.
//!
//! Up to 0.16 the Audit Log's file backend kept the two slots alone and
//! wrote the one the generation's parity names; [`newest`] makes its
//! choice between them. The log now keeps its slots in a
//! [`LogStorage`](crate::log_persistence::LogStorage) and writes version
//! 5, which 0.16 and [`newest`] refuse ([`VERSION_JOURNALED`]): read a log
//! that has a journal with [`recover`].

use crate::prelude::*;
use bacnet_types::primitives::ObjectIdentifier;

use super::PersistenceError;
use crate::audit::AuditLogSnapshot;
use crate::audit::persistence::codec;

/// The magic tag every slot starts with.
pub const MAGIC: [u8; 8] = *codec::MAGIC;
/// The schema version [`encode`] writes for a snapshot without a written
/// Description.
pub const VERSION: u16 = codec::SCHEMA_VERSION;
/// The schema version [`encode`] writes for a snapshot with a written
/// Description (#2407): the newest [`newest`] takes.
pub const VERSION_WITH_DESCRIPTION: u16 = codec::SCHEMA_VERSION_DESCRIBED;
/// The schema version of an image that has a journal beside it (#2921):
/// the newest [`decode`] reads. [`newest`], which is given no journal, and
/// a build that predates it refuse such an image as an unknown version;
/// [`recover`] reads it with its journal.
pub const VERSION_JOURNALED: u16 = codec::SCHEMA_VERSION_JOURNALED;
/// The oldest schema version [`decode`] still reads.
pub const OLDEST_VERSION: u16 = codec::SCHEMA_VERSION_V1;
/// The most octets a slot may take.
pub const MAX_LEN: usize = codec::MAX_SNAPSHOT_BYTES;

/// The slot octets for `snapshot`.
///
/// Refuses ([`OutOfRange`](super::PersistenceErrorKind::RefusedOnEncode)) a snapshot that
/// doesn't hold together, as [`decode`] would refuse it (a zero generation,
/// more records than its capacity or than the Audit Log keeps, sequence
/// numbers that don't rise to Total_Record_Count, receipts past their
/// caps or repeated), a record past 1 MiB, a Description past 16 KiB, and a
/// slot past [`MAX_LEN`].
pub fn encode(snapshot: &AuditLogSnapshot) -> Result<Vec<u8>, PersistenceError> {
    codec::encode(snapshot)
}

/// The snapshot one slot's `octets` hold for `object`. That of a version 5
/// slot lacks what only the journal beside it holds; [`recover`] reads both.
///
/// Refuses damage (a slot cut short or past [`MAX_LEN`], a bad magic tag,
/// length or checksum, or contents that don't decode or don't hold
/// together), and a sound slot of another object or of a schema version
/// this build doesn't read (any but [`OLDEST_VERSION`] to
/// [`VERSION_JOURNALED`]).
pub fn decode(
    object: ObjectIdentifier,
    octets: &[u8],
) -> Result<AuditLogSnapshot, PersistenceError> {
    codec::decode(octets, object)
}

/// The slot to load, as [`newest`] picks it.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct NewestSlot {
    /// The slot it came from, 0 or 1.
    pub slot: usize,
    /// Its generation: the next commit is one past it, to the other slot.
    pub generation: u64,
    /// The snapshot.
    pub snapshot: AuditLogSnapshot,
    /// Each damaged slot passed over, by slot, for the backend to report.
    pub passed_over: [Option<PersistenceError>; 2],
}

/// Pick the snapshot to load for `object` from a two-slot store's slots,
/// `None` for a slot that holds nothing, as 0.16's file backend picked
/// it. It reads whole snapshots, versions 1 to 4: a log that keeps a
/// journal is read with [`recover`].
///
/// The slot of the higher generation that decodes wins, and a damaged slot
/// is passed over for the other. `Ok(None)` when neither slot holds
/// anything. Refused:
///
/// - a slot that is a sound snapshot this log must not take (another
///   object's, or an unknown schema version), without falling back to the
///   other;
/// - a version 5 slot ([`VERSION_JOURNALED`]) whose checksum holds, the
///   newer or the older, in the same way and as 0.16 does:
///   [`UnknownVersion`](super::PersistenceErrorKind::UnknownVersion) (5).
///   Its records since are in a journal this function is not given. One
///   whose checksum fails is damaged like any other;
/// - both slots damaged, or one damaged and the other empty: the error of
///   the last damaged slot (slot 1's when both are). The file backend never
///   reads a slot past the size cap, and reports it only when no slot it
///   read was damaged;
/// - two slots of one generation that encode, in today's schema, to
///   different octets ([`Damaged`](super::PersistenceErrorKind::Damaged)). Two slots
///   that differ only in schema version, holding the same state, are one
///   snapshot.
///
/// Of two slots of one generation, one whose snapshot decodes but does
/// not encode in today's schema is damaged, and is passed over for the
/// other as a slot that does not decode is, with that error, of kind
/// [`Damaged`](super::PersistenceErrorKind::Damaged).
pub fn newest(
    object: ObjectIdentifier,
    slots: [Option<&[u8]>; 2],
) -> Result<Option<NewestSlot>, PersistenceError> {
    let mut newest: Option<NewestSlot> = None;
    let mut passed_over = [None, None];
    let mut damage = None;
    for (slot, octets) in slots.into_iter().enumerate() {
        let Some(octets) = octets else {
            continue;
        };
        match codec::decode_without_journal(octets, object) {
            Err(error) if !error.is_damage() => return Err(error),
            Err(error) => {
                damage = Some(error.clone());
                passed_over[slot] = Some(error);
            }
            Ok(snapshot) => {
                let [held, found] = match &newest {
                    Some(current) if current.generation > snapshot.generation => continue,
                    Some(current) if current.generation == snapshot.generation => {
                        super::tie(encode(&current.snapshot), encode(&snapshot), "AuditLog")?
                    }
                    _ => [None, None],
                };
                if let Some(error) = held {
                    // The slot held so far does not encode: passed over.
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

/// The slot octets for `snapshot` as schema version 5
/// ([`VERSION_JOURNALED`]). Test support, not a stable API: the image a
/// log with a journal writes, for a test or a fuzz target to put beside
/// one.
#[cfg(any(test, feature = "test-support"))]
pub fn encode_journaled(snapshot: &AuditLogSnapshot) -> Result<Vec<u8>, PersistenceError> {
    codec::encode_for_version(snapshot, codec::SCHEMA_VERSION_JOURNALED)
}

/// What an Audit Log that keeps a journal serves from its stored octets;
/// see [`recover`].
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Recovery {
    /// The newer image that loads with the journal's transactions that
    /// follow on from it applied; `None` when no image loads, and the
    /// log starts as configured. Its generation is the image's.
    pub snapshot: Option<AuditLogSnapshot>,
    /// Total_Record_Count the log goes on from: the snapshot's, which
    /// damage has moved past every record number the journal shows was
    /// given out.
    pub total_record_count: u64,
    /// The start reports damage: it keeps a copy of the journal, warns,
    /// and writes what it recovered as a new image.
    pub damaged: bool,
}

/// Read the stored octets of an Audit Log that keeps a journal (#2921)
/// as its start does, changing nothing: choose the image as [`newest`]
/// does, version 5 included, replay the journal's transactions that
/// follow on from it, and say what the log would serve. A slot or journal
/// that holds nothing is `None` or empty.
///
/// Every record such a log stored was synchronized before it was
/// answered for, so its journal is read more strictly than the other
/// logs': a transaction that fails a checksum is damage wherever it
/// lies, as is a last transaction begun and not finished, and a journal
/// with no header beside a version 5 image. Only a tail too short to be
/// a transaction is cut without damage. An image of a version before 5
/// has no journal: it is taken as it is, to be written again as
/// version 5.
///
/// Refused: a sound image or journal of another object or of a version
/// this build does not read; a journal longer than [`MAX_LEN`]; and
/// slots that hold octets and do not load beside a journal with no
/// header.
pub fn recover(
    object: ObjectIdentifier,
    slots: [Option<&[u8]>; 2],
    journal: &[u8],
) -> Result<Recovery, PersistenceError> {
    use crate::log_persistence::store::audit::AuditLogs;
    use crate::log_persistence::store::replay::{self, Finding, SlotRead};
    let [first, second] = slots.map(|slot| SlotRead::of(slot, MAX_LEN));
    let journal = (journal.len() <= MAX_LEN).then_some(journal);
    let recovered = replay::recover::<AuditLogs>(object, [first, second], journal)?;
    Ok(Recovery {
        total_record_count: recovered.total_record_count,
        damaged: matches!(recovered.finding, Finding::Damaged(_)),
        snapshot: recovered.snapshot,
    })
}
