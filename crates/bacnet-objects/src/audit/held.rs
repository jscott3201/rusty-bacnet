//! Unconfirmed audit notifications held in memory while the log refuses
//! records (#2921; maintainer decision 2026-12-12, "Hold in a bounded
//! memory queue").
//!
//! While storage has failed and no image from memory has landed since,
//! or while the copy of a damaged journal is owed, the log takes no
//! record. A peer's UnconfirmedAuditNotification has no answer to carry a
//! refusal, so instead of being lost its notifications wait here, in
//! arrival order, unnumbered and not stored. Once an image from memory
//! has landed they are staged a peer batch at a time, numbered and
//! written as any batch is, ahead of whatever arrives after them. Until
//! then nothing held is served or answered for as stored, and a restart
//! loses them. Records taken while an image is queued or being written
//! (local ones, and confirmed batches) are numbered ahead of them.
//!
//! An unconfirmed batch staged while storage showed no fault, whose own
//! job then fails, is held too, ahead of anything held since, as a held
//! chunk is after a failed job (#3088).
//!
//! Held notifications, once stored, are forwarded to a parent log as any
//! stored batch is (Clause 12.64.13, #3088): a chunk whose job succeeds is
//! owed its forward on the log's [`AuditLogForwarding`], and the server's
//! next forward to start (its pass's, or a later batch's) sends what is
//! owed first, re-encoded into requests within the APDU limit, once the
//! database guard is released. A chunk whose job fails is owed nothing
//! and is held again. What is owed is bounded as what is held is; past
//! the bound a chunk is a failed forward.
//!
//! [`AuditLogForwarding`]: super::AuditLogForwarding
//!
//! The queue is bounded by the octets its notifications encode to
//! ([`MAX_HELD_NOTIFICATION_OCTETS`]). Past it the newest notifications
//! are dropped, which keeps those from the start of the outage; each one
//! dropped is counted ([`AuditLogObject::held_notifications_dropped`])
//! and the count is logged as it reaches each power of two.
//!
//! A confirmed notification keeps its DEVICE / OPERATIONAL_PROBLEM
//! refusal, which its sender retries on; local calls keep their error;
//! the server's own reporter keeps its records and tries again, as
//! before.

use alloc::collections::VecDeque;
use alloc::vec::Vec;

use bacnet_encoding::constructed::encode_audit_notification;
use bacnet_types::constructed::BACnetAuditNotification;
use bacnet_types::enums::{ErrorClass, ErrorCode};
use bacnet_types::error::Error;

use super::AuditLogObject;
use super::staging::{AuditBatchStage, StagedKind};
use crate::durable::SaveWait;

/// The most octets of encoded notifications an Audit Log holds in memory
/// while storage fails it: 1 MiB. Past it the newest are dropped.
///
/// The bound counts each notification's encoding, not the memory it
/// takes: a held notification is kept decoded, as a struct with
/// allocations of its own, beside its length in a `VecDeque<usize>`, so
/// a full queue takes several times this in RAM. Size a heap for that,
/// on a build without std especially.
pub const MAX_HELD_NOTIFICATION_OCTETS: usize = 1 << 20;

/// The most notifications one chunk of what is held stages: one peer
/// batch, as the server takes one (its `MAX_AUDIT_NOTIFICATIONS`).
pub(super) const HELD_CHUNK_NOTIFICATIONS: usize = 256;

/// The most encoded octets one chunk stages, the server's bound on one
/// peer request (its `MAX_AUDIT_NOTIFICATION_BYTES`). A notification
/// longer than that is a chunk of its own.
pub(super) const HELD_CHUNK_OCTETS: usize = 64 * 1024;

/// The notifications held, and what was dropped.
#[derive(Default)]
pub(super) struct Held {
    pub(super) notifications: VecDeque<BACnetAuditNotification>,
    /// The octets each encodes to, in the same order.
    lengths: VecDeque<usize>,
    /// Their sum.
    octets: usize,
    /// The newest batch's APDU_Timeout, which sets the matching window
    /// when they are stored.
    pub(super) apdu_timeout_ms: u32,
    /// Notifications dropped since the log opened.
    dropped: u64,
}

impl Held {
    /// Count `count` notifications dropped, and return whether the count
    /// passed a power of two, when it is said.
    fn count_dropped(&mut self, count: u64) -> bool {
        let before = self.dropped;
        self.dropped = self.dropped.saturating_add(count);
        before.checked_ilog2() != self.dropped.checked_ilog2()
    }

    /// Count `count` notifications dropped because the queue is full.
    fn drop_newest(&mut self, count: u64, oid: bacnet_types::primitives::ObjectIdentifier) {
        if self.count_dropped(count) {
            log_warn!(
                audit_log = %oid,
                dropped = self.dropped,
                "An Audit Log that refuses records has a full memory queue of unconfirmed \
                 notifications, and drops the newest"
            );
        }
    }

    /// Count `count` held notifications dropped because the log no longer
    /// takes them once storage is back: Enable is off, or they do not fit.
    fn drop_unstored(&mut self, count: u64, oid: bacnet_types::primitives::ObjectIdentifier) {
        if self.count_dropped(count) {
            log_warn!(
                audit_log = %oid,
                dropped = self.dropped,
                "An Audit Log drops unconfirmed notifications it held while storage failed: \
                 it no longer takes them (Enable is off, or they do not fit)"
            );
        }
    }

    /// Drop the newest until what is held fits the bound.
    fn trim(&mut self, oid: bacnet_types::primitives::ObjectIdentifier) {
        let mut dropped = 0;
        while self.octets > MAX_HELD_NOTIFICATION_OCTETS {
            let (Some(_), Some(length)) = (self.notifications.pop_back(), self.lengths.pop_back())
            else {
                break;
            };
            self.octets -= length;
            dropped += 1;
        }
        if dropped > 0 {
            self.drop_newest(dropped, oid);
        }
    }
}

impl AuditLogObject {
    /// How many unconfirmed notifications the log holds in memory while
    /// it refuses records, waiting to be stored.
    pub fn held_notifications(&self) -> usize {
        self.held.notifications.len()
    }

    /// How many unconfirmed notifications the log has dropped since it
    /// opened because its memory queue was full
    /// ([`MAX_HELD_NOTIFICATION_OCTETS`]).
    pub fn held_notifications_dropped(&self) -> u64 {
        self.held.dropped
    }

    /// Whether the log holds unconfirmed notifications rather than
    /// staging them: storage fails it. That lasts until an image from
    /// memory lands, so a batch that comes while one is queued or being
    /// written is held too, never staged behind an image that may fail;
    /// and while a damaged journal's copy is owed.
    pub(super) fn holds_notifications(&self) -> bool {
        self.store.storage_fault()
    }

    /// The octets `notification` encodes to.
    fn held_length(&mut self, notification: &BACnetAuditNotification) -> Result<usize, Error> {
        self.scratch.clear();
        encode_audit_notification(notification, &mut self.scratch)?;
        Ok(self.scratch.len())
    }

    /// Hold an unconfirmed batch while the log refuses records. A batch
    /// the log would refuse for itself (Enable off, empty, a notification
    /// that does not encode) is refused as it would be when stored.
    pub(super) fn hold_notifications(
        &mut self,
        notifications: &[BACnetAuditNotification],
        apdu_timeout_ms: u32,
    ) -> Result<AuditBatchStage, Error> {
        if !self.log_enable {
            return Err(Error::protocol(
                ErrorClass::SERVICES,
                ErrorCode::SERVICE_REQUEST_DENIED,
            ));
        }
        if notifications.is_empty() {
            return Err(Error::invalid_argument(
                "Audit notification batch must not be empty",
            ));
        }
        let mut lengths = Vec::with_capacity(notifications.len());
        for notification in notifications {
            lengths.push(self.held_length(notification)?);
        }
        self.held.apdu_timeout_ms = apdu_timeout_ms;
        let mut dropped = 0;
        for (notification, length) in notifications.iter().zip(lengths) {
            let octets = self.held.octets.saturating_add(length);
            if octets > MAX_HELD_NOTIFICATION_OCTETS {
                dropped += 1;
                continue;
            }
            self.held.octets = octets;
            self.held.lengths.push_back(length);
            self.held.notifications.push_back(notification.clone());
        }
        if dropped > 0 {
            self.held.drop_newest(dropped, self.oid);
        }
        Ok(AuditBatchStage::Held)
    }

    /// Stage the oldest of what is held, once the log takes records
    /// again, so it is stored ahead of anything newer: one chunk of at
    /// most a peer batch ([`HELD_CHUNK_NOTIFICATIONS`],
    /// [`HELD_CHUNK_OCTETS`]), since each notification is checked against
    /// the records held under the database guard. The next chunk follows
    /// once this one's job has settled. Returns the wait for its job, or
    /// `None` when nothing is held or nothing was staged.
    ///
    /// A chunk that stores nothing (merged into records held already) or
    /// that the log can no longer take (Enable turned off, or no longer
    /// fitting the image; dropped and counted) moves on to the next, so
    /// nothing newer is staged ahead of what is still held. A chunk
    /// refused because storage failed after the check here (a job the
    /// writer was running, such as a checkpoint) is held again.
    pub(super) fn stage_held(&mut self) -> Option<SaveWait> {
        if self.staged.is_some() || self.holds_notifications() {
            return None;
        }
        while !self.held.notifications.is_empty() {
            let (chunk, octets) = self.held_chunk();
            let count = chunk.len() as u64;
            match self.notification_changes(&chunk, self.held.apdu_timeout_ms, None) {
                Ok(Some((changes, true))) => match self.queue_holdable(&changes) {
                    Ok(ticket) => {
                        let kind = StagedKind::Held {
                            notifications: chunk,
                            octets,
                        };
                        return Some(self.stage(changes, ticket, kind));
                    }
                    Err(_) if self.store.storage_fault() => {
                        self.hold_again(chunk);
                        return None;
                    }
                    Err(_) => self.held.drop_unstored(count, self.oid),
                },
                // Merged into records the log holds already.
                Ok(_) => {}
                Err(_) => self.held.drop_unstored(count, self.oid),
            }
        }
        None
    }

    /// Take the oldest held notifications, up to one chunk's bounds; at
    /// least one. Returns them and the octets they encode to.
    fn held_chunk(&mut self) -> (Vec<BACnetAuditNotification>, usize) {
        let mut count = 0;
        let mut octets = 0usize;
        for length in &self.held.lengths {
            let more = octets.saturating_add(*length);
            if count == HELD_CHUNK_NOTIFICATIONS || (count > 0 && more > HELD_CHUNK_OCTETS) {
                break;
            }
            count += 1;
            octets = more;
        }
        self.held.lengths.drain(..count);
        self.held.octets = self.held.octets.saturating_sub(octets);
        (self.held.notifications.drain(..count).collect(), octets)
    }

    /// A held chunk's job has stored it: owe the parent log its forward,
    /// as a batch the request path stores is forwarded (#3088). Not when
    /// the log forwards nowhere, nor when it keeps no records (a
    /// Buffer_Size of zero), which the request path does not forward
    /// either.
    pub(super) fn held_stored(
        &mut self,
        notifications: Vec<BACnetAuditNotification>,
        octets: usize,
    ) {
        if let Some(forwarding) = &self.forwarding
            && self.buffer_size != 0
        {
            forwarding.owe(notifications, octets);
        }
    }

    /// Hold again, ahead of anything held since, notifications staging did
    /// not store: a job that failed (their numbers are spent, and they are
    /// numbered afresh), or a refusal as storage failed before they were
    /// queued.
    pub(super) fn hold_again(&mut self, notifications: Vec<BACnetAuditNotification>) {
        for notification in notifications.into_iter().rev() {
            let length = self.held_length(&notification).unwrap_or(0);
            self.held.octets = self.held.octets.saturating_add(length);
            self.held.lengths.push_front(length);
            self.held.notifications.push_front(notification);
        }
        self.held.trim(self.oid);
    }
}
