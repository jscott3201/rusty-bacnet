//! Per-certificate limit on relayed network-layer messages (#2034).
//!
//! The BACnet/SC transports and the direct listener charge each source's
//! network-layer messages against [`ScControlRateLimit`] (#518). The hub's
//! relay charges them too, with the same limit and the same table,
//! [`ControlRate`]: its token buckets, its shared overflow bucket, its
//! eviction of buckets that have refilled, and its test of what counts (an
//! ASHRAE NPDU with the message bit set). An APDU is never charged, so a
//! control flood cannot hold back anyone's application traffic. The hub's
//! table has room for a bucket per client the hub admits, and at least 256
//! (#2900); a certificate shares the overflow bucket only while buckets of
//! certificates no longer connected, not yet refilled, take that room.
//!
//! A source is a client certificate, as on the direct listener: the
//! [`ScPrincipal`] of the leaf the TLS handshake verified. Reconnects and
//! parallel connections under one certificate share its budget, and so do
//! clients that share a certificate. A budget outlives its connections
//! until it has refilled and the table needs its slot. The hub's TLS
//! policy verifies every client's certificate, so every registered
//! connection has a principal; one without (only test fixtures build such
//! a connection) would spend a budget keyed by its registered VMAC. A
//! transport behind the hub still keys its own budget by the originating
//! VMAC the hub stamps.
//!
//! Where it runs: in the Encapsulated-NPDU path, after the relay target is
//! known and before the broadcast budget, the relay frame's encoding and
//! any fan-out. One message is charged once, whatever its recipients,
//! unicast and broadcast alike (as the transports charge both), and a
//! message this limit drops spends no broadcast budget and counts in no
//! other outcome. A message that passes here and is then refused by the
//! broadcast budget keeps its spent token, as a sender token is kept when
//! the hub-wide broadcast budget refuses. Drops are silent on the wire, as
//! broadcast drops are, and warn at most once a second per connection.
//!
//! Cost per relayed NPDU: one comparison on two octets for an APDU. A
//! network-layer message also takes the hub-wide table's std lock for one
//! hash lookup and bucket update, never across an await; a certificate's
//! first message may grow the table, which stays within its capacity.

use std::sync::Mutex as StdMutex;

use bacnet_types::MacAddr;
use bacnet_types::sync::MutexExt;
use tokio::time::Instant;

use crate::port::ScPrincipal;
use crate::rate_table::RATE_TABLE_SOURCES;
use crate::sc::ScControlRateLimit;
use crate::sc::control_rate::{ControlRate, ControlSource, is_network_message};
use crate::sc::diagnostic_throttle::DiagnosticThrottle;
use crate::sc::npdu_admission::ScIngressPath;
use crate::sc_frame::Vmac;

use super::Clients;

/// The hub's control-message budgets, one table for all its connections.
pub(super) struct HubControlRate(StdMutex<ControlRate>);

impl HubControlRate {
    /// Empty budgets under `limit`, which the caller has validated, for at
    /// most `certificates` certificates.
    pub(super) fn new(limit: ScControlRateLimit, certificates: usize) -> Self {
        Self(StdMutex::new(ControlRate::new(limit, certificates)))
    }

    /// Whether `source` may relay one more network-layer message now,
    /// charging its bucket if so. The lock is held for this call only.
    fn admit(&self, source: ControlSource) -> bool {
        self.0.locked().admit(source, Instant::now())
    }

    #[cfg(test)]
    pub(super) fn capacity(&self) -> usize {
        self.0.locked().capacity()
    }
}

impl Default for HubControlRate {
    fn default() -> Self {
        Self::new(ScControlRateLimit::default(), RATE_TABLE_SOURCES)
    }
}

/// One connection's handle on its certificate's budget, and its own drop
/// warnings.
pub(super) struct SourceControl {
    principal: Option<ScPrincipal>,
    diagnostic: DiagnosticThrottle,
}

impl SourceControl {
    /// The handle for a connection whose TLS handshake verified `principal`.
    pub(super) fn for_connection(principal: Option<ScPrincipal>) -> Self {
        Self {
            principal,
            diagnostic: DiagnosticThrottle::new(),
        }
    }

    /// Whether the connection registered as `registered_vmac` may relay
    /// `npdu` now. An APDU always may; a network-layer message spends one
    /// of its certificate's tokens, and without one it is counted and
    /// dropped.
    pub(super) fn admit(&mut self, npdu: &[u8], registered_vmac: Vmac, clients: &Clients) -> bool {
        if !is_network_message(npdu) {
            return true;
        }
        let source = match self.principal {
            Some(principal) => ControlSource::Principal(principal),
            // Test fixtures only: every hub TLS configuration requires a
            // verified client certificate (sc_tls/material.rs), so a real
            // connection always has a principal. A client picks its own
            // VMAC, so a production path must never key its budget by one.
            None => ControlSource::Vmac(ScIngressPath::Hub, MacAddr::from_slice(&registered_vmac)),
        };
        if clients.control_rate.admit(source) {
            return true;
        }
        super::outcomes::increment(&clients.outcomes.control_rate_drops);
        super::malformed_diag::emit(&mut self.diagnostic, |suppressed| {
            tracing::warn!(
                ?registered_vmac,
                suppressed,
                "Hub: network-layer message rate limit exceeded, dropping"
            );
        });
        false
    }
}
