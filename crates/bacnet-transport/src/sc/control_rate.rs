//! Per-source rate limit for network-layer messages at SC NPDU ingress (#518).
//!
//! Routing-control messages (I-Am-Router-To-Network, Router-Busy and the
//! rest of Clause 6.4) can change a router's table and are relayed to its
//! other ports, so one peer sending them fast costs every port. The queue
//! quota in `npdu_admission` bounds how many NPDUs one source holds at once;
//! this bounds how many network-layer messages one source may hand in over
//! time.
//!
//! Each source has a token bucket: `burst` messages at once, refilling at
//! `per_second`. A message over budget is dropped before it takes a queue
//! slot. Only network-layer messages are charged; APDUs, unicast or
//! broadcast, never touch a bucket, so a control flood can't starve
//! application traffic from that source or any other.
//!
//! A direct peer's source is its verified certificate principal, so one
//! certificate has one budget across VMACs and reconnects. A hub-relayed
//! message's source is its originating VMAC, the hub's registration of its
//! client: a hub client that registers under several VMACs, one after
//! another or through several hubs, gets a budget for each. The hub's own
//! relay keeps one of these tables for all its clients, keyed by each
//! client's certificate principal (#2034), with room for every client it
//! admits (#2900).
//!
//! Bounds: the buckets live in a [`RateTable`], which here keeps at most
//! [`RATE_TABLE_SOURCES`](crate::rate_table::RATE_TABLE_SOURCES) (256)
//! sources and one shared overflow bucket, and drops buckets that have
//! refilled when it needs room. New VMACs therefore cannot take the budgets
//! of sources already tracked; once the table is full of drained buckets,
//! they share the overflow budget for their control messages until some
//! bucket refills.

use bacnet_types::MacAddr;
use bacnet_types::error::{Error, Refusal};
use tokio::time::Instant;

use crate::port::ScPrincipal;

use super::npdu_admission::ScIngressPath;
use crate::rate_table::{RateTable, TokenBucket};

/// Per-source limit on inbound network-layer messages for one SC NPDU queue.
///
/// The default allows a burst of 256 and 32 a second after it: room for a
/// router's start-up announcements, discovery and the replies of many
/// routers on one link, and still about a quarter of the hub's own
/// per-sender broadcast budget (#644). A site where one peer legitimately
/// sends more, such as a router fronting many networks that each announce
/// separately, raises it. Both values must be at least 1, and the burst at
/// most 4,096.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ScControlRateLimit {
    /// Messages one source may send back to back.
    pub burst: u32,
    /// Messages one source may send each second once its burst is spent.
    pub per_second: u32,
}

impl Default for ScControlRateLimit {
    fn default() -> Self {
        Self::new(256, 32)
    }
}

impl ScControlRateLimit {
    /// A limit of `burst` messages at once and `per_second` after it;
    /// [`validate`](Self::validate) checks it.
    pub const fn new(burst: u32, per_second: u32) -> Self {
        Self { burst, per_second }
    }

    /// Check the limit before any transport I/O or state change.
    pub fn validate(&self) -> Result<(), Error> {
        if self.burst == 0 || self.burst > 4096 || self.per_second == 0 {
            return Err(Error::InvalidConfig(
                Refusal::new(
                    "BACnet/SC control-message rate needs a burst in 1..=4096 and a \
                     nonzero rate, got burst {} at {}/s",
                )
                .with_values(self.burst.into(), self.per_second.into()),
            ));
        }
        Ok(())
    }
}

/// One source's control-message bucket, in `f64` tokens.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Bucket {
    tokens: f64,
    refilled: Instant,
}

impl Bucket {
    fn refill(&mut self, limit: ScControlRateLimit, now: Instant) {
        let elapsed = now.saturating_duration_since(self.refilled).as_secs_f64();
        self.tokens =
            (self.tokens + elapsed * f64::from(limit.per_second)).min(f64::from(limit.burst));
        self.refilled = now;
    }
}

impl TokenBucket for Bucket {
    type Limit = ScControlRateLimit;

    fn full(limit: ScControlRateLimit, now: Instant) -> Self {
        Self {
            tokens: f64::from(limit.burst),
            refilled: now,
        }
    }

    fn take(&mut self, limit: ScControlRateLimit, now: Instant) -> bool {
        self.refill(limit, now);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    fn is_full(&self, limit: ScControlRateLimit, now: Instant) -> bool {
        let mut probe = *self;
        probe.refill(limit, now);
        probe.tokens >= f64::from(limit.burst)
    }
}

/// Whose budget a network-layer message spends.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum ControlSource {
    /// A verified direct peer, whatever VMAC it claims.
    Principal(ScPrincipal),
    /// Anything else: the ingress path and source VMAC.
    Vmac(ScIngressPath, MacAddr),
}

/// The control-message buckets of one SC NPDU queue (guarded by its
/// admission lock) or of a hub's relay: whether a source may hand in one
/// more network-layer message is [`RateTable::admit`].
pub(crate) type ControlRate = RateTable<ControlSource, Bucket>;

/// Whether `npdu` carries a network-layer message rather than an APDU: an
/// ASHRAE NPDU (version 1) with the control octet's message bit set
/// (Clause 6.2.2). Anything shorter or of another version is left to the
/// network layer, which refuses it there.
pub(crate) fn is_network_message(npdu: &[u8]) -> bool {
    matches!(npdu, [0x01, control, ..] if control & 0x80 != 0)
}

#[cfg(test)]
#[path = "control_rate_tests.rs"]
mod tests;
