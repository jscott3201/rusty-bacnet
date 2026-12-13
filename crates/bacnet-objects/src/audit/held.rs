//! Unconfirmed audit notifications held in memory while the log refuses
//! records (#2921; maintainer decision 2026-12-12, "Hold in a bounded
//! memory queue").
//!
//! While storage has failed and no image from memory has landed since,
//! or while the copy of a damaged journal is owed, the log takes no
//! record. A peer's UnconfirmedAuditNotification has no answer to carry a
//! refusal, so instead of being lost its notifications wait here, in
//! arrival order, unnumbered and not stored. Once the log takes records
//! again they are staged as one batch, numbered and written as any batch
//! is, ahead of whatever arrives after them. Until then nothing held is
//! served, forwarded or answered for as stored, and a restart loses them.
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
/// while it refuses records: 1 MiB. Past it the newest are dropped.
pub const MAX_HELD_NOTIFICATION_OCTETS: usize = 1 << 20;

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
    apdu_timeout_ms: u32,
    /// Notifications dropped since the log opened.
    dropped: u64,
}

impl Held {
    /// Count `count` notifications dropped, and say so as the count
    /// passes each power of two.
    fn drop_newest(&mut self, count: u64, oid: bacnet_types::primitives::ObjectIdentifier) {
        let before = self.dropped;
        self.dropped = self.dropped.saturating_add(count);
        if before.checked_ilog2() != self.dropped.checked_ilog2() {
            log_warn!(
                audit_log = %oid,
                dropped = self.dropped,
                "An Audit Log that refuses records has a full memory queue of unconfirmed \
                 notifications, and drops the newest"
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

    /// Stage what is held as one batch once the log takes records again,
    /// so it is stored ahead of anything newer; the wait for its job, or
    /// `None` when nothing is held or nothing was staged. Held
    /// notifications the log can no longer take (Enable was turned off,
    /// or they no longer fit the log's image) are dropped and counted.
    pub(super) fn stage_held(&mut self) -> Option<SaveWait> {
        if self.held.notifications.is_empty() || self.staged.is_some() || self.holds_notifications()
        {
            return None;
        }
        let held: Vec<_> = self.held.notifications.drain(..).collect();
        self.held.lengths.clear();
        self.held.octets = 0;
        let count = held.len() as u64;
        let staged = match self.notification_changes(&held, self.held.apdu_timeout_ms, None) {
            Ok(Some((changes, true))) => self.queue_staged(changes, StagedKind::Held(held)),
            // Merged into records the log holds already: nothing to store.
            Ok(_) => return None,
            Err(error) => Err(error),
        };
        match staged {
            Ok(saved) => Some(saved),
            Err(_) => {
                self.held.drop_newest(count, self.oid);
                None
            }
        }
    }

    /// Hold again, ahead of anything held since, notifications whose job
    /// failed: their numbers are spent, and they are numbered afresh.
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
