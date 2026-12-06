//! The throttle on wrong DeviceCommunicationControl and ReinitializeDevice
//! passwords (#2915): one failure bucket per source and one for the whole
//! server, shared by both services.
//!
//! Each wrong or missing password spends a token from its source's bucket
//! and from the global one. While either bucket is empty, a request from
//! that source is answered SECURITY / PASSWORD_FAILURE whatever its
//! password, so even the right one is refused until a token comes back. The
//! answer is the one a wrong password gets. A throttled refusal still runs
//! the constant-time compare against the configured password and discards
//! the result, but spends no token, so it is a little faster than a
//! wrong-password refusal: its timing can tell that the throttle is active,
//! never anything about the password. A service with no configured password
//! has nothing to guess and is never throttled.
//!
//! A source is what request admission's per-peer share counts (#2936,
//! #2954): the verified certificate of a direct BACnet/SC peer making its
//! own request, and for every other request the address it claims.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use bacnet_encoding::npdu::NpduAddress;
use bacnet_transport::port::TransportProvenance;
use bacnet_types::error::Error;
use bacnet_types::sync::MutexExt;

use super::dcc_disable_rate::{Credit, Rate};
use super::request_peer::{CanonicalRequester, admission_requester};
use super::{BipServerBuilder, ServerBuilder, TransportPort, runtime_clock};
use crate::handlers::device_mgmt::{PasswordRefusal, password_matches};

/// One token bucket of the password throttle: `capacity` wrong passwords in
/// a burst, then one more each time `refill_interval_ms` passes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PasswordFailureLimit {
    /// Initial and maximum whole tokens (1..=65535).
    pub capacity: u32,
    /// Time to earn one token back, in milliseconds (1..=86400000).
    pub refill_interval_ms: u64,
}

impl PasswordFailureLimit {
    fn validate(self, which: &'static str) -> Result<(), Error> {
        if !(1..=65535).contains(&self.capacity)
            || !(1..=86_400_000).contains(&self.refill_interval_ms)
        {
            return Err(Error::invalid_config(which));
        }
        Ok(())
    }
}

/// The throttle on wrong DeviceCommunicationControl and ReinitializeDevice
/// passwords, always on. Set it with
/// [`ServerConfig::password_throttle`](super::ServerConfig::password_throttle)
/// or a builder's `password_throttle`.
///
/// A source is the address a request claims: its routed source network and
/// address when it names a valid one, else its link address (on BACnet/SC,
/// the VMAC). It is not request admission's key, which counts a direct
/// BACnet/SC peer by its certificate (#2936). A source whose bucket is empty, or any source
/// while the global bucket is empty, gets PASSWORD_FAILURE whatever its
/// password. Both services share the buckets, and only a service with a
/// configured password is throttled.
///
/// The defaults let a source make 5 wrong guesses at once and then one a
/// minute, and the whole server 50 at once and then one every 6 seconds.
///
/// **What a source is.** A direct BACnet/SC peer making its own request is
/// its verified leaf certificate, the principal request admission counts
/// (`ScPrincipal`: the SHA-256 of the certificate, so a renewed
/// certificate is a new source). Its bucket follows the certificate across
/// VMACs and reconnections, and a new VMAC opens no fresh one. Every other
/// source is the address the request claims: the link address, a
/// hub-relayed BACnet/SC VMAC, or the routed source of a request a router
/// forwarded, a direct BACnet/SC router included.
///
/// **Forged addresses can lock an operator out.** Source addresses are
/// claims anyone on the network can forge, so per-source buckets alone
/// would let an attacker guess at line rate from ever new addresses. The
/// global bucket caps that, and the price is that someone who keeps it
/// empty refuses every password, the operator's right one included, until
/// the attack stops and a token comes back. Raise its capacity for a site
/// where that matters more than the guess rate. In the same way, forging
/// one operator's address can keep that operator out: after the first
/// burst, one wrong password per refill interval (a packet a minute by
/// default) keeps that source's bucket empty.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PasswordThrottle {
    /// Each source's bucket (default: 5 tokens, one back every 60 s).
    pub per_source: PasswordFailureLimit,
    /// The server's bucket, across every source (default: 50 tokens, one
    /// back every 6 s).
    pub global: PasswordFailureLimit,
    /// How many sources' buckets are kept (1..=65536, default 256). A new
    /// source past it takes the place of the source whose last wrong
    /// password is the oldest, which starts afresh if it comes back: each of
    /// those new sources had to spend a global token first.
    pub max_sources: usize,
}

impl Default for PasswordThrottle {
    fn default() -> Self {
        Self {
            per_source: PasswordFailureLimit {
                capacity: 5,
                refill_interval_ms: 60_000,
            },
            global: PasswordFailureLimit {
                capacity: 50,
                refill_interval_ms: 6_000,
            },
            max_sources: 256,
        }
    }
}

impl PasswordThrottle {
    /// Validate before transport startup or dialing.
    pub fn validate(&self) -> Result<(), Error> {
        self.per_source.validate(
            "password_throttle.per_source needs capacity 1..=65535 and refill_interval_ms 1..=86400000",
        )?;
        self.global.validate(
            "password_throttle.global needs capacity 1..=65535 and refill_interval_ms 1..=86400000",
        )?;
        if !(1..=65536).contains(&self.max_sources) {
            return Err(Error::invalid_config(
                "password_throttle.max_sources must be 1..=65536",
            ));
        }
        Ok(())
    }
}

/// Lifetime totals of ReinitializeDevice password refusals, saturating at
/// `u64::MAX`. New servers start at zero; fields are sampled independently.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReinitOutcomeCounters {
    /// The configured password check failed: the password was wrong or
    /// missing.
    pub password_failure_total: u64,
    /// Refused by [`PasswordThrottle`] whatever the password.
    pub throttled_total: u64,
}

/// One source's bucket and when it last spent a token.
struct Source {
    credit: Credit,
    last_failure: Instant,
}

struct Table {
    global: Credit,
    sources: HashMap<CanonicalRequester, Source>,
}

/// A server's password throttle and its ReinitializeDevice counters.
pub(crate) struct PasswordGuard {
    per_source: Rate,
    global: Rate,
    max_sources: usize,
    table: Mutex<Table>,
    /// ReinitializeDevice's password failures, then its throttled refusals.
    reinit: [AtomicU64; 2],
}

impl Default for PasswordGuard {
    fn default() -> Self {
        Self::new(PasswordThrottle::default())
    }
}

impl PasswordGuard {
    /// A guard with full buckets. `settings` passed
    /// [`PasswordThrottle::validate`] at startup.
    pub(crate) fn new(settings: PasswordThrottle) -> Self {
        let rate =
            |limit: PasswordFailureLimit| Rate::new(limit.capacity, limit.refill_interval_ms);
        let global = rate(settings.global);
        Self {
            per_source: rate(settings.per_source),
            global,
            max_sources: settings.max_sources,
            table: Mutex::new(Table {
                global: global.full(runtime_clock::now()),
                sources: HashMap::new(),
            }),
            reinit: Default::default(),
        }
    }

    /// Check `supplied` against `configured` for a request from link
    /// address `source_mac`, or from `source` when a router relayed it,
    /// that arrived with `provenance`. No configured password admits every
    /// request, unthrottled.
    pub(crate) fn check(
        &self,
        configured: Option<&str>,
        supplied: Option<&str>,
        (source_mac, source): (&[u8], Option<&NpduAddress>),
        provenance: &TransportProvenance,
    ) -> Result<(), PasswordRefusal> {
        let Some(expected) = configured else {
            return Ok(());
        };
        let key = source_key(source_mac, source, provenance);
        // No await while the table is held. Taken poisoned or not: every
        // update is a single field write that a later refill repairs.
        let mut table = self.table.locked();
        let now = runtime_clock::now();
        let global_spent = !table.global.has_token(self.global, now);
        let source_spent = table
            .sources
            .get_mut(&key)
            .is_some_and(|entry| !entry.credit.has_token(self.per_source, now));
        if global_spent || source_spent {
            // The compare a wrong password costs, its result discarded, so
            // the refusal takes the time a checked one does. Over the padded
            // buffers it takes the same time whatever the configured
            // password, and nothing of its result reaches the answer.
            std::hint::black_box(password_matches(supplied.unwrap_or_default(), expected));
            return Err(PasswordRefusal::Throttled);
        }
        if supplied.is_some_and(|supplied| password_matches(supplied, expected)) {
            return Ok(());
        }
        table.global.spend(self.global);
        self.charge(&mut table, key, now);
        Err(PasswordRefusal::Wrong)
    }

    /// Spend a token from `key`'s bucket, making one when it has none and
    /// putting it in place of the least recently failed source when the
    /// table is full.
    fn charge(&self, table: &mut Table, key: CanonicalRequester, now: Instant) {
        if !table.sources.contains_key(&key) && table.sources.len() >= self.max_sources {
            let oldest = table
                .sources
                .iter()
                .min_by_key(|(_, source)| source.last_failure)
                // Not admission's copy, which must keep one caller (see
                // `CanonicalRequester::copied`).
                .map(|(key, _)| key.copied());
            if let Some(oldest) = oldest {
                table.sources.remove(&oldest);
            }
        }
        let source = table.sources.entry(key).or_insert_with(|| Source {
            credit: self.per_source.full(now),
            last_failure: now,
        });
        source.credit.spend(self.per_source);
        source.last_failure = now;
    }

    /// Count a ReinitializeDevice password refusal.
    pub(crate) fn record_reinit(&self, refusal: PasswordRefusal) {
        let counter = match refusal {
            PasswordRefusal::Wrong => &self.reinit[0],
            PasswordRefusal::Throttled => &self.reinit[1],
        };
        let _ = counter.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
            Some(n.saturating_add(1))
        });
    }

    /// The ReinitializeDevice counters now.
    pub(crate) fn reinit_counters(&self) -> ReinitOutcomeCounters {
        let [password_failure_total, throttled_total] =
            self.reinit.each_ref().map(|n| n.load(Ordering::Relaxed));
        ReinitOutcomeCounters {
            password_failure_total,
            throttled_total,
        }
    }

    /// How many sources have a bucket.
    #[cfg(test)]
    pub(crate) fn sources(&self) -> usize {
        self.table.locked().sources.len()
    }
}

/// The source a password check is charged to: request admission's key, so
/// a direct BACnet/SC peer making its own request is its verified
/// certificate whatever VMAC it claims, and every other request its
/// claimed source (#2954). Out of line, so that the certificate case stays
/// off the two services' own paths and the helpers every request shares
/// gain no inlined caller here (#2817, #2913); not `#[cold]` (#2820).
#[inline(never)]
fn source_key(
    source_mac: &[u8],
    source: Option<&NpduAddress>,
    provenance: &TransportProvenance,
) -> CanonicalRequester {
    admission_requester(source_mac, source, provenance)
}

impl<T: TransportPort + 'static> super::BACnetServer<T> {
    /// Sample the ReinitializeDevice password refusals, including after
    /// `stop()`. A request that fails to decode is not counted.
    pub fn reinit_outcome_counters(&self) -> ReinitOutcomeCounters {
        self.dcc_outcomes.passwords.reinit_counters()
    }
}

impl<T: TransportPort + 'static> ServerBuilder<T> {
    /// Set the throttle on wrong DeviceCommunicationControl and
    /// ReinitializeDevice passwords; see [`PasswordThrottle`] for its
    /// defaults.
    pub fn password_throttle(mut self, throttle: PasswordThrottle) -> Self {
        self.config.password_throttle = throttle;
        self
    }
}

impl BipServerBuilder {
    /// Set the throttle on wrong passwords; see [`PasswordThrottle`].
    pub fn password_throttle(mut self, throttle: PasswordThrottle) -> Self {
        self.config.password_throttle = throttle;
        self
    }
}

#[cfg(feature = "sc-tls")]
impl super::ScServerBuilder {
    /// Set the throttle on wrong passwords; see [`PasswordThrottle`].
    pub fn password_throttle(mut self, throttle: PasswordThrottle) -> Self {
        self.config.password_throttle = throttle;
        self
    }
}

#[cfg(test)]
#[path = "password_throttle_tests.rs"]
mod tests;
