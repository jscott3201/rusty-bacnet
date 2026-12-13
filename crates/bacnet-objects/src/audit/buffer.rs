//! Resizing and purging an Audit Log (#1238).
//!
//! Buffer_Size is writable, but only while Enable is FALSE (Clause
//! 12.64.9). The clause leaves the records already held to the
//! implementation. This log keeps the newest of them, as many as the new
//! size holds: the records its ring would hold had it been that size all
//! along. Growing the buffer therefore loses nothing, and shrinking it drops
//! the oldest records without a status record, as an overflowing ring does;
//! their sequence numbers stay unused.
//!
//! No peer can empty an Audit Log. Its Record_Count is read-only, unlike the
//! other logs' (Clause 12.64.11), and Clause 12.64.10 gives no other way to
//! reset one. The application purges it instead, through
//! [`AuditLogObject::purge`] or the bundled server's `purge_audit_log`. The
//! purge leaves one BUFFER_PURGED status record, which also carries
//! LOG_DISABLED while logging is off; it is written either way, since a
//! log-status record ignores Enable (Clause 12.64.10). Total_Record_Count
//! and the completed receipts survive the purge, so sequence numbers
//! keep counting and a confirmed notification sent again after it is still
//! recognized as a duplicate.
//!
//! Both changes reach storage before the log serves them, through the same
//! writer as every other commit ([`super::staging`]). A commit that fails
//! refuses the change with DEVICE / OPERATIONAL_PROBLEM and leaves the log as
//! it was.
//!
//! A Description a peer writes is kept the same way (#2407), as the other
//! object types with storage keep theirs (#2364): committed before the write
//! is answered, refused with DEVICE / OPERATIONAL_PROBLEM when the commit
//! fails, and winning over `set_description` until
//! `clear_written_description`. A NULL changes nothing and is never
//! committed (Clause 15.9), and a text past 16 KiB is refused with
//! RESOURCES / NO_SPACE_TO_WRITE_PROPERTY before anything is committed.

use bytes::BytesMut;

use super::staging::{StagedChange, operational_problem};
use super::*;
use crate::log_persistence::store::audit::encode_settings;
use crate::log_persistence::store::delta::{Building, NotQueued, Pending};
use crate::snapshot::journal::{LogState, SequenceCycle};
use crate::write_config::description;

/// The local date and time a record is stamped with.
pub(super) type Timestamp = (
    bacnet_types::primitives::Date,
    bacnet_types::primitives::Time,
);

impl AuditLogObject {
    /// Clear the records and append a BUFFER_PURGED status record. Returns
    /// that record's sequence number.
    ///
    /// This is the application's purge: peers cannot purge an Audit Log,
    /// whose Record_Count is read-only (Clause 12.64.11). The record is
    /// appended whether or not logging is enabled, flagged LOG_DISABLED too
    /// while it is not, and Total_Record_Count keeps counting. Without a
    /// valid clock, or when the commit fails, the purge fails with DEVICE /
    /// OPERATIONAL_PROBLEM and the log is left as it was.
    ///
    /// Called directly, the purge commits in place and waits for the commit
    /// there. The bundled server's `purge_audit_log` stages it instead, so
    /// the commit runs with the object database guard dropped.
    pub fn purge(&mut self) -> Result<u64, Error> {
        self.commit_change(StagedChange::Purge)?;
        Ok(self.total_record_count)
    }

    /// A Buffer_Size write. Writing the size the log already has changes
    /// nothing.
    pub(super) fn write_buffer_size(&mut self, value: &PropertyValue) -> Result<(), Error> {
        let size = written_buffer_size(self.log_enable, value)?;
        if size == self.buffer_size {
            return Ok(());
        }
        self.commit_change(StagedChange::BufferSize(size))
    }

    /// A Description write. A NULL changes nothing; a write of the text
    /// storage already holds changes nothing either.
    pub(super) fn write_description(&mut self, value: &PropertyValue) -> Result<(), Error> {
        if *value == PropertyValue::Null {
            return Ok(());
        }
        let text = description::written(value)?;
        if self.written_description() == Some(text.as_str()) {
            return Ok(());
        }
        self.commit_change(StagedChange::Description(text))
    }
}

/// The size a Buffer_Size write asks for, written while Enable is
/// `log_enable`, or the reason it is refused: PROPERTY / WRITE_ACCESS_DENIED
/// while logging is on, INVALID_DATA_TYPE for a value that is not Unsigned,
/// and VALUE_OUT_OF_RANGE above [`MAX_AUDIT_RECORDS`]. That includes 2^32-1,
/// which Clause 12.64.9 sets aside for a log whose size is unknown.
pub(super) fn written_buffer_size(log_enable: bool, value: &PropertyValue) -> Result<u32, Error> {
    if log_enable {
        return Err(property_error(ErrorCode::WRITE_ACCESS_DENIED));
    }
    let PropertyValue::Unsigned(size) = value else {
        return Err(property_error(ErrorCode::INVALID_DATA_TYPE));
    };
    u32::try_from(*size)
        .ok()
        .filter(|size| *size <= MAX_AUDIT_RECORDS)
        .ok_or_else(|| property_error(ErrorCode::VALUE_OUT_OF_RANGE))
}

/// What the log will hold, as far as a change's entries depend on it,
/// once the changes before it in the same transaction are made.
#[derive(Clone, Copy, Debug)]
pub(super) struct Prospect {
    pub(super) capacity: u32,
    pub(super) log_enable: bool,
    pub(super) total_record_count: u64,
}

impl Prospect {
    /// A State entry for the log as it will then stand.
    fn state(&self) -> LogState {
        LogState {
            buffer_size: self.capacity,
            log_enable: self.log_enable,
            total_record_count: self.total_record_count,
            ..LogState::default()
        }
    }

    /// Queue `record` under the next number, which it takes.
    pub(super) fn append(
        &mut self,
        building: &mut Building<'_>,
        record: &BACnetAuditLogRecord,
        scratch: &mut BytesMut,
    ) -> Result<u64, Error> {
        let number = SequenceCycle::Unsigned64
            .next(self.total_record_count)
            .unwrap_or(1);
        persistence::codec::record_len(record, scratch)?;
        building.append(number, scratch);
        self.total_record_count = number;
        Ok(number)
    }
}

/// The error a transaction the journal cannot take gets.
pub(super) fn not_queued(why: NotQueued) -> Error {
    match why {
        NotQueued::TooLong => {
            Error::limit_reached("Audit Log change is longer than one journal transaction may be")
        }
        NotQueued::Entry | NotQueued::Empty => crate::snapshot::refused_on_encode(
            "Audit Log change holds an entry the journal cannot keep",
        )
        .into(),
    }
}

/// Queue the entries of `change` to the log as `prospect` says it will
/// stand, as one transaction of `pending`, and move `prospect` on. A
/// smaller size keeps the newest records that fit. A Enable change and a
/// purge append a status record stamped with `timestamp`, and fail with
/// DEVICE / OPERATIONAL_PROBLEM without one.
pub(super) fn change_entries(
    prospect: &mut Prospect,
    change: &StagedChange,
    timestamp: Option<Timestamp>,
    pending: &mut Pending,
    scratch: &mut BytesMut,
) -> Result<(), Error> {
    let mut next = *prospect;
    let mut building = pending.transaction();
    match *change {
        StagedChange::LogEnable(log_enable) => {
            let timestamp = timestamp.ok_or_else(operational_problem)?;
            next.log_enable = log_enable;
            building.state(next.state());
            next.append(
                &mut building,
                &log_enable_record(timestamp, log_enable),
                scratch,
            )?;
        }
        StagedChange::BufferSize(size) => {
            next.capacity = size;
            building.state(next.state());
        }
        StagedChange::Description(ref text) => building.settings(&encode_settings(Some(text))),
        StagedChange::Purge => {
            let timestamp = timestamp.ok_or_else(operational_problem)?;
            building.purge();
            let mut status = LogStatus::BUFFER_PURGED;
            status.set(LogStatus::LOG_DISABLED, !next.log_enable);
            next.append(
                &mut building,
                &BACnetAuditLogRecord {
                    timestamp,
                    datum: BACnetAuditLogDatum::LogStatus(status),
                },
                scratch,
            )?;
        }
    }
    building.end().map_err(not_queued)?;
    *prospect = next;
    Ok(())
}

/// Queue the change that drops the written Description.
pub(super) fn clear_description_entries(pending: &mut Pending) -> Result<(), Error> {
    let mut building = pending.transaction();
    building.settings(&encode_settings(None));
    building.end().map(drop).map_err(not_queued)
}

fn property_error(code: ErrorCode) -> Error {
    Error::protocol(ErrorClass::PROPERTY, code)
}
