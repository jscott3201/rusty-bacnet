use alloc::vec::Vec;

use bacnet_types::constructed::{BACnetAuditNotification, BACnetDeviceObjectReference};

use super::held::MAX_HELD_NOTIFICATION_OCTETS;
use super::{AuditLogObject, AuditReporterStatus};
use crate::sync::Mutex;

/// Instance-owned, memory-only forwarding configuration and delivery health.
/// It does not change the durable snapshot. The one thing it carries for
/// the server is a short hand-off, not a retry queue: held notifications
/// the log has stored since the server last forwarded ([`owed`](Self::owed)).
#[doc(hidden)]
pub struct AuditLogForwarding {
    parent: BACnetDeviceObjectReference,
    status: AuditReporterStatus,
    owed: Mutex<Owed>,
}

/// Held notifications stored and not yet handed to the server to forward
/// (#3088), oldest first, and the octets they encode to.
#[derive(Default)]
struct Owed {
    notifications: Vec<BACnetAuditNotification>,
    octets: usize,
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

    /// Run `send` on the held notifications the log has stored since the
    /// last call, oldest first (empty when there are none), with the
    /// hand-off locked: a forward that starts in another call waits until
    /// `send` returns, so what `send` starts is started ahead of it. The
    /// server starts every forward through this, the held notifications
    /// first, so the parent is sent records in the order they are
    /// numbered (#3088). `send` must not block.
    pub fn owed<R>(&self, send: impl FnOnce(Vec<BACnetAuditNotification>) -> R) -> R {
        let mut owed = self.owed.lock();
        let notifications = core::mem::take(&mut owed.notifications);
        owed.octets = 0;
        send(notifications)
    }

    /// Owe a forward of held notifications the log has just stored,
    /// `octets` being what they encode to. The hand-off is bounded as the
    /// held queue is ([`MAX_HELD_NOTIFICATION_OCTETS`]): a chunk past it
    /// is not forwarded, and that counts as a failed forward
    /// (COMMUNICATION_FAILURE), as a send the server could not start does.
    pub(super) fn owe(&self, notifications: Vec<BACnetAuditNotification>, octets: usize) {
        {
            let mut owed = self.owed.lock();
            let total = owed.octets.saturating_add(octets);
            if total <= MAX_HELD_NOTIFICATION_OCTETS {
                owed.octets = total;
                owed.notifications.extend(notifications);
                return;
            }
        }
        self.status
            .complete_delivery(self.status.begin_delivery(), false);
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
    pub fn set_member_of(&mut self, parent: Option<BACnetDeviceObjectReference>) {
        self.forwarding = parent.map(|parent| {
            alloc::sync::Arc::new(AuditLogForwarding {
                parent,
                status: AuditReporterStatus::default(),
                owed: Mutex::default(),
            })
        });
    }
}
