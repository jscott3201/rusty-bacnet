//! Always-on local broadcast relay policy; see `broadcast-rate-policy.md`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use bacnet_types::error::{Error, Refusal};
use bacnet_types::sync::MutexExt;
use tokio::time::Instant;

use super::{HubRelayTarget, ScHub};
use crate::port::ScPrincipal;
use crate::rate_table::{RATE_TABLE_SOURCES, RateTable, TokenBucket};
use crate::sc::diagnostic_throttle::DiagnosticThrottle;
use crate::sc_frame::Vmac;

const TOKEN: u64 = 1_000_000_000;

/// Always-on, continuously refilled token buckets for hub broadcast relay only.
///
/// Defaults: each sender gets **128 broadcasts/second, burst 1024**; the entire
/// hub gets **512 broadcasts/second, burst 4096**. One token admits one broadcast
/// request, not one recipient. The existing 256-client cap bounds each admitted
/// request to at most 255 recipient writes. Buckets start full and never queue.
///
/// These generous local defaults use a one-second tuning scale (the node's
/// solicited-advertisement interval), well below the default 30-second Hub probe scan
/// interval and 6-second transaction retry timeout. Even a single sender may
/// relay 768 broadcasts per retry interval after its initial burst. They are not
/// normative BACnet rates or a measured site capacity guarantee.
/// The sender burst leaves headroom over the existing 513-broadcast retirement
/// test; eight seconds of credit covers that burst independently of test speed.
///
/// Tune to measured broadcast peaks and recipient count with
/// [`super::ScHubTlsConfig::with_broadcast_rate_policy`]. Reduce the global rate
/// for large/slow fanouts; increase burst capacity for legitimate discovery
/// bursts. Exhaustion silently drops; there is no disabled/zero setting.
/// Startup rejects every bound outside `1..=u64::MAX / 1_000_000_000`.
///
/// A sender is a client certificate, the leaf the TLS handshake verified,
/// never a peer-supplied origin or a connection (#2900). Reconnects and
/// parallel connections under one certificate spend one sender budget, and
/// so do clients that share a certificate. A certificate's bucket starts
/// full and outlives its connections. The hub keeps one for each client it
/// admits ([`ScHubAdmissionLimits::max_clients`](super::ScHubAdmissionLimits::max_clients)),
/// and room for at least 256, dropping buckets that have refilled when it
/// needs room; only when buckets of certificates no longer connected, not
/// yet refilled, take that room do new certificates share one overflow
/// bucket. Nothing resets the hub
/// aggregate. NPDU, Unknown and Proprietary broadcasts share both budgets.
/// Unicast (including destination-stripped relays) and control processing
/// are excluded. Existing activity/heartbeat policy is unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScHubBroadcastRatePolicy {
    /// Maximum immediate burst per client certificate.
    pub sender_burst: u64,
    /// Continuous refill of each certificate's bucket, in broadcast requests
    /// per second.
    pub sender_per_second: u64,
    /// Maximum immediate burst across all connections of one hub.
    pub global_burst: u64,
    /// Continuous aggregate refill, in broadcast requests per second.
    pub global_per_second: u64,
}

impl Default for ScHubBroadcastRatePolicy {
    fn default() -> Self {
        Self {
            sender_burst: 1024,
            sender_per_second: 128,
            global_burst: 4096,
            global_per_second: 512,
        }
    }
}

impl ScHubBroadcastRatePolicy {
    /// Check all four bounds before TLS file I/O or binding a socket.
    pub fn new(
        sender_burst: u64,
        sender_per_second: u64,
        global_burst: u64,
        global_per_second: u64,
    ) -> Result<Self, Error> {
        let policy = Self {
            sender_burst,
            sender_per_second,
            global_burst,
            global_per_second,
        };
        policy.validate()?;
        Ok(policy)
    }

    fn validate(self) -> Result<(), Error> {
        for (name, value) in [
            ("sender_burst", self.sender_burst),
            ("sender_per_second", self.sender_per_second),
            ("global_burst", self.global_burst),
            ("global_per_second", self.global_per_second),
        ] {
            if value == 0 || value.checked_mul(TOKEN).is_none() {
                return Err(Error::InvalidConfig(Refusal::text(format!(
                    "hub broadcast {name} must be in 1..={}",
                    u64::MAX / TOKEN
                ))));
            }
        }
        Ok(())
    }
}

/// Saturating lifetime drop counts for one hub, independent of admission state.
///
/// Every rate drop increments exactly one field. Sender exhaustion is checked
/// first. A sender token is spent even if the aggregate subsequently rejects;
/// sender-rejected requests never spend aggregate tokens. Counts are not reset
/// on peer replacement/reconnection and are never inputs to limiting decisions.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ScHubBroadcastDropCounts {
    /// Broadcasts dropped because their sender's bucket was exhausted.
    pub sender_exhausted: u64,
    /// Broadcasts passing the sender budget but exceeding the hub budget.
    pub global_exhausted: u64,
}

impl ScHub {
    /// Read the two broadcast-drop counters, including after [`Self::stop`].
    ///
    /// Each counter is atomic; the pair is not a transactional snapshot while
    /// workers are active. No per-VMAC statistics/map or wire response is created.
    pub fn broadcast_drop_counts(&self) -> ScHubBroadcastDropCounts {
        self.tasks.broadcast.drop_counts()
    }
}

/// One bucket's bounds in nanotokens: its credit when full, and the credit
/// it gains each nanosecond (its rate in whole tokens a second).
#[derive(Debug, Clone, Copy)]
struct Rate {
    capacity: u64,
    per_second: u64,
}

impl Rate {
    // Bounds are validated once before construction, so the product fits.
    fn new(burst: u64, per_second: u64) -> Self {
        Self {
            capacity: burst * TOKEN,
            per_second,
        }
    }
}

/// Credit in nanotokens. Partial refills are kept exactly, so frequent
/// rejected requests cannot postpone replenishment.
#[derive(Debug, Clone, Copy)]
struct Bucket {
    credit: u64,
    updated: Instant,
}

impl Bucket {
    fn refill(&mut self, rate: Rate, now: Instant) {
        // An earlier sample taken before the lock never moves the clock back.
        if now > self.updated {
            let refill = now
                .duration_since(self.updated)
                .as_nanos()
                .saturating_mul(u128::from(rate.per_second))
                .min(u128::from(rate.capacity - self.credit));
            self.credit += refill as u64;
            self.updated = now;
        }
    }
}

impl TokenBucket for Bucket {
    type Limit = Rate;

    fn full(rate: Rate, now: Instant) -> Self {
        Self {
            credit: rate.capacity,
            updated: now,
        }
    }

    fn take(&mut self, rate: Rate, now: Instant) -> bool {
        self.refill(rate, now);
        if self.credit < TOKEN {
            return false;
        }
        self.credit -= TOKEN;
        true
    }

    fn is_full(&self, rate: Rate, now: Instant) -> bool {
        let mut probe = *self;
        probe.refill(rate, now);
        probe.credit == rate.capacity
    }
}

/// Whose sender bucket a broadcast spends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Sender {
    /// The client certificate the connection's TLS handshake verified.
    Principal(ScPrincipal),
    /// A connection without one, by its registered VMAC: test fixtures only.
    Vmac(Vmac),
}

/// The sender buckets and the hub bucket, under one lock.
struct Buckets {
    /// Each certificate's bucket, in the transports' bounded table (#2900).
    senders: RateTable<Sender, Bucket>,
    /// The hub-wide bucket.
    hub: Bucket,
}

/// One hub's broadcast budgets and drop counters, shared by its connections.
pub(super) struct HubBudget {
    hub_rate: Rate,
    /// Taken only around [`Self::charge`]'s arithmetic and table lookup:
    /// never across an await, with no other lock held or taken while it is.
    buckets: Mutex<Buckets>,
    sender_drops: AtomicU64,
    global_drops: AtomicU64,
}

impl HubBudget {
    /// Full buckets under `policy`, with sender buckets for at most
    /// `certificates` certificates.
    pub(super) fn new(
        policy: ScHubBroadcastRatePolicy,
        certificates: usize,
    ) -> Result<Self, Error> {
        policy.validate()?;
        let hub_rate = Rate::new(policy.global_burst, policy.global_per_second);
        let sender_rate = Rate::new(policy.sender_burst, policy.sender_per_second);
        Ok(Self {
            hub_rate,
            buckets: Mutex::new(Buckets {
                senders: RateTable::new(sender_rate, certificates),
                hub: Bucket::full(hub_rate, Instant::now()),
            }),
            sender_drops: AtomicU64::new(0),
            global_drops: AtomicU64::new(0),
        })
    }

    pub(super) fn drop_counts(&self) -> ScHubBroadcastDropCounts {
        ScHubBroadcastDropCounts {
            sender_exhausted: self.sender_drops.load(Ordering::Relaxed),
            global_exhausted: self.global_drops.load(Ordering::Relaxed),
        }
    }

    /// Charge one broadcast request from `sender`: its own bucket first,
    /// then the hub's. A request the sender bucket refuses never debits the
    /// hub bucket; one the hub bucket refuses keeps its spent sender token.
    fn charge(&self, sender: Sender, now: Instant) -> bool {
        let refused = {
            let mut buckets = self.buckets.locked();
            if !buckets.senders.admit(sender, now) {
                Some(&self.sender_drops)
            } else if !buckets.hub.take(self.hub_rate, now) {
                Some(&self.global_drops)
            } else {
                None
            }
        };
        let Some(counter) = refused else {
            return true;
        };
        increment(counter);
        false
    }

    #[cfg(test)]
    pub(super) fn sender_capacity(&self) -> usize {
        self.buckets.locked().senders.capacity()
    }
}

impl Default for HubBudget {
    fn default() -> Self {
        Self::new(ScHubBroadcastRatePolicy::default(), RATE_TABLE_SOURCES)
            .expect("valid default broadcast policy")
    }
}

tokio::task_local! {
    // Explicit connection-scoped injection keeps rate policy out of handshake,
    // heartbeat and retirement APIs. The hub's Tasks owner retains the Arc.
    pub(super) static HUB_BUDGET: Arc<HubBudget>;
}

/// One connection's handle on its certificate's sender budget, with its own
/// drop warnings.
pub(super) struct SenderBudget {
    hub: Arc<HubBudget>,
    principal: Option<ScPrincipal>,
    diagnostic: DiagnosticThrottle,
}

fn increment(counter: &AtomicU64) {
    // Statistics only: no state publication or admission decision uses them.
    let _ = counter.try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
        Some(value.saturating_add(1))
    });
}

impl SenderBudget {
    /// The handle for a connection whose TLS handshake verified `principal`.
    pub(super) fn for_connection(principal: Option<ScPrincipal>) -> Self {
        #[cfg(not(test))]
        let hub = HUB_BUDGET.with(Arc::clone);
        #[cfg(test)]
        let hub = HUB_BUDGET.try_with(Arc::clone).unwrap_or_else(|_| {
            // Only private direct-handler test harnesses bypass accept_loop.
            // Public startup always supplies a hub-owned shared budget.
            Arc::new(HubBudget::default())
        });
        Self::new(hub, principal)
    }

    fn new(hub: Arc<HubBudget>, principal: Option<ScPrincipal>) -> Self {
        Self {
            hub,
            principal,
            diagnostic: DiagnosticThrottle::new(),
        }
    }

    pub(super) fn admit(&mut self, target: HubRelayTarget, registered_vmac: Vmac) -> bool {
        if self.admit_at(target, registered_vmac, Instant::now()) {
            return true;
        }
        // Same bounded warning idiom as malformed_diag, separate from the
        // saturating lifetime counters. AB.2 disallows broadcast responses.
        super::malformed_diag::emit(&mut self.diagnostic, |suppressed| {
            tracing::warn!(
                ?registered_vmac,
                suppressed,
                "Hub: broadcast relay rate limit exceeded, dropping"
            );
        });
        false
    }

    fn admit_at(&self, target: HubRelayTarget, registered_vmac: Vmac, now: Instant) -> bool {
        if target != HubRelayTarget::Broadcast {
            return true;
        }
        let sender = match self.principal {
            Some(principal) => Sender::Principal(principal),
            // Test fixtures only: every hub TLS configuration requires a
            // verified client certificate (sc_tls/material.rs), so a real
            // connection always has a principal. A client picks its own
            // VMAC, so a production path must never key its budget by one.
            None => Sender::Vmac(registered_vmac),
        };
        self.hub.charge(sender, now)
    }
}

#[cfg(test)]
#[path = "broadcast_rate_live_tests.rs"]
mod live_tests;
#[cfg(test)]
#[path = "broadcast_rate_tests.rs"]
mod tests;
