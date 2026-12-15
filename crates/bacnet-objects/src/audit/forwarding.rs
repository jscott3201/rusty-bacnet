use alloc::collections::VecDeque;
use alloc::vec::Vec;

use bacnet_types::constructed::{BACnetAuditNotification, BACnetDeviceObjectReference};
use bacnet_types::primitives::ObjectIdentifier;
use bytes::Bytes;

use super::held::MAX_HELD_NOTIFICATION_OCTETS;
use super::{AuditLogObject, AuditReporterStatus};
use crate::sync::Mutex;

/// Instance-owned, memory-only forwarding configuration and delivery health.
/// It does not change the durable snapshot. The one thing it carries for
/// the server is a short, bounded hand-off, not a retry queue: forwards
/// owed to the parent that have not been sent yet ([`owed`](Self::owed)).
#[doc(hidden)]
pub struct AuditLogForwarding {
    parent: BACnetDeviceObjectReference,
    status: AuditReporterStatus,
    owed: Mutex<OwedForwards>,
}

/// One forward owed to the parent log (#3088).
#[doc(hidden)]
#[derive(Debug)]
pub enum OwedForward {
    /// Held notifications the log stored, oldest first, not yet encoded
    /// into requests.
    Held(Vec<BACnetAuditNotification>),
    /// A service request ready to send: one the server encoded from held
    /// notifications and has not sent yet, or a batch's own payload
    /// queued behind what was owed before it.
    Request(Bytes),
}

/// The forwards owed to the parent log, oldest first, bounded at
/// [`MAX_HELD_NOTIFICATION_OCTETS`] of encoded notifications.
#[doc(hidden)]
#[derive(Default)]
pub struct OwedForwards {
    /// Each forward and the octets it counts against the bound.
    entries: VecDeque<(OwedForward, usize)>,
    octets: usize,
}

impl OwedForwards {
    /// Whether nothing is owed.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Take the oldest forward owed.
    pub fn pop_front(&mut self) -> Option<OwedForward> {
        let (forward, octets) = self.entries.pop_front()?;
        self.octets = self.octets.saturating_sub(octets);
        Some(forward)
    }

    /// Put a request back ahead of everything owed: one taken and not sent
    /// yet, or one encoded from held notifications just taken. Not bounded,
    /// since it takes the place of what was taken.
    pub fn push_front_request(&mut self, payload: Bytes) {
        let octets = payload.len();
        self.octets = self.octets.saturating_add(octets);
        self.entries
            .push_front((OwedForward::Request(payload), octets));
    }

    /// Queue a batch's own request behind everything owed, so the parent
    /// gets records in the order they are numbered. Returns false, queuing
    /// nothing, when it would pass the bound: a failed forward.
    pub fn push_back_request(&mut self, payload: Bytes) -> bool {
        let octets = payload.len();
        self.push_back(OwedForward::Request(payload), octets)
    }

    fn push_back(&mut self, forward: OwedForward, octets: usize) -> bool {
        let total = self.octets.saturating_add(octets);
        if total > MAX_HELD_NOTIFICATION_OCTETS {
            return false;
        }
        self.octets = total;
        self.entries.push_back((forward, octets));
        true
    }

    /// How many held records and requests are owed.
    fn counts(&self) -> (usize, usize) {
        self.entries
            .iter()
            .fold((0, 0), |(records, requests), (forward, _)| match forward {
                OwedForward::Held(held) => (records + held.len(), requests),
                OwedForward::Request(_) => (records, requests + 1),
            })
    }
}

impl AuditLogForwarding {
    /// Locally configured parent; validity and route availability are checked by the server.
    pub fn parent(&self) -> &BACnetDeviceObjectReference {
        &self.parent
    }

    /// Reuse the instance-owned delivery health rules without Reporter production.
    pub fn status(&self) -> &AuditReporterStatus {
        &self.status
    }

    /// Run `send` on the forwards owed, with the hand-off locked: a forward
    /// that starts in another call waits until `send` returns, so what
    /// `send` starts is started ahead of it. The server starts every
    /// forward through this, what is owed first, so the parent is sent
    /// records in the order they are numbered (#3088). `send` takes what
    /// it sends and leaves the rest, in order; it must not block.
    pub fn owed<R>(&self, send: impl FnOnce(&mut OwedForwards) -> R) -> R {
        send(&mut self.owed.lock())
    }

    /// Owe a forward of held notifications the log has just stored,
    /// `octets` being what they encode to. The hand-off is bounded as the
    /// held queue is ([`MAX_HELD_NOTIFICATION_OCTETS`]): a chunk past it
    /// is not forwarded, and that counts as a failed forward
    /// (COMMUNICATION_FAILURE), as a send the server could not start does.
    pub(super) fn owe(&self, notifications: Vec<BACnetAuditNotification>, octets: usize) {
        if self
            .owed
            .lock()
            .push_back(OwedForward::Held(notifications), octets)
        {
            return;
        }
        self.status
            .complete_delivery(self.status.begin_delivery(), false);
    }

    /// This parent is replaced: what is still owed to it is not sent.
    /// Warned of with the count; not a failed forward, which would set
    /// COMMUNICATION_FAILURE on a configuration that no longer exists.
    fn let_go(&self, log: ObjectIdentifier) {
        let owed = core::mem::take(&mut *self.owed.lock());
        let (records, requests) = owed.counts();
        if records > 0 || requests > 0 {
            log_warn!(
                audit_log = %log,
                records = records,
                requests = requests,
                "An Audit Log's parent changed with forwards still owed to the old one: \
                 they are not sent"
            );
        }
    }
}

impl AuditLogObject {
    /// Configure immediate, best-effort confirmed forwarding to one parent.
    ///
    /// Only the server's explicit `audit_notification_sink` forwards accepted
    /// notification batches, and unconfirmed ones held while storage failed
    /// once they are stored (#3088). No backlog is replayed, no records are
    /// deleted, and restart can lose forwarding progress. Reapply this local configuration on
    /// restart; it is not part of the persisted snapshot. `None` removes the
    /// forwarding properties. Invalid/unresolved parents remain visible as
    /// CONFIGURATION_ERROR and cause no forwarding I/O.
    ///
    /// Forwards still owed to the parent replaced here (held records
    /// stored while sends waited for room) are not sent; a warning gives
    /// their count (#3088).
    pub fn set_member_of(&mut self, parent: Option<BACnetDeviceObjectReference>) {
        if let Some(old) = self.forwarding.take() {
            old.let_go(self.oid);
        }
        self.forwarding = parent.map(|parent| {
            alloc::sync::Arc::new(AuditLogForwarding {
                parent,
                status: AuditReporterStatus::default(),
                owed: Mutex::default(),
            })
        });
    }
}
