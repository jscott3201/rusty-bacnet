//! COV policies, canonical-recipient accounting, and telemetry counters.

use alloc::vec::Vec;

use bacnet_types::MacAddr;
use bacnet_types::constructed::BACnetAddress;
use bacnet_types::error::Error;

use super::CovRecipient;
use crate::counters::add;

/// Configuration policy for COV subscriptions and notification work budgets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CovPolicy {
    /// Global maximum number of active COV subscriptions across all peers.
    pub max_subscriptions_global: usize,
    /// Maximum number of active COV subscriptions allowed for a single peer.
    pub max_subscriptions_per_peer: usize,
    /// Number of subscription slots reserved for reserved peers.
    pub reserved_capacity: usize,
    /// List of MAC addresses of direct peers permitted to use reserved subscription capacity.
    pub reserved_peers: Vec<MacAddr>,
    /// List of canonical peer keys permitted to use reserved subscription capacity.
    pub reserved_recipients: Vec<CovRecipient>,
    /// Whether indefinite (infinite lifetime) subscriptions are permitted.
    pub allow_indefinite_subscriptions: bool,
    /// Maximum number of indefinite subscriptions allowed for a single peer.
    pub max_indefinite_per_peer: usize,
    /// Maximum notifications emitted per single COV event (fanout budget).
    pub max_notifications_per_event: usize,
    /// Maximum bytes across all notifications emitted per single COV event.
    pub max_notification_bytes_per_event: usize,
    /// Maximum in-flight confirmed COV notifications per peer.
    pub max_confirmed_in_flight_per_peer: usize,
}

impl Default for CovPolicy {
    fn default() -> Self {
        Self {
            max_subscriptions_global: 1024,
            max_subscriptions_per_peer: 64,
            reserved_capacity: 64,
            reserved_peers: Vec::new(),
            reserved_recipients: Vec::new(),
            allow_indefinite_subscriptions: true,
            max_indefinite_per_peer: 16,
            max_notifications_per_event: 64,
            max_notification_bytes_per_event: 65_536,
            max_confirmed_in_flight_per_peer: 16,
        }
    }
}

impl CovPolicy {
    /// Return an unlimited policy with maximum quotas and no restrictions.
    pub fn unlimited() -> Self {
        Self {
            max_subscriptions_global: usize::MAX,
            max_subscriptions_per_peer: usize::MAX,
            reserved_capacity: 0,
            reserved_peers: Vec::new(),
            reserved_recipients: Vec::new(),
            allow_indefinite_subscriptions: true,
            max_indefinite_per_peer: usize::MAX,
            max_notifications_per_event: usize::MAX,
            max_notification_bytes_per_event: usize::MAX,
            max_confirmed_in_flight_per_peer: usize::MAX,
        }
    }

    /// Reject a policy that would refuse all COV work or reserve capacity for
    /// a peer that can never be matched. The server runs this before it
    /// starts a transport.
    ///
    /// The subscription caps, the per-event notification and byte budgets
    /// and the confirmed in-flight limit must be positive. `reserved_capacity`
    /// and `max_indefinite_per_peer` may be zero, and a value larger than the
    /// cap it shares is clamped by [`sanitized`](Self::sanitized), not
    /// refused. Reserved entries follow the DCC source restriction rule: a
    /// MAC of 1 to [`BACnetAddress::MAX_MAC_LEN`] (18) octets, and for a
    /// routed recipient a network in 1..=65534. The network layer drops any
    /// other source, direct or routed (#1141, #1198), so such an entry could
    /// never match a subscriber (#1199).
    pub fn validate(&self) -> Result<(), Error> {
        // Whole static messages: the core formats nothing (#2187).
        for (message, value) in [
            (
                "COV policy max_subscriptions_global must be positive",
                self.max_subscriptions_global,
            ),
            (
                "COV policy max_subscriptions_per_peer must be positive",
                self.max_subscriptions_per_peer,
            ),
            (
                "COV policy max_notifications_per_event must be positive",
                self.max_notifications_per_event,
            ),
            (
                "COV policy max_notification_bytes_per_event must be positive",
                self.max_notification_bytes_per_event,
            ),
            (
                "COV policy max_confirmed_in_flight_per_peer must be positive",
                self.max_confirmed_in_flight_per_peer,
            ),
        ] {
            if value == 0 {
                return Err(Error::invalid_config(message));
            }
        }
        const _: () = assert!(BACnetAddress::MAX_MAC_LEN == 18);
        const PEER_MAC: &str = "COV policy reserved_peers entries need a MAC of 1..=18 octets";
        const RECIPIENT_MAC: &str =
            "COV policy reserved_recipients entries need a MAC of 1..=18 octets";
        let mac_length = |refusal: &'static str, mac: &MacAddr| {
            if (1..=BACnetAddress::MAX_MAC_LEN).contains(&mac.len()) {
                Ok(())
            } else {
                Err(Error::invalid_config(refusal))
            }
        };
        for mac in &self.reserved_peers {
            mac_length(PEER_MAC, mac)?;
        }
        for recipient in &self.reserved_recipients {
            match recipient {
                CovRecipient::Direct(mac) => mac_length(RECIPIENT_MAC, mac)?,
                CovRecipient::Routed(source) => {
                    if !(1..=65534).contains(&source.network) {
                        return Err(Error::invalid_config(
                            "COV policy reserved_recipients networks must be 1..=65534",
                        ));
                    }
                    mac_length(RECIPIENT_MAC, &source.mac_address)?;
                }
            }
        }
        Ok(())
    }

    /// Return a sanitized copy with valid bounds.
    pub fn sanitized(&self) -> Self {
        let mut policy = self.clone();
        policy.reserved_capacity = policy
            .reserved_capacity
            .min(policy.max_subscriptions_global);
        policy.max_indefinite_per_peer = policy
            .max_indefinite_per_peer
            .min(policy.max_subscriptions_per_peer);
        policy
    }

    /// Check if a peer is in the reserved peers list.
    pub fn is_peer_reserved(&self, peer: &CovRecipient) -> bool {
        if self.reserved_recipients.contains(peer) {
            return true;
        }
        match peer {
            CovRecipient::Direct(mac) => self.reserved_peers.contains(mac),
            CovRecipient::Routed(_) => false,
        }
    }

    /// Return the effective unreserved capacity available to unreserved peers.
    ///
    /// When neither `reserved_peers` nor `reserved_recipients` is configured or
    /// `reserved_capacity` is 0, no capacity is set aside, and the entire global
    /// capacity is available to unreserved peers.
    pub fn effective_unreserved_capacity(&self) -> usize {
        if (self.reserved_peers.is_empty() && self.reserved_recipients.is_empty())
            || self.reserved_capacity == 0
        {
            self.max_subscriptions_global
        } else {
            self.max_subscriptions_global
                .saturating_sub(self.reserved_capacity)
        }
    }
}

/// What COV reporting counted since the counts were last taken
/// ([`CovTable::take_counts`](super::CovTable::take_counts), and with the
/// notifications sent
/// [`Reporter::take_counters`](crate::report::Reporter::take_counters)).
///
/// Each is a `u32` that saturates between takes; the host adds each take to
/// totals as wide as it needs (`bacnet_server::cov::CovCounters` are
/// `u64`s). How many subscriptions are live now is no count:
/// [`CovTable::len`](super::CovTable::len) says it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CovCounters {
    /// Subscriptions created.
    pub subscriptions_created: u32,
    /// Subscriptions rejected for their peer's quota.
    pub subscriptions_rejected_quota: u32,
    /// Subscriptions rejected for the global or reserved capacity.
    pub subscriptions_rejected_capacity: u32,
    /// Subscriptions rejected for the indefinite-lifetime policy or quota.
    pub subscriptions_rejected_indefinite: u32,
    /// Subscriptions explicitly cancelled.
    pub subscriptions_cancelled: u32,
    /// Expired subscriptions purged.
    pub subscriptions_purged: u32,
    /// COV notifications sent, confirmed and unconfirmed.
    pub notifications_sent: u32,
    /// Confirmed COV notifications sent.
    pub notifications_confirmed: u32,
    /// Unconfirmed COV notifications sent.
    pub notifications_unconfirmed: u32,
    /// Octets of the COV notifications sent.
    pub notification_bytes_sent: u32,
    /// Notifications left out for their input's notification or octet
    /// budget.
    pub notifications_throttled_fanout: u32,
    /// Pending timestamped COV-multiple changes discarded while their
    /// reference stayed subscribed (`cov::timed::TimedCounts`'
    /// `changes_dropped`).
    pub timed_changes_dropped: u32,
    /// Times a COV-multiple report left out an untimestamped reference
    /// whose values alone exceed one notification to the subscriber
    /// (`cov::timed::TimedCounts`' `untimed_oversized`).
    pub untimed_references_oversized: u32,
}

impl CovCounters {
    /// Add `more`, taken elsewhere, each count saturating.
    pub(crate) fn add(&mut self, more: &Self) {
        // Taken apart, so a new count can't be left out.
        let Self {
            subscriptions_created,
            subscriptions_rejected_quota,
            subscriptions_rejected_capacity,
            subscriptions_rejected_indefinite,
            subscriptions_cancelled,
            subscriptions_purged,
            notifications_sent,
            notifications_confirmed,
            notifications_unconfirmed,
            notification_bytes_sent,
            notifications_throttled_fanout,
            timed_changes_dropped,
            untimed_references_oversized,
        } = *more;
        add(&mut self.subscriptions_created, subscriptions_created);
        add(
            &mut self.subscriptions_rejected_quota,
            subscriptions_rejected_quota,
        );
        add(
            &mut self.subscriptions_rejected_capacity,
            subscriptions_rejected_capacity,
        );
        add(
            &mut self.subscriptions_rejected_indefinite,
            subscriptions_rejected_indefinite,
        );
        add(&mut self.subscriptions_cancelled, subscriptions_cancelled);
        add(&mut self.subscriptions_purged, subscriptions_purged);
        add(&mut self.notifications_sent, notifications_sent);
        add(&mut self.notifications_confirmed, notifications_confirmed);
        add(
            &mut self.notifications_unconfirmed,
            notifications_unconfirmed,
        );
        add(&mut self.notification_bytes_sent, notification_bytes_sent);
        add(
            &mut self.notifications_throttled_fanout,
            notifications_throttled_fanout,
        );
        add(&mut self.timed_changes_dropped, timed_changes_dropped);
        add(
            &mut self.untimed_references_oversized,
            untimed_references_oversized,
        );
    }
}
