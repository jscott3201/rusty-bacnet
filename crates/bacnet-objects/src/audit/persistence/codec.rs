//! The octets of one Audit Log snapshot slot (`RBALOG01`), public as
//! [`crate::snapshot::audit_log`], and the checks every snapshot passes
//! before it is written or after it is read.
//!
//! A slot is a 26-octet header (magic tag, schema version, object
//! identifier, generation, payload length), the payload, and a CRC-32 of
//! everything before it. The payload holds the capacity, a Boolean Enable
//! octet, Total_Record_Count, the record count, then each record's sequence
//! number, length and Clause 21 encoding, and from schema version 2 the
//! completed receipts. Schema version 4 (#2407) ends the payload with a
//! written Description, its length in four octets and then its UTF-8; only
//! a snapshot holding one takes it, so a slot without one keeps version 3's
//! octets, and a build that predates version 4 refuses one with it as an
//! unknown version. Schema version 5 ([`SCHEMA_VERSION_JOURNALED`], #2921)
//! is the image of a log that keeps a journal beside its slots: it ends
//! the payload with one octet, 0 or 1, and after a 1 the written
//! Description as version 4 holds it. A build that predates it refuses it
//! as an unknown version, which is the point: such a build would load the
//! image and never read the journal. Every integer is big-endian.
//!
//! In version 5 record numbers rise from each record to the next and
//! never pass Total_Record_Count, but need not be consecutive: a log that
//! found its journal damaged, or whose storage failed under a record,
//! skips the numbers it cannot account for, and a reader sees the gap.
//! Below version 5 they are consecutive and end at the count, as every
//! build that reads those versions requires.

use crate::prelude::*;
use bacnet_encoding::constructed::{
    decode_audit_log_record, encode_audit_log_record, is_record_too_deep,
};
use bacnet_types::bitstring::LogStatus;
use bacnet_types::constructed::{
    BACnetAuditLogDatum, BACnetAuditLogRecord, BACnetAuditLogRecordResult, BACnetRecipient,
};
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;
use bytes::BytesMut;

use super::{AuditLogSnapshot, MAX_AUDIT_RECORDS};
use crate::audit::receipt;
use crate::durable::crc32;
use crate::snapshot::framing;
use crate::snapshot::journal::SequenceCycle;
use crate::snapshot::{PersistenceError, PersistenceErrorKind};
use crate::write_config::description::MAX_OCTETS as MAX_DESCRIPTION_OCTETS;

#[path = "receipt_codec.rs"]
mod receipt_codec;

pub(crate) const MAGIC: &[u8; 8] = b"RBALOG01";
pub(crate) const SCHEMA_VERSION_V1: u16 = 1;
/// Adds completed receipts. Like v1, it holds log-status records in the
/// reversed bit order of releases up to 0.11.0.
pub(crate) const SCHEMA_VERSION_V2: u16 = 2;
/// Holds log-status records in the bit0-first order of every BACnet bit
/// string: the schema written for a snapshot without a Description.
pub(crate) const SCHEMA_VERSION: u16 = 3;
/// Version 3 with a written Description after the receipts (#2407): the
/// schema written for a snapshot holding one.
pub(crate) const SCHEMA_VERSION_DESCRIBED: u16 = 4;
/// The image of a log with a journal (#2921): what the journaled store
/// writes, always.
pub(crate) const SCHEMA_VERSION_JOURNALED: u16 = 5;
pub(crate) const HEADER_LEN: usize = 8 + 2 + 4 + 8 + 4;
pub(crate) const TRAILER_LEN: usize = 4;
const MAX_RECORD_BYTES: usize = 1024 * 1024;
pub(crate) const MAX_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;
/// What an Audit Log snapshot's error text is led by.
pub(crate) const WHAT: &str = "AuditLog snapshot";

/// The slot octets for `snapshot` in today's schema: version 4 for a
/// snapshot holding a Description, version 3 for one without. Every refusal
/// is [`OutOfRange`](PersistenceErrorKind::RefusedOnEncode): nothing was stored.
pub(crate) fn encode(snapshot: &AuditLogSnapshot) -> Result<Vec<u8>, PersistenceError> {
    let version = match snapshot.description {
        Some(_) => SCHEMA_VERSION_DESCRIBED,
        None => SCHEMA_VERSION,
    };
    encode_for_version(snapshot, version)
}

/// [`encode`] under the header of schema `version`. Only tests write an
/// older one; the records are encoded as today's codec does.
pub(crate) fn encode_for_version(
    snapshot: &AuditLogSnapshot,
    version: u16,
) -> Result<Vec<u8>, PersistenceError> {
    encode_slot(snapshot, version).map_err(|error| {
        error
            .with_kind(crate::snapshot::PersistenceErrorKind::RefusedOnEncode)
            .in_format(WHAT)
    })
}

/// The check of an image of `version`: numbers that skip are version 5's
/// alone, so nothing an older build refuses is written, or read, under an
/// older version's number.
fn check_as(snapshot: &AuditLogSnapshot, version: u16) -> Result<(), PersistenceError> {
    if version == SCHEMA_VERSION_JOURNALED {
        check_journaled(snapshot)
    } else {
        check(snapshot)
    }
}

fn encode_slot(snapshot: &AuditLogSnapshot, version: u16) -> Result<Vec<u8>, PersistenceError> {
    check_as(snapshot, version)?;
    if version == SCHEMA_VERSION_V1 && !snapshot.completed_receipts.is_empty() {
        return Err(crate::snapshot::refused_on_encode(
            "in schema version 1 cannot hold completed receipts",
        ));
    }
    // Below version 5 only version 4 holds a Description, and it always
    // holds one.
    if version != SCHEMA_VERSION_JOURNALED
        && (version == SCHEMA_VERSION_DESCRIBED) != snapshot.description.is_some()
    {
        return Err(crate::snapshot::refused_on_encode(
            "holds a Description only in schema version 4",
        ));
    }
    let too_long = || crate::snapshot::refused_on_encode("length exceeds the slot cap");
    // The header goes first, its payload length filled in at the end, so
    // the payload is written in place rather than copied in after (#2233).
    let mut data = Vec::new();
    data.extend_from_slice(MAGIC);
    data.extend_from_slice(&version.to_be_bytes());
    data.extend_from_slice(&snapshot.object_identifier.encode());
    data.extend_from_slice(&snapshot.generation.to_be_bytes());
    data.extend_from_slice(&[0; 4]);
    data.extend_from_slice(&snapshot.capacity.to_be_bytes());
    data.push(u8::from(snapshot.log_enable));
    data.extend_from_slice(&snapshot.total_record_count.to_be_bytes());
    data.extend_from_slice(&(snapshot.records.len() as u32).to_be_bytes());
    // One buffer for every record, cleared before each.
    let mut record = record_buffer(snapshot.records.len());
    for result in &snapshot.records {
        record_len(&result.record, &mut record)?;
        let projected = data
            .len()
            .checked_add(8 + 4 + record.len())
            .and_then(|length| length.checked_add(TRAILER_LEN))
            .ok_or_else(too_long)?;
        if projected > MAX_SNAPSHOT_BYTES {
            return Err(too_long());
        }
        data.extend_from_slice(&result.sequence_number.to_be_bytes());
        data.extend_from_slice(&(record.len() as u32).to_be_bytes());
        data.extend_from_slice(&record);
    }
    if version != SCHEMA_VERSION_V1 {
        receipt_codec::encode(&snapshot.completed_receipts, &mut data)?;
    }
    if version == SCHEMA_VERSION_JOURNALED {
        data.push(u8::from(snapshot.description.is_some()));
    }
    if let Some(text) = &snapshot.description {
        framing::put_description(&mut data, text)?;
    }
    let total_len = data.len().checked_add(TRAILER_LEN).ok_or_else(too_long)?;
    if total_len > MAX_SNAPSHOT_BYTES {
        return Err(too_long());
    }
    let payload_len = (data.len() - HEADER_LEN) as u32;
    data[HEADER_LEN - 4..HEADER_LEN].copy_from_slice(&payload_len.to_be_bytes());
    let checksum = crc32(&data);
    data.extend_from_slice(&checksum.to_be_bytes());
    Ok(data)
}

/// Read one slot's octets as a snapshot for `expected`.
///
/// A slot that is damaged, or not a snapshot at all, fails with an error
/// that [is damage](PersistenceError::is_damage): the other slot may still
/// serve. A sound slot of another object, or of a schema version this build
/// doesn't read, fails with one that isn't.
pub(crate) fn decode(
    data: &[u8],
    expected: ObjectIdentifier,
) -> Result<AuditLogSnapshot, PersistenceError> {
    decode_slot(data, expected, SCHEMA_VERSION_JOURNALED).map_err(|error| error.in_format(WHAT))
}

/// [`decode`] for a reader with no journal to replay: a slot of schema
/// version 5 is an unknown version to it, as it is to 0.16. The version is
/// judged once the checksum holds and before the object or the payload, so
/// a slot that fails its checksum is damage whatever version it names.
pub(crate) fn decode_without_journal(
    data: &[u8],
    expected: ObjectIdentifier,
) -> Result<AuditLogSnapshot, PersistenceError> {
    decode_slot(data, expected, SCHEMA_VERSION_DESCRIBED).map_err(|error| error.in_format(WHAT))
}

/// Read a slot of any schema version up to `newest_version`.
fn decode_slot(
    data: &[u8],
    expected: ObjectIdentifier,
    newest_version: u16,
) -> Result<AuditLogSnapshot, PersistenceError> {
    verify_integrity(data)?;
    let version = u16::from_be_bytes([data[8], data[9]]);
    let known = matches!(
        version,
        SCHEMA_VERSION_V1
            | SCHEMA_VERSION_V2
            | SCHEMA_VERSION
            | SCHEMA_VERSION_DESCRIBED
            | SCHEMA_VERSION_JOURNALED
    );
    if !known || version > newest_version {
        return Err(PersistenceError::new(
            PersistenceErrorKind::UnknownVersion(version),
            "",
        ));
    }
    let object_identifier = ObjectIdentifier::decode(&data[10..14])
        .map_err(|_| crate::snapshot::damaged("object identifier does not decode"))?;
    if object_identifier != expected {
        return Err(PersistenceError::new(
            PersistenceErrorKind::OtherObject,
            "object identity does not match",
        ));
    }
    decode_payload(data, object_identifier, version)
}

pub(crate) fn verify_integrity(data: &[u8]) -> Result<(), PersistenceError> {
    if data.len() > MAX_SNAPSHOT_BYTES {
        return Err(PersistenceError::new(
            PersistenceErrorKind::TooLarge,
            "length exceeds the slot cap",
        ));
    }
    if data.len() < HEADER_LEN + TRAILER_LEN {
        return Err(crate::snapshot::truncated("is truncated"));
    }
    if &data[..8] != MAGIC {
        return Err(PersistenceError::new(
            PersistenceErrorKind::NotThisFormat,
            "magic is invalid",
        ));
    }
    // In 64 bits: an erased length field (all ones) would overflow a 32-bit
    // usize.
    let payload_len = u64::from(u32::from_be_bytes(data[22..26].try_into().unwrap()));
    let declared = (HEADER_LEN + TRAILER_LEN) as u64 + payload_len;
    if declared > data.len() as u64 {
        return Err(crate::snapshot::truncated(
            "declared length does not match file length",
        ));
    }
    if declared != data.len() as u64 {
        return Err(crate::snapshot::damaged(
            "declared length does not match file length",
        ));
    }
    let checksum_start = data.len() - TRAILER_LEN;
    let stored_checksum = u32::from_be_bytes(data[checksum_start..].try_into().unwrap());
    if crc32(&data[..checksum_start]) != stored_checksum {
        return Err(crate::snapshot::damaged("checksum is invalid"));
    }
    Ok(())
}

fn decode_payload(
    data: &[u8],
    object_identifier: ObjectIdentifier,
    version: u16,
) -> Result<AuditLogSnapshot, PersistenceError> {
    let generation = u64::from_be_bytes(data[14..22].try_into().unwrap());
    if generation == 0 {
        return Err(crate::snapshot::damaged("generation must be nonzero"));
    }
    let checksum_start = data.len() - TRAILER_LEN;
    let payload = &data[HEADER_LEN..checksum_start];
    let mut offset = 0;
    let capacity = take_u32(payload, &mut offset, "capacity")?;
    if capacity > MAX_AUDIT_RECORDS {
        return Err(crate::snapshot::damaged(
            "persisted capacity exceeds the cap",
        ));
    }
    let log_enable = match take(payload, &mut offset, 1, "log-enable")?[0] {
        0 => false,
        1 => true,
        _ => {
            return Err(crate::snapshot::damaged(
                "persisted log-enable is not Boolean",
            ));
        }
    };
    let total_record_count = take_u64(payload, &mut offset, "total-record-count")?;
    let record_count = take_u32(payload, &mut offset, "record-count")?;
    if record_count > capacity {
        return Err(crate::snapshot::damaged(
            "persisted record count exceeds its capacity",
        ));
    }
    // Each record takes at least its sequence number and length: reserve no
    // more than the octets left could hold.
    let room = (payload.len() - offset) / (8 + 4);
    let mut records = Vec::with_capacity((record_count as usize).min(room));
    for _ in 0..record_count {
        let sequence_number = take_u64(payload, &mut offset, "sequence-number")?;
        let record_len = take_u32(payload, &mut offset, "record-length")? as usize;
        if record_len > MAX_RECORD_BYTES {
            return Err(crate::snapshot::damaged(
                "persisted record length exceeds the record cap",
            ));
        }
        let record_data = take(payload, &mut offset, record_len, "record")?;
        let mut record = decode_audit_log_record(record_data)
            .map_err(|_| crate::snapshot::damaged("record does not decode"))?;
        if version < SCHEMA_VERSION {
            restore_pre_v3_log_status(&mut record);
        }
        records.push(BACnetAuditLogRecordResult {
            sequence_number,
            record,
        });
    }
    let completed_receipts = if version == SCHEMA_VERSION_V1 {
        Vec::new()
    } else {
        receipt_codec::decode(payload, &mut offset)?
    };
    let described = match version {
        SCHEMA_VERSION_DESCRIBED => true,
        SCHEMA_VERSION_JOURNALED => match take(payload, &mut offset, 1, "description-flag")?[0] {
            0 => false,
            1 => true,
            _ => {
                return Err(crate::snapshot::damaged(
                    "persisted Description flag is not Boolean",
                ));
            }
        },
        _ => false,
    };
    let description = if described {
        let (text, rest) = framing::take_description(&payload[offset..])
            .map_err(|error| error.in_field("description"))?;
        offset = payload.len() - rest.len();
        Some(text)
    } else {
        None
    };
    if offset != payload.len() {
        return Err(crate::snapshot::damaged("payload has trailing bytes"));
    }

    let mut snapshot = AuditLogSnapshot {
        object_identifier,
        generation,
        capacity,
        log_enable,
        total_record_count,
        records,
        completed_receipts,
        description,
    };
    // A record that decodes but would not encode again could never be
    // served, so such a snapshot is damaged. The exception is a record an
    // older build saved nested deeper than an AuditLogQuery-ACK carries
    // (#2483): every field of it is sound, so it is dropped and the rest
    // restores. Only a snapshot that fails its check pays for the search.
    if check_as(&snapshot, version).is_err() {
        drop_too_deep(&mut snapshot);
    }
    check_as(&snapshot, version)
        .map_err(|error| error.with_kind(crate::snapshot::PersistenceErrorKind::Damaged))?;
    Ok(snapshot)
}

/// Drop the records of `snapshot` that fail only the whole-record depth
/// check, logging a warning when there are any. The sequence numbers stay
/// contiguous up to Total_Record_Count: each record older than a dropped
/// one takes the next number up, as the other logs' records do. A record
/// that fails for any other reason stays, for the snapshot check to refuse.
pub(super) fn drop_too_deep(snapshot: &mut AuditLogSnapshot) {
    let mut scratch = record_buffer(snapshot.records.len());
    let mut dropped = 0u64;
    let mut kept = Vec::with_capacity(snapshot.records.len());
    // Newest first, so each kept record knows how many newer ones went.
    for mut result in core::mem::take(&mut snapshot.records).into_iter().rev() {
        scratch.clear();
        if check_record_dynamic_size(&result.record).is_some()
            && encode_audit_log_record(&result.record, &mut scratch)
                .is_err_and(|error| is_record_too_deep(&error))
        {
            dropped += 1;
            continue;
        }
        result.sequence_number = advance(result.sequence_number, dropped);
        kept.push(result);
    }
    kept.reverse();
    snapshot.records = kept;
    if dropped != 0 {
        log_warn!(
            audit_log = %snapshot.object_identifier,
            dropped,
            "Dropping saved audit records nested too deep for an AuditLogQuery-ACK to carry"
        );
    }
}

/// `sequence_number` moved `by` places on, wrapping from the largest
/// Unsigned64 to 1 as Total_Record_Count does. Zero, which no record may
/// hold, stays zero for the snapshot check to refuse.
fn advance(sequence_number: u64, by: u64) -> u64 {
    let Some(from_zero) = sequence_number.checked_sub(1) else {
        return 0;
    };
    let moved = (u128::from(from_zero) + u128::from(by)) % u128::from(u64::MAX);
    // Below u64::MAX by the modulus, so the cast keeps it.
    moved as u64 + 1
}

/// Recover the log status a v1 or v2 snapshot meant to store.
///
/// Up to 0.11.0 the encoder shifted the three status bits up by five, so
/// log-disabled (bit 0) landed on the `0x20` bit that belongs to
/// log-interrupted, and log-interrupted on `0x80`. Today's decoder reads
/// that octet bit0-first, which yields the intended three bits in reverse
/// order: reversing them once more restores the record. Other records are
/// left as they are.
fn restore_pre_v3_log_status(record: &mut BACnetAuditLogRecord) {
    if let BACnetAuditLogDatum::LogStatus(status) = &mut record.datum {
        *status = LogStatus::from_bits_truncate(status.bits().reverse_bits() >> 5);
    }
}

/// Check what any snapshot must hold, whether it is about to be written or
/// was just read: a nonzero generation, the capacity and record count
/// within their caps, valid receipts, contiguous nonzero sequence numbers
/// ending at Total_Record_Count, and a size that fits a slot. A cap or size
/// is [`OutOfRange`](PersistenceErrorKind::RefusedOnEncode) and an inconsistency
/// [`Damaged`](PersistenceErrorKind::Damaged), as the log has always reported
/// them; the codec relabels both for its direction.
///
/// This is the rule of every version below 5, which no build that reads
/// only those versions takes otherwise: [`check_journaled`] with the
/// record numbers consecutive and ending at Total_Record_Count.
pub(crate) fn check(snapshot: &AuditLogSnapshot) -> Result<(), PersistenceError> {
    check_journaled(snapshot)?;
    if snapshot
        .records
        .last()
        .is_some_and(|last| last.sequence_number != snapshot.total_record_count)
    {
        return Err(crate::snapshot::damaged(
            "record identities do not match Total_Record_Count",
        ));
    }
    for pair in snapshot.records.windows(2) {
        let expected = if pair[0].sequence_number == u64::MAX {
            1
        } else {
            pair[0].sequence_number + 1
        };
        if pair[1].sequence_number != expected {
            return Err(crate::snapshot::damaged(
                "sequence identities are not contiguous",
            ));
        }
    }
    Ok(())
}

/// [`check`] for the image of a log with a journal (version 5), whose
/// record numbers rise and never pass Total_Record_Count but may skip
/// (see the module).
pub(crate) fn check_journaled(snapshot: &AuditLogSnapshot) -> Result<(), PersistenceError> {
    let too_long = || crate::snapshot::refused_on_encode("length exceeds the slot cap");
    if snapshot.generation == 0 {
        return Err(crate::snapshot::refused_on_encode(
            "generation must be nonzero",
        ));
    }
    if snapshot.capacity > MAX_AUDIT_RECORDS {
        return Err(crate::snapshot::refused_on_encode(
            "capacity exceeds the cap",
        ));
    }
    if snapshot.records.len() > snapshot.capacity as usize {
        return Err(crate::snapshot::refused_on_encode(
            "record count exceeds its capacity",
        ));
    }
    receipt::validate_receipts(&snapshot.completed_receipts).map_err(|error| match error {
        Error::Range(_) => {
            crate::snapshot::refused_on_encode("holds completed receipts past their caps")
        }
        _ => crate::snapshot::damaged("holds a completed receipt key that is empty or repeated"),
    })?;
    // A counted log may hold no records: one grown from Buffer_Size 0 keeps
    // its count with an empty ring (#1238).
    // The newest record is numbered at or before Total_Record_Count, and
    // each record after the one before it: by one, or by more where the
    // log skipped numbers (see the module).
    if (snapshot.total_record_count == 0 && !snapshot.records.is_empty())
        || snapshot
            .records
            .last()
            .is_some_and(|last| ahead(last.sequence_number, snapshot.total_record_count).is_none())
    {
        return Err(crate::snapshot::damaged(
            "record identities do not match Total_Record_Count",
        ));
    }
    for pair in snapshot.records.windows(2) {
        if pair[0].sequence_number == 0
            || ahead(pair[0].sequence_number, pair[1].sequence_number).is_none_or(|by| by == 0)
        {
            return Err(crate::snapshot::damaged("sequence identities do not rise"));
        }
    }
    if snapshot
        .records
        .first()
        .is_some_and(|first| first.sequence_number == 0)
    {
        return Err(crate::snapshot::damaged(
            "sequence identities must be nonzero",
        ));
    }

    let mut projected_len = HEADER_LEN + 4 + 1 + 8 + 4 + TRAILER_LEN;
    let mut scratch = record_buffer(snapshot.records.len());
    for result in &snapshot.records {
        let encoded_len = record_len(&result.record, &mut scratch)?;
        projected_len = projected_len
            .checked_add(8 + 4 + encoded_len)
            .ok_or_else(too_long)?;
        if projected_len > MAX_SNAPSHOT_BYTES {
            return Err(too_long());
        }
    }
    // An empty receipt list contributes no projected bytes here so every valid
    // schema-v1 snapshot remains loadable. The v2 encoder's final concrete
    // length check still includes its four-byte zero count.
    let receipt_len = if snapshot.completed_receipts.is_empty() {
        0
    } else {
        receipt_codec::checked_len(&snapshot.completed_receipts)?
    };
    projected_len = projected_len
        .checked_add(receipt_len)
        .ok_or_else(too_long)?;
    // A written Description: its length in four octets, then its text.
    if let Some(text) = &snapshot.description {
        if text.len() > MAX_DESCRIPTION_OCTETS {
            return Err(crate::snapshot::refused_on_encode(
                "holds a Description past its cap",
            ));
        }
        projected_len = projected_len
            .checked_add(4 + text.len())
            .ok_or_else(too_long)?;
    }
    if projected_len > MAX_SNAPSHOT_BYTES {
        return Err(too_long());
    }
    Ok(())
}

/// A buffer to encode `count` records in one at a time: room for a typical
/// one from the start, and no allocation at all for none (#2233).
/// How far `to` lies at or after `from`, round the cycle of record
/// numbers (1 follows 2^64 - 1); `None` when it lies before it, which is
/// more than half the cycle on.
fn ahead(from: u64, to: u64) -> Option<u64> {
    const CYCLE: SequenceCycle = SequenceCycle::Unsigned64;
    if from == to {
        return Some(0);
    }
    Some(CYCLE.distance(from, to)).filter(|by| *by != 0 && *by <= CYCLE.last() / 2)
}

fn record_buffer(count: usize) -> BytesMut {
    BytesMut::with_capacity(if count == 0 { 0 } else { 128 })
}

/// The encoded length of `record`, encoding it into `scratch`, which it
/// clears first, so a caller checking many records reuses one buffer
/// (#2233). Refuses ([`OutOfRange`](PersistenceErrorKind::RefusedOnEncode)) a
/// record past the record cap or one that doesn't encode.
pub(crate) fn record_len(
    record: &BACnetAuditLogRecord,
    scratch: &mut BytesMut,
) -> Result<usize, PersistenceError> {
    let too_long = || crate::snapshot::refused_on_encode("record length exceeds the record cap");
    check_record_dynamic_size(record).ok_or_else(too_long)?;
    scratch.clear();
    encode_audit_log_record(record, scratch)
        .map_err(|_| crate::snapshot::refused_on_encode("record does not encode"))?;
    if scratch.len() > MAX_RECORD_BYTES {
        return Err(too_long());
    }
    Ok(scratch.len())
}

/// `Some` when the variable-length parts of `record` fit the record cap
/// together, before anything is encoded.
fn check_record_dynamic_size(record: &BACnetAuditLogRecord) -> Option<()> {
    let notification = match &record.datum {
        BACnetAuditLogDatum::AuditNotification(notification) => notification,
        // A datum kept as received (#2483) is only its octets.
        BACnetAuditLogDatum::Opaque(opaque) => {
            return (opaque.data.len() <= MAX_RECORD_BYTES).then_some(());
        }
        BACnetAuditLogDatum::LogStatus(_) | BACnetAuditLogDatum::TimeChange(_) => {
            return Some(());
        }
    };
    let recipient_size = |recipient: &BACnetRecipient| match recipient {
        BACnetRecipient::Device(_) => 4,
        BACnetRecipient::Address(address) => address.mac_address.len(),
    };
    let lengths = [
        recipient_size(&notification.source_device),
        recipient_size(&notification.target_device),
        notification.source_comment.as_ref().map_or(0, String::len),
        notification.target_comment.as_ref().map_or(0, String::len),
        notification.target_value.as_ref().map_or(0, Vec::len),
        notification.current_value.as_ref().map_or(0, Vec::len),
    ];
    let dynamic = lengths
        .into_iter()
        .try_fold(0usize, |sum, length| sum.checked_add(length))?;
    (dynamic <= MAX_RECORD_BYTES).then_some(())
}

fn take<'a>(
    data: &'a [u8],
    offset: &mut usize,
    length: usize,
    field: &'static str,
) -> Result<&'a [u8], PersistenceError> {
    let end = offset
        .checked_add(length)
        .filter(|end| *end <= data.len())
        .ok_or(crate::snapshot::truncated("is truncated").in_field(field))?;
    let value = &data[*offset..end];
    *offset = end;
    Ok(value)
}

fn take_u32(data: &[u8], offset: &mut usize, field: &'static str) -> Result<u32, PersistenceError> {
    Ok(u32::from_be_bytes(
        take(data, offset, 4, field)?.try_into().unwrap(),
    ))
}

fn take_u64(data: &[u8], offset: &mut usize, field: &'static str) -> Result<u64, PersistenceError> {
    Ok(u64::from_be_bytes(
        take(data, offset, 8, field)?.try_into().unwrap(),
    ))
}
