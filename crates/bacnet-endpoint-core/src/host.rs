//! What the workspace's own crates use of the endpoint core to run roles on
//! a node's link (#2929): `bacnet-endpoint`'s node starts the link and
//! hands out seats, and `bacnet-client` and `bacnet-server` run on them.
//!
//! **Not a supported API.** Everything here is outside this crate's semver
//! promise: it changes with the crates that use it, in any release.
//! Applications run a node with `bacnet-endpoint`, and use the public API of
//! this crate's [`coordinator`](crate::coordinator),
//! [`endpoint_ingress`](crate::endpoint_ingress) and [`seat`](crate::seat)
//! modules otherwise.
//!
//! - [`NodeIngress`]: what a node asks of an
//!   [`EndpointIngress`](crate::endpoint_ingress::EndpointIngress) beyond its
//!   public API: the link's facts before start, a start with a server's seat
//!   attached, and the seats themselves.
//! - [`SeatParts`], [`ClientSeatParts`] and [`ServerSeatParts`]: what a
//!   [`ClientSeat`] or a [`ServerSeat`] carries, for the role that runs on
//!   it.
//! - [`LinkReceivers`]: what a started ingress hands its node beside the
//!   role queues, through [`NodeReceivers`].
//! - [`EndpointEgress`] and the types around it: the node's bounded send
//!   path.
//! - [`LeaseHolds`]: leases held past their transactions' end (#3024).
//! - [`SeatHolds`], [`SeatEnd`], [`SeatNumber`], [`NodeDcc`],
//!   [`ServerDcc`], [`InitiationGate`], [`NodeDevice`] and [`ClientCopies`]:
//!   what a seat carries of its node.

use std::future::Future;
use std::net::SocketAddrV4;
use std::sync::Arc;

use bacnet_network::layer::{NetworkLayer, ReceivedApdu, ReceivedNetworkControl};
use bacnet_network::router_learning::RouterReports;
use bacnet_transport::port::{Bip6Port, BipPort, GroupDestinations, TransportPort};
use bacnet_types::MacAddr;
use bacnet_types::error::Error;
use tokio::sync::mpsc;

use crate::coordinator::{LeaseToken, OutboundTransactionCoordinator};
use crate::endpoint_ingress::{IngressReceivers, SourceObserver};
use crate::seat::{ClientSeat, SeatRoles, ServerSeat};

pub use crate::endpoint_ingress::destination::EndpointApduDestination;
pub use crate::endpoint_ingress::egress::{
    EndpointEgress, EndpointEgressAdmissionError, EndpointSend, EndpointSendOutcome,
};
pub use crate::seat::copies::ClientCopies;
pub use crate::seat::node::{
    InitiationGate, NodeDcc, NodeDevice, SeatEnd, SeatHold, SeatHolds, SeatNumber, ServerDcc,
};

/// What a node asks of its ingress beyond the public API of
/// [`EndpointIngress`](crate::endpoint_ingress::EndpointIngress) (#2617).
pub trait NodeIngress {
    /// The link's transport.
    type Transport: TransportPort;

    /// Before start, have `observer` see what comes from another network
    /// (an SNET in its NPDU) before any role takes it: every request, and
    /// each answer that a lease of the ingress's pool holds. A server's
    /// seat takes both, so the endpoint's own roles would see neither. The
    /// look at the pool claims nothing.
    fn observe_sources(&mut self, observer: SourceObserver);

    /// Whether the link calls `mac` a group address, as its transport's own
    /// [`TransportPort::is_group_destination`] says, before start as after:
    /// what a server's start checks its bindings against.
    fn is_group_destination(&self, mac: &[u8]) -> bool;

    /// The B/IP link's broadcast endpoint before start; `None` on any other
    /// link. Never retains or exposes a transport reference.
    fn bip_broadcast_endpoint(&self) -> Option<SocketAddrV4>;

    /// Pre-start unicast facts of any link (#2357): the transport's own MAC
    /// as configured, and its group-destination rule. The MAC is empty when
    /// the link learns it only at start: B/IPv6 reports a zero VMAC until
    /// then, which is also Device 0's, so its self check waits for
    /// [`LinkReceivers::local_mac`].
    fn link_unicast_facts(&self) -> Option<(MacAddr, GroupDestinations)>;

    /// Whether the transport is a router's application port, which is on
    /// each of the router's networks
    /// ([`TransportPort::attached_networks`]), so that a link address alone
    /// names no station on it (#3191).
    fn on_a_routers_port(&self) -> bool;

    /// The numbers of the networks the link's transport is directly
    /// attached to when it has no link of its own
    /// ([`TransportPort::attached_networks`]): a router's application port
    /// is on each of the router's networks. Empty on any other link.
    fn attached_networks(&self) -> &[u16];

    /// Pre-bind B/IP registration capability, with the configured mode.
    fn bip_port(&self) -> Option<BipPort>;

    /// Pre-bind B/IPv6 registration capability, with the configured mode.
    fn bip6_port(&self) -> Option<Bip6Port>;

    /// The live view a BACnet/SC link lends its Network Port (#2852).
    fn sc_port_status(&self) -> Option<Arc<dyn bacnet_types::sc_port::ScPortStatus>>;

    /// Attach a registered Network Port's protection before the transport
    /// starts: the layer holds `lease` while it runs.
    fn retain_network_port_lease(&mut self, lease: Arc<()>) -> Result<(), Error>;

    /// [`EndpointIngress::start`](crate::endpoint_ingress::EndpointIngress::start)
    /// with a seat for a full server attached before the classifier takes
    /// its first APDU, so no request reaches the endpoint's own queue
    /// first; `coordinator` as for [`Self::server_seat`]. Should the seat be
    /// refused, the endpoint is still running when this fails: stop it.
    fn start_with_server_seat(
        &mut self,
        coordinator: Arc<OutboundTransactionCoordinator>,
    ) -> impl Future<Output = Result<(IngressReceivers, ServerSeat<Self::Transport>), Error>> + Send;

    /// A seat for a full client on the started link: the layer and
    /// `coordinator` shared, and queues of `capacity` APDUs for what is the
    /// client's to take (see [`crate::seat`]). One client at a time. Fails
    /// before start and once the endpoint is stopping.
    fn client_seat(
        &self,
        coordinator: Arc<OutboundTransactionCoordinator>,
        roles: SeatRoles,
        capacity: usize,
    ) -> Result<ClientSeat<Self::Transport>, Error>;

    /// A seat for a full server on the started link: the layer and
    /// `coordinator` shared, and a queue for what is the server's to take.
    /// While it is attached it takes the place of the endpoint's own
    /// request queue (see [`crate::seat`]), so its queue is as deep as that
    /// one, the capacity the ingress was made with. One server at a time;
    /// `coordinator` must be the client seat's when one is attached. Fails
    /// before start and once the endpoint is stopping.
    fn server_seat(
        &self,
        coordinator: Arc<OutboundTransactionCoordinator>,
    ) -> Result<ServerSeat<Self::Transport>, Error>;

    /// The started link's network layer, which the session task owns:
    /// `None` before start and once it has gone. A holder sends on it as a
    /// seat does, and is stopped before the ingress (#2831).
    fn started_network(&self) -> Option<Arc<NetworkLayer<Self::Transport>>>;

    /// The node's DeviceCommunicationControl state, which a full server on
    /// its seat sets. `None` before start.
    fn node_dcc(&self) -> Option<NodeDcc>;
}

/// The parts of a seat, for the role that runs on it.
pub trait SeatParts {
    /// What the seat carries.
    type Parts;

    /// The seat's parts.
    fn parts(&self) -> &Self::Parts;

    /// The seat's parts, to change before a role takes the seat: the node
    /// gives a server's seat its device settings this way.
    fn parts_mut(&mut self) -> &mut Self::Parts;

    /// The seat's parts, for the role that takes the seat.
    fn into_parts(self) -> Self::Parts;
}

/// What a [`ClientSeat`] carries.
pub struct ClientSeatParts<T: TransportPort> {
    /// The node's started network layer. The seat never stops it.
    pub network: Arc<NetworkLayer<T>>,
    /// The node's one pool of invoke IDs.
    pub coordinator: Arc<OutboundTransactionCoordinator>,
    /// The APDUs that are the client's.
    pub apdus: mpsc::Receiver<ReceivedApdu>,
    /// A copy of every network control the node receives.
    pub controls: mpsc::Receiver<ReceivedNetworkControl>,
    /// The other roles on the node.
    pub roles: SeatRoles,
    /// Fires when the node's Number owner publishes the network number.
    pub number: SeatNumber,
    /// The line back to the endpoint, for each task that keeps the layer.
    pub holds: SeatHolds,
    /// The node's DeviceCommunicationControl state, which the client
    /// follows unless its operator started it outside it.
    pub dcc: NodeDcc,
}

/// What a [`ServerSeat`] carries.
pub struct ServerSeatParts<T: TransportPort> {
    /// The node's started network layer. The seat never stops it.
    pub network: Arc<NetworkLayer<T>>,
    /// The node's one pool of invoke IDs.
    pub coordinator: Arc<OutboundTransactionCoordinator>,
    /// The APDUs that are the server's.
    pub apdus: mpsc::Receiver<ReceivedApdu>,
    /// The line back to the endpoint.
    pub holds: SeatHolds,
    /// Fires when the node's Number owner publishes the network number.
    pub number: SeatNumber,
    /// The server's hold on the node's DeviceCommunicationControl state.
    pub dcc: ServerDcc,
    /// The node's device settings, when the node has them: the node gives
    /// them; a seat made from the ingress alone has none, and its server
    /// serves its own Device.
    pub node: Option<NodeDevice>,
    /// Where the server hands the node's client a request it reassembled
    /// from segments that the client hears a copy of (#2743).
    pub client_copies: ClientCopies,
    /// The router announcements the node's link receives, for the server's
    /// router learning (#2831).
    pub router_reports: RouterReports,
}

impl<T: TransportPort> SeatParts for ClientSeat<T> {
    type Parts = ClientSeatParts<T>;

    fn parts(&self) -> &ClientSeatParts<T> {
        &self.0
    }

    fn parts_mut(&mut self) -> &mut ClientSeatParts<T> {
        &mut self.0
    }

    fn into_parts(self) -> ClientSeatParts<T> {
        self.0
    }
}

impl<T: TransportPort> SeatParts for ServerSeat<T> {
    type Parts = ServerSeatParts<T>;

    fn parts(&self) -> &ServerSeatParts<T> {
        &self.0
    }

    fn parts_mut(&mut self) -> &mut ServerSeatParts<T> {
        &mut self.0
    }

    fn into_parts(self) -> ServerSeatParts<T> {
        self.0
    }
}

/// What a started ingress hands its node beside the role queues of
/// [`IngressReceivers`].
#[non_exhaustive]
pub struct LinkReceivers {
    /// The local Number controls, on a link that takes them (NORMAL B/IP,
    /// B/IPv6 and SC); `None` on any other, which discards them.
    pub network_controls: Option<mpsc::Receiver<bacnet_network::network_number::Received>>,
    /// Post-bind registration capability, with the B/IP mode, and
    /// independently supported port capacity.
    pub bip_port: Option<(BipPort, u16)>,
    /// The same for a B/IPv6 link: its bound address, VMAC, group and mode,
    /// with the port capacity.
    pub bip6_port: Option<(Bip6Port, u16)>,
    /// Actual announced IPv4 address and bound UDP port, when this is B/IP.
    pub bip_local_address: Option<SocketAddrV4>,
    /// Actual IPv4 B/IP broadcast endpoint after transport startup.
    pub bip_broadcast_endpoint: Option<SocketAddrV4>,
    /// The link's own MAC after transport startup, in its own format (#2357).
    pub local_mac: MacAddr,
    /// Bounded network-service egress for the node's roles.
    pub egress: EndpointEgress,
    /// Tells a seated client the Number owner published the number (#2617).
    pub seat_number: SeatNumber,
    /// The router announcements the link receives, for router learning
    /// (#2831), with a count of the controls the layer's queue turned away.
    pub router_reports: RouterReports,
}

/// What a node takes from [`IngressReceivers`] beyond its public queues.
pub trait NodeReceivers {
    /// What the link handed the node at start.
    fn link(&self) -> &LinkReceivers;

    /// What the link handed the node at start, to take parts of.
    fn link_mut(&mut self) -> &mut LinkReceivers;
}

impl NodeReceivers for IngressReceivers {
    fn link(&self) -> &LinkReceivers {
        &self.link
    }

    fn link_mut(&mut self) -> &mut LinkReceivers {
        &mut self.link
    }
}

/// Leases held past their transactions' end (#3024).
///
/// A role that cancels its open transactions in one go (a client's stop,
/// its drop, its seat's close), or a request whose caller dropped it
/// (#3037), can't give the invoke IDs back at once: a frame may still be on
/// its way out through the node's link, and another role leasing the ID
/// for the same device would take the old request's answer as its own.
/// The role keeps such a lease active and records it with
/// [`hold`](Self::hold), then ends the hold itself, on its own timer
/// ([`end_hold`](Self::end_hold)).
///
/// The record is for the one moment the role can't see: the node's link
/// stopping. From then on no frame can leave, so the node calls
/// [`link_stopped`](Self::link_stopped), which releases every held lease
/// and every one held afterwards (a seat closing behind the stop).
///
/// A held lease is an active lease like any other: nothing here changes
/// what a lease, an admission or a release does, and the record has a lock
/// of its own, which none of those takes. That lock is let go of before a
/// lease is released, so the coordinator's state lock stays the last in
/// any order.
///
/// For the client's transaction state machine and the node alone: anything
/// else that called [`link_stopped`](Self::link_stopped) would end every
/// hold on a link that still sends.
pub trait LeaseHolds {
    /// Record that `tokens`, still leased, are held past their
    /// transactions' end until [`Self::end_hold`] or
    /// [`Self::link_stopped`], whichever comes first. Once the link has
    /// stopped nothing is held: the leases are released here.
    fn hold(&self, tokens: &[LeaseToken]);

    /// End the hold on `tokens` and release them. One that
    /// [`Self::link_stopped`] released already, or that ended some other
    /// way, is left as it is, as is a later lease of its invoke ID.
    fn end_hold(&self, tokens: &[LeaseToken]);

    /// The node's link has stopped, for good: no frame of an ended
    /// transaction can leave any more. Every held lease is released, and
    /// each [`Self::hold`] after this releases at once.
    fn link_stopped(&self);

    /// Wait until [`Self::link_stopped`] has been called; at once if it
    /// was. For a hold's timer, which has nothing left to time then. No
    /// lock is held across the wait, and dropping it gives up nothing.
    fn until_link_stopped(&self) -> impl Future<Output = ()> + Send + '_;
}
