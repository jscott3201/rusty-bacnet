//! The Audit Log's family ([`ImageFamily`]): its image, and the one
//! function that applies a journal's entries to it.
//!
//! An Audit Log answers for a record only once the record is in storage
//! and synchronized, so it takes the other side of every switch the
//! three logs leave off ([`Policy::ACKNOWLEDGED`]): no sync markers and
//! no hole rule, a torn write and a blank journal are damage, a damaged
//! journal whose copy cannot be kept leaves the start unfinished (the log
//! serves what it read and its writer tries the copy again), and a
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
//! # The slot's limit
//!
//! A transaction that leaves a state no slot holds does not fit, like
//! any other: no checkpoint could ever write that state, so the journal
//! would fill behind it and the log could store nothing more. The log
//! that wrote a journal never served such a state; a journal that leads
//! there had its checksums made to pass by other means. The state's
//! octets as an image are measured once and kept exact by each step
//! after, which costs a step the encoding of the records it drops. The
//! measure is the slot's length when the image came from a slot of
//! version 5, which this build wrote as the state encodes (a slot that
//! decodes to less, such as one whose too-deep records are dropped, only
//! makes the measure larger), and otherwise the state encoded before the
//! first transaction applied.
//! The live log keeps the same measure, through the same steps
//! ([`Replaying::try_apply`]), and refuses a change before it is queued
//! when it would pass the limit: so a start never refuses a transaction
//! the log acknowledged.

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
    insert_removing,
};
use crate::prelude::*;
use crate::snapshot::journal::{self, Entry, Image, SequenceCycle};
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
    /// A record, and the octets its encoding takes.
    Append(u64, BACnetAuditLogRecord, usize),
    Replace(u64, BACnetAuditLogRecord, usize),
    Purge,
    State {
        capacity: u32,
        log_enable: bool,
    },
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
    /// What taking a receipt took out of the list, each beside the index
    /// it was at, and whether the receipt was stored.
    Receipt {
        stored: bool,
        removed: Vec<(usize, CompletedAuditReceipt)>,
    },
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
    /// The octets the state takes as an image, once a transaction has
    /// asked: measured by encoding it before the first one, and kept by
    /// each step after. `None` before that, and for a state that did not
    /// encode. A state loaded from a slot of version 5 starts from the
    /// slot's length instead ([`Apply::slot_octets`]).
    image_octets: Option<usize>,
    /// What the last transaction tried left `image_octets` at, kept or
    /// not.
    after: usize,
}

/// The octets a record takes in an image beside its encoding: its number
/// and its length.
const RECORD_FRAMING: usize = 8 + 4;

/// The octets a receipt takes in an image: its time, its key's length
/// and its key.
fn receipt_octets(receipt: &CompletedAuditReceipt) -> usize {
    8 + 4 + receipt.key().len()
}

/// The octets a written Description takes in an image after its flag:
/// its length and its text.
fn description_octets(description: Option<&str>) -> usize {
    description.map_or(0, |text| 4 + text.len())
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
            image_octets: None,
            after: 0,
        }
    }

    /// The octets the state takes as an image, by encoding it: for an
    /// image from an older version's slot, or from no slot.
    fn measure(&mut self) -> Option<usize> {
        self.head.records = core::mem::take(&mut self.records).into();
        let octets = AuditLogs::encode(&self.head).ok().map(|image| image.len());
        self.records = core::mem::take(&mut self.head.records).into();
        octets
    }

    /// The octets `record` takes in an image. Every record held encoded
    /// when it was taken.
    fn record_octets(&mut self, record: &BACnetAuditLogRecord) -> usize {
        RECORD_FRAMING + codec::record_len(record, &mut self.scratch).unwrap_or(0)
    }

    fn grow(&mut self, octets: usize) {
        self.image_octets = self.image_octets.map(|image| image.saturating_add(octets));
    }

    fn shrink(&mut self, octets: usize) {
        self.image_octets = self.image_octets.map(|image| image.saturating_sub(octets));
    }

    /// The octets the state takes as an image, if a transaction has been
    /// applied since the image.
    #[cfg(all(test, feature = "std"))]
    pub(super) fn image_octets(&self) -> Option<usize> {
        self.image_octets
    }

    /// A record an entry carries: one that decodes, to its last octet,
    /// and encodes again, as every record of an image does.
    fn record(&mut self, octets: &[u8]) -> Result<(BACnetAuditLogRecord, usize), &'static str> {
        let record = decode_audit_log_record(octets).map_err(|_| "record does not decode")?;
        let encoded = codec::record_len(&record, &mut self.scratch)
            .map_err(|_| "record does not encode again")?;
        Ok((record, encoded))
    }

    /// Decode `entries` into steps, changing nothing.
    fn decode<'a>(&mut self, entries: impl Iterator<Item = Entry<'a>>) -> Result<(), &'static str> {
        self.steps.clear();
        for entry in entries {
            let step = match entry {
                Entry::Append {
                    sequence_number,
                    record,
                } => {
                    let (record, octets) = self.record(record)?;
                    Step::Append(sequence_number, record, octets)
                }
                Entry::Replace {
                    sequence_number,
                    record,
                } => {
                    let (record, octets) = self.record(record)?;
                    Step::Replace(sequence_number, record, octets)
                }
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
            Step::Append(sequence_number, record, octets) => {
                let capacity = self.head.capacity as usize;
                let mut dropped = None;
                if capacity != 0 {
                    if self.records.len() >= capacity {
                        dropped = self.records.pop_front();
                    }
                    if let Some(dropped) = &dropped {
                        let gone = self.record_octets(&dropped.record);
                        self.shrink(gone);
                    }
                    self.records.push_back(BACnetAuditLogRecordResult {
                        sequence_number,
                        record,
                    });
                    self.grow(RECORD_FRAMING + octets);
                }
                self.undo.push(Undo::Append {
                    total_record_count: self.head.total_record_count,
                    pushed: capacity != 0,
                    dropped,
                });
                self.head.total_record_count = sequence_number;
            }
            Step::Replace(sequence_number, record, octets) => {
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
                let gone = self.record_octets(&before);
                self.shrink(gone);
                self.grow(RECORD_FRAMING + octets);
                self.undo.push(Undo::Replace(index, before));
            }
            Step::Purge => {
                let purged = core::mem::take(&mut self.records);
                for held in &purged {
                    let gone = self.record_octets(&held.record);
                    self.shrink(gone);
                }
                self.undo.push(Undo::Purge(purged));
            }
            Step::State {
                capacity,
                log_enable,
            } => {
                let over = self.records.len().saturating_sub(capacity as usize);
                let dropped: Vec<_> = self.records.drain(..over).collect();
                for held in &dropped {
                    let gone = self.record_octets(&held.record);
                    self.shrink(gone);
                }
                self.undo.push(Undo::State {
                    capacity: self.head.capacity,
                    log_enable: self.head.log_enable,
                    dropped,
                });
                self.head.capacity = capacity;
                self.head.log_enable = log_enable;
            }
            Step::Settings(description) => {
                let before = core::mem::replace(&mut self.head.description, description);
                self.shrink(description_octets(before.as_deref()));
                self.grow(description_octets(self.head.description.as_deref()));
                self.undo.push(Undo::Settings(before));
            }
            Step::Receipt(receipt) => {
                // Taking one also drops those past their retention, and
                // the oldest of a full list: only those are kept.
                let mut removed = Vec::new();
                let octets = receipt_octets(&receipt);
                let outcome =
                    insert_removing(&mut self.head.completed_receipts, receipt, &mut removed);
                let stored = matches!(outcome, Ok(ConfirmedAuditNotificationOutcome::Stored));
                self.shrink(removed.iter().map(|(_, gone)| receipt_octets(gone)).sum());
                if stored {
                    self.grow(octets);
                }
                self.undo.push(Undo::Receipt { stored, removed });
                match outcome {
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
                Undo::Receipt { stored, removed } => {
                    let receipts = &mut self.head.completed_receipts;
                    if stored {
                        receipts.pop();
                    }
                    for (index, receipt) in removed.into_iter().rev() {
                        receipts.insert(index.min(receipts.len()), receipt);
                    }
                }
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
    fn apply<'a>(&mut self, entries: impl Iterator<Item = Entry<'a>>) -> Result<(), &'static str> {
        self.run(entries, true)
    }

    /// A slot of this family's version holds the octets its state
    /// encodes to (see the [module](self)), so its length is the measure,
    /// and nothing is encoded.
    fn slot_octets(&mut self, octets: usize) {
        if self.image_octets.is_none() {
            self.image_octets = Some(octets);
        }
    }

    fn image_octets(&self) -> Option<usize> {
        self.image_octets
    }

    /// The state as a snapshot, its generation still the image's.
    fn into_snapshot(self) -> AuditLogSnapshot {
        let mut snapshot = self.head;
        snapshot.records = self.records.into();
        snapshot
    }
}

impl Replaying {
    /// A live log's state, moved in to have entries applied to it:
    /// everything but the records in `head`, and `image_octets`, the
    /// octets it takes as an image, as the log keeps that measure.
    pub(crate) fn live(
        head: AuditLogSnapshot,
        records: VecDeque<BACnetAuditLogRecordResult>,
        image_octets: usize,
    ) -> Self {
        let mut live = Self::of(head);
        live.records = records;
        live.image_octets = Some(image_octets);
        live
    }

    /// The state moved out again: everything but the records, the
    /// records, and the octets it takes as an image.
    pub(crate) fn into_live(
        mut self,
    ) -> (
        AuditLogSnapshot,
        VecDeque<BACnetAuditLogRecordResult>,
        Option<usize>,
    ) {
        let records = core::mem::take(&mut self.records);
        (self.head, records, self.image_octets)
    }

    /// Whether `entries` apply, and the octets the state would then take
    /// as an image, with the state left as it is: the check a live log
    /// makes before it queues a transaction, by the measure a replay of
    /// it makes.
    pub(crate) fn try_apply<'a>(
        &mut self,
        entries: impl Iterator<Item = Entry<'a>>,
    ) -> Result<usize, &'static str> {
        self.run(entries, false)?;
        Ok(self.after)
    }

    /// Apply `entries`, and keep the result only when `keep` says so.
    fn run<'a>(
        &mut self,
        entries: impl Iterator<Item = Entry<'a>>,
        keep: bool,
    ) -> Result<(), &'static str> {
        self.decode(entries)?;
        self.undo.clear();
        if self.image_octets.is_none() {
            self.image_octets = self.measure();
        }
        let before = self.image_octets;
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
        if result.is_ok()
            && self
                .image_octets
                .is_some_and(|image| image > AuditLogs::MAX_IMAGE_OCTETS)
        {
            // No slot holds the state this transaction leaves: no
            // checkpoint could ever write it, and the journal would fill
            // behind it. The log that wrote the journal never served
            // such a state.
            result = Err("transaction leaves an image longer than a slot holds");
        }
        self.after = self.image_octets.unwrap_or(0);
        if result.is_err() || !keep {
            self.take_back();
            self.image_octets = before;
        }
        self.undo.clear();
        result
    }
}
