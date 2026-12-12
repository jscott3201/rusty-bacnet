//! The B/IPv6 resolver: `bacnet-bip-core`'s [`Neighbours`] state behind one
//! lock, the task that sends the Address-Resolutions and
//! Virtual-Address-Resolutions it schedules, and the unicast send path that
//! consults it (U.5).
//!
//! The lock is a `std::sync::Mutex` and is never held across an await: each
//! caller takes it, decides, and lets go before any I/O. A send that has to
//! wait parks on a oneshot that a learn or the driver completes.
//!
//! The state is I/O-free, so this module is its host:
//!
//! - **Waits.** The state names each wait by a [`ResolutionId`]. The
//!   oneshot sender that waits under it is kept here, beside the state and
//!   under the same lock ([`State::waiters`]), and each call that can end a
//!   wait passes the state's [`Action`]s on to their senders before the
//!   lock is let go ([`State::settle`]).
//! - **Time.** The state takes `bacnet-time` instants. [`Resolver::clock`]
//!   maps Tokio's clock onto them and a deadline back, exactly both ways,
//!   so paused-time tests drive the state's schedule.
//! - **Counts.** The state's drained counts are added to the transport's
//!   totals in the same pass.

use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::net::SocketAddrV6;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use bacnet_bip_core::bip6::{
    Action, Closed, Due, Failure, Heard, Hold, Learn, Limit, Neighbours, OnLink,
    RESOLUTION_INTERVAL, RESOLUTION_TIMEOUT, ResolutionId, Route, VirtualRoute,
};
use bacnet_time::HostClock;
use bacnet_types::error::{Error, Lifecycle};
use bacnet_types::sync::MutexExt;
use tokio::sync::{Notify, oneshot};
use tracing::debug;

use super::frame::encoded;
use super::resolve_counters::{Bip6ResolutionCounters, ResolutionCounts};
use super::socket::Bip6Socket;
use super::{Bip6Vmac, Bvll6};
use crate::runtime_clock::tokio_clock_centred;

/// How long a wait gives its resolution before it gives up by itself: the
/// state ends it at [`RESOLUTION_TIMEOUT`], and the wait one interval later
/// should the driver be gone.
fn wait_limit() -> Duration {
    Duration::from(RESOLUTION_TIMEOUT) + Duration::from(RESOLUTION_INTERVAL)
}

/// What [`send_unicast`](crate::port::TransportPort::send_unicast) does with
/// an NPDU for a VMAC the transport has no address for yet. Either way the
/// transport starts resolving the VMAC (U.5); the two differ in when the
/// call returns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UnresolvedSend {
    /// Wait for the resolution, then send. The call returns once the NPDU
    /// is sent, or fails after about three seconds with
    /// [`TimedOut`](std::io::ErrorKind::TimedOut). The default, for
    /// applications, which then see a clear error for a peer that isn't
    /// there.
    #[default]
    Wait,
    /// Copy the NPDU and return at once; it goes out when the VMAC
    /// resolves, and is dropped and counted if it doesn't. For a router
    /// port, whose sends must not stall behind one unknown destination:
    /// `BACnetRouter` selects it through
    /// [`prepare_for_routing`](crate::port::TransportPort::prepare_for_routing).
    Queue,
}

/// How the resolver reaches the network; a test captures what it sends.
pub(super) trait DatagramSender: Send + Sync + 'static {
    /// Send `bytes` to `peer`.
    fn send_to(
        &self,
        bytes: &[u8],
        peer: SocketAddrV6,
    ) -> impl Future<Output = io::Result<usize>> + Send;
}

impl DatagramSender for Bip6Socket {
    fn send_to(
        &self,
        bytes: &[u8],
        peer: SocketAddrV6,
    ) -> impl Future<Output = io::Result<usize>> + Send {
        Bip6Socket::send_to(self, bytes, peer)
    }
}

impl From<UnresolvedSend> for Hold {
    fn from(hold: UnresolvedSend) -> Self {
        match hold {
            UnresolvedSend::Wait => Self::Wait,
            UnresolvedSend::Queue => Self::Queue,
        }
    }
}

/// What waits under a [`ResolutionId`]: a send, for its peer's address, or
/// a [`Resolver::resolve_virtual`] call, for its peer's VMAC.
#[derive(Debug)]
enum Waiter {
    Send(oneshot::Sender<Result<SocketAddrV6, Failure>>),
    Lookup(oneshot::Sender<Result<Bip6Vmac, Failure>>),
}

impl Waiter {
    /// Whether the waiting side has gone, as when its future was dropped.
    fn is_closed(&self) -> bool {
        match self {
            Self::Send(tx) => tx.is_closed(),
            Self::Lookup(tx) => tx.is_closed(),
        }
    }

    /// End the wait as failed. A waiting side that has gone is not told.
    fn fail(self, reason: Failure) {
        match self {
            Self::Send(tx) => drop(tx.send(Err(reason))),
            Self::Lookup(tx) => drop(tx.send(Err(reason))),
        }
    }
}

/// The neighbour state and what waits on it, under the resolver's lock.
#[derive(Debug, Default)]
pub(super) struct State {
    neighbours: Neighbours,
    /// The sender of each wait the state holds an id for. A wait leaves
    /// when an [`Action`] names it, when the state asks whether it still
    /// waits and it does not ([`Self::still_waiting`]), and at a stop. The
    /// state bounds its waits, and so this map.
    waiters: HashMap<ResolutionId, Waiter>,
}

impl State {
    /// Whether the wait `id` still has its waiting side, as the state asks
    /// before it counts the wait against a bound. One that has not is
    /// forgotten: the state drops its id on a `false`.
    fn still_waiting(waiters: &mut HashMap<ResolutionId, Waiter>, id: ResolutionId) -> bool {
        match waiters.get(&id) {
            Some(waiter) if !waiter.is_closed() => true,
            Some(_) => {
                waiters.remove(&id);
                false
            }
            None => false,
        }
    }

    /// Pass each wait that ended on to its sender, and add what the state
    /// counted to `counts`. Called under the lock after every call into the
    /// state that can end a wait or count, so a waiter is told before any
    /// later call sees the state.
    fn settle(&mut self, counts: &ResolutionCounts) {
        counts.add(self.neighbours.take_counters());
        loop {
            match self.neighbours.poll_action() {
                Action::Idle => return,
                Action::Resolved { id, addr } => {
                    if let Some(Waiter::Send(tx)) = self.waiters.remove(&id) {
                        let _ = tx.send(Ok(addr));
                    }
                }
                Action::VirtualResolved { id, vmac } => {
                    if let Some(Waiter::Lookup(tx)) = self.waiters.remove(&id) {
                        let _ = tx.send(Ok(vmac));
                    }
                }
                Action::Failed { id, reason } => {
                    if let Some(waiter) = self.waiters.remove(&id) {
                        waiter.fail(reason);
                    }
                }
            }
        }
    }
}

/// The neighbour table shared by the transport, its receive loop and its
/// driver. It lives as long as the transport, so its counts survive a
/// restart; stop clears the rest.
#[derive(Debug)]
pub(super) struct Resolver {
    state: Mutex<State>,
    /// Wakes the driver for a new lookup or for queued NPDUs to send.
    wake: Notify,
    counts: ResolutionCounts,
    /// Tokio's clock on the state's timeline: every `now` the state is
    /// given, and the driver's wake-up at the state's next deadline, go
    /// through it.
    clock: HostClock,
}

impl Default for Resolver {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            wake: Notify::default(),
            counts: ResolutionCounts::default(),
            clock: tokio_clock_centred(),
        }
    }
}

fn failed(kind: io::ErrorKind, message: String) -> Error {
    Error::Transport(io::Error::new(kind, message))
}

/// A VMAC as six hex digits, as in `0x0004D2`.
pub(super) fn vmac_text(vmac: Bip6Vmac) -> String {
    format!("0x{}", bacnet_types::hex::Hex::upper(&vmac.octets()))
}

/// The VMAC a network-layer MAC names: exactly three octets (U.1.3).
pub(super) fn vmac_of(mac: &[u8]) -> Result<Bip6Vmac, Error> {
    <[u8; 3]>::try_from(mac).map(Bip6Vmac::new).map_err(|_| {
        failed(
            io::ErrorKind::InvalidInput,
            format!(
                "a B/IPv6 MAC is the peer's 3-octet VMAC, not {} octets",
                mac.len()
            ),
        )
    })
}

/// The Original-Unicast-NPDU that carries `npdu` from `source` to
/// `destination`. Each send awaits the socket itself: one async layer
/// fewer under every request future (the Python crate's deepest one sits
/// at the compiler's default recursion limit).
fn original_unicast(
    source: Bip6Vmac,
    destination: Bip6Vmac,
    npdu: &[u8],
) -> Result<bytes::BytesMut, Error> {
    encoded(&Bvll6::OriginalUnicastNpdu {
        source,
        destination,
        npdu,
    })
}

impl Resolver {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.locked()
    }

    /// Set this node's own VMAC, which the table never learns.
    pub(super) fn set_own(&self, own: Option<Bip6Vmac>) {
        self.lock().neighbours.set_own(own);
    }

    /// Set the prefixes on this node's link, which decide how the table
    /// counts a peer's address.
    pub(super) fn set_on_link(&self, on_link: OnLink) {
        self.lock().neighbours.set_on_link(on_link);
    }

    /// Forget every peer and fail every waiting send and lookup, counting
    /// the queued NPDUs dropped, and take no send or lookup until
    /// [`Self::open`] (#2617). Dropping a waiter's sender is how it learns.
    pub(super) fn clear(&self) {
        let mut state = self.lock();
        state.neighbours.clear();
        state.settle(&self.counts);
        state.waiters.clear();
    }

    /// Take sends and lookups: the transport started.
    pub(super) fn open(&self) {
        self.lock().neighbours.open();
    }

    /// Take no send or lookup until [`Self::open`]: a transport not
    /// started yet.
    pub(super) fn close_until_started(&self) {
        self.lock().neighbours.close(Closed::NotStarted);
    }

    /// Learn that `vmac` is at `addr`, completing any resolution of it, and
    /// say what the table did ([`Neighbours::learn`]).
    pub(super) fn learn(&self, vmac: Bip6Vmac, addr: SocketAddrV6, heard: Heard) -> Learn {
        let learned = {
            let mut state = self.lock();
            let learned = state.neighbours.learn(vmac, addr, heard, self.clock.now());
            state.settle(&self.counts);
            learned
        };
        if learned.wake {
            self.wake.notify_one();
        }
        learned.outcome
    }

    /// The Tokio instant of the state's deadline `at`, for the driver's
    /// timer. A deadline past the host clock's range never comes.
    pub(super) fn deadline(
        &self,
        at: Option<bacnet_time::Instant>,
    ) -> Option<tokio::time::Instant> {
        let at = self.clock.to_std(at?)?;
        Some(tokio::time::Instant::from_std(at))
    }

    /// Advance the state to now and say what the driver has to send, with
    /// every wait whose time ran out told so.
    pub(super) fn poll(&self) -> Due {
        let mut state = self.lock();
        let due = state.neighbours.poll(self.clock.now());
        state.settle(&self.counts);
        due
    }

    /// Decide what a lookup of `peer`'s VMAC does, with a receiver for its
    /// wait when it has to wait.
    pub(super) fn look_up(&self, peer: SocketAddrV6) -> Looked {
        let mut state = self.lock();
        let State {
            neighbours,
            waiters,
        } = &mut *state;
        let waiting = |id| State::still_waiting(waiters, id);
        match neighbours.resolve_virtual(peer, self.clock.now(), waiting) {
            VirtualRoute::Wait { id, wake } => {
                let (tx, rx) = oneshot::channel();
                waiters.insert(id, Waiter::Lookup(tx));
                Looked::Wait { rx, wake }
            }
            VirtualRoute::Closed(closed) => Looked::Closed(closed),
            VirtualRoute::Known(vmac) => Looked::Known(vmac),
            VirtualRoute::Full(limit) => Looked::Full(limit),
        }
    }

    /// Decide what a send of `npdu` to `vmac` does, with a receiver for its
    /// wait when it has to wait.
    pub(super) fn route(&self, vmac: Bip6Vmac, npdu: &[u8], hold: UnresolvedSend) -> Routed {
        let mut state = self.lock();
        let State {
            neighbours,
            waiters,
        } = &mut *state;
        let waiting = |id| State::still_waiting(waiters, id);
        let route = neighbours.route(vmac, npdu, hold.into(), self.clock.now(), waiting);
        let routed = match route {
            Route::Wait { id, wake } => {
                let (tx, rx) = oneshot::channel();
                waiters.insert(id, Waiter::Send(tx));
                Routed::Wait { rx, wake }
            }
            Route::Send { addr, wake } => Routed::Send { addr, wake },
            Route::Queued { wake } => Routed::Queued { wake },
            Route::Unreachable => Routed::Unreachable,
            Route::Full(limit) => Routed::Full(limit),
            Route::Closed(closed) => Routed::Closed(closed),
        };
        state.settle(&self.counts);
        routed
    }

    /// The counts, for the start-up probe to add to.
    pub(super) fn counts(&self) -> &ResolutionCounts {
        &self.counts
    }

    /// Where `vmac` is, if the table knows.
    pub(super) fn lookup(&self, vmac: Bip6Vmac) -> Option<SocketAddrV6> {
        self.lock().neighbours.lookup(vmac)
    }

    /// The configured BBMD sent an Address-Resolution NAK.
    pub(super) fn refuse_resolutions(&self) {
        self.lock().neighbours.refuse_resolutions();
    }

    /// `peer` answered a Virtual-Address-Resolution with `vmac`.
    pub(super) fn virtual_answered(&self, peer: SocketAddrV6, vmac: Bip6Vmac) {
        let mut state = self.lock();
        state.neighbours.virtual_answered(peer, vmac);
        state.settle(&self.counts);
    }

    /// `peer` sent a Virtual-Address-Resolution NAK.
    pub(super) fn virtual_refused(&self, peer: SocketAddrV6) {
        let mut state = self.lock();
        state.neighbours.virtual_refused(peer);
        state.settle(&self.counts);
    }

    /// The counts so far.
    pub(super) fn counters(&self) -> Bip6ResolutionCounters {
        self.counts.snapshot()
    }

    /// Send `npdu` from `source` to the node whose VMAC `mac` holds,
    /// resolving it first as `hold` says when the table lacks it.
    pub(super) async fn send_unicast(
        &self,
        socket: &impl DatagramSender,
        source: Bip6Vmac,
        hold: super::UnresolvedSend,
        npdu: &[u8],
        mac: &[u8],
    ) -> Result<(), Error> {
        let destination = vmac_of(mac)?;
        if destination == source {
            return Err(failed(
                io::ErrorKind::InvalidInput,
                format!("{} is this node's own VMAC", vmac_text(destination)),
            ));
        }
        let addr = match self.route(destination, npdu, hold) {
            Routed::Send { addr, wake } => {
                if wake {
                    self.wake.notify_one();
                }
                addr
            }
            Routed::Queued { wake } => {
                if wake {
                    self.wake.notify_one();
                }
                return Ok(());
            }
            Routed::Wait { rx, wake } => {
                if wake {
                    self.wake.notify_one();
                }
                wait(rx, destination).await?
            }
            Routed::Unreachable => {
                return Err(failed(
                    io::ErrorKind::HostUnreachable,
                    format!(
                        "B/IPv6 VMAC {} did not resolve a moment ago",
                        vmac_text(destination)
                    ),
                ));
            }
            Routed::Full(limit) => {
                return Err(failed(
                    io::ErrorKind::QuotaExceeded,
                    format!(
                        "too many B/IPv6 sends waiting on resolution ({limit:?} bound), refusing one to VMAC {}",
                        vmac_text(destination)
                    ),
                ));
            }
            Routed::Closed(closed) => return Err(not_running(closed)),
        };
        let frame = original_unicast(source, destination, npdu)?;
        socket
            .send_to(&frame, addr)
            .await
            .map(drop)
            .map_err(Error::Transport)
    }

    /// Find the VMAC of the node at `peer` with a Virtual-Address-Resolution,
    /// unless the table already maps that address to one.
    pub(super) async fn resolve_virtual(&self, peer: SocketAddrV6) -> Result<Bip6Vmac, Error> {
        let ip = peer.ip();
        if peer.port() == 0 || ip.is_unspecified() || ip.is_multicast() {
            return Err(failed(
                io::ErrorKind::InvalidInput,
                format!("{peer} is not one B/IPv6 node's address"),
            ));
        }
        let rx = match self.look_up(peer) {
            Looked::Closed(closed) => return Err(not_running(closed)),
            Looked::Known(vmac) => return Ok(vmac),
            Looked::Full(limit) => {
                return Err(failed(
                    io::ErrorKind::QuotaExceeded,
                    format!("too many Virtual-Address-Resolutions running ({limit:?} bound)"),
                ));
            }
            Looked::Wait { rx, wake } => {
                if wake {
                    self.wake.notify_one();
                }
                rx
            }
        };
        match tokio::time::timeout(wait_limit(), rx).await {
            Ok(Ok(Ok(vmac))) => Ok(vmac),
            Ok(Ok(Err(Failure::Refused))) => Err(failed(
                io::ErrorKind::ConnectionRefused,
                format!("{peer} refused Virtual-Address-Resolution"),
            )),
            Ok(Ok(Err(Failure::TimedOut))) | Err(_) => Err(failed(
                io::ErrorKind::TimedOut,
                format!(
                    "no Virtual-Address-Resolution-ACK from {peer} within {} s",
                    RESOLUTION_TIMEOUT.as_secs()
                ),
            )),
            Ok(Err(_)) => Err(stopped()),
        }
    }
}

/// What a send does now: [`Route`], with the receiver of its wait.
pub(super) enum Routed {
    /// Send to this address; `wake` the driver for a check of the peer.
    Send { addr: SocketAddrV6, wake: bool },
    /// The NPDU is queued; `wake` the driver for a new resolution.
    Queued { wake: bool },
    /// Wait on `rx`; `wake` the driver for a new resolution.
    Wait {
        rx: oneshot::Receiver<Result<SocketAddrV6, Failure>>,
        wake: bool,
    },
    /// The VMAC failed to resolve a moment ago.
    Unreachable,
    /// Refused: a bound is reached.
    Full(Limit),
    /// The transport isn't running.
    Closed(Closed),
}

/// What a lookup does now: [`VirtualRoute`], with the receiver of its wait.
pub(super) enum Looked {
    /// The transport isn't running.
    Closed(Closed),
    /// The table already maps the address to one VMAC.
    Known(Bip6Vmac),
    /// Refused: a bound is reached.
    Full(Limit),
    /// Wait on `rx`; `wake` the driver for a new lookup.
    Wait {
        rx: oneshot::Receiver<Result<Bip6Vmac, Failure>>,
        wake: bool,
    },
}

/// A send or lookup a stop ended while it waited for a resolution: the
/// NPDU was not sent. The transport starts again, so
/// [`Lifecycle::NotRunning`] (#1833).
#[cold]
#[inline(never)]
fn stopped() -> Error {
    Error::state(
        Lifecycle::NotRunning,
        "the B/IPv6 transport stopped while resolving",
    )
}

/// The error for a send before start (#1833): it can start, so
/// [`Lifecycle::NotRunning`].
#[cold]
#[inline(never)]
pub(super) fn not_started() -> Error {
    Error::state(Lifecycle::NotRunning, "Transport not started")
}

/// The error for a send or lookup while the transport isn't running.
fn not_running(closed: Closed) -> Error {
    match closed {
        Closed::NotStarted => not_started(),
        Closed::Stopped => crate::port::stopped(),
    }
}

/// Wait for the resolution of `vmac` that `rx` follows. The driver ends it
/// at [`RESOLUTION_TIMEOUT`]; the wait gives up one interval later should
/// the driver be gone.
async fn wait(
    rx: oneshot::Receiver<Result<SocketAddrV6, Failure>>,
    vmac: Bip6Vmac,
) -> Result<SocketAddrV6, Error> {
    let secs = RESOLUTION_TIMEOUT.as_secs();
    match tokio::time::timeout(wait_limit(), rx).await {
        Ok(Ok(Ok(addr))) => Ok(addr),
        Ok(Ok(Err(Failure::Refused))) => Err(failed(
            io::ErrorKind::ConnectionRefused,
            format!(
                "the BBMD refused to pass on Address-Resolution for B/IPv6 VMAC {}, and nothing answered within {secs} s",
                vmac_text(vmac)
            ),
        )),
        Ok(Ok(Err(Failure::TimedOut))) | Err(_) => Err(failed(
            io::ErrorKind::TimedOut,
            format!(
                "no Address-Resolution-ACK for B/IPv6 VMAC {} within {secs} s",
                vmac_text(vmac)
            ),
        )),
        Ok(Err(_)) => Err(stopped()),
    }
}

/// The task that sends what the resolver schedules: Address-Resolutions to
/// `resolution_to`, Virtual-Address-Resolutions to their peers and to quiet
/// peers being checked, and the queued NPDUs whose VMAC resolved. It sleeps until the next deadline or
/// until woken, and the transport aborts it on stop and on drop.
pub(super) struct Driver<S> {
    pub(super) socket: Arc<S>,
    pub(super) resolver: Arc<Resolver>,
    /// This node's VMAC.
    pub(super) source: Bip6Vmac,
    /// Where Address-Resolutions go for a node that isn't a foreign
    /// device: the scope's BACnet group at this node's port.
    pub(super) resolution_to: SocketAddrV6,
    /// A foreign device's registration: its Address-Resolutions go to the
    /// BBMD it names at the time (U.4.4).
    pub(super) foreign: Option<Arc<super::foreign_target::ForeignTarget>>,
}

impl<S: DatagramSender> Driver<S> {
    /// Run until aborted.
    pub(super) async fn run(self) {
        loop {
            let due = self.resolver.poll();
            for target in due.resolutions {
                let request = Bvll6::AddressResolution {
                    source: self.source,
                    target,
                };
                // A foreign device waiting for its BBMD's name has nowhere
                // to send it; the resolution times out (#2365).
                let to = match &self.foreign {
                    Some(target) => target.bbmd_addr(),
                    None => Some(self.resolution_to),
                };
                let Some(to) = to else { continue };
                self.send(&request, to).await;
                self.resolver.counts.address_resolution_sent();
            }
            let request = Bvll6::VirtualAddressResolution {
                source: self.source,
            };
            for peer in due.virtual_resolutions {
                self.send(&request, peer).await;
                self.resolver.counts.virtual_sent();
            }
            // A quiet peer is asked at the address on file, by unicast, so
            // the check reaches it however it was learned.
            for peer in due.revalidations {
                self.send(&request, peer).await;
                self.resolver.counts.revalidation_sent();
            }
            // A contested binding's address on file is asked the same way:
            // only the node there can answer a unicast to it (#2837).
            for peer in due.challenges {
                self.send(&request, peer).await;
                self.resolver.counts.challenge_query_sent();
            }
            for (addr, destination, npdu) in due.flush {
                let sent = match original_unicast(self.source, destination, &npdu) {
                    Ok(frame) => self
                        .socket
                        .send_to(&frame, addr)
                        .await
                        .map(drop)
                        .map_err(Error::Transport),
                    Err(error) => Err(error),
                };
                if let Err(error) = sent {
                    debug!(%error, to = %addr, "BIP6: failed to send a queued NPDU");
                }
            }
            match self.resolver.deadline(due.next) {
                Some(at) => {
                    let _ = tokio::time::timeout_at(at, self.resolver.wake.notified()).await;
                }
                None => self.resolver.wake.notified().await,
            }
        }
    }

    async fn send(&self, message: &Bvll6<'_>, to: SocketAddrV6) {
        match encoded(message) {
            Ok(frame) => {
                if let Err(error) = self.socket.send_to(&frame, to).await {
                    debug!(%error, %to, "BIP6: failed to send a resolution request");
                }
            }
            Err(error) => debug!(%error, "BIP6: failed to encode a resolution request"),
        }
    }
}

#[cfg(test)]
impl Resolver {
    /// A resolver for a node whose VMAC is `own`, as a running transport's.
    pub(super) fn with_own(own: Bip6Vmac) -> Arc<Self> {
        let resolver = Arc::new(Self::default());
        resolver.set_own(Some(own));
        resolver
    }

    /// How many waits have a sender here.
    pub(super) fn waiting(&self) -> usize {
        self.lock().waiters.len()
    }

    /// Run `f` on the state at the resolver's time now, under the lock,
    /// then pass on what it ended and counted.
    pub(super) fn with_state<R>(
        &self,
        f: impl FnOnce(&mut Neighbours, bacnet_time::Instant) -> R,
    ) -> R {
        let mut state = self.lock();
        let result = f(&mut state.neighbours, self.clock.now());
        state.settle(&self.counts);
        result
    }
}
