//! The Audit Log's family ([`ImageFamily`]): its image, and the one
//! function that applies a journal's entries to it.
//!
//! An Audit Log answers for a record only once the record is in storage
//! and synchronized, so it takes the other side of every switch the
//! three logs leave off ([`Policy::ACKNOWLEDGED`]): no sync markers and
//! no hole rule, a torn write and a blank journal are damage, a damaged
//! journal whose copy cannot be kept leaves the start unfinished, and a
//! journal past its limit refuses the start.
//!
//! # The entries
//!
//! - **Append**: a record under the number it carries, which the
//!   journal's codec has held to be the next one. A full buffer drops its
//!   oldest record for it, and a buffer of no size only counts.
//! - **Replace**: the record held under a number, written again: the
//!   other side's notification merged into a stored record. The record
//!   must be held; the codec cannot tell, since a log that skipped
//!   numbers holds records further back than it holds records.
//! - **Purge**: every record dropped. The status record a purge leaves is
//!   an Append after it.
//! - **State**: Enable and Buffer_Size, which a peer may write on this
//!   log. A smaller size keeps the newest records that fit, as the log
//!   does. The fields an Audit Log has none of are zero.
//! - **Settings**: the written Description: one octet, 0 for none or 1,
//!   and after a 1 its UTF-8. Never empty, so it is never read as the
//!   three logs' sync marker.
//! - **Receipt**: a completed confirmed request, taken as the log takes
//!   one: receipts past their retention go first, then the oldest of a
//!   full list. One that repeats a held key is refused; the log's side
//!   never journals a duplicate.
//!
//! A transaction applies whole or not at all. Its entries are decoded
//! before anything changes, and each change is kept so that an entry
//! which does not fit (a Replace of a record not held, a repeated
//! receipt) takes the ones before it back.
//!
//! # What the applier does not check
//!
//! That the state still fits a slot. The log's side refuses a change
//! that would take its image past the slot's limit before it queues it,
//! so a journal this build wrote never leads there, and adding up every
//! record's octets for each transaction would cost a replay more than
//! the journal's own checksums do. A journal that does lead there (its
//! checksums made to pass by other means) fails when the image is
//! encoded: the start that must write one is refused, and a checkpoint
//! fails into the writer's refusal, which the log's side answers from
//! memory.

use alloc::collections::VecDeque;

use bacnet_encoding::constructed::decode_audit_log_record;
use bacnet_types::constructed::{BACnetAuditLogRecord, BACnetAuditLogRecordResult};
use bacnet_types::error::PersistenceError;
use bacnet_types::primitives::ObjectIdentifier;
use bytes::BytesMut;

use super::family::{Apply, ImageFamily, Policy};
use crate::audit::persistence::codec;
use crate::audit::{
    AuditLogSnapshot, CompletedAuditReceipt, ConfirmedAuditNotificationOutcome, MAX_AUDIT_RECORDS,
    insert_receipt,
};
use crate::prelude::*;
use crate::snapshot::journal::{self, Entries, Entry, Image, SequenceCycle};
use crate::write_config::description::MAX_OCTETS as MAX_DESCRIPTION_OCTETS;

/// The Audit Log's family.
pub(crate) struct AuditLogs;

impl ImageFamily for AuditLogs {
    type Snapshot = AuditLogSnapshot;
    type Replaying = Replaying;

    const WHAT: &'static str = codec::WHAT;
    const SCHEMA_VERSION: u16 = codec::SCHEMA_VERSION_JOURNALED;
    const MAX_IMAGE_OCTETS: usize = codec::MAX_SNAPSHOT_BYTES;
    const CYCLE: SequenceCycle = SequenceCycle::Unsigned64;
    // Every change is one transaction, synchronized before it is
    // answered: an emptied journal has room for the longest one.
    const MIN_HARD_CAP: usize = journal::TRANSACTIONS_OFFSET + journal::MAX_TRANSACTION_LEN;
    const POLICY: Policy = Policy::ACKNOWLEDGED;

    fn encode(snapshot: &AuditLogSnapshot) -> Result<Vec<u8>, PersistenceError> {
        codec::encode_for_version(snapshot, codec::SCHEMA_VERSION_JOURNALED)
    }

    fn decode(
        octets: &[u8],
        object: ObjectIdentifier,
    ) -> Result<AuditLogSnapshot, PersistenceError> {
        codec::decode(octets, object)
    }

    fn generation(snapshot: &AuditLogSnapshot) -> u64 {
        snapshot.generation
    }

    fn set_generation(snapshot: &mut AuditLogSnapshot, generation: u64) {
        snapshot.generation = generation;
    }

    fn total_record_count(snapshot: &AuditLogSnapshot) -> u64 {
        snapshot.total_record_count
    }

    fn set_total_record_count(snapshot: &mut AuditLogSnapshot, count: u64) {
        snapshot.total_record_count = count;
    }

    fn replaying(image: AuditLogSnapshot) -> Replaying {
        Replaying::of(image)
    }
}

/// The octets of a Settings entry for a written Description, or for none.
// The log's side queues it once the Audit Log keeps a journal (#2921);
// until then only the tests do.
#[allow(dead_code)]
pub(crate) fn encode_settings(description: Option<&str>) -> Vec<u8> {
    let text = description.unwrap_or_default();
    let mut settings = Vec::with_capacity(1 + text.len());
    settings.push(u8::from(description.is_some()));
    settings.extend_from_slice(text.as_bytes());
    settings
}

/// The written Description a Settings entry's octets hold.
fn decode_settings(octets: &[u8]) -> Result<Option<String>, &'static str> {
    match octets.split_first() {
        Some((0, [])) => Ok(None),
        Some((1, text)) if text.len() <= MAX_DESCRIPTION_OCTETS => core::str::from_utf8(text)
            .map(|text| Some(String::from(text)))
            .map_err(|_| "Description is not UTF-8"),
        Some((1, _)) => Err("Description exceeds its cap"),
        _ => Err("settings do not decode"),
    }
}

/// One entry, decoded and checked on its own, waiting for the rest of
/// its transaction.
enum Step {
    Append(u64, BACnetAuditLogRecord),
    Replace(u64, BACnetAuditLogRecord),
    Purge,
    State { capacity: u32, log_enable: bool },
    Settings(Option<String>),
    Receipt(CompletedAuditReceipt),
}

/// What a step changed, to take it back.
enum Undo {
    Append {
        total_record_count: u64,
        pushed: bool,
        dropped: Option<BACnetAuditLogRecordResult>,
    },
    Replace(usize, BACnetAuditLogRecord),
    Purge(VecDeque<BACnetAuditLogRecordResult>),
    State {
        capacity: u32,
        log_enable: bool,
        dropped: Vec<BACnetAuditLogRecordResult>,
    },
    Settings(Option<String>),
    Receipts(Vec<CompletedAuditReceipt>),
}

/// An Audit Log's state with a journal's transactions being applied to
/// it.
pub(crate) struct Replaying {
    /// Everything but the records.
    head: AuditLogSnapshot,
    /// The records held, oldest first.
    records: VecDeque<BACnetAuditLogRecordResult>,
    /// The steps of the transaction in hand, and what they changed; kept
    /// for their allocations.
    steps: Vec<Step>,
    undo: Vec<Undo>,
    /// Space to encode a record in.
    scratch: BytesMut,
}

impl Replaying {
    /// Start from `image`, as its slot held it.
    fn of(mut image: AuditLogSnapshot) -> Self {
        let records = VecDeque::from(core::mem::take(&mut image.records));
        Self {
            head: image,
            records,
            steps: Vec::new(),
            undo: Vec::new(),
            scratch: BytesMut::new(),
        }
    }

    /// A record an entry carries: one that decodes, to its last octet,
    /// and encodes again, as every record of an image does.
    fn record(&mut self, octets: &[u8]) -> Result<BACnetAuditLogRecord, &'static str> {
        let record = decode_audit_log_record(octets).map_err(|_| "record does not decode")?;
        codec::record_len(&record, &mut self.scratch)
            .map_err(|_| "record does not encode again")?;
        Ok(record)
    }

    /// Decode `entries` into steps, changing nothing.
    fn decode(&mut self, entries: Entries<'_>) -> Result<(), &'static str> {
        self.steps.clear();
        for entry in entries {
            let step = match entry {
                Entry::Append {
                    sequence_number,
                    record,
                } => Step::Append(sequence_number, self.record(record)?),
                Entry::Replace {
                    sequence_number,
                    record,
                } => Step::Replace(sequence_number, self.record(record)?),
                Entry::Purge => Step::Purge,
                Entry::State(state) => {
                    if state.buffer_size > MAX_AUDIT_RECORDS {
                        return Err("State entry's Buffer_Size exceeds the cap");
                    }
                    if state.stop_when_full
                        || state.last_notify_record != 0
                        || state.records_since_notification_from != 0
                        || state.notification_threshold != 0
                    {
                        return Err("State entry holds what an Audit Log has none of");
                    }
                    Step::State {
                        capacity: state.buffer_size,
                        log_enable: state.log_enable,
                    }
                }
                Entry::Settings(octets) => Step::Settings(decode_settings(octets)?),
                Entry::Receipt {
                    completed_at_unix_millis,
                    key,
                } => Step::Receipt(
                    CompletedAuditReceipt::new(key.to_vec(), completed_at_unix_millis)
                        .map_err(|_| "receipt key does not fit")?,
                ),
            };
            self.steps.push(step);
        }
        Ok(())
    }

    /// Make one step's change, keeping what it replaced.
    fn step(&mut self, step: Step) -> Result<(), &'static str> {
        match step {
            Step::Append(sequence_number, record) => {
                let capacity = self.head.capacity as usize;
                let mut dropped = None;
                if capacity != 0 {
                    if self.records.len() >= capacity {
                        dropped = self.records.pop_front();
                    }
                    self.records.push_back(BACnetAuditLogRecordResult {
                        sequence_number,
                        record,
                    });
                }
                self.undo.push(Undo::Append {
                    total_record_count: self.head.total_record_count,
                    pushed: capacity != 0,
                    dropped,
                });
                self.head.total_record_count = sequence_number;
            }
            Step::Replace(sequence_number, record) => {
                // The newest records are the ones merged into.
                let index = self
                    .records
                    .iter()
                    .rposition(|held| held.sequence_number == sequence_number)
                    .ok_or("Replace entry names a record the log does not hold")?;
                let held = self
                    .records
                    .get_mut(index)
                    .ok_or("Replace entry names a record the log does not hold")?;
                let before = core::mem::replace(&mut held.record, record);
                self.undo.push(Undo::Replace(index, before));
            }
            Step::Purge => {
                self.undo
                    .push(Undo::Purge(core::mem::take(&mut self.records)));
            }
            Step::State {
                capacity,
                log_enable,
            } => {
                let over = self.records.len().saturating_sub(capacity as usize);
                self.undo.push(Undo::State {
                    capacity: self.head.capacity,
                    log_enable: self.head.log_enable,
                    dropped: self.records.drain(..over).collect(),
                });
                self.head.capacity = capacity;
                self.head.log_enable = log_enable;
            }
            Step::Settings(description) => {
                let before = core::mem::replace(&mut self.head.description, description);
                self.undo.push(Undo::Settings(before));
            }
            Step::Receipt(receipt) => {
                // The whole list: taking one also drops those past
                // their retention.
                self.undo
                    .push(Undo::Receipts(self.head.completed_receipts.clone()));
                match insert_receipt(&mut self.head.completed_receipts, receipt) {
                    Ok(ConfirmedAuditNotificationOutcome::Stored) => {}
                    Ok(ConfirmedAuditNotificationOutcome::Duplicate) => {
                        return Err("Receipt entry repeats a receipt the log holds");
                    }
                    Err(_) => return Err("receipt key does not fit"),
                }
            }
        }
        Ok(())
    }

    /// Take back every change kept, newest first.
    fn take_back(&mut self) {
        while let Some(undo) = self.undo.pop() {
            match undo {
                Undo::Append {
                    total_record_count,
                    pushed,
                    dropped,
                } => {
                    if pushed {
                        self.records.pop_back();
                    }
                    if let Some(dropped) = dropped {
                        self.records.push_front(dropped);
                    }
                    self.head.total_record_count = total_record_count;
                }
                Undo::Replace(index, before) => {
                    if let Some(held) = self.records.get_mut(index) {
                        held.record = before;
                    }
                }
                Undo::Purge(records) => self.records = records,
                Undo::State {
                    capacity,
                    log_enable,
                    dropped,
                } => {
                    for record in dropped.into_iter().rev() {
                        self.records.push_front(record);
                    }
                    self.head.capacity = capacity;
                    self.head.log_enable = log_enable;
                }
                Undo::Settings(description) => self.head.description = description,
                Undo::Receipts(receipts) => self.head.completed_receipts = receipts,
            }
        }
    }
}

impl Apply for Replaying {
    type Snapshot = AuditLogSnapshot;

    /// What the journal's codec needs to know of the image.
    fn image(&self) -> Image {
        Image {
            generation: self.head.generation,
            total_record_count: self.head.total_record_count,
            buffer_size: self.head.capacity,
            held: u32::try_from(self.records.len()).unwrap_or(u32::MAX),
        }
    }

    /// Apply one transaction's `entries`, all of them or, when one does
    /// not fit an Audit Log, none: the label says why. See the
    /// [module](self) for what each entry does.
    fn apply(&mut self, entries: Entries<'_>) -> Result<(), &'static str> {
        self.decode(entries)?;
        self.undo.clear();
        let mut steps = core::mem::take(&mut self.steps);
        let mut result = Ok(());
        for step in steps.drain(..) {
            result = self.step(step);
            if result.is_err() {
                break;
            }
        }
        steps.clear();
        self.steps = steps;
        if result.is_err() {
            self.take_back();
        }
        self.undo.clear();
        result
    }

    /// The state as a snapshot, its generation still the image's.
    fn into_snapshot(self) -> AuditLogSnapshot {
        let mut snapshot = self.head;
        snapshot.records = self.records.into();
        snapshot
    }
}
