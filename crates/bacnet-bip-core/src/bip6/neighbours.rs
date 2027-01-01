//! The B/IPv6 neighbour table: the [`VmacTable`] and the resolutions in
//! flight for it, as plain state driven with explicit instants (U.5).
//!
//! A send to a VMAC the table lacks starts a resolution: an
//! Address-Resolution goes out at once and again each
//! [`RESOLUTION_INTERVAL`], [`RESOLUTION_ATTEMPTS`] times in all, and the
//! resolution fails one interval after the last. Any learn of the VMAC
//! completes it, an Address-Resolution-ACK or any other frame from the peer.
//! While it runs, a send waits for it or its NPDU is queued, as the send
//! chose ([`Hold`]). A failed VMAC fails sends at once for a while
//! ([`UNREACHABLE_FOR`](super::table::UNREACHABLE_FOR)).
//!
//! [`Neighbours::resolve_virtual`] runs the reverse lookup the same way,
//! with Virtual-Address-Resolutions sent to the peer itself. So does the check on a peer that has been quiet
//! for a while: a Virtual-Address-Resolution to the address on file, which
//! reaches the peer however it was learned, multicast or not.
//!
//! A claim to a known peer's VMAC from another address is the table's to
//! refuse ([`Neighbours::learn`]); one sent to this node by unicast starts a
//! check of the address on file here (#2837).
//!
//! The state sends nothing and wakes nobody. A wait is an id
//! ([`ResolutionId`]) whose end the host reads from
//! [`Neighbours::poll_action`]; the requests to send, the queued NPDUs ready
//! to go and the next deadline come back from [`Neighbours::poll`]
//! ([`Due`]); and the counts are drained with
//! [`Neighbours::take_counters`].
//!
//! Everything here is bounded, so a flood of sends to VMACs nobody answers,
//! which any node on any network a router serves can cause, costs a fixed
//! amount of memory and Address-Resolutions.

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
use core::net::SocketAddrV6;

use bacnet_time::{Duration, Instant, earliest};

use super::Bip6Vmac;
use super::counters::Counters;
use super::table::{Heard, Learn, OnLink, VmacTable};

/// Address-Resolutions sent for one resolution.
pub const RESOLUTION_ATTEMPTS: u32 = 3;
/// Time between two attempts, and from the last attempt to failure.
pub const RESOLUTION_INTERVAL: Duration = Duration::from_secs(1);
/// How long a resolution runs before it fails.
pub const RESOLUTION_TIMEOUT: Duration = RESOLUTION_INTERVAL.saturating_mul(RESOLUTION_ATTEMPTS);
/// Most VMACs resolving at once.
pub const MAX_RESOLVING: usize = 64;
/// Most sends waiting on one VMAC.
pub const MAX_WAITERS_PER_VMAC: usize = 64;
/// Most sends waiting in all.
pub const MAX_WAITERS: usize = 512;
/// Most NPDUs queued for one VMAC.
pub const MAX_QUEUED_PER_VMAC: usize = 8;
/// Most NPDUs queued in all: about 190 KB of the largest NPDUs.
pub const MAX_QUEUED: usize = 128;
/// Most Virtual-Address-Resolutions running at once.
pub const MAX_VIRTUAL: usize = 16;
/// Most contested bindings being checked at once. They have
/// their own bound, apart from [`MAX_RESOLVING`], so forged claims can't use
/// up the room a send's resolution needs.
pub const MAX_CHALLENGES: usize = 16;
/// Most of those checks one claimant's source may have running: an address
/// on the link, or a /64 off it, as the table counts sources. Without it a
/// host that bound VMACs at an address which stays silent could claim them
/// from another, hold every check for its three seconds, and keep a device
/// that really moved from being followed.
pub const MAX_CHALLENGES_PER_CLAIMANT: usize = 2;
const _: () = assert!(
    super::table::CHALLENGE_HOLDOFF.as_nanos() >= RESOLUTION_TIMEOUT.as_nanos(),
    "a binding's next check must wait for the one running to end"
);

/// Why a resolution failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// Nothing answered in time.
    TimedOut,
    /// The configured BBMD refused to pass an Address-Resolution on, or the
    /// peer refused a Virtual-Address-Resolution.
    Refused,
}

/// Names one send or lookup that waits on the table: [`Neighbours::route`]
/// and [`Neighbours::resolve_virtual`] hand one out with each wait, and an
/// [`Action`] names it again when the wait ends. The host keeps what waits
/// under each id (a channel's sender, a task's waker) and the table keeps
/// only the id. An id is never handed out twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ResolutionId(u64);

impl ResolutionId {
    /// The next id after `last`, which it advances.
    fn next(last: &mut u64) -> Self {
        *last += 1;
        Self(*last)
    }
}

/// How a wait ended, for the host to pass on to whatever waits under the
/// id: [`Neighbours::poll_action`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Nothing more to pass on.
    Idle,
    /// A send's wait ([`Route::Wait`]) ended: its VMAC is at `addr`.
    Resolved {
        /// The wait.
        id: ResolutionId,
        /// Where to send.
        addr: SocketAddrV6,
    },
    /// A lookup's wait ([`VirtualRoute::Wait`]) ended: its peer's VMAC is
    /// `vmac`.
    VirtualResolved {
        /// The wait.
        id: ResolutionId,
        /// The peer's VMAC.
        vmac: Bip6Vmac,
    },
    /// A wait of either kind failed.
    Failed {
        /// The wait.
        id: ResolutionId,
        /// Why.
        reason: Failure,
    },
}

/// What a send of an NPDU to a VMAC the table has no address for does while
/// the VMAC resolves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    /// The send waits: [`Route::Wait`].
    Wait,
    /// The table copies the NPDU and hands it back once the VMAC resolves
    /// ([`Due::flush`]), or drops and counts it: [`Route::Queued`].
    Queue,
}

/// Which bound a refused send hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    /// [`MAX_RESOLVING`] or [`MAX_VIRTUAL`].
    Resolving,
    /// [`MAX_WAITERS_PER_VMAC`] or [`MAX_QUEUED_PER_VMAC`].
    PerVmac,
    /// [`MAX_WAITERS`] or [`MAX_QUEUED`].
    Total,
}

/// What a send to a VMAC does now.
#[derive(Debug)]
pub enum Route {
    /// Send to this address. `wake` asks the driver to send the first
    /// query of a check that the peer is still there.
    Send {
        /// Where the peer is.
        addr: SocketAddrV6,
        /// Whether a check of the peer starts.
        wake: bool,
    },
    /// The VMAC failed to resolve a moment ago.
    Unreachable,
    /// Refused: a bound is reached.
    Full(Limit),
    /// Wait for the resolution. `wake` when it is a new one.
    Wait {
        /// The wait, which an [`Action::Resolved`] or [`Action::Failed`]
        /// ends.
        id: ResolutionId,
        /// Whether the resolution is a new one.
        wake: bool,
    },
    /// The NPDU is queued until the resolution ends.
    Queued {
        /// Whether the resolution is a new one.
        wake: bool,
    },
    /// The host isn't running: nothing is sent or waited for.
    Closed(Closed),
}

/// Why the table takes no send or lookup (#2617).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closed {
    /// The host hasn't started.
    NotStarted,
    /// The host has stopped.
    Stopped,
}

/// What a Virtual-Address-Resolution call does now.
#[derive(Debug)]
pub enum VirtualRoute {
    /// The host isn't running.
    Closed(Closed),
    /// The table already maps the address to one VMAC.
    Known(Bip6Vmac),
    /// Refused: a bound is reached.
    Full(Limit),
    /// Wait for the answer. `wake` when it is a new lookup.
    Wait {
        /// The wait, which an [`Action::VirtualResolved`] or
        /// [`Action::Failed`] ends.
        id: ResolutionId,
        /// Whether the lookup is a new one.
        wake: bool,
    },
}

/// One VMAC being resolved, or a quiet peer being checked.
#[derive(Debug)]
struct Pending {
    started: Instant,
    /// Queries sent so far.
    sent: u32,
    /// Whether the configured BBMD refused an Address-Resolution.
    refused: bool,
    /// For a check on a known peer that has been quiet: the address on
    /// file, which each query goes to as a Virtual-Address-Resolution.
    revalidating: Option<SocketAddrV6>,
    /// Whether a send waits on it or queued an NPDU for it, which makes it
    /// a resolution, counted as one, whose queries are Address-Resolutions.
    /// A send joins a check this way only when the peer's entry has gone
    /// meanwhile.
    resolving: bool,
    waiters: Vec<ResolutionId>,
    queued: VecDeque<Box<[u8]>>,
}

/// The check of one contested binding (#2837): a datagram sent to this node
/// claimed a VMAC from `claimant`, and the table has it at `on_file`, which
/// spoke for it at some time, however long ago. The address on file is asked, with a
/// Virtual-Address-Resolution each [`RESOLUTION_INTERVAL`],
/// [`RESOLUTION_ATTEMPTS`] times in all. Anything heard from it ends the
/// check and the binding stays; silence until [`RESOLUTION_TIMEOUT`] moves
/// the binding to the claimant. Sends go to the address on file all the
/// while.
///
/// The query is a unicast to the address on file, never an
/// Address-Resolution to the group, which the claimant could answer.
#[derive(Clone, Copy, Debug)]
struct Challenge {
    on_file: SocketAddrV6,
    claimant: SocketAddrV6,
    started: Instant,
    /// Queries sent so far.
    sent: u32,
}

/// What became of a claim that asked for a [`Challenge`].
enum Check {
    /// The check started.
    Started,
    /// None started: [`MAX_CHALLENGES`] are running, or the binding's
    /// hold-off has not run out.
    Limited,
    /// None started: the claimant's source has
    /// [`MAX_CHALLENGES_PER_CLAIMANT`] running.
    ClaimantLimited,
}

/// One address being asked for its VMAC.
#[derive(Debug)]
struct Virtual {
    peer: SocketAddrV6,
    started: Instant,
    sent: u32,
    waiters: Vec<ResolutionId>,
}

/// Whether a lookup that started at `started` and sent `sent` attempts is
/// due another, has failed, or is waiting until the instant returned.
fn schedule(started: Instant, sent: u32, now: Instant) -> Step {
    if now >= started + RESOLUTION_TIMEOUT {
        Step::Failed
    } else if sent < RESOLUTION_ATTEMPTS
        && now >= started + RESOLUTION_INTERVAL.saturating_mul(sent)
    {
        Step::Send
    } else if sent < RESOLUTION_ATTEMPTS {
        Step::Until(started + RESOLUTION_INTERVAL.saturating_mul(sent))
    } else {
        Step::Until(started + RESOLUTION_TIMEOUT)
    }
}

enum Step {
    Send,
    Failed,
    Until(Instant),
}

/// What [`Neighbours::learn`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Learned {
    /// What the table did with the address.
    pub outcome: Learn,
    /// Whether the driver has work: queued NPDUs to send, or a check to
    /// start.
    pub wake: bool,
}

/// What the driver has to do after [`Neighbours::poll`].
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct Due {
    /// VMACs to send an Address-Resolution for.
    pub resolutions: Vec<Bip6Vmac>,
    /// Addresses to send a Virtual-Address-Resolution to.
    pub virtual_resolutions: Vec<SocketAddrV6>,
    /// Quiet peers' addresses on file, each to be checked with a
    /// Virtual-Address-Resolution.
    pub revalidations: Vec<SocketAddrV6>,
    /// Contested bindings' addresses on file, each to be asked with a
    /// Virtual-Address-Resolution.
    pub challenges: Vec<SocketAddrV6>,
    /// Queued NPDUs whose VMAC resolved: the address, the VMAC, the NPDU.
    pub flush: Vec<(SocketAddrV6, Bip6Vmac, Box<[u8]>)>,
    /// When to poll again, unless woken first.
    pub next: Option<Instant>,
}

/// The neighbour table and the resolutions in flight.
///
/// Every call that takes `now` takes a `now` earlier than the latest it has
/// seen as that latest one: time never runs backwards here.
#[derive(Debug, Default)]
pub struct Neighbours {
    pub(crate) table: VmacTable,
    pending: BTreeMap<Bip6Vmac, Pending>,
    /// The contested bindings being checked, at most [`MAX_CHALLENGES`] and
    /// one per VMAC.
    challenges: BTreeMap<Bip6Vmac, Challenge>,
    virtual_pending: Vec<Virtual>,
    /// Waiters across `pending`, those nothing waits under any more
    /// included until pruned.
    waiters: usize,
    /// NPDUs queued across `pending` and `flush`.
    queued: usize,
    /// Queued NPDUs whose VMAC resolved, for the driver to send.
    flush: Vec<(SocketAddrV6, Bip6Vmac, Box<[u8]>)>,
    /// Set while the host isn't running, by [`Self::clear`] at a stop: a
    /// send or lookup then registers nothing that no driver would end
    /// (#2617). Open by default, as a table on its own is.
    pub(crate) closed: Option<Closed>,
    /// The last [`ResolutionId`] handed out.
    last_id: u64,
    /// The waits that ended, until [`Self::poll_action`] hands them over.
    settled: VecDeque<Action>,
    /// The counts since [`Self::take_counters`].
    counters: Counters,
    /// The latest `now` seen.
    latest: Option<Instant>,
}

impl Neighbours {
    /// The state of a node that has heard nobody, open to sends and
    /// lookups.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `now`, or the latest instant seen when that is later.
    fn clock(&mut self, now: Instant) -> Instant {
        let now = self.latest.map_or(now, |latest| latest.max(now));
        self.latest = Some(now);
        now
    }

    /// Set this node's own VMAC, which the table then refuses to learn.
    pub fn set_own(&mut self, own: Option<Bip6Vmac>) {
        self.table.set_own(own);
    }

    /// Set the prefixes on this node's link, as a start does: they decide
    /// whose share of the table a peer's address counts against. The table
    /// forgets its peers, whose shares were counted by the old prefixes.
    pub fn set_on_link(&mut self, on_link: OnLink) {
        self.table.set_on_link(on_link);
    }

    /// Take sends and lookups: the host started.
    pub fn open(&mut self) {
        self.closed = None;
    }

    /// Take no send or lookup until [`Self::open`], and answer each with
    /// `why`.
    pub fn close(&mut self, why: Closed) {
        self.closed = Some(why);
    }

    /// Where `vmac` is, if the table knows.
    #[must_use]
    pub fn lookup(&self, vmac: Bip6Vmac) -> Option<SocketAddrV6> {
        self.table.lookup(vmac)
    }

    /// How many peers the table maps.
    #[must_use]
    pub fn peers(&self) -> usize {
        self.table.len()
    }

    /// How one wait ended, or [`Action::Idle`] when none is left to pass
    /// on. The host calls it until it is idle after [`Self::learn`],
    /// [`Self::virtual_answered`], [`Self::virtual_refused`] and
    /// [`Self::poll`], the calls that end waits.
    pub fn poll_action(&mut self) -> Action {
        self.settled.pop_front().unwrap_or(Action::Idle)
    }

    /// The counts since the last take, which start again from zero.
    pub fn take_counters(&mut self) -> Counters {
        core::mem::take(&mut self.counters)
    }

    /// The counts since the last take.
    #[must_use]
    pub fn counters(&self) -> Counters {
        self.counters
    }

    /// Add the peers the table dropped to make room to the counts.
    fn count_evictions(&mut self) {
        let evictions = core::mem::take(&mut self.table.evictions);
        self.counters.evicted(evictions);
    }

    /// Decide what a send of `npdu` to `vmac` at `now` does, holding it as
    /// `hold` says when the VMAC needs resolving.
    ///
    /// `waiting` says whether anything still waits under an id handed out
    /// earlier: a send that gave up (its future dropped, say) frees its
    /// place only here, when the next send to the same VMAC asks. The host
    /// forgets each id it answers `false` for; no [`Action`] names it
    /// again.
    ///
    /// Allocates when it starts a resolution, adds a wait or queues the
    /// NPDU, which it copies; a send to a known peer does not.
    pub fn route(
        &mut self,
        vmac: Bip6Vmac,
        npdu: &[u8],
        hold: Hold,
        now: Instant,
        mut waiting: impl FnMut(ResolutionId) -> bool,
    ) -> Route {
        if let Some(closed) = self.closed {
            return Route::Closed(closed);
        }
        let now = self.clock(now);
        if let Some(addr) = self.table.lookup(vmac) {
            // A check the bound leaves no room for isn't recorded, so the
            // next send tries again.
            let wake = !self.pending.contains_key(&vmac)
                && self.pending.len() < MAX_RESOLVING
                && self.table.revalidation_due(vmac, now);
            if wake {
                self.pending.insert(vmac, Pending::new(now, Some(addr)));
            }
            return Route::Send { addr, wake };
        }
        if self.table.is_unreachable(vmac, now) {
            self.counters.unreachable();
            return Route::Unreachable;
        }
        let new = !self.pending.contains_key(&vmac);
        // A check on a peer whose entry has gone becomes this send's
        // resolution.
        let joins_check = self
            .pending
            .get(&vmac)
            .is_some_and(|pending| !pending.resolving);
        if new && self.pending.len() >= MAX_RESOLVING {
            self.counters.over_limit();
            return Route::Full(Limit::Resolving);
        }
        let held = self.pending.get_mut(&vmac).map_or(0, |pending| {
            let before = pending.waiters.len();
            pending.waiters.retain(|id| waiting(*id));
            self.waiters -= before - pending.waiters.len();
            match hold {
                Hold::Wait => pending.waiters.len(),
                Hold::Queue => pending.queued.len(),
            }
        });
        let limit = match hold {
            Hold::Wait if held >= MAX_WAITERS_PER_VMAC => Some(Limit::PerVmac),
            Hold::Wait if self.waiters >= MAX_WAITERS => Some(Limit::Total),
            Hold::Queue if held >= MAX_QUEUED_PER_VMAC => Some(Limit::PerVmac),
            Hold::Queue if self.queued >= MAX_QUEUED => Some(Limit::Total),
            _ => None,
        };
        if let Some(limit) = limit {
            self.counters.over_limit();
            return Route::Full(limit);
        }
        if new || joins_check {
            self.counters.started();
        }
        let pending = self
            .pending
            .entry(vmac)
            .or_insert_with(|| Pending::new(now, None));
        pending.resolving = true;
        match hold {
            Hold::Wait => {
                let id = ResolutionId::next(&mut self.last_id);
                pending.waiters.push(id);
                self.waiters += 1;
                Route::Wait { id, wake: new }
            }
            Hold::Queue => {
                pending.queued.push_back(Box::from(npdu));
                self.queued += 1;
                Route::Queued { wake: new }
            }
        }
    }

    /// Learn that `vmac` is at `addr`, heard at `now`, and say what the
    /// table did, by [the binding rules](super#bindings), and whether the
    /// driver has work.
    /// Binding the VMAC completes any resolution of it and ends a check of
    /// its address. A claim the table refuses is counted, and one sent to
    /// this node by unicast starts a check of the address on file
    /// when the bounds allow: [`MAX_CHALLENGES`],
    /// [`MAX_CHALLENGES_PER_CLAIMANT`], one per VMAC, and the table's
    /// hold-off between two checks of one binding. A claim that starts none
    /// changes nothing but a count. A new peer there is no room for is
    /// counted too, by which bound refused it; heard from its own address
    /// it still completes a resolution of it, which this node asked for.
    pub fn learn(
        &mut self,
        vmac: Bip6Vmac,
        addr: SocketAddrV6,
        heard: Heard,
        now: Instant,
    ) -> Learned {
        let now = self.clock(now);
        let outcome = self.table.learn(vmac, addr, heard, now);
        self.count_evictions();
        let mut wake = false;
        match outcome {
            Learn::Bound | Learn::Moved => {
                if outcome == Learn::Moved {
                    self.counters.binding_moved();
                }
                self.challenges.remove(&vmac);
                wake = self.complete(vmac, addr);
            }
            Learn::Conflict(on_file) => {
                self.counters.binding_conflict();
                if heard == Heard::Direct {
                    match self.challenge(vmac, on_file, addr, now) {
                        Check::Started => {
                            self.counters.challenge_started();
                            wake = true;
                        }
                        Check::Limited => self.counters.challenge_limited(),
                        Check::ClaimantLimited => self.counters.challenge_limited_per_claimant(),
                    }
                }
            }
            Learn::Taken => self.counters.carried_refused(),
            Learn::Full | Learn::SourceFull => {
                self.counters.peer_refused(outcome);
                // The peer is not learned, but a send waiting on its VMAC
                // has its answer, as from any sender that names the VMAC
                // from its own address: the resolution asked the group.
                if heard != Heard::Carried {
                    wake = self.complete(vmac, addr);
                }
            }
            Learn::Own => {}
        }
        Learned { outcome, wake }
    }

    /// Start a check of `vmac`'s address `on_file`, which `claimant`
    /// contests, and say whether one started.
    fn challenge(
        &mut self,
        vmac: Bip6Vmac,
        on_file: SocketAddrV6,
        claimant: SocketAddrV6,
        now: Instant,
    ) -> Check {
        // The claimant's share comes first, so that a claimant over it
        // neither takes a place nor uses up the binding's hold-off.
        let source = self.table.source(*claimant.ip());
        let running = self.challenges.values();
        let same = |challenge: &&Challenge| self.table.source(*challenge.claimant.ip()) == source;
        if running.filter(same).count() >= MAX_CHALLENGES_PER_CLAIMANT {
            return Check::ClaimantLimited;
        }
        // One per VMAC needs no test of its own: the table's hold-off
        // outlasts a check (asserted beside `MAX_CHALLENGES`).
        if self.closed.is_some()
            || self.challenges.len() >= MAX_CHALLENGES
            || !self.table.challenge_due(vmac, now)
        {
            return Check::Limited;
        }
        let challenge = Challenge {
            on_file,
            claimant,
            started: now,
            sent: 0,
        };
        self.challenges.insert(vmac, challenge);
        Check::Started
    }

    /// End the resolution of `vmac`, now known to be at `addr`. Returns
    /// whether queued NPDUs are now ready for the driver.
    fn complete(&mut self, vmac: Bip6Vmac, addr: SocketAddrV6) -> bool {
        let Some(pending) = self.pending.remove(&vmac) else {
            return false;
        };
        if pending.resolving {
            self.counters.resolved();
        }
        self.waiters -= pending.waiters.len();
        let resolved = |id| Action::Resolved { id, addr };
        self.settled
            .extend(pending.waiters.into_iter().map(resolved));
        // The NPDUs stay counted in `queued` until the driver takes them,
        // so the queue bound holds while they wait to go out.
        let ready = !pending.queued.is_empty();
        self.flush
            .extend(pending.queued.into_iter().map(|npdu| (addr, vmac, npdu)));
        ready
    }

    /// The configured BBMD refused an Address-Resolution: every resolution
    /// now running fails as refused unless it is answered after all.
    pub fn refuse_resolutions(&mut self) {
        for pending in self.pending.values_mut() {
            pending.refused = true;
        }
    }

    /// Decide what a lookup of `peer`'s VMAC at `now` does. `waiting` is
    /// [`Self::route`]'s: a lookup that gave up frees its place when the
    /// next lookup of the same peer asks.
    pub fn resolve_virtual(
        &mut self,
        peer: SocketAddrV6,
        now: Instant,
        mut waiting: impl FnMut(ResolutionId) -> bool,
    ) -> VirtualRoute {
        if let Some(closed) = self.closed {
            return VirtualRoute::Closed(closed);
        }
        let now = self.clock(now);
        if let Some(vmac) = self.table.by_address(peer) {
            return VirtualRoute::Known(vmac);
        }
        if let Some(lookup) = self
            .virtual_pending
            .iter_mut()
            .find(|v| same_peer(v.peer, peer))
        {
            lookup.waiters.retain(|id| waiting(*id));
            if lookup.waiters.len() >= MAX_WAITERS_PER_VMAC {
                return VirtualRoute::Full(Limit::PerVmac);
            }
            let id = ResolutionId::next(&mut self.last_id);
            lookup.waiters.push(id);
            return VirtualRoute::Wait { id, wake: false };
        }
        if self.virtual_pending.len() >= MAX_VIRTUAL {
            return VirtualRoute::Full(Limit::Resolving);
        }
        let id = ResolutionId::next(&mut self.last_id);
        self.virtual_pending.push(Virtual {
            peer,
            started: now,
            sent: 0,
            waiters: alloc::vec![id],
        });
        VirtualRoute::Wait { id, wake: true }
    }

    /// `peer` answered a Virtual-Address-Resolution with `vmac`.
    pub fn virtual_answered(&mut self, peer: SocketAddrV6, vmac: Bip6Vmac) {
        if let Some(lookup) = self.take_virtual(peer) {
            self.counters.virtual_resolved();
            let resolved = |id| Action::VirtualResolved { id, vmac };
            self.settled
                .extend(lookup.waiters.into_iter().map(resolved));
        }
    }

    /// `peer` refused a Virtual-Address-Resolution.
    pub fn virtual_refused(&mut self, peer: SocketAddrV6) {
        if let Some(lookup) = self.take_virtual(peer) {
            self.counters.virtual_refused();
            let refused = failure(Failure::Refused);
            self.settled.extend(lookup.waiters.into_iter().map(refused));
        }
    }

    fn take_virtual(&mut self, peer: SocketAddrV6) -> Option<Virtual> {
        let index = self
            .virtual_pending
            .iter()
            .position(|lookup| same_peer(lookup.peer, peer))?;
        Some(self.virtual_pending.swap_remove(index))
    }

    /// Advance every lookup to `now`: say which requests are due, fail the
    /// lookups whose time is up, and hand over the queued NPDUs ready to go.
    pub fn poll(&mut self, now: Instant) -> Due {
        let now = self.clock(now);
        let mut due = Due::default();
        // First, so that what a moved binding completes is flushed below.
        self.poll_challenges(now, &mut due);
        due.flush = core::mem::take(&mut self.flush);
        self.queued -= due.flush.len();
        let mut failed = Vec::new();
        for (vmac, pending) in &mut self.pending {
            match schedule(pending.started, pending.sent, now) {
                Step::Failed => failed.push(*vmac),
                Step::Send => {
                    pending.sent += 1;
                    match pending.revalidating {
                        Some(addr) if !pending.resolving => due.revalidations.push(addr),
                        _ => due.resolutions.push(*vmac),
                    }
                    due.next = earliest([due.next, schedule_next(pending.started, pending.sent)]);
                }
                Step::Until(at) => due.next = earliest([due.next, Some(at)]),
            }
        }
        for vmac in failed {
            self.fail(vmac, now);
        }
        let mut index = 0;
        while index < self.virtual_pending.len() {
            let lookup = &mut self.virtual_pending[index];
            match schedule(lookup.started, lookup.sent, now) {
                Step::Failed => {
                    self.counters.virtual_timed_out();
                    let waiters = self.virtual_pending.swap_remove(index).waiters;
                    let timed_out = failure(Failure::TimedOut);
                    self.settled.extend(waiters.into_iter().map(timed_out));
                    continue;
                }
                Step::Send => {
                    lookup.sent += 1;
                    due.virtual_resolutions.push(lookup.peer);
                    due.next = earliest([due.next, schedule_next(lookup.started, lookup.sent)]);
                }
                Step::Until(at) => due.next = earliest([due.next, Some(at)]),
            }
            index += 1;
        }
        due
    }

    /// Advance every check of a contested binding to `now`. One nothing
    /// answered moves the binding to its claimant, which also ends any other
    /// lookup of the VMAC; one whose binding went or moved meanwhile just
    /// ends.
    fn poll_challenges(&mut self, now: Instant, due: &mut Due) {
        let mut unanswered = Vec::new();
        let table = &self.table;
        self.challenges.retain(|vmac, challenge| {
            if table.lookup(*vmac) != Some(challenge.on_file) {
                return false;
            }
            match schedule(challenge.started, challenge.sent, now) {
                Step::Failed => {
                    unanswered.push((*vmac, challenge.claimant));
                    return false;
                }
                Step::Send => {
                    challenge.sent += 1;
                    due.challenges.push(challenge.on_file);
                    let next = schedule_next(challenge.started, challenge.sent);
                    due.next = earliest([due.next, next]);
                }
                Step::Until(at) => due.next = earliest([due.next, Some(at)]),
            }
            true
        });
        for (vmac, claimant) in unanswered {
            match self.table.rebind(vmac, claimant, now) {
                Learn::Bound | Learn::Moved => self.counters.binding_moved(),
                refused => self.counters.peer_refused(refused),
            }
            self.count_evictions();
            self.complete(vmac, claimant);
        }
    }

    /// Fail the resolution of `vmac`: its waiters get the reason, its queue
    /// is dropped, and the VMAC is held unreachable for a while. A check on
    /// a quiet peer that nothing answered removes the peer. A check counts
    /// as a failed revalidation, and a resolution, a check a send joined
    /// included, as timed out or refused.
    fn fail(&mut self, vmac: Bip6Vmac, now: Instant) {
        let Some(pending) = self.pending.remove(&vmac) else {
            return;
        };
        self.waiters -= pending.waiters.len();
        self.queued -= pending.queued.len();
        self.counters.queued_dropped(pending.queued.len());
        let reason = if pending.refused {
            Failure::Refused
        } else {
            Failure::TimedOut
        };
        if pending.revalidating.is_some() {
            self.counters.revalidation_failed();
            self.table.forget(vmac);
        }
        if pending.resolving && reason == Failure::Refused {
            self.counters.refused();
        } else if pending.resolving {
            self.counters.timed_out();
        }
        self.table.mark_unreachable(vmac, now);
        self.settled
            .extend(pending.waiters.into_iter().map(failure(reason)));
    }

    /// Forget everything, as the host stops, and take no send or lookup
    /// until [`Self::open`]. Every wait ends unanswered: no [`Action`] names
    /// its id, not even one that had ended and was not yet passed on, so the
    /// host drops whatever waits under each id it holds. The queued NPDUs,
    /// those waiting for the driver included, are dropped and counted.
    pub fn clear(&mut self) {
        self.closed = Some(Closed::Stopped);
        self.counters.queued_dropped(self.queued);
        self.table.clear();
        self.pending.clear();
        self.challenges.clear();
        self.virtual_pending.clear();
        self.flush.clear();
        // A new deque, so a burst's capacity goes too.
        self.settled = VecDeque::new();
        self.waiters = 0;
        self.queued = 0;
    }

    /// Move every time the table keeps `by` into the past, as if that long
    /// had gone by. The lookups in flight keep their times. For a host's
    /// tests on real sockets, which can't wait five minutes: only with the
    /// `test-support` feature, and not a stable API.
    #[cfg(any(test, feature = "test-support"))]
    #[cfg_attr(docsrs, doc(cfg(feature = "test-support")))]
    pub fn backdate(&mut self, by: Duration) {
        self.table.backdate(by);
    }

    /// How many contested bindings are being checked.
    #[must_use]
    pub fn challenging(&self) -> usize {
        self.challenges.len()
    }

    /// How many VMACs are resolving or being checked after silence.
    #[must_use]
    pub fn resolving(&self) -> usize {
        self.pending.len()
    }
}

/// When a lookup that started at `started` and sent `sent` attempts needs
/// its next poll.
fn schedule_next(started: Instant, sent: u32) -> Option<Instant> {
    Some(if sent < RESOLUTION_ATTEMPTS {
        started + RESOLUTION_INTERVAL.saturating_mul(sent)
    } else {
        started + RESOLUTION_TIMEOUT
    })
}

/// The failure of a wait, for `reason`.
fn failure(reason: Failure) -> impl Fn(ResolutionId) -> Action {
    move |id| Action::Failed { id, reason }
}

/// Whether two addresses name the same peer: the same IP address and port.
/// The scope ID is left out, since the socket gives a link-local peer the
/// link's scope whether or not the caller named it.
fn same_peer(a: SocketAddrV6, b: SocketAddrV6) -> bool {
    a.ip() == b.ip() && a.port() == b.port()
}

impl Pending {
    /// A lookup started at `now`: a check on the quiet peer at
    /// `revalidating`, or, with `None`, a resolution once a send joins it.
    fn new(now: Instant, revalidating: Option<SocketAddrV6>) -> Self {
        Self {
            started: now,
            sent: 0,
            refused: false,
            revalidating,
            resolving: false,
            waiters: Vec::new(),
            queued: VecDeque::new(),
        }
    }
}
