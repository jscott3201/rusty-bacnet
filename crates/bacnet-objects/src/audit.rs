//! AuditLog (type 61) and AuditReporter (type 62) objects per Addendum 135-2016bj.

use crate::prelude::*;
use alloc::borrow::Cow;
use alloc::collections::VecDeque;
use alloc::sync::Arc;

use bacnet_types::bitstring::{AuditOperationFlags, BACnetPriorityFilter, LogStatus};
use bacnet_types::constructed::{
    BACnetAuditLogDatum, BACnetAuditLogQueryParameters, BACnetAuditLogRecord,
    BACnetAuditLogRecordResult, BACnetAuditNotification, BACnetObjectSelector, BACnetRecipient,
};
use bacnet_types::enums::{
    AuditLevel, BACnetSuccessFilter, ErrorClass, ErrorCode, EventState, ObjectType,
    PropertyIdentifier, Reliability,
};
use bacnet_types::error::{Error, RangeError};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue, StatusFlags};

use crate::clock::ClockReader;
use crate::log_persistence::store::audit_store::AuditStore;
use crate::log_persistence::{LockPolicy, LogStorage};
use crate::property_metadata::PropertyMetadata;
use crate::property_metadata::read_property_list;
use crate::traits::BACnetObject;

mod association;
pub use association::{SelectedAuditReporter, TargetAuditAssociation};
mod object_policy;
mod policy_authority;
pub use object_policy::{AuditPriorityPolicy, EffectiveAuditPolicy, ObjectAuditPolicy};
pub use policy_authority::{AuditPolicyAuthority, PreparedAuditPolicyWrite};

mod buffer;
mod forwarding;
mod log_metadata;
pub use forwarding::{AuditLogForwarding, OwedForward, OwedForwards};
mod notification;
pub(crate) mod persistence;
mod receipt;
mod reporter_change;
mod reporter_delay;
pub use reporter_delay::AuditSendDelay;
mod held;
mod reporter_metadata;
mod reporter_object;
mod reporter_status;
mod staging;
pub use notification::AuditLogNotificationSink;
pub use persistence::{AuditLogSnapshot, MAX_AUDIT_RECORDS};
use persistence::{validate_record, validate_snapshot};
pub use receipt::{
    CompletedAuditReceipt, ConfirmedAuditNotificationOutcome, MAX_AUDIT_RECEIPT_KEY_BYTES,
    MAX_COMPLETED_AUDIT_RECEIPTS,
};
// For the journal's applier, which takes a receipt as the log does.
#[cfg(all(test, feature = "std"))]
pub(crate) use receipt::insert as insert_receipt;
pub(crate) use receipt::insert_removing;
// For the crate's table of range refusal texts (#1833).
pub use held::MAX_HELD_NOTIFICATION_OCTETS;
#[cfg(test)]
pub(crate) use receipt::validate_receipts;
pub use reporter_change::{
    AuditReporterAuthority, AuditReporterChangeSink, AuditReporterConfiguration,
};
pub use reporter_status::{AuditDeliveryToken, AuditReporterStatus};
pub use staging::{AuditBatchStage, StagedAuditBatch};
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[path = "audit/test_support.rs"]
pub mod test_support;

/// One owned page returned by an object-level AuditLogQuery capability.
#[derive(Debug, Clone, PartialEq)]
pub struct AuditLogQueryPage {
    /// Matching records in newest-first retained insertion order.
    pub records: Vec<BACnetAuditLogRecordResult>,
    /// Whether a complete retained-buffer scan found no unreturned match.
    pub no_more_items: bool,
}

/// Read-only query capability for an object's retained Audit Log records.
///
/// Implementations return owned pages so the server can release its object
/// database read guard before building and encoding the ComplexACK. This
/// interface never performs persistence I/O or mutates the log.
pub trait AuditLogStorage: Send + Sync {
    /// Filter and page the currently retained in-memory records.
    ///
    /// A present start is the corrected-baseline `Unsigned64` cursor
    /// (Errata 2024-04-29 item 8) and admits only literal sequence identities
    /// below it. This intentionally does not add a modular cursor across
    /// `u64::MAX -> 1`.
    fn query(
        &self,
        parameters: &BACnetAuditLogQueryParameters,
        start_at_sequence_number: Option<u64>,
        requested_count: u16,
    ) -> AuditLogQueryPage;

    /// The retained records oldest-to-newest, each with its sequence number.
    ///
    /// This is the Log_Buffer list that ReadRange pages (Clause 12.64.10), the
    /// same ring `query` scans, so the two services never see different
    /// copies. The view is borrowed: the caller reads it under its object
    /// database guard, and nothing is copied or persisted.
    ///
    /// The numbers are nonzero and rise from the oldest record, 2^64 - 1
    /// wrapping to 1. The built-in log numbers its records on by one, but
    /// for the numbers of a change storage failed to keep, which no record
    /// takes (#2921): the ring then skips them. ReadRange computes where a
    /// sequence number sits as if none were skipped, checks the record it
    /// computes, and searches the ring when that record has another number
    /// (#1536), as it has past a gap. A store whose numbers do not rise
    /// still gets records carrying the number asked for, but not always
    /// the ones a search from the oldest would find: a number held twice
    /// may be served from its later record, and a zero elsewhere in the
    /// ring goes unnoticed when the computed record matches.
    fn retained_records(&self) -> &VecDeque<BACnetAuditLogRecordResult>;
}

// ---------------------------------------------------------------------------
// AuditLog (type 61)
// ---------------------------------------------------------------------------

/// BACnet AuditLog object, kept in a two-slot image and a journal on the
/// storage the application gives it (#2921).
///
/// Every change is one journal transaction, synchronized before the log
/// serves it or a request about it is answered: a record is acknowledged
/// once its sync has returned. See `docs/design/log-append-persistence.md`
/// for the layout, and `with_file` (with `std`) for files beside a
/// path.
///
/// # Record numbers can skip
///
/// A record storage failed to keep spends its number, and no later record
/// takes it, so after a storage failure the buffer's numbers can skip one
/// or more. A ReadRange by sequence number whose reference is a skipped
/// number names no record and returns no items, whatever its count. A
/// client that reads on from a number it keeps should start again from
/// the last number it actually read, or read by time, or use
/// AuditLogQuery, which steps over the gap.
///
/// # Unwind safety
///
/// The log is neither `UnwindSafe` nor `RefUnwindSafe`, by decision (#1452).
/// It holds the [`ClockReader`] the application supplies, which runs on the
/// caller's thread with nothing to catch its panics, so asserting the traits
/// for it would claim more than the type can promise. It also keeps the
/// result of each staged batch that settled before its request collected it,
/// and that result's [`Error`] can wrap a `std::io::Error`, which has
/// neither trait. Caller clocks get no unwind-safety bound.
pub struct AuditLogObject {
    oid: ObjectIdentifier,
    name: String,
    description: String,
    /// Whether `description` is one a peer wrote and storage holds
    /// (#2407): it then wins over [`set_description`](Self::set_description)
    /// until [`clear_written_description`](Self::clear_written_description).
    description_kept: bool,
    log_enable: bool,
    buffer_size: u32,
    buffer: VecDeque<BACnetAuditLogRecordResult>,
    completed_receipts: Vec<CompletedAuditReceipt>,
    total_record_count: u64,
    status_flags: StatusFlags,
    forwarding: Option<Arc<AuditLogForwarding>>,
    /// The storage, and the writer its calls run on.
    store: AuditStore,
    /// Changes the log has taken since it opened: what a staged step must
    /// build on.
    version: u64,
    /// A change, while its staged job runs.
    staged: Option<staging::StagedCommit>,
    /// Staged batches settled before their requests finished them.
    settled: VecDeque<staging::Settled>,
    /// Unconfirmed notifications held while the log refuses records.
    held: held::Held,
    next_token: u64,
    /// Space a record is encoded in before it is queued.
    scratch: bytes::BytesMut,
    clock: Option<Arc<dyn ClockReader>>,
}

impl AuditLogObject {
    /// Open one Audit Log on `storage`, or start it there as configured.
    ///
    /// `buffer_size` sizes a log that storage does not hold yet. A log
    /// reopened from storage keeps the Buffer_Size it stored, which a write
    /// may have changed since (#1238), and logs a warning when that differs
    /// from `buffer_size`. To give a stored log a new size, turn Enable
    /// off, write Buffer_Size and turn it on again, or start from empty
    /// storage.
    ///
    /// Storage keeps a Description a peer writes too (#2407), at most
    /// 16 KiB: it is saved before the write is answered, a write whose save
    /// fails is refused with DEVICE / OPERATIONAL_PROBLEM, and the saved one
    /// is served from the start and wins over
    /// [`set_description`](Self::set_description).
    ///
    /// The start puts storage in order before the log takes a record: it
    /// writes an image of a new log, writes an image 0.16 left (schema
    /// version 4 or older, in the same two slot files) again in this
    /// build's version, which 0.16 then refuses, and keeps a numbered copy
    /// of a damaged journal before it moves the record count past every
    /// number the damage could have taken. A copy that cannot be kept
    /// leaves the files as they were found, under the lock: the log
    /// serves what it loaded, refuses records (holding a peer's
    /// unconfirmed notifications in memory), reports Reliability
    /// UNRELIABLE_OTHER, and tries the copy again on the server's pass,
    /// after a wait that doubles from 1 s to 60 s, and at each start.
    ///
    /// Every record is acknowledged as stored, so the log refuses storage
    /// that keeps no second writer out
    /// ([`WriterExclusion::None`](crate::log_persistence::WriterExclusion::None): a file
    /// system without file locks, or a backend of the application's own
    /// that says so) with [`Error::InvalidConfig`], unless `lock` is
    /// [`LockPolicy::WarnIfUnsupported`]: then it opens with a warning.
    /// Pass `Require` unless the application knows nothing else writes
    /// the storage.
    pub fn new(
        instance: u32,
        name: impl Into<String>,
        buffer_size: u32,
        storage: Arc<dyn LogStorage>,
        lock: LockPolicy,
    ) -> Result<Self, Error> {
        let oid = ObjectIdentifier::new(ObjectType::AUDIT_LOG, instance)?;
        if buffer_size > MAX_AUDIT_RECORDS {
            return Err(RangeError::new("AuditLog capacity {} exceeds {}")
                .with_values(u64::from(buffer_size), u64::from(MAX_AUDIT_RECORDS))
                .into());
        }
        let (opening, read) = AuditStore::open(oid, storage, lock)?;
        let live = match read.snapshot {
            Some(snapshot) => {
                if snapshot.capacity != buffer_size {
                    log_warn!(
                        audit_log = %oid,
                        configured = buffer_size,
                        stored = snapshot.capacity,
                        "Audit Log keeps the Buffer_Size it stored, not the one configured"
                    );
                }
                snapshot
            }
            None => AuditLogSnapshot {
                object_identifier: oid,
                generation: 1,
                capacity: buffer_size,
                log_enable: true,
                total_record_count: read.total_record_count,
                records: Vec::new(),
                completed_receipts: Vec::new(),
                description: None,
            },
        };
        validate_snapshot(&live)?;
        let (store, snapshot) = opening.finish(oid, live)?;
        Ok(Self {
            oid,
            name: name.into(),
            description_kept: snapshot.description.is_some(),
            description: snapshot.description.unwrap_or_default(),
            log_enable: snapshot.log_enable,
            buffer_size: snapshot.capacity,
            buffer: snapshot.records.into(),
            completed_receipts: snapshot.completed_receipts,
            total_record_count: snapshot.total_record_count,
            status_flags: StatusFlags::empty(),
            forwarding: None,
            store,
            version: 0,
            staged: None,
            settled: VecDeque::new(),
            held: held::Held::default(),
            next_token: 0,
            scratch: bytes::BytesMut::new(),
            clock: None,
        })
    }

    /// [`new`](Self::new) on files beside `base_path`: `base_path.slot0`
    /// and `.slot1` (the files 0.16 kept the log in, which open as they
    /// are), `.journal`, and `.lock`, which this log holds locked while it
    /// has them open, so that a second opener, in this process or
    /// another, is refused.
    ///
    /// On a file system that has no file locks, `lock` says what happens,
    /// as for the storage of the three other logs:
    /// [`LockPolicy::Require`] refuses to open, with
    /// [`Error::InvalidConfig`], and [`LockPolicy::WarnIfUnsupported`]
    /// opens with a warning, after which a second process opening the
    /// same files is no longer refused. Pass `Require` unless the
    /// application knows it is the only process that opens them.
    #[cfg(feature = "std")]
    pub fn with_file(
        instance: u32,
        name: impl Into<String>,
        buffer_size: u32,
        base_path: impl AsRef<std::path::Path>,
        lock: LockPolicy,
    ) -> Result<Self, Error> {
        let storage = crate::log_persistence::FileLogStorage::new(base_path, lock)?;
        Self::new(instance, name, buffer_size, Arc::new(storage), lock)
    }

    /// Append one application-supplied record when logging is enabled.
    pub fn add_record(&mut self, record: BACnetAuditLogRecord) -> Result<Option<u64>, Error> {
        if !self.log_enable {
            return Ok(None);
        }
        validate_record(&record)?;
        self.settle_staged();
        let mut changes = crate::log_persistence::store::delta::Pending::default();
        let mut prospect = self.prospect();
        let mut building = changes.transaction();
        let sequence_number = prospect.append(&mut building, &record, &mut self.scratch)?;
        building.end().map_err(buffer::not_queued)?;
        self.commit_in_place(changes)?;
        Ok(Some(sequence_number))
    }

    /// Get the current buffer contents.
    pub fn records(&self) -> &VecDeque<BACnetAuditLogRecordResult> {
        &self.buffer
    }

    /// Buffer_Size: the ring's capacity, as configured or last written.
    pub fn buffer_size(&self) -> u32 {
        self.buffer_size
    }

    /// Persisted logging enable policy.
    pub fn log_enable(&self) -> bool {
        self.log_enable
    }

    /// Monotonic record identity counter with BACnet MAX-to-one wrap.
    pub fn total_record_count(&self) -> u64 {
        self.total_record_count
    }

    /// The generation of the newest image storage holds: the number of
    /// the last journal transaction folded into it. It moves at a
    /// checkpoint, not at each change.
    pub fn generation(&self) -> u64 {
        self.store.generation()
    }

    /// Set the description string. Once storage holds a Description a
    /// peer wrote, that one wins and this leaves it alone (#2407), until
    /// [`clear_written_description`](Self::clear_written_description).
    pub fn set_description(&mut self, desc: impl Into<String>) {
        if !self.description_kept {
            self.description = desc.into();
        }
    }

    /// The Description storage holds, one a peer wrote now or before a
    /// restart (#2407); `None` while there is none.
    pub fn written_description(&self) -> Option<&str> {
        self.description_kept.then_some(self.description.as_str())
    }

    /// Drop the Description a write saved (#2407): storage keeps none from
    /// now on, so [`set_description`](Self::set_description) applies
    /// again. The text served now stays until it, or a write, changes it.
    /// Stored before it returns; a store that fails keeps the written
    /// Description and returns storage's error.
    /// Does nothing while no saved Description is held. Call it before the
    /// object joins the database, as the setters are, not under the
    /// database guard: it waits for its commit.
    pub fn clear_written_description(&mut self) -> Result<(), Error> {
        if !self.description_kept {
            return Ok(());
        }
        self.settle_staged();
        let mut changes = crate::log_persistence::store::delta::Pending::default();
        buffer::clear_description_entries(&mut changes)?;
        self.commit_in_place(changes)
    }

    fn valid_timestamp(
        &self,
    ) -> Result<
        (
            bacnet_types::primitives::Date,
            bacnet_types::primitives::Time,
        ),
        Error,
    > {
        let frame = self
            .clock
            .as_ref()
            .and_then(|clock| clock.read_clock())
            .filter(|frame| frame.is_valid_actual_datetime())
            .ok_or(Error::protocol(
                ErrorClass::DEVICE,
                ErrorCode::OPERATIONAL_PROBLEM,
            ))?;
        Ok((frame.local_date, frame.local_time))
    }

    /// What a change's entries build on: the log as it serves.
    fn prospect(&self) -> buffer::Prospect {
        buffer::Prospect {
            capacity: self.buffer_size,
            log_enable: self.log_enable,
            total_record_count: self.total_record_count,
        }
    }

    /// The state served, whole: what an image from memory holds.
    fn current_snapshot(&self) -> AuditLogSnapshot {
        AuditLogSnapshot {
            object_identifier: self.oid,
            generation: self.store.generation(),
            capacity: self.buffer_size,
            log_enable: self.log_enable,
            total_record_count: self.total_record_count,
            records: self.buffer.iter().cloned().collect(),
            completed_receipts: self.completed_receipts.clone(),
            description: self.written_description().map(String::from),
        }
    }
}

/// The log-status record a Enable change appends.
fn log_enable_record(
    timestamp: (
        bacnet_types::primitives::Date,
        bacnet_types::primitives::Time,
    ),
    log_enable: bool,
) -> BACnetAuditLogRecord {
    BACnetAuditLogRecord {
        timestamp,
        datum: BACnetAuditLogDatum::LogStatus(if log_enable {
            LogStatus::empty()
        } else {
            LogStatus::LOG_DISABLED
        }),
    }
}

fn recipient_matches(
    actual: &BACnetRecipient,
    required_identifier: ObjectIdentifier,
    optional_address: Option<&bacnet_types::constructed::BACnetAddress>,
) -> bool {
    match actual {
        BACnetRecipient::Device(identifier) => *identifier == required_identifier,
        BACnetRecipient::Address(address) => {
            optional_address.is_some_and(|filter| address == filter)
        }
    }
}

fn operation_matches(
    notification: &BACnetAuditNotification,
    operations: Option<bacnet_types::bitstring::AuditOperationFlags>,
    success_filter: BACnetSuccessFilter,
) -> bool {
    operations.is_none_or(|flags| flags.contains(notification.operation))
        // Corrected-baseline three-state filtering (RB-20, Errata 2024-04-29
        // item 7): ALL matches every outcome, SUCCESSES_ONLY matches records
        // without a result, and FAILURES_ONLY matches records with one. A
        // reserved raw value matches nothing rather than widening the query.
        && match success_filter.to_raw() {
            0 => true,
            1 => notification.result.is_none(),
            2 => notification.result.is_some(),
            _ => false,
        }
}

fn query_matches(
    notification: &BACnetAuditNotification,
    parameters: &BACnetAuditLogQueryParameters,
) -> bool {
    match parameters {
        BACnetAuditLogQueryParameters::ByTarget {
            target_device_identifier,
            target_device_address,
            target_object_identifier,
            target_property_identifier,
            target_array_index,
            target_priority,
            operations,
            successful_actions_only,
        } => {
            recipient_matches(
                &notification.target_device,
                *target_device_identifier,
                target_device_address.as_ref(),
            ) && target_object_identifier
                .is_none_or(|filter| notification.target_object == Some(filter))
                && target_property_identifier.is_none_or(|filter| {
                    notification.target_property.as_ref().is_some_and(|property| {
                        property.property_identifier == filter
                    })
                })
                && target_array_index.is_none_or(|filter| {
                    notification.target_property.as_ref().is_some_and(|property| {
                        property.property_array_index == Some(filter)
                    })
                })
                // Clause 13.19 says a record without Priority matches any
                // requested Target Priority.
                && target_priority.is_none_or(|filter| {
                    notification
                        .target_priority
                        .is_none_or(|priority| priority == filter)
                })
                && operation_matches(notification, *operations, *successful_actions_only)
        }
        BACnetAuditLogQueryParameters::BySource {
            source_device_identifier,
            source_device_address,
            source_object_identifier,
            operations,
            successful_actions_only,
        } => {
            recipient_matches(
                &notification.source_device,
                *source_device_identifier,
                source_device_address.as_ref(),
            ) && source_object_identifier
                .is_none_or(|filter| notification.source_object == Some(filter))
                && operation_matches(notification, *operations, *successful_actions_only)
        }
    }
}

impl AuditLogStorage for AuditLogObject {
    fn query(
        &self,
        parameters: &BACnetAuditLogQueryParameters,
        start_at_sequence_number: Option<u64>,
        requested_count: u16,
    ) -> AuditLogQueryPage {
        let limit = usize::from(requested_count).min(MAX_AUDIT_RECORDS as usize);
        let mut records = Vec::with_capacity(limit.min(self.buffer.len()));
        let mut unreturned_match = false;

        // The ring is stored oldest-to-newest. Reverse insertion order is the
        // query order even across sequence wrap; numeric sorting would turn
        // retained [MAX, 1] into the wrong chronology.
        for result in self.buffer.iter().rev() {
            if start_at_sequence_number.is_some_and(|start| result.sequence_number >= start) {
                continue;
            }
            let BACnetAuditLogDatum::AuditNotification(notification) = &result.record.datum else {
                continue;
            };
            if !query_matches(notification, parameters) {
                continue;
            }
            if records.len() < limit {
                records.push(result.clone());
            } else {
                // Keep scanning the complete retained snapshot so a full page
                // can still truthfully distinguish exhaustion from a later
                // eligible match. This also defines count=0.
                unreturned_match = true;
            }
        }

        AuditLogQueryPage {
            records,
            no_more_items: !unreturned_match,
        }
    }

    fn retained_records(&self) -> &VecDeque<BACnetAuditLogRecordResult> {
        &self.buffer
    }
}

impl BACnetObject for AuditLogObject {
    crate::traits::no_event_standing!();

    fn object_identifier(&self) -> ObjectIdentifier {
        self.oid
    }

    fn object_name(&self) -> &str {
        &self.name
    }

    fn read_property(
        &self,
        property: PropertyIdentifier,
        array_index: Option<u32>,
    ) -> Result<PropertyValue, Error> {
        crate::property_metadata::check_read_array_index(self, property, array_index)?;
        match property {
            p if p == PropertyIdentifier::OBJECT_IDENTIFIER => {
                Ok(PropertyValue::ObjectIdentifier(self.oid))
            }
            p if p == PropertyIdentifier::OBJECT_NAME => {
                Ok(PropertyValue::CharacterString(self.name.clone()))
            }
            p if p == PropertyIdentifier::DESCRIPTION => {
                Ok(PropertyValue::CharacterString(self.description.clone()))
            }
            p if p == PropertyIdentifier::OBJECT_TYPE => {
                Ok(PropertyValue::Enumerated(ObjectType::AUDIT_LOG.to_raw()))
            }
            p if p == PropertyIdentifier::ENABLE => Ok(PropertyValue::Boolean(self.log_enable)),
            p if p == PropertyIdentifier::BUFFER_SIZE => {
                Ok(PropertyValue::Unsigned(self.buffer_size as u64))
            }
            p if p == PropertyIdentifier::RECORD_COUNT => {
                Ok(PropertyValue::Unsigned(self.buffer.len() as u64))
            }
            p if p == PropertyIdentifier::TOTAL_RECORD_COUNT => {
                Ok(PropertyValue::Unsigned(self.total_record_count))
            }
            p if p == PropertyIdentifier::STATUS_FLAGS => {
                let mut flags = self.status_flags;
                flags.set(
                    StatusFlags::FAULT,
                    self.served_reliability() != Reliability::NO_FAULT_DETECTED,
                );
                Ok(PropertyValue::BitString {
                    unused_bits: 4,
                    data: vec![flags.bits() << 4],
                })
            }
            p if self.forwarding.is_some() && p == PropertyIdentifier::MEMBER_OF => {
                Ok(crate::device_reference::reference_value(
                    self.forwarding.as_ref().unwrap().parent(),
                ))
            }
            p if self.forwarding.is_some() && p == PropertyIdentifier::DELETE_ON_FORWARD => {
                Ok(PropertyValue::Boolean(false))
            }
            p if self.forwarding.is_some()
                && p == PropertyIdentifier::ISSUE_CONFIRMED_NOTIFICATIONS =>
            {
                Ok(PropertyValue::Boolean(true))
            }
            p if p == PropertyIdentifier::RELIABILITY => Ok(PropertyValue::Enumerated(
                self.served_reliability().to_raw(),
            )),
            p if p == PropertyIdentifier::EVENT_STATE => {
                Ok(PropertyValue::Enumerated(EventState::NORMAL.to_raw()))
            }
            p if p == PropertyIdentifier::PROPERTY_LIST => {
                read_property_list(&self.property_metadata(), array_index)
            }
            // ReadRange pages the ring through
            // `AuditLogStorage::retained_records`.
            p if p == PropertyIdentifier::LOG_BUFFER => {
                Err(crate::log_buffer::log_buffer_read_denied())
            }
            _ => Err(Error::protocol(
                ErrorClass::PROPERTY,
                ErrorCode::UNKNOWN_PROPERTY,
            )),
        }
    }

    fn write_property(
        &mut self,
        property: PropertyIdentifier,
        array_index: Option<u32>,
        value: PropertyValue,
        _priority: Option<u8>,
    ) -> Result<(), Error> {
        crate::property_metadata::check_write_array_index(&*self, property, array_index)?;
        if property == PropertyIdentifier::ENABLE {
            if let PropertyValue::Boolean(v) = value {
                if v == self.log_enable {
                    return Ok(());
                }
                return self.commit_change(staging::StagedChange::LogEnable(v));
            }
            return Err(Error::protocol(
                ErrorClass::PROPERTY,
                ErrorCode::INVALID_DATA_TYPE,
            ));
        }
        if property == PropertyIdentifier::BUFFER_SIZE {
            return self.write_buffer_size(&value);
        }
        // Clause 12.64.11 keeps an Audit Log's Record_Count read-only, so no
        // peer can purge the log; the application uses `purge`.
        if property == PropertyIdentifier::RECORD_COUNT {
            return Err(Error::protocol(
                ErrorClass::PROPERTY,
                ErrorCode::WRITE_ACCESS_DENIED,
            ));
        }
        if property == PropertyIdentifier::DESCRIPTION {
            return self.write_description(&value);
        }
        Err(crate::common::unhandled_write_error(
            self.property_metadata().as_ref(),
            property,
        ))
    }

    fn property_metadata(&self) -> Cow<'_, [PropertyMetadata]> {
        log_metadata::for_object(self)
    }

    fn audit_log(&self) -> Option<&dyn crate::traits::AuditLog> {
        Some(self)
    }

    fn audit_log_mut(&mut self) -> Option<&mut dyn crate::traits::AuditLog> {
        Some(self)
    }

    #[cfg(feature = "durable-writes")]
    fn durable_writes(&mut self) -> Option<&mut dyn crate::durable::DurableWrites> {
        Some(self)
    }

    #[cfg(feature = "durable-writes")]
    fn holds_storage_lock(&self) -> bool {
        !self.store.is_released()
    }

    fn timed(&mut self) -> Option<&mut dyn crate::traits::Timed> {
        Some(self)
    }
}

impl crate::traits::AuditLog for AuditLogObject {
    fn storage(&self) -> &dyn AuditLogStorage {
        self
    }

    fn forwarding(&self) -> Option<Arc<AuditLogForwarding>> {
        self.forwarding.clone()
    }

    fn set_parent(
        &mut self,
        parent: bacnet_types::constructed::BACnetDeviceObjectReference,
    ) -> Result<(), Error> {
        self.set_member_of(Some(parent));
        Ok(())
    }

    fn notification_sink(&mut self) -> Option<&mut dyn AuditLogNotificationSink> {
        Some(self)
    }
}

impl crate::traits::Timed for AuditLogObject {
    fn bind_clocks(&mut self, clocks: &crate::traits::Clocks) {
        self.clock = clocks.clock.clone();
    }

    fn advance_monotonic_time(&mut self, now: core::time::Duration) -> bool {
        self.storage_pass(now);
        false
    }
}

// ---------------------------------------------------------------------------
// AuditReporter (type 62)
// ---------------------------------------------------------------------------

/// BACnet AuditReporter object — configures which audit notifications to send.
///
/// Ordinary Reporters are always targets. Source ownership is an endpoint-private
/// adapter, not a mutable flag or capability available from this crate.
///
/// ```compile_fail,E0599
/// use bacnet_objects::{audit::AuditReporterObject, database::ObjectDatabase, traits::BACnetObject};
/// let reporter = AuditReporterObject::new(1, "Reporter").unwrap();
/// let oid = reporter.object_identifier();
/// let mut db = ObjectDatabase::new();
/// db.add(Box::new(reporter)).unwrap();
/// AuditReporterObject::designate_source_internal(&mut db, oid).unwrap();
/// ```
///
/// ```compile_fail,E0432
/// use bacnet_objects::audit::SourceReporterBinding;
/// ```
pub struct AuditReporterObject {
    oid: ObjectIdentifier,
    name: String,
    status: Arc<AuditReporterStatus>,
    change_sink: Option<alloc::sync::Weak<dyn AuditReporterChangeSink>>,
    change_owner: alloc::sync::Weak<crate::database::AuditOwnership>,
    clock: Option<Arc<dyn ClockReader>>,
}

impl AuditReporterObject {
    /// Construct a disabled target Reporter, not yet bound to a server destination.
    pub fn new(instance: u32, name: impl Into<String>) -> Result<Self, Error> {
        Ok(Self {
            oid: ObjectIdentifier::new(ObjectType::AUDIT_REPORTER, instance)?,
            name: name.into(),
            status: Arc::new(AuditReporterStatus::default()),
            change_sink: None,
            change_owner: alloc::sync::Weak::new(),
            clock: None,
        })
    }
    /// Change Description through the installed target owner, if any.
    pub fn set_description(&mut self, desc: impl Into<String>) -> Result<(), Error> {
        AuditReporterAuthority::new(self).write_description(
            PropertyValue::CharacterString(desc.into()),
            None,
            None,
        )
    }
    /// Nominal selector membership; mandatory self-reporting is a separate election.
    #[doc(hidden)]
    pub fn monitors_object_internal(&self, target: ObjectIdentifier) -> bool {
        self.configuration_internal().monitors(target)
    }
    #[doc(hidden)]
    pub fn monitors_unassigned_create_internal(&self, kind: ObjectType) -> bool {
        self.configuration_internal().monitors_unassigned(kind)
    }
    /// Evaluate an already associated Reporter's WRITE filter.
    #[doc(hidden)]
    pub fn reports_write_internal(
        &self,
        property: PropertyIdentifier,
        command_priority: Option<u8>,
    ) -> bool {
        ObjectAuditPolicy::default()
            .effective_internal(&self.configuration_internal())
            .reports(
                bacnet_types::enums::AuditOperation::WRITE,
                Some(property),
                command_priority,
            )
    }
    /// Instance-owned configuration and delivery authority.
    #[doc(hidden)]
    pub fn status_internal(&self) -> Arc<AuditReporterStatus> {
        Arc::clone(&self.status)
    }
    #[doc(hidden)]
    pub fn confirmed_internal(&self) -> bool {
        self.status.confirmed()
    }
    fn reliability(&self) -> Reliability {
        if !self.configuration_internal().enabled() {
            Reliability::NO_FAULT_DETECTED
        } else {
            self.status.reliability()
        }
    }
}

#[cfg(test)]
#[path = "audit/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "audit/query_tests.rs"]
mod query_tests;

#[cfg(test)]
#[path = "audit/notification_tests.rs"]
mod notification_tests;

#[cfg(test)]
#[path = "audit/receipt_tests.rs"]
mod receipt_tests;

// std: these load and save through the file backend.
#[cfg(all(test, feature = "std"))]
#[path = "audit/persistence_receipt_tests.rs"]
mod persistence_receipt_tests;

// std: these load and save through the file backend.
#[cfg(all(test, feature = "std"))]
#[path = "audit/persistence_schema_tests.rs"]
mod persistence_schema_tests;

#[path = "audit/reporter_configuration.rs"]
mod reporter_configuration;

#[cfg(test)]
#[path = "audit/reporter_delay_tests.rs"]
mod reporter_delay_tests;

#[cfg(test)]
#[path = "audit/staging_tests.rs"]
mod staging_tests;

#[cfg(test)]
#[path = "audit/buffer_tests.rs"]
mod buffer_tests;

// std: read through the test-support encoder of a journaled image.
#[cfg(all(test, feature = "std"))]
#[path = "audit/journal_family_tests.rs"]
mod journal_family_tests;

// std: threads, and files.
#[cfg(all(test, feature = "std"))]
#[path = "audit/exclusion_tests.rs"]
mod exclusion_tests;
#[cfg(all(test, feature = "std"))]
#[path = "audit/held_forward_tests.rs"]
mod held_forward_tests;
#[cfg(all(test, feature = "std"))]
#[path = "audit/held_tests.rs"]
mod held_tests;
#[cfg(all(test, feature = "std"))]
#[path = "audit/journal_staged_tests.rs"]
mod journal_staged_tests;
#[cfg(all(test, feature = "std"))]
#[path = "audit/journal_tests.rs"]
mod journal_tests;
#[cfg(all(test, feature = "std"))]
#[path = "audit/storage_fault_tests.rs"]
mod storage_fault_tests;
