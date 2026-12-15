//! A received frame, from its link source to the decision on its APDU.

use super::Group;
use super::Storage;
use super::config::Options;
use super::counters::bump;
use super::host::Host;
use super::tasks::Task;
use crate::discovery::Omitted;
pub(super) use crate::node::is_unconfirmed;
use crate::node::{admit_npdu, admit_source};
use crate::npdu::RejectMessageReason;
use crate::npdu::{Address, AddressField, GLOBAL_NETWORK, Malformed, NetworkPriority, Npdu};
use crate::table::{Reachability, Route};
use crate::{Instant, Mac, PortId};

/// A frame a port received.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame<'f> {
    /// The port.
    pub port: PortId,
    /// The link-layer source address. For a B/IP Forwarded-NPDU it is the
    /// origin the BBMD names, so the SADR the router adds names the origin.
    /// One of no octets, or more than [`MAX_MAC_LEN`](crate::MAX_MAC_LEN),
    /// is dropped as [`Discard::LinkSourceLength`].
    pub source: &'f [u8],
    /// Whether it arrived as a link-layer broadcast or multicast.
    pub link_group: bool,
    /// The NPDU.
    pub npdu: &'f [u8],
}

/// What a frame means for the router itself. It borrows the frame, not the
/// router, so the caller can poll the actions the frame also prompted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "a frame may be for the router's own application"]
pub enum Received<'f> {
    /// An APDU for the router's own application entity, if it has one. It
    /// may come with sends: a global broadcast, or a DLEN 0 broadcast on
    /// the arrival network, is also passed on.
    Local(Local<'f>),
    /// A reject addressed to the router: for its network-control consumer,
    /// if it has one. The table has already taken it.
    ToRouter(Npdu<'f>),
    /// Routed, answered, relayed or taken into the table: see the actions.
    Handled,
    /// Discarded, and counted, for this reason.
    Discarded(Discard),
}

/// An APDU for the router's own application entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Local<'f> {
    /// The APDU.
    pub apdu: &'f [u8],
    /// Where it starts in the frame's NPDU, so a host can slice its own
    /// buffer.
    pub apdu_offset: usize,
    /// SNET and SADR, when a router relayed it.
    pub source: Option<Address<'f>>,
    /// Whether it was sent to a group: a link broadcast with no DNET, a
    /// DLEN 0 broadcast, or a global broadcast.
    pub group: bool,
    /// Whether it was a global broadcast.
    pub global: bool,
    /// Whether its sender expects a reply.
    pub expecting_reply: bool,
    /// Its network priority.
    pub priority: NetworkPriority,
    /// Owned return route and explicitly addressed local source, if any.
    pub reply: super::ReplyPlan,
}

/// Why a frame was discarded. Each reason the router gives has its count
/// in its [`Counters`](super::Counters); [`NotRouted`](Self::NotRouted),
/// which only a node gives, is counted in the node's
/// [`Counters`](crate::node::Counters) instead.
///
/// It is `#[non_exhaustive]`, so a new reason isn't a breaking change: a
/// `match` needs a wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Discard {
    /// It came on a port the router doesn't have, or its route names one
    /// (a route written through [`Router::table_mut`](super::Router::table_mut)).
    UnknownPort,
    /// Its link source is empty, which names no node (#2851), or longer
    /// than [`MAX_MAC_LEN`](crate::MAX_MAC_LEN) (#1198): outside 1 to 18
    /// octets. Nothing is sent back to such a source.
    LinkSourceLength {
        /// The link source's length, 0 or past the bound.
        length: usize,
    },
    /// A DLEN or SLEN past [`MAX_MAC_LEN`](crate::MAX_MAC_LEN) (#1141).
    /// With a DNET other than 0xFFFF, reject reason 6 is queued.
    AddressTooLong {
        /// Which address.
        field: AddressField,
        /// Its length octet.
        length: u8,
    },
    /// It isn't an NPDU.
    Malformed(Malformed),
    /// A DADR beside DNET 0xFFFF (#1379).
    GlobalWithDadr,
    /// A broadcast whose APDU isn't an Unconfirmed-Request (#1491).
    BroadcastNotUnconfirmed,
    /// For a DADR that is a group address on its delivery port: an APDU
    /// other than an Unconfirmed-Request, a network message, or anything
    /// for a [`Group::Refuse`] address ([`Group`]; #1504, #1677).
    GroupDadr,
    /// Its hop count had run out.
    HopCount,
    /// [`Host::authorize`] refused it, or it was an Initialize-Routing-Table
    /// update from another network with
    /// [`Options::remote_table_updates`](super::Options::remote_table_updates)
    /// off.
    Denied,
    /// A network message whose data, or whose addressing, its type doesn't
    /// allow.
    BadMessage,
    /// A received reject that isn't for this router and has nowhere to go:
    /// its DNET is 0xFFFF or the arrival network, or has no route.
    Unroutable,
    /// Its rewrite can't be written: longer than the scratch, or with a
    /// field no NPDU may carry, such as an SNET of 0. Or, for a local
    /// delivery, its reply can't be addressed.
    Unwritable,
    /// A global broadcast, or an I-Am-Router, Router-Busy,
    /// Router-Available or Who-Is-Router the router would pass on, seen
    /// within the duplicate time to live
    /// ([`Options::duplicates`](super::Options::duplicates), #1698, #1810,
    /// #2020): neither relayed, delivered nor applied, except that a
    /// repeated I-Am-Router is still learned from where it moves no route
    /// to another port (#2713).
    Duplicate,
    /// A global broadcast or a Who-Is-Router whose SNET and SADR name the
    /// router itself, on one of its ports: the router's own, come back
    /// round a loop (#2021). Neither relayed nor delivered. Any other frame
    /// that names the router so, arriving through a port other than that
    /// network's, is counted here too, not as
    /// [`SourceBehindOtherPort`](Self::SourceBehindOtherPort).
    OwnSource,
    /// Its way on lies between two isolated ports
    /// ([`PortConfig::isolated`](super::PortConfig::isolated), #2684): a
    /// message for a network behind the other port, a reject on its way to
    /// one, or a Who-Is-Router for one. A message for one node there draws
    /// reject reason 1; a broadcast, a reject and a Who-Is-Router draw
    /// nothing.
    Isolated,
    /// Only a [`Node`](crate::node::Node) gives this: an NPDU whose DNET
    /// names one network is for a device elsewhere, which a node that
    /// doesn't route drops (Clauses 6.5.2.1, 6.5.2.2 and 6.5.4).
    NotRouted,
    /// Its SNET names a network the router's table places behind a port
    /// other than the arrival port: one directly connected there, or one
    /// reached through a router there (#2837). An internetwork has one
    /// path between any two nodes (Clauses 4.2 and 6.2.3), so a frame
    /// from that network can only come in through that port; this one is
    /// forged, or has come round a loop. It is dropped before the routing
    /// and network-message rules read its SNET or change the table,
    /// whatever its destination: routed, relayed back
    /// onto the arrival network, for the router's own application, or a
    /// network message. No reject is sent: Clause 6.4.4 sends one to the
    /// source the frame names, which here is the claim in doubt; for the
    /// same reason a frame refused at admission (an over-long DADR, say)
    /// draws no reject toward such an SNET, though it is counted under its
    /// own reason. An SNET the table doesn't hold passes, and so does one
    /// whose learned route has aged out. The check is as strong as the
    /// table: a direct route is never moved by a claim, but a learned one
    /// moves on one I-Am-Router under
    /// [`Convergence::Standard`](crate::table::Convergence::Standard), so a
    /// false claim turns the check against the real network's frames, and
    /// a network that really moved is dropped until it is relearned. One
    /// that names the router itself is [`OwnSource`](Self::OwnSource).
    SourceBehindOtherPort {
        /// The SNET.
        snet: u16,
        /// The port the table places it behind.
        behind: PortId,
    },
}

/// What the router knows about the frame in hand.
#[derive(Debug, Clone, Copy)]
pub(super) struct Arrival<'f> {
    /// The arrival port.
    pub(super) port: PortId,
    /// Its network.
    pub(super) network: u16,
    /// The link source.
    pub(super) source: &'f [u8],
    /// The same, stored.
    pub(super) source_mac: Mac,
    /// Whether it was a link broadcast or multicast.
    pub(super) link_group: bool,
    /// The time.
    pub(super) now: Instant,
}

/// The local delivery of `npdu`'s APDU, or `None` when its reply can't be
/// addressed ([`ReplyPlan::new`](super::ReplyPlan::new) refuses it).
///
/// A received frame never gets `None`. The reply goes to the SNET and SADR,
/// which the decoder refuses as 0, 0xFFFF, empty or too long, and comes
/// from the DNET and DADR only when they name the router itself: a DNET the
/// decoder found nonzero, not 0xFFFF, and a DADR that is neither empty nor
/// too long. The link source was admitted as a [`Mac`] already.
fn local<'f>(at: &Arrival<'_>, npdu: &Npdu<'f>, group: bool, global: bool) -> Option<Local<'f>> {
    let reply = super::ReplyPlan::new(
        at.port,
        at.source,
        (!group).then_some(npdu.destination).flatten(),
        npdu.source,
    )
    .ok()?;
    Some(Local {
        apdu: npdu.payload,
        apdu_offset: npdu.payload_offset,
        source: npdu.source,
        group,
        global,
        expecting_reply: npdu.expecting_reply,
        priority: npdu.priority,
        reply,
    })
}

/// A delivery, or one [`local`] refused, discarded as unwritable.
fn delivery(local: Option<Local<'_>>) -> Received<'_> {
    local.map_or(Received::Discarded(Discard::Unwritable), Received::Local)
}

impl<
    const P: usize,
    const R: usize,
    const H: usize,
    const D: usize,
    const N: usize,
    G: super::GroupClassifier,
    const B: usize,
> Storage<P, R, H, D, N, G, B>
{
    /// [`Router::receive`](super::Router::receive).
    pub(super) fn receive<'f>(
        &mut self,
        frame: Frame<'f>,
        now: Instant,
        options: &Options,
        host: &mut impl Host,
    ) -> Received<'f> {
        self.drop_undrained();
        let Some(config) = self.ports[..self.port_count].get(usize::from(frame.port.0)) else {
            bump(&mut self.counters.unknown_port);
            return Received::Discarded(Discard::UnknownPort);
        };
        // The checks a node makes too, in one place (crate::node). The
        // refusal carries no copy of the link source: the one arrival
        // built here serves the reject path and the accepted frame alike.
        let refused = match admit_source(frame.source) {
            Err(refused) => refused,
            Ok(source_mac) => {
                let at = Arrival {
                    port: frame.port,
                    network: config.network,
                    source: frame.source,
                    source_mac,
                    link_group: frame.link_group,
                    now,
                };
                match admit_npdu(frame.npdu) {
                    Ok(npdu) => return self.dispatch(&at, &npdu, options, host),
                    Err(refused) => {
                        // A global broadcast draws no reject, and an NPDU
                        // without a DNET has no network to name. Nor does
                        // one whose SNET lies behind another port: the
                        // source it names is in doubt (#2837).
                        if let Some((Some(dnet), source)) = refused.reject_to
                            && dnet != GLOBAL_NETWORK
                            && !source.is_some_and(|source| {
                                self.port_behind(at.port, source.network).is_some()
                            })
                        {
                            self.reject(
                                &at,
                                source,
                                dnet,
                                RejectMessageReason::ADDRESSING_ERROR,
                                host,
                            );
                        }
                        refused
                    }
                }
            }
        };
        bump(self.counters.slot(refused.count));
        Received::Discarded(refused.discard)
    }

    /// Hand an admitted frame to the network-message or the APDU path,
    /// once its SNET, if it has one, is known to lie behind the arrival
    /// port or not to be in the table ([`Discard::SourceBehindOtherPort`]).
    /// Every path after this one that reads the SNET, or changes the table,
    /// sees only a frame that passed.
    fn dispatch<'f>(
        &mut self,
        at: &Arrival<'f>,
        npdu: &Npdu<'f>,
        options: &Options,
        host: &mut impl Host,
    ) -> Received<'f> {
        if let Some(source) = npdu.source
            && let Some(behind) = self.port_behind(at.port, source.network)
        {
            return self.source_port_drop(source, behind);
        }
        if let Some(kind) = npdu.message_type {
            return self.network_message(at, npdu, kind, options, host);
        }
        self.route_apdu(at, npdu, options, host)
    }

    /// The port the table places `snet` behind, when it isn't `port`.
    fn port_behind(&self, port: PortId, snet: u16) -> Option<PortId> {
        self.table
            .lookup(snet)
            .map(|route| route.port())
            .filter(|behind| *behind != port)
    }

    /// Count a frame whose SNET lies behind another port (#2837). One whose
    /// SNET and SADR name the router itself is its own, come back round a
    /// loop, and is counted as that, the narrower reason (#2021). Out of
    /// line, so the path every frame takes carries none of it.
    #[cold]
    #[inline(never)]
    fn source_port_drop<'f>(&mut self, source: Address<'_>, behind: PortId) -> Received<'f> {
        if self.is_own(source) {
            bump(&mut self.counters.own_source_drops);
            return Received::Discarded(Discard::OwnSource);
        }
        bump(&mut self.counters.source_behind_other_port_drops);
        Received::Discarded(Discard::SourceBehindOtherPort {
            snet: source.network,
            behind,
        })
    }

    /// Deliver or route an APDU by its DNET.
    fn route_apdu<'f>(
        &mut self,
        at: &Arrival<'f>,
        npdu: &Npdu<'f>,
        options: &Options,
        host: &mut impl Host,
    ) -> Received<'f> {
        let Some(destination) = npdu.destination else {
            return delivery(self.deliver(at, npdu, at.link_group, false));
        };
        if destination.network == GLOBAL_NETWORK {
            if self.dropped_as_own(npdu) {
                return Received::Discarded(Discard::OwnSource);
            }
            if let Some(duplicates) = options.duplicates {
                // Keyed by its origin: the SNET and SADR it carries, or
                // those a relay would add.
                let (network, source) = npdu.source.map_or((at.network, at.source), |source| {
                    (source.network, source.mac)
                });
                if self
                    .recent
                    .repeat(network, source, npdu.payload, at.now, duplicates.ttl)
                {
                    bump(&mut self.counters.duplicate_drops);
                    return Received::Discarded(Discard::Duplicate);
                }
            }
            self.forward_global(at, npdu, host);
            return delivery(self.deliver(at, npdu, true, true));
        }
        // The router's own address on any of its networks is its own
        // application's, before any route is looked up (Clause 6.1, Figure
        // 6-12). A DLEN 0 broadcast names no one node, so it is never that.
        if !destination.mac.is_empty() && self.is_own(destination) {
            return delivery(self.deliver(at, npdu, false, false));
        }
        let route = match self.find_route(at, npdu, destination.network, options, host) {
            Ok(route) => route,
            Err(done) => return done,
        };
        let mut delivered = None;
        if route.port() == at.port && route.is_direct() {
            let own = self
                .ports
                .get(usize::from(at.port.0))
                .map(|config| &config.mac);
            if !destination.mac.is_empty() && own.is_some_and(|own| *own == *destination.mac) {
                return delivery(self.deliver(at, npdu, false, false));
            }
            // A DLEN 0 broadcast on the arrival network is delivered, and
            // also sent back out the arrival port below, as the hosted
            // router does (group_dadr_tests.rs:96 pins that relay). One at
            // the port's limit is delivered and also draws reason 4, since
            // the relay gains SNET and SADR.
            if destination.mac.is_empty() {
                delivered = self.deliver(at, npdu, true, false);
            }
        }
        let mut npdu = *npdu;
        match self.group_of(&route, &npdu) {
            Group::No => {}
            // An Unconfirmed-Request for a group of the port's own goes out
            // as the port's local broadcast: no DADR on a directly attached
            // network. It reaches the router's application where a DLEN 0
            // broadcast would: when it came from that network.
            Group::Broadcast if is_unconfirmed(npdu.payload) => {
                npdu.destination = Some(Address {
                    network: destination.network,
                    mac: &[],
                });
                if route.port() == at.port {
                    delivered = self.deliver(at, &npdu, true, false);
                }
            }
            Group::Broadcast | Group::Refuse => return self.group_drop(),
        }
        let forwarded = self.forward(at, &npdu, &route, host);
        delivered.map_or(forwarded, Received::Local)
    }

    /// [`local`], counting a delivery whose reply can't be addressed as a
    /// write failure.
    fn deliver<'f>(
        &mut self,
        at: &Arrival<'f>,
        npdu: &Npdu<'f>,
        group: bool,
        global: bool,
    ) -> Option<Local<'f>> {
        let delivered = local(at, npdu, group, global);
        if delivered.is_none() {
            bump(&mut self.counters.write_failures);
        }
        delivered
    }

    /// Whether `npdu`'s SNET and SADR name the router itself; if so, it is
    /// counted (#2021). SNET and SADR name a message's first sender
    /// (Clause 6.2.2), and a router adds them only for a sender on the
    /// network it heard the message on (Clause 6.5.4), so on arrival they
    /// can name this router only for a message it sent, come back: a
    /// global broadcast it already sent on every port (Clauses 6.3.2,
    /// 6.5.3), or a search of its own for a network (Clauses 6.5.3,
    /// 6.6.3.1; Clause 6.6.3.2 has the relays add its address). Only
    /// a loop, which the single path of Clauses 4.2 and 6.2.3 rules out,
    /// brings one back. It needs no record, so it holds with
    /// [`Options::duplicates`] off, as in firmware.
    pub(super) fn dropped_as_own(&mut self, npdu: &Npdu<'_>) -> bool {
        let own = npdu.source.is_some_and(|source| self.is_own(source));
        if own {
            bump(&mut self.counters.own_source_drops);
        }
        own
    }

    /// Ask only links that this request can reach and that still need the
    /// search. With isolation off the historical per-DNET cooldown applies.
    pub(super) fn solicit(
        &mut self,
        except: PortId,
        network: u16,
        now: Instant,
        options: &Options,
    ) {
        let ports = &self.ports[..self.port_count];
        let omitted = if !self.has_isolated_pair || except == super::NO_PORT {
            Omitted::NONE
        } else if super::config::isolated(ports, except) {
            if ports.iter().all(|p| p.isolated) {
                return;
            }
            Omitted::ISOLATED_PORTS
        } else {
            Omitted::ordinary(except)
        };
        if let Some(gap) = self
            .discovery
            .search(network, now, options.discovery_cooldown, omitted)
        {
            bump(&mut self.counters.solicitations);
            self.out.push(Task::solicit(except, network, gap));
        }
    }

    /// Whether a network's current egress is isolated from the requester.
    pub(super) fn hidden_from(&self, port: PortId, network: u16) -> bool {
        self.table
            .lookup(network)
            .is_some_and(|route| super::config::isolated_pair(&self.ports, port, route.port()))
    }

    /// Whether `port` is isolated and has an isolated peer: only then does
    /// the router refuse what it sends about routes through other ports.
    pub(super) fn isolated_arrival(&self, port: PortId) -> bool {
        self.has_isolated_pair && super::config::isolated(&self.ports, port)
    }

    /// Count and report a route change refused to isolated port `port`.
    pub(super) fn isolation_refused(
        &mut self,
        port: PortId,
        network: u16,
        class: super::host::ControlClass,
        host: &mut impl Host,
    ) {
        bump(&mut self.counters.isolated_refusals);
        host.observe(super::host::Event::IsolationRefused {
            network,
            port,
            class,
        });
    }

    /// Count a frame whose way on lies between two isolated ports.
    pub(super) fn isolated_drop<'f>(&mut self) -> Received<'f> {
        bump(&mut self.counters.isolated_drops);
        Received::Discarded(Discard::Isolated)
    }

    /// A frame from one isolated port for a network whose `route` leaves by
    /// another: dropped. Its sender is told what the router tells that port
    /// everywhere else, that it doesn't reach the network: reject reason 1,
    /// back out of the arrival port (Clauses 6.4.4, 6.6.3.5). No search
    /// follows, since one would only probe the other isolated ports. A
    /// broadcast draws no reject: a DLEN 0 one, or one for a group address
    /// on its delivery port.
    fn isolated_transit<'f>(
        &mut self,
        at: &Arrival<'_>,
        npdu: &Npdu<'_>,
        dnet: u16,
        route: &Route,
        host: &mut impl Host,
    ) -> Received<'f> {
        let one_node = npdu
            .destination
            .is_some_and(|destination| !destination.mac.is_empty())
            && self.group_of(route, npdu) == Group::No;
        if one_node {
            self.reject(
                at,
                npdu.source,
                dnet,
                RejectMessageReason::NOT_DIRECTLY_CONNECTED,
                host,
            );
        }
        self.isolated_drop()
    }

    /// The usable route to `dnet`, marked as used; or, when the table has
    /// none or can't use it now, what became of the frame, with the search
    /// and the reject that answer it queued (Clauses 6.6.3.1, 6.6.3.5,
    /// 6.6.3.6). Nothing is held back for the search: the sender gets
    /// reason 1 at once, and its next message takes whatever route the
    /// search finds. A route between two isolated ports is no route
    /// (`isolated_transit`).
    pub(super) fn find_route<'f>(
        &mut self,
        at: &Arrival<'_>,
        npdu: &Npdu<'_>,
        dnet: u16,
        options: &Options,
        host: &mut impl Host,
    ) -> Result<Route, Received<'f>> {
        let route = self.table.lookup(dnet);
        let reachability = self.table.effective_reachability(dnet, at.now);
        let Some(route) = route else {
            self.solicit(at.port, dnet, at.now, options);
            self.reject(
                at,
                npdu.source,
                dnet,
                RejectMessageReason::NOT_DIRECTLY_CONNECTED,
                host,
            );
            return Err(Received::Handled);
        };
        if super::config::isolated_pair(&self.ports, at.port, route.port()) {
            return Err(self.isolated_transit(at, npdu, dnet, &route, host));
        }
        self.table.touch(dnet, at.now);
        let refusal = match reachability {
            Some(Reachability::Busy) => RejectMessageReason::ROUTER_BUSY,
            Some(Reachability::Unreachable) => RejectMessageReason::NOT_DIRECTLY_CONNECTED,
            _ => return Ok(route),
        };
        self.reject(at, npdu.source, dnet, refusal, host);
        Err(Received::Handled)
    }

    /// What `npdu`'s DADR is on its delivery port: read from its port only
    /// when `route` hands it to a node on a directly attached port. A DLEN
    /// 0 broadcast, and a DADR beyond another router, are [`Group::No`].
    pub(super) fn group_of(&self, route: &Route, npdu: &Npdu<'_>) -> Group {
        match npdu.destination {
            Some(destination) if route.is_direct() && !destination.mac.is_empty() => {
                // A public table edit can name an absent port. Leave that
                // route to forward's UnknownPort guard, without classifying.
                self.ports[..self.port_count]
                    .get(usize::from(route.port().0))
                    .map_or(Group::No, |port| port.groups.classify(destination.mac))
            }
            _ => Group::No,
        }
    }

    /// Count a frame dropped for a group DADR (#1504, #1677).
    pub(super) fn group_drop<'f>(&mut self) -> Received<'f> {
        bump(&mut self.counters.group_dadr_drops);
        Received::Discarded(Discard::GroupDadr)
    }
}

#[cfg(test)]
#[path = "ingress_tests.rs"]
mod tests;
