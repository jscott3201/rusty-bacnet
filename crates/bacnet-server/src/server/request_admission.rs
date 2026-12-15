//! Local fail-fast handler policy, not a protocol or throughput guarantee.
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::request_peer::CanonicalRequester;

use bacnet_types::error::{Error, Refusal};
use bacnet_types::map_hash::BuildMapHasher;
use bacnet_types::sync::MutexExt;
use tokio::sync::Semaphore;

#[path = "recovery_classifier.rs"]
mod recovery_classifier;
#[cfg(test)]
#[path = "request_admission_slot_tests.rs"]
mod slot_tests;
pub(super) use recovery_classifier::confirmed_class;

/// Global and logical-peer top-level handler limits with a strict recovery reserve.
/// Defaults are provisional owner policy, not benchmark-derived values.
///
/// # Confirmed requests under load
///
/// By default the server runs at most 64 confirmed handlers at once and keeps
/// 4 of them for DeviceCommunicationControl requests that re-enable
/// communication, so 60 ordinary confirmed requests run at a time, at most 16
/// of them from one peer. Nothing waits for a slot: a confirmed request that
/// finds no room is refused at once with an Abort (OUT_OF_RESOURCES), sent by
/// one of 8 Abort workers. When all 8 are busy the request is dropped
/// silently and counted in
/// [`confirmed_fallback_dropped_total`](RequestAdmissionCounters::confirmed_fallback_dropped_total);
/// that client waits out one request timeout and its retry is then served.
///
/// A handler keeps its slot until its reply has been handed to the transport.
/// A client can get its reply and send its next request before the handler
/// that answered it lets go, so refusals can start a little below the limit.
/// Above the limit, how many requests are refused depends on scheduling, not
/// on how costly each request is, and varies widely between runs. Silent
/// drops are a start-up effect: they come while many clients still send in
/// step and more than 8 refusals arrive together.
///
/// To avoid refusals, set [`max_confirmed_in_flight`](Self::max_confirmed_in_flight)
/// above the most confirmed requests you expect at once, plus the
/// [`confirmed_recovery_reserve`](Self::confirmed_recovery_reserve), with
/// headroom. The measured curve of clients against Aborts is in
/// [`benchmarks/results/perf-s2`](https://github.com/jscott3201/rusty-bacnet/tree/dev/benchmarks/results/perf-s2).
///
/// # What one peer is
///
/// The per-peer limits count a request under one of three keys (#2936):
///
/// - a valid routed source's network and address, on any link;
/// - otherwise, on a direct BACnet/SC connection, the certificate the
///   peer's TLS handshake verified, whatever VMAC it claims: another
///   certificate on that VMAC has a share of its own, and one certificate
///   under several VMACs has one share;
/// - otherwise the immediate source MAC, which for a BACnet/SC peer behind
///   a hub is the VMAC the hub relayed.
///
/// Only the certificate is an authenticated principal. The other keys are
/// claims: a peer that multiplies them is bounded by the global limits
/// alone.
///
/// # Segmented responses
///
/// A response too long for one APDU is sent in segments by a task of its
/// own, after its handler has given back its slot. The server runs at most
/// 128 such transfers at once, and at most
/// [`max_segmented_responses_per_peer`](Self::max_segmented_responses_per_peer)
/// (8) for one peer, so a peer that never acknowledges a segment can't hold
/// them all. A response past either limit is refused with an Abort
/// (BUFFER_OVERFLOW) and counted in
/// [`segmented_global_overloaded_total`](RequestAdmissionCounters::segmented_global_overloaded_total)
/// or
/// [`segmented_peer_overloaded_total`](RequestAdmissionCounters::segmented_peer_overloaded_total).
///
/// ```
/// use bacnet_server::server::RequestAdmissionPolicy;
///
/// let policy = RequestAdmissionPolicy::default();
/// assert_eq!(policy.max_confirmed_in_flight, 64);
/// assert_eq!(policy.confirmed_recovery_reserve, 4);
/// assert_eq!(policy.max_confirmed_in_flight_per_peer, 16);
/// assert_eq!(policy.max_unconfirmed_in_flight, 32);
/// assert_eq!(policy.max_unconfirmed_in_flight_per_peer, 8);
/// assert_eq!(policy.max_recovery_in_flight_per_peer, 1);
/// assert_eq!(policy.max_segmented_responses_per_peer, 8);
///
/// // 100 concurrent confirmed requests, the reserve of 4, and headroom.
/// let roomy = RequestAdmissionPolicy {
///     max_confirmed_in_flight: 100 + 4 + 16,
///     ..RequestAdmissionPolicy::default()
/// };
/// assert!(roomy.validate().is_ok());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestAdmissionPolicy {
    /// Maximum concurrent confirmed handlers, the recovery reserve included
    /// (default 64). Requests past it are refused with an Abort.
    pub max_confirmed_in_flight: usize,
    /// Maximum concurrent unconfirmed handlers (default 32).
    pub max_unconfirmed_in_flight: usize,
    /// Maximum concurrent ordinary confirmed handlers per logical peer (default 16).
    /// Clamped to global capacity minus the reserve; independent of recovery.
    pub max_confirmed_in_flight_per_peer: usize,
    /// Maximum concurrent unconfirmed handlers per logical peer (default 8).
    /// This partitions capacity by identity; it does not guarantee fairness.
    pub max_unconfirmed_in_flight_per_peer: usize,
    /// Strict DCC ENABLE partition inside the confirmed global limit (default 4).
    /// Zero disables protection; otherwise must be smaller than the global limit.
    pub confirmed_recovery_reserve: usize,
    /// Independent protected per-peer limit (default 1), always positive.
    /// Clamped only to the reserve; zero reserve uses ordinary accounting instead.
    pub max_recovery_in_flight_per_peer: usize,
    /// Maximum live segmented responses to one logical peer (default 8),
    /// within the server's fixed total of 128 (#2913). Each holds its place
    /// until its last segment is acknowledged or the transfer ends. A value
    /// of 128 or more puts no per-peer limit inside that total.
    pub max_segmented_responses_per_peer: usize,
}

impl Default for RequestAdmissionPolicy {
    fn default() -> Self {
        Self {
            max_confirmed_in_flight: 64,
            max_unconfirmed_in_flight: 32,
            max_confirmed_in_flight_per_peer: 16,
            max_unconfirmed_in_flight_per_peer: 8,
            confirmed_recovery_reserve: 4,
            max_recovery_in_flight_per_peer: 1,
            max_segmented_responses_per_peer: 8,
        }
    }
}

impl RequestAdmissionPolicy {
    /// Reject zero and limits above tokio's `Semaphore::MAX_PERMITS`, the
    /// bound these limits have always had.
    pub fn validate(&self) -> Result<(), Error> {
        for (label, value) in [
            (
                "max_confirmed_in_flight must be in 1..={}",
                self.max_confirmed_in_flight,
            ),
            (
                "max_unconfirmed_in_flight must be in 1..={}",
                self.max_unconfirmed_in_flight,
            ),
            (
                "max_recovery_in_flight_per_peer must be in 1..={}",
                self.max_recovery_in_flight_per_peer,
            ),
            (
                "max_confirmed_in_flight_per_peer must be in 1..={}",
                self.max_confirmed_in_flight_per_peer,
            ),
            (
                "max_unconfirmed_in_flight_per_peer must be in 1..={}",
                self.max_unconfirmed_in_flight_per_peer,
            ),
            (
                "max_segmented_responses_per_peer must be in 1..={}",
                self.max_segmented_responses_per_peer,
            ),
        ] {
            if value == 0 || value > Semaphore::MAX_PERMITS {
                return Err(Error::InvalidConfig(
                    Refusal::new(label).with_value(Semaphore::MAX_PERMITS as u64),
                ));
            }
        }
        if self.confirmed_recovery_reserve >= self.max_confirmed_in_flight {
            return Err(Error::invalid_config(
                "confirmed_recovery_reserve must be smaller than max_confirmed_in_flight",
            ));
        }
        Ok(())
    }
}

/// Independently sampled counters for one server lifetime, not an atomic aggregate.
/// Admitted totals count registrations, not successful responses. Active counts
/// include registered futures not yet polled and exclude completed unreaped tasks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RequestAdmissionCounters {
    /// Live protected handlers, also included in confirmed_active.
    pub recovery_active: usize,
    /// Protected registrations, also included in confirmed_admitted_total.
    pub recovery_admitted_total: u64,
    /// Protected capacity rejections, also included in confirmed_overloaded_total.
    pub recovery_overloaded_total: u64,
    /// Live confirmed handlers.
    pub confirmed_active: usize,
    /// Confirmed handlers registered since startup.
    pub confirmed_admitted_total: u64,
    /// Confirmed requests rejected for exhausted handler capacity.
    pub confirmed_overloaded_total: u64,
    /// Confirmed capacity rejections classified partition-first (ordinary or protected).
    pub confirmed_global_overloaded_total: u64,
    /// Confirmed rejections with a partition permit but no slot in that peer partition.
    pub confirmed_peer_overloaded_total: u64,
    /// Confirmed registrations rejected after shutdown sealed the owner.
    pub confirmed_shutdown_rejected_total: u64,
    /// Live unconfirmed handlers.
    pub unconfirmed_active: usize,
    /// Unconfirmed handlers registered since startup.
    pub unconfirmed_admitted_total: u64,
    /// Unconfirmed requests dropped for exhausted handler capacity.
    pub unconfirmed_overloaded_total: u64,
    /// Unconfirmed capacity rejections classified global-first.
    pub unconfirmed_global_overloaded_total: u64,
    /// Unconfirmed capacity rejections with a global permit but no peer slot.
    pub unconfirmed_peer_overloaded_total: u64,
    /// Unconfirmed registrations rejected after shutdown sealed the owner.
    pub unconfirmed_shutdown_rejected_total: u64,
    /// Live overload Abort send workers (private fixed capacity 8).
    pub abort_active: usize,
    /// Overload Abort workers registered, not necessarily successfully sent.
    pub abort_admitted_total: u64,
    /// Confirmed overloads silently dropped because all Abort workers were busy.
    pub confirmed_fallback_dropped_total: u64,
    /// Abort registrations rejected after shutdown sealed the owner.
    pub abort_shutdown_rejected_total: u64,
    /// Segmented responses refused because all 128 of the server's
    /// segmented senders were live.
    pub segmented_global_overloaded_total: u64,
    /// Segmented responses refused because the peer already had
    /// [`max_segmented_responses_per_peer`](RequestAdmissionPolicy::max_segmented_responses_per_peer)
    /// live (#2913).
    pub segmented_peer_overloaded_total: u64,
}

#[derive(Clone, Copy)]
pub(super) enum Class {
    Confirmed = 0,
    Unconfirmed = 1,
    Abort = 2,
    Recovery = 3,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Rejection {
    Closed,
    Overloaded,
}

pub(super) struct Admission {
    pools: [Arc<Pool>; 3],
    recovery: Arc<Pool>,
    recovery_enabled: bool,
}

/// One class's capacity. `held` counts the handlers that hold a slot here;
/// [`Admission::try_enter`] takes one with a compare-and-swap, so a full
/// pool rejects at once and nothing ever waits for a slot. A semaphore did
/// this before (#1713): its release took a lock on every request.
struct Pool {
    limit: usize,
    held: AtomicUsize,
    peer_limit: usize,
    // Holds only requests running here, so the pool's limit bounds it and
    // the cheap hasher is safe (#1713; see bacnet_types::map_hash).
    peers: Mutex<HashMap<CanonicalRequester, usize, BuildMapHasher>>,
    active: AtomicUsize,
    // The most handlers `active` has counted at once: a measurement for the
    // admission experiments (#1979), not part of the policy. Every pool keeps
    // one; only the confirmed pool's is read, and like `confirmed_active` it
    // includes the protected recovery handlers counted into it.
    peak_active: AtomicUsize,
    admitted: AtomicU64,
    overloaded: AtomicU64,
    global_overloaded: AtomicU64,
    peer_overloaded: AtomicU64,
    closed: AtomicU64,
}

impl Pool {
    fn new(limit: usize, peer_limit: usize) -> Arc<Self> {
        Arc::new(Self {
            limit,
            held: AtomicUsize::new(0),
            peer_limit,
            peers: Mutex::new(HashMap::default()),
            active: AtomicUsize::new(0),
            peak_active: AtomicUsize::new(0),
            admitted: AtomicU64::new(0),
            overloaded: AtomicU64::new(0),
            global_overloaded: AtomicU64::new(0),
            peer_overloaded: AtomicU64::new(0),
            closed: AtomicU64::new(0),
        })
    }

    /// Take a slot unless all `limit` are held.
    fn take_slot(&self) -> bool {
        let mut held = self.held.load(Ordering::Relaxed);
        while held < self.limit {
            match self.held.compare_exchange_weak(
                held,
                held + 1,
                Ordering::Acquire,
                Ordering::Relaxed,
            ) {
                Ok(_) => return true,
                Err(now) => held = now,
            }
        }
        false
    }

    /// Count one more live handler, and keep the peak.
    fn enter_active(&self) {
        let live = self.active.fetch_add(1, Ordering::Relaxed) + 1;
        self.peak_active.fetch_max(live, Ordering::Relaxed);
    }

    #[cfg(test)]
    fn free_slots(&self) -> usize {
        self.limit - self.held.load(Ordering::Relaxed)
    }
}

pub(super) struct Guard {
    pool: Arc<Pool>,
    // Counters only: recovery never registers in the ordinary peer map.
    aggregate: Option<Arc<Pool>>,
    peer: Option<CanonicalRequester>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        // Remove the peer registration and the active counts first; the
        // `held.fetch_sub` at the end then releases the pool slot. This lock
        // never acquires the task owner's lock.
        if let Some(peer) = &self.peer {
            let mut peers = self.pool.peers.locked();
            let count = peers.get_mut(peer).expect("live peer registration");
            *count -= 1;
            if *count == 0 {
                peers.remove(peer);
            }
        }
        for pool in std::iter::once(&self.pool).chain(self.aggregate.iter()) {
            pool.active.fetch_sub(1, Ordering::Relaxed);
        }
        self.pool.held.fetch_sub(1, Ordering::Release);
    }
}

impl Admission {
    #[cfg(test)]
    pub(super) fn peer_entries(&self) -> [usize; 3] {
        let mut entries = std::array::from_fn(|i| self.pools[i].peers.lock().unwrap().len());
        // Count entries in both confirmed maps, not distinct confirmed identities.
        entries[0] += self.recovery.peers.lock().unwrap().len();
        entries
    }

    pub(super) fn new(policy: RequestAdmissionPolicy) -> Result<Self, Error> {
        policy.validate()?;
        Ok(Self {
            pools: [
                Pool::new(
                    policy.max_confirmed_in_flight - policy.confirmed_recovery_reserve,
                    policy
                        .max_confirmed_in_flight_per_peer
                        .min(policy.max_confirmed_in_flight - policy.confirmed_recovery_reserve),
                ),
                Pool::new(
                    policy.max_unconfirmed_in_flight,
                    policy
                        .max_unconfirmed_in_flight_per_peer
                        .min(policy.max_unconfirmed_in_flight),
                ),
                Pool::new(8, 8),
            ],
            recovery: Pool::new(
                policy.confirmed_recovery_reserve,
                policy
                    .max_recovery_in_flight_per_peer
                    .min(policy.confirmed_recovery_reserve),
            ),
            recovery_enabled: policy.confirmed_recovery_reserve != 0,
        })
    }

    // Called under the task owner's spawn/close lock. No capacity waiters exist.
    pub(super) fn try_enter(
        &self,
        class: Class,
        peer: CanonicalRequester,
        closed: bool,
    ) -> Result<Guard, Rejection> {
        let (pool, aggregate) = if matches!(class, Class::Recovery) {
            if self.recovery_enabled {
                (&self.recovery, Some(&self.pools[0]))
            } else {
                (&self.pools[0], None)
            }
        } else {
            (&self.pools[class as usize], None)
        };
        if closed {
            pool.closed.fetch_add(1, Ordering::Relaxed);
            if let Some(total) = aggregate {
                total.closed.fetch_add(1, Ordering::Relaxed);
            }
            return Err(Rejection::Closed);
        }
        if !pool.take_slot() {
            pool.overloaded.fetch_add(1, Ordering::Relaxed);
            pool.global_overloaded.fetch_add(1, Ordering::Relaxed);
            if let Some(total) = aggregate {
                total.overloaded.fetch_add(1, Ordering::Relaxed);
                total.global_overloaded.fetch_add(1, Ordering::Relaxed);
            }
            return Err(Rejection::Overloaded);
        }
        // Spawn serialization belongs to RequestTasks. Peer registrations are
        // partition-local, while confirmed counters remain inclusive. Only one
        // map is locked, so no cross-partition registration or rollback is needed.
        // Abort workers are global-only, with no peer registration or charge.
        let peer = if matches!(class, Class::Abort) {
            None
        } else {
            let mut peers = pool.peers.locked();
            // One lookup for the check and the registration. Admission's
            // own copy: see `CanonicalRequester::copy_for_admission`.
            let count = peers.entry(peer.copy_for_admission()).or_insert(0);
            if *count >= pool.peer_limit {
                // Only a zero limit refuses a new entry; leave none behind.
                if *count == 0 {
                    peers.remove(&peer);
                }
                pool.overloaded.fetch_add(1, Ordering::Relaxed);
                pool.peer_overloaded.fetch_add(1, Ordering::Relaxed);
                if let Some(total) = aggregate {
                    total.overloaded.fetch_add(1, Ordering::Relaxed);
                    total.peer_overloaded.fetch_add(1, Ordering::Relaxed);
                }
                pool.held.fetch_sub(1, Ordering::Release);
                return Err(Rejection::Overloaded);
            }
            *count += 1;
            Some(peer)
        };
        pool.enter_active();
        pool.admitted.fetch_add(1, Ordering::Relaxed);
        if let Some(total) = aggregate {
            total.enter_active();
            total.admitted.fetch_add(1, Ordering::Relaxed);
        }
        Ok(Guard {
            pool: Arc::clone(pool),
            aggregate: aggregate.map(Arc::clone),
            peer,
        })
    }

    /// The highest `confirmed_active` since startup: the most confirmed
    /// handlers live at once, protected recovery handlers included.
    pub(super) fn confirmed_peak_active(&self) -> usize {
        self.pools[0].peak_active.load(Ordering::Relaxed)
    }

    pub(super) fn snapshot(&self) -> RequestAdmissionCounters {
        let [c, u, a] = &self.pools;
        RequestAdmissionCounters {
            recovery_active: self.recovery.active.load(Ordering::Relaxed),
            recovery_admitted_total: self.recovery.admitted.load(Ordering::Relaxed),
            recovery_overloaded_total: self.recovery.overloaded.load(Ordering::Relaxed),
            confirmed_active: c.active.load(Ordering::Relaxed),
            confirmed_admitted_total: c.admitted.load(Ordering::Relaxed),
            confirmed_overloaded_total: c.overloaded.load(Ordering::Relaxed),
            confirmed_global_overloaded_total: c.global_overloaded.load(Ordering::Relaxed),
            confirmed_peer_overloaded_total: c.peer_overloaded.load(Ordering::Relaxed),
            confirmed_shutdown_rejected_total: c.closed.load(Ordering::Relaxed),
            unconfirmed_active: u.active.load(Ordering::Relaxed),
            unconfirmed_admitted_total: u.admitted.load(Ordering::Relaxed),
            unconfirmed_overloaded_total: u.overloaded.load(Ordering::Relaxed),
            unconfirmed_global_overloaded_total: u.global_overloaded.load(Ordering::Relaxed),
            unconfirmed_peer_overloaded_total: u.peer_overloaded.load(Ordering::Relaxed),
            unconfirmed_shutdown_rejected_total: u.closed.load(Ordering::Relaxed),
            abort_active: a.active.load(Ordering::Relaxed),
            abort_admitted_total: a.admitted.load(Ordering::Relaxed),
            confirmed_fallback_dropped_total: a.overloaded.load(Ordering::Relaxed),
            abort_shutdown_rejected_total: a.closed.load(Ordering::Relaxed),
            // The segmented senders' registry keeps these; the server's
            // accessor adds them.
            segmented_global_overloaded_total: 0,
            segmented_peer_overloaded_total: 0,
        }
    }
}

impl<T: super::TransportPort + 'static> super::ServerBuilder<T> {
    /// Set positive global and peer handler limits, validated before startup.
    /// See [`RequestAdmissionPolicy`] for what happens past them and how to
    /// size `max_confirmed_in_flight`.
    pub fn request_admission_policy(mut self, policy: RequestAdmissionPolicy) -> Self {
        self.config.request_admission_policy = policy;
        self
    }
}

impl super::BipServerBuilder {
    /// Set positive global and peer handler limits, validated before startup.
    /// See [`RequestAdmissionPolicy`] for what happens past them and how to
    /// size `max_confirmed_in_flight`.
    pub fn request_admission_policy(mut self, policy: RequestAdmissionPolicy) -> Self {
        self.config.request_admission_policy = policy;
        self
    }
}

#[cfg(feature = "sc-tls")]
impl super::ScServerBuilder {
    /// Set positive global and peer handler limits, validated before TLS dialing.
    /// See [`RequestAdmissionPolicy`] for what happens past them and how to
    /// size `max_confirmed_in_flight`.
    pub fn request_admission_policy(mut self, policy: RequestAdmissionPolicy) -> Self {
        self.config.request_admission_policy = policy;
        self
    }
}

impl<T: super::TransportPort + 'static> super::BACnetServer<T> {
    /// Sample admission counters. Available after stop; active counts then are zero.
    pub fn request_admission_counters(&self) -> RequestAdmissionCounters {
        let (segmented_global, segmented_peer) = self.seg_ack_senders.refusals();
        RequestAdmissionCounters {
            segmented_global_overloaded_total: segmented_global,
            segmented_peer_overloaded_total: segmented_peer,
            ..self.request_tasks.counters()
        }
    }

    /// The highest [`RequestAdmissionCounters::confirmed_active`] since
    /// startup: the most confirmed handlers live at once, protected recovery
    /// handlers included. A measurement hook for the admission experiments
    /// (#1979): the stress benchmark reads it, with the `test-support`
    /// feature, and it is not a supported API.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn request_admission_confirmed_peak(&self) -> usize {
        self.request_tasks.confirmed_peak_active()
    }
}
