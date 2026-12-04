//! Per-source limit on relayed network-layer messages (#2034).
//!
//! The BACnet/SC transports and the direct listener charge each source's
//! network-layer messages against [`ScControlRateLimit`] (#518). The hub's
//! relay charges them too, with the same limit, the same token bucket and
//! the same test of what counts (an ASHRAE NPDU with the message bit set);
//! an APDU is never charged, so a control flood cannot hold back anyone's
//! application traffic.
//!
//! A source is one registered connection. Its bucket lives in that
//! connection's handler, as its broadcast sender bucket does, so the hub
//! keeps no map: a connection relays only once registered, so at most the
//! registered-client cap of buckets are ever charged, and a bucket goes when
//! its connection ends. A reconnect therefore starts with a full bucket, the
//! same trade the broadcast budget makes; it costs the sender a whole TLS,
//! WebSocket and Connect handshake under the hub's handshake caps. A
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
//! Cost per relayed NPDU: one comparison on two octets for an APDU, and one
//! bucket update in handler-owned state for a network-layer message. No
//! lock, allocation or await is added.

use tokio::time::Instant;

use crate::sc::ScControlRateLimit;
use crate::sc::control_rate::{ControlBudget, is_network_message};
use crate::sc::diagnostic_throttle::DiagnosticThrottle;
use crate::sc_frame::Vmac;

use super::Clients;

/// One connection's network-layer message budget and its drop warnings.
pub(super) struct SourceControl {
    budget: ControlBudget,
    diagnostic: DiagnosticThrottle,
}

impl SourceControl {
    /// A full budget for a new connection.
    pub(super) fn for_connection(limit: ScControlRateLimit) -> Self {
        Self {
            budget: ControlBudget::new(limit, Instant::now()),
            diagnostic: DiagnosticThrottle::new(),
        }
    }

    /// Whether the connection registered as `registered_vmac` may relay
    /// `npdu` now. An APDU always may; a network-layer message spends one
    /// token, and without one it is counted and dropped.
    pub(super) fn admit(&mut self, npdu: &[u8], registered_vmac: Vmac, clients: &Clients) -> bool {
        if !is_network_message(npdu) || self.budget.admit(Instant::now()) {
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
