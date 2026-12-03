//! The router's own application requests, sent through its engine (#1699).

use std::fmt;
use std::sync::Weak;

use bacnet_npdu::{Address, Npdu};
use bacnet_router_core::router::{OriginateError, Request, SourceSelection};

use super::BACnetRouter;
use super::actions::{Drained, drain};
use super::dispatch::{Outputs, Shared};

/// Why [`BACnetRouter::originate`] failed: it queued nothing, but for a
/// global broadcast's [`QueueFull`](Self::QueueFull) or
/// [`Stopped`](Self::Stopped).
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
    /// The router has stopped, or an egress port's queue had closed. A stop
    /// closes every port's queue before its dispatch ends (#2865). While the
    /// router runs, one port's queue closes for good if that port's sender
    /// ends early, after a panic in its send loop (its transport's, say):
    /// every later send to that port fails this way too, though the other
    /// ports still work. A global broadcast may have left by the ports whose
    /// queues were still open.
    Stopped,
}

impl fmt::Display for OriginateFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(error) => error.fmt(f),
            Self::QueueFull => f.write_str("the egress port's queue refused the request"),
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
    /// [`OriginateFailure::Stopped`].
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
    refusal(drained).map_or(Ok(()), Err)
}

/// How a drain's refusal of the router's own request fails it: a closed
/// queue says the router is stopping, or that port's sender has ended (see
/// [`OriginateFailure::Stopped`]), so the request fails as stopped, not as a
/// full queue to try again (#2865).
fn refusal(drained: Drained) -> Option<OriginateFailure> {
    if drained.originate_closed {
        Some(OriginateFailure::Stopped)
    } else {
        drained
            .originate_refused
            .then_some(OriginateFailure::QueueFull)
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
/// fails the call with the first refusal, or as stopped once any queue had
/// closed, and the other ports' copies still go out.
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
            Ok(()) => refusal(drained),
        };
        failure = match refused {
            Some(OriginateFailure::Stopped) => refused,
            _ => failure.or(refused),
        };
    }
    drop(router);
    failure.map_or(Ok(()), Err)
}
