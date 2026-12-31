//! The router's own application requests, sent through its engine (#1699).

use std::fmt;
use std::sync::Weak;

use bacnet_npdu::{Address, Npdu};
use bacnet_router_core::router::{OriginateError, Request, SourceSelection};

use super::BACnetRouter;
use super::actions::{Drained, drain};
use super::dispatch::{Outputs, Shared};

/// Why [`BACnetRouter::originate`] failed: it queued nothing, but for a
/// global broadcast's [`QueueFull`](Self::QueueFull),
/// [`PortDown`](Self::PortDown) or [`Stopped`](Self::Stopped).
///
/// When the ports of a global broadcast fail for different reasons, the
/// call says `Stopped` before `PortDown` and `PortDown` before `QueueFull`:
/// a stop makes the rest moot, and a port that is down stays down, while a
/// full queue drains and is counted in any case.
///
/// It is `#[non_exhaustive]`, so a new reason isn't a breaking change: a
/// `match` needs a wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum OriginateFailure {
    /// The engine refused the request, for this reason.
    Refused(OriginateError),
    /// The egress port's queue was full; the refusal is counted in
    /// [`Counters::refused`](super::Counters::refused).
    ///
    /// For a global broadcast, which goes on every port's queue, this
    /// means at least one port refused its copy: the other ports' copies
    /// were queued and are sent. Retrying the whole request sends those
    /// ports a second copy, so don't retry a global broadcast blindly.
    QueueFull,
    /// The egress port on `network` is down for good, while the router and
    /// its other ports still run (#2875): the port's sender ended after a
    /// panic in its send loop (its transport's, say), and its transport was
    /// stopped. Every later send to that port fails this way, so a retry
    /// never helps: only a new router brings the port back. The refusal is
    /// counted in [`Counters::refused`](super::Counters::refused).
    ///
    /// For a global broadcast this means at least one port is down, the
    /// first in port order being named: the copies of the ports whose queues
    /// had room were queued and are sent.
    ///
    /// Once none of the router's ports is left, every send fails as
    /// [`Stopped`](Self::Stopped) instead, though no one stopped it.
    PortDown {
        /// The port's network number.
        network: u16,
    },
    /// The router has stopped, or is stopping: a stop closes every port's
    /// queue before its dispatch ends (#2865). A global broadcast may have
    /// left by the ports whose queues were still open.
    ///
    /// A router with none of its ports left fails every send this way too,
    /// though no one stopped it: it has nothing left to send on.
    Stopped,
}

impl fmt::Display for OriginateFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(error) => error.fmt(f),
            Self::QueueFull => f.write_str("the egress port's queue refused the request"),
            Self::PortDown { network } => write!(
                f,
                "the router's port on network {network} is down: its sender has ended"
            ),
            Self::Stopped => f.write_str("the router has stopped"),
        }
    }
}

impl std::error::Error for OriginateFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Refused(error) => Some(error),
            _ => None,
        }
    }
}

impl From<OriginateError> for OriginateFailure {
    fn from(error: OriginateError) -> Self {
        Self::Refused(error)
    }
}

impl BACnetRouter {
    /// Send a request from the router's own application to another
    /// network, routed by its table like any other traffic (#1699).
    ///
    /// The engine picks the route and writes the NPDU: toward the next
    /// router with the DNET, DADR and a full hop count, or onto a directly
    /// attached network to the DADR, with the source address
    /// [`Request::source`] selects. By default that is the router's
    /// address on the egress port, so a reply comes back to that port and
    /// reaches the router's local APDU receiver as any APDU for the router
    /// does. The NPDU goes on the egress port's queue at the request's
    /// network priority, as any routed send does, with no data attributes.
    /// `Ok` means it was queued, not sent.
    ///
    /// Synchronous: it takes the engine's lock for the call and its drain,
    /// like a port's dispatch of one frame, and never waits. A network the
    /// table lacks is refused with [`OriginateError::NoRoute`], and a
    /// Who-Is-Router for it goes out on every port, once per cooldown;
    /// retry once it is learned. After [`Self::stop`] every call fails with
    /// [`OriginateFailure::Stopped`]. A port whose sender ended while the
    /// router runs fails the sends to it with [`OriginateFailure::PortDown`].
    ///
    /// A global broadcast (DNET 0xFFFF with an empty DADR, such as a
    /// Who-Is for every network; #1809) goes on every port's queue as that
    /// link's broadcast, still global with a full hop count so the routers
    /// there pass it on. With [`SourceSelection::EgressPort`] each copy is
    /// from its own port's address; with [`SourceSelection::Port`] the
    /// other ports' copies name that port's address as SNET and SADR. A
    /// queue that refuses its copy fails the call with
    /// [`OriginateFailure::QueueFull`], but the copies the other ports'
    /// queues took are still sent: the call is not all or nothing, and a
    /// retry repeats the broadcast on those ports.
    ///
    /// [`SourceSelection::EgressPort`]: bacnet_router_core::router::SourceSelection::EgressPort
    /// [`SourceSelection::Port`]: bacnet_router_core::router::SourceSelection::Port
    pub fn originate(&self, request: &Request<'_>) -> Result<(), OriginateFailure> {
        originate(&self.outputs, &self.shared, request)
    }
}

/// [`BACnetRouter::originate`] on the router's queues and engine: the
/// router's own call, and its [application port's](super::RouterApplicationPort),
/// which holds the same two handles.
pub(super) fn originate(
    outputs: &Weak<Outputs>,
    shared: &Shared,
    request: &Request<'_>,
) -> Result<(), OriginateFailure> {
    // Only the dispatch tasks own the queues: once `stop` has ended them,
    // nothing is left to send on.
    let outputs = outputs.upgrade().ok_or(OriginateFailure::Stopped)?;
    let now = shared.engine.now();
    let mut router = shared.engine.lock();
    let result = router.originate(request, now);
    // A search for a missing route is polled too. Only the request's own
    // refusal fails it: a Router-Busy or search refused in the same drain
    // doesn't.
    let drained = drain(&mut router, &[], &outputs.send_txs, now);
    drop(router);
    result?;
    refusal(drained, &outputs, shared).map_or(Ok(()), Err)
}

/// How a drain's refusal of the router's own request fails it. A closed
/// queue says the router is stopping (#2865) or, if it isn't, that the
/// port's own sender has ended (#2875): neither is a full queue to try
/// again.
fn refusal(drained: Drained, outputs: &Outputs, shared: &Shared) -> Option<OriginateFailure> {
    if !drained.originate_refused {
        return None;
    }
    let Some(port) = drained.originate_closed else {
        return Some(OriginateFailure::QueueFull);
    };
    if outputs.stopping() {
        return Some(OriginateFailure::Stopped);
    }
    // Every port has a queue and a network number, by the same index, so
    // the other arm never runs.
    Some(match shared.networks.get(usize::from(port.0)) {
        Some(&network) => OriginateFailure::PortDown { network },
        None => OriginateFailure::Stopped,
    })
}

/// Which of two ports' failures a broadcast to all of them reports, `first`
/// being the earlier port's: see [`OriginateFailure`]. The engine's refusal
/// of one copy ranks with a full queue.
pub(super) fn worse(first: OriginateFailure, later: OriginateFailure) -> OriginateFailure {
    let rank = |failure: &OriginateFailure| match failure {
        OriginateFailure::Stopped => 2,
        OriginateFailure::PortDown { .. } => 1,
        OriginateFailure::Refused(_) | OriginateFailure::QueueFull => 0,
    };
    if rank(&later) > rank(&first) {
        later
    } else {
        first
    }
}

/// `npdu`, a local broadcast with no DNET, from `source`, once to each of
/// the router's directly attached networks (#2601): the local broadcast of
/// the router's [application port](super::RouterApplicationPort), which is
/// on all of them. Each copy is a broadcast to that port's network, so the
/// engine's direct route sends it as the port's link broadcast, with no
/// DNET left for another router to act on (Clause 6.5.4). Isolated ports
/// are included: isolation keeps traffic from passing between them, and
/// the router's own sends pass between nothing.
///
/// The networks are the router's own list, read here, at the send. Like a
/// global broadcast, it is not all or nothing: a port that refuses its copy
/// fails the call, with the first of the worst refusals ([`worse`]), and the
/// other ports' copies still go out.
pub(super) fn originate_attached(
    outputs: &Weak<Outputs>,
    shared: &Shared,
    npdu: &Npdu<'_>,
    source: SourceSelection,
) -> Result<(), OriginateFailure> {
    let outputs = outputs.upgrade().ok_or(OriginateFailure::Stopped)?;
    let now = shared.engine.now();
    let mut router = shared.engine.lock();
    let mut failure = None;
    for &network in &shared.networks {
        let mut request = Request::new(Address { network, mac: &[] }, npdu.payload);
        request.expecting_reply = npdu.expecting_reply;
        request.priority = npdu.priority;
        request.source = source;
        let result = router.originate(&request, now);
        let drained = drain(&mut router, &[], &outputs.send_txs, now);
        let refused = match result {
            Err(error) => Some(OriginateFailure::Refused(error)),
            Ok(()) => refusal(drained, &outputs, shared),
        };
        failure = match (failure, refused) {
            (Some(first), Some(later)) => Some(worse(first, later)),
            (first, later) => first.or(later),
        };
    }
    drop(router);
    failure.map_or(Ok(()), Err)
}
