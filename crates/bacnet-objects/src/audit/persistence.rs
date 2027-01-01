//! An Audit Log's state as one image holds it ([`AuditLogSnapshot`]), the
//! codec of its slots ([`codec`], public as [`crate::snapshot::audit_log`]),
//! and the checks every state passes. The log keeps its images and its
//! journal through [`crate::log_persistence::LogStorage`] (#2921).

use crate::prelude::*;

use bacnet_types::constructed::BACnetAuditLogRecordResult;
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;
use bytes::BytesMut;

use super::receipt::CompletedAuditReceipt;

pub(crate) mod codec;

/// Maximum configured AuditLog capacity accepted by the repository.
pub const MAX_AUDIT_RECORDS: u32 = 10_000;

/// Complete durable state for exactly one AuditLog object.
#[derive(Clone, Debug, PartialEq)]
pub struct AuditLogSnapshot {
    /// AuditLog identity that owns this state.
    pub object_identifier: ObjectIdentifier,
    /// Nonzero image generation: the number of the last journal
    /// transaction folded into it.
    pub generation: u64,
    /// Persisted ring-buffer capacity: Buffer_Size, as configured or last
    /// written.
    pub capacity: u32,
    /// Persisted Enable policy.
    pub log_enable: bool,
    /// Persisted Total_Record_Count and next sequence source.
    pub total_record_count: u64,
    /// Oldest-to-newest retained typed records.
    pub records: Vec<BACnetAuditLogRecordResult>,
    /// Bounded completed confirmed-request receipts owned by this Audit Log.
    pub completed_receipts: Vec<CompletedAuditReceipt>,
    /// Description, once a peer's write has set it (#2407), at most 16 KiB
    /// of UTF-8; `None` until then. Only a snapshot holding one takes
    /// schema version 4, so one without it keeps version 3's octets.
    pub description: Option<String>,
}

/// Check `snapshot` as the codec does before writing it as an image of
/// a log with a journal, whose record numbers may skip those of a change
/// storage failed to keep: the stack's [`Error::Persistence`], of kind
/// [`OutOfRange`](bacnet_types::error::PersistenceErrorKind::RefusedOnEncode) for a cap or size and
/// [`Damaged`](bacnet_types::error::PersistenceErrorKind::Damaged) for state that doesn't hold
/// together.
pub(super) fn validate_snapshot(snapshot: &AuditLogSnapshot) -> Result<(), Error> {
    codec::check_journaled(snapshot).map_err(|error| error.in_format(codec::WHAT).into())
}

/// The encoded length of `record`, refusing one past the record cap.
pub(super) fn validate_record(
    record: &bacnet_types::constructed::BACnetAuditLogRecord,
) -> Result<usize, Error> {
    codec::record_len(record, &mut BytesMut::new())
        .map_err(|error| error.in_format(codec::WHAT).into())
}

/// A schema-v1 slot for `snapshot`, which must hold no receipts.
#[cfg(test)]
pub(super) fn encode_snapshot_v1(snapshot: &AuditLogSnapshot) -> Result<Vec<u8>, Error> {
    Ok(codec::encode_for_version(
        snapshot,
        codec::SCHEMA_VERSION_V1,
    )?)
}

/// Encode `snapshot` under the schema-v2 header. The records are encoded as
/// today's codec does, so a test reproduces a 0.11.0 file by handing it the
/// log statuses that encode to the old octets.
// std: only the file-backed schema tests write v2.
#[cfg(all(test, feature = "std"))]
pub(super) fn encode_snapshot_v2(snapshot: &AuditLogSnapshot) -> Result<Vec<u8>, Error> {
    Ok(codec::encode_for_version(
        snapshot,
        codec::SCHEMA_VERSION_V2,
    )?)
}

#[cfg(test)]
mod codec_tests;
