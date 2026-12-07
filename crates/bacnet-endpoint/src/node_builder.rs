//! [`NodeBuilder`]: how a [`Node`] is made (#2617).
//!
//! The builder holds a link spec and the node's settings. Its
//! [`build`](NodeBuilder::build) makes every check that needs no I/O, opens
//! the link and returns the unstarted node; the checks and the composition
//! are in `node_build.rs`.

use std::path::PathBuf;

use bacnet_server::server::ServerBuilder;
use bacnet_transport::link::{LinkSpec, Mapped};
use bacnet_types::MacAddr;

use super::*;
use crate::identity::DeviceIdentity;

/// A node's settings, apart from its link and its server builder, which
/// carry the transport's type.
pub(crate) struct NodeSettings {
    pub(crate) identity: Option<DeviceIdentity>,
    pub(crate) silent: bool,
    /// The role of a session made through the endpoint builders or
    /// [`EndpointSession::new`], which may be one the node's own API
    /// refuses (`ServerOnly`, or `ClientOnly` with a Device). `Some` skips
    /// the checks a session made only at its start. It goes with those
    /// builders.
    pub(crate) legacy_role: Option<SessionRole>,
    pub(crate) database: Option<ObjectDatabase>,
    pub(crate) device_storage_path: Option<PathBuf>,
    pub(crate) registered_network_port: Option<ObjectIdentifier>,
    pub(crate) requests: RequestSettings,
    pub(crate) max_apdu_length: Option<u16>,
    pub(crate) queue_capacity: usize,
    /// [`NodeBuilder::accept_complex_ack_for_simple_services`].
    pub(crate) accept_complex_ack_for_simple_services: bool,
    pub(crate) source_audit_reporter: Option<ObjectIdentifier>,
    /// Direct source Audit bindings, each peer as a MAC on the link.
    pub(crate) bindings: Vec<(ObjectIdentifier, MacAddr)>,
    pub(crate) routed: RoutedBindings,
    /// `map_transport` came after `server`, whose builder it had to drop.
    pub(crate) mapped_after_server: bool,
}

impl NodeSettings {
    /// The settings of a builder nothing was set on.
    pub(crate) fn new() -> Self {
        let defaults = SessionConfig::default();
        Self {
            identity: None,
            silent: false,
            legacy_role: None,
            database: None,
            device_storage_path: None,
            registered_network_port: None,
            requests: defaults.requests,
            max_apdu_length: None,
            queue_capacity: defaults.queue_capacity,
            accept_complex_ack_for_simple_services: defaults.accept_complex_ack_for_simple_services,
            source_audit_reporter: None,
            bindings: Vec::new(),
            routed: Vec::new(),
            mapped_after_server: false,
        }
    }

    /// The settings of a session of `role`, as an endpoint builder starts
    /// with them.
    pub(crate) fn legacy(role: SessionRole) -> Self {
        Self {
            legacy_role: Some(role),
            ..Self::new()
        }
    }

    /// `path`, a relative one resolved against the current directory now.
    pub(crate) fn set_device_storage_path(&mut self, path: PathBuf) {
        self.device_storage_path = Some(std::path::absolute(&path).unwrap_or(path));
    }
}

/// Builds a [`Node`] over the link `L`.
///
/// A node is told what it is, once: [`device`](Self::device) for one that
/// serves a Device and can ask, or [`silent_client`](Self::silent_client)
/// for one that only asks. [`build`](Self::build) refuses a builder given
/// neither or both.
///
/// | Call | The node | Invoke IDs kept for the client, the server |
/// |---|---|---|
/// | `device(identity)` | serves the Device and can ask | 128, 64 |
/// | `silent_client()` | no Device; answers no Who-Is and serves nothing; [`Node::server`] is `None` | 128, 0 |
///
/// ```no_run
/// use std::net::Ipv4Addr;
/// use std::time::Duration;
///
/// use bacnet_endpoint::link::BipLink;
/// use bacnet_endpoint::{DeviceIdentity, Node, RequestSettings};
///
/// # async fn run() -> Result<(), bacnet_types::error::Error> {
/// // A device that serves and asks on one address.
/// let link = BipLink::new(Ipv4Addr::UNSPECIFIED, 47808, Ipv4Addr::BROADCAST);
/// let mut node = Node::builder(link)
///     .device(DeviceIdentity::new(1001, 555)?)
///     .start()
///     .await?;
/// let client = node.client()?;
/// let server = node.server().expect("a node with a Device has a server");
/// # let _ = (client, server);
/// node.stop().await?;
///
/// // A scanner that must not appear as a device.
/// let link = BipLink::new(Ipv4Addr::UNSPECIFIED, 0, Ipv4Addr::BROADCAST);
/// let requests = RequestSettings::new()
///     .with_apdu_timeout(Duration::from_secs(2))
///     .with_apdu_retries(0);
/// let mut scanner = Node::builder(link)
///     .silent_client()
///     .requests(requests)
///     .start()
///     .await?;
/// assert!(scanner.server().is_none());
/// scanner.stop().await?;
/// # Ok(())
/// # }
/// ```
///
/// A server that never asks is a node with a Device whose
/// [`client`](Node::client) is never called. A standalone
/// [`BACnetClient`](bacnet_client::client::BACnetClient) or
/// [`BACnetServer`](bacnet_server::server::BACnetServer) owns its transport
/// and reads its own receive queue, so it is the lightest way to run one
/// role; a node is the way to run both on one address.
#[must_use = "a builder does nothing until build() or start()"]
pub struct NodeBuilder<L: LinkSpec> {
    pub(crate) link: L,
    // Boxed, as is the server's builder: a builder is moved by each setter,
    // and the frames of those moves land in whichever future builds the
    // node. Unboxed, they grew a caller's `poll` frame past what the
    // instruction count rows allow (#2617: +17 per request in a future
    // that only held two nodes, all of it stack probing).
    pub(crate) settings: Box<NodeSettings>,
    pub(crate) server: Option<Box<ServerBuilder<L::Transport>>>,
}

impl Node {
    /// A builder of a node over `link`: a
    /// [`BipLink`](bacnet_transport::link::BipLink), an
    /// [`MstpLink`](bacnet_transport::link::MstpLink), a BACnet/SC or
    /// B/IPv6 link, or [`Prebuilt`](bacnet_transport::link::Prebuilt) for a
    /// transport the caller built. The node's transport type is the link's.
    pub fn builder<L: LinkSpec>(link: L) -> NodeBuilder<L> {
        NodeBuilder {
            link,
            settings: Box::new(NodeSettings::new()),
            server: None,
        }
    }
}

impl<L: LinkSpec> NodeBuilder<L> {
    /// A builder with `settings` over `link`, for the endpoint builders.
    pub(crate) fn with_settings(link: L, settings: Box<NodeSettings>) -> Self {
        Self {
            link,
            settings,
            server: None,
        }
    }

    /// The node serves the Device `identity` describes, and can ask.
    ///
    /// The identity is the node's one set of device settings: its I-Am, its
    /// Device object and the limits of both roles (the largest APDU and the
    /// segmentation the client follows too). [`Node::start`] resolves its
    /// largest APDU against the link. Without a
    /// [`database`](Self::database) the node builds a stock one from it.
    ///
    /// The node runs a full server from its start: the standalone default,
    /// which lets peers write, or the one [`server`](Self::server) is given.
    /// Its Device lists the services the node's client executes whether or
    /// not [`Node::client`] is ever called (Clause 12.11.14).
    pub fn device(mut self, identity: DeviceIdentity) -> Self {
        self.settings.identity = Some(identity);
        self
    }

    /// The node has no Device: it answers no Who-Is and serves nothing, and
    /// [`Node::server`] is `None`. For a scanner or a monitor that must not
    /// appear as a device.
    ///
    /// Every setting that describes or serves a Device
    /// ([`database`](Self::database), [`server`](Self::server),
    /// [`device_storage_path`](Self::device_storage_path),
    /// [`registered_network_port`](Self::registered_network_port),
    /// [`source_audit_reporter`](Self::source_audit_reporter)) is refused
    /// beside it, as each would be taken and then do nothing.
    pub fn silent_client(mut self) -> Self {
        self.settings.silent = true;
        self
    }

    /// The objects the node serves. Their Device must be the identity's
    /// ([`device`](Self::device)); a refused build or start hands the
    /// database back in its [`StartError`].
    pub fn database(mut self, db: ObjectDatabase) -> Self {
        self.settings.database = Some(db);
        self
    }

    /// Keeps what peers write to the Device the node builds from its
    /// identity in the file at `path`, a relative one resolved against the
    /// current directory here (#2730), as a server builder's
    /// [`device_storage_path`](ServerBuilder::device_storage_path) does.
    /// Refused beside a [`database`](Self::database), whose Device brings
    /// its own storage.
    pub fn device_storage_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.settings.set_device_storage_path(path.into());
        self
    }

    /// Names the Network Port object, already in the identity and the
    /// database, that stands for the node's own B/IP or B/IPv6 link. The
    /// start reserves it and publishes the bound address before the server
    /// takes requests. Declaring a port in the identity does not register
    /// it.
    pub fn registered_network_port(mut self, oid: ObjectIdentifier) -> Self {
        self.settings.registered_network_port = Some(oid);
        self
    }

    /// The settings of the node's server: its policies, budgets, handlers,
    /// COV policy, device bindings and clock.
    ///
    /// Without this call the server is the standalone default, what
    /// [`BACnetServer::generic_builder`](bacnet_server::server::BACnetServer::generic_builder)
    /// builds: peers may write, create and delete, and time synchronization
    /// is accepted. Pass [`read_only_server`] for a node whose peers only
    /// read, discover and subscribe to COV.
    ///
    /// `builder` has no transport, database, registered Network Port or
    /// Device storage path of its own: each is the node's, and
    /// [`build`](Self::build) refuses a builder that has one. Beside a
    /// [`source_audit_reporter`](Self::source_audit_reporter) its policy
    /// must decide mutations and it has no Audit Reporters of its own.
    /// [`Node::start`] checks the rest of it against the link.
    ///
    /// Call [`map_transport`](Self::map_transport) first: a server builder
    /// is typed by the transport it will run on.
    pub fn server(mut self, builder: ServerBuilder<L::Transport>) -> Self {
        self.server = Some(Box::new(builder));
        self
    }

    /// The node's one set of request settings, which both roles use: the
    /// APDU timeout and retries of the client's requests and of the
    /// server's confirmed notifications, which the Device states as
    /// APDU_Timeout and Number_Of_APDU_Retries (Clauses 12.11.28 and
    /// 12.11.29), and the least time between the client's confirmed
    /// requests to one destination.
    ///
    /// A node with a Device takes its segment timeout from its identity:
    /// one set here must equal it.
    pub fn requests(mut self, settings: RequestSettings) -> Self {
        self.settings.requests = settings;
        self
    }

    /// The largest APDU a silent client accepts (default 480). A node with
    /// a Device takes its identity's and does not read this.
    pub fn max_apdu_length(mut self, len: u16) -> Self {
        self.settings.max_apdu_length = Some(len);
        self
    }

    /// Whether the node's client takes a Complex-ACK as the success of a
    /// service that is answered with a Simple-ACK, a write for one (default
    /// `false`: such an answer fails the request). For devices in the field
    /// that answer so; a Simple-ACK where data is due fails either way.
    pub fn accept_complex_ack_for_simple_services(mut self, accept: bool) -> Self {
        self.settings.accept_complex_ack_for_simple_services = accept;
        self
    }

    /// The bounded capacity of each of the node's ingress queues and of its
    /// egress channel (default 256). What finds a queue full is dropped and
    /// counted ([`Node::counters`]); a full queue never ends the node. Zero
    /// is refused.
    pub fn queue_capacity(mut self, capacity: usize) -> Self {
        self.settings.queue_capacity = capacity;
        self
    }

    /// Selects the node's one source Audit Reporter, an object in its
    /// [`database`](Self::database): what the node's client asks is then
    /// audited ([`Node::client`] lists the services).
    ///
    /// The node's server must decide mutations, so that no peer rewrites
    /// the audited Device's recipient unasked: pass a
    /// [`server`](Self::server) whose policy does, such as
    /// [`read_only_server`]; the standalone default is refused here.
    pub fn source_audit_reporter(mut self, reporter: ObjectIdentifier) -> Self {
        self.settings.source_audit_reporter = Some(reporter);
        self
    }

    /// Binds a Device to `peer`, a station on the node's link, for source
    /// Audit delivery to that Device: a socket address on B/IP, a VMAC on
    /// BACnet/SC or B/IPv6, a station number on MS/TP. Route data only:
    /// provision the recipient on the Device itself.
    ///
    /// [`build`](Self::build) refuses a peer that is no direct unicast
    /// destination on the link (the node's own address, a broadcast or
    /// group one) and a repeated or non-Device identifier. A link that
    /// knows its own address only once it has started
    /// ([`Prebuilt`](bacnet_transport::link::Prebuilt), B/IPv6) is checked
    /// as far as it is known, and again by the start.
    pub fn source_audit_device_binding(mut self, device: ObjectIdentifier, peer: L::Peer) -> Self {
        self.settings.bindings.push((device, L::peer_mac(&peer)));
        self
    }

    /// Binds a Device behind a router, on `network` at `mac` there, for
    /// source Audit delivery to that Device (#2371). `mac` is in the format
    /// of that network's link. Refused: network 0 or 65535, an empty MAC or
    /// one past 18 octets, and a repeated or non-Device identifier.
    pub fn source_audit_routed_device_binding(
        mut self,
        device: ObjectIdentifier,
        network: u16,
        mac: MacAddr,
    ) -> Self {
        self.settings.routed.push((device, network, mac, false));
        self
    }

    /// [`source_audit_routed_device_binding`](Self::source_audit_routed_device_binding)
    /// with the address marked one station (#2738): for a Device at an
    /// address that is a broadcast or group form on some links and a
    /// station on others.
    pub fn source_audit_routed_one_station_binding(
        mut self,
        device: ObjectIdentifier,
        network: u16,
        mac: MacAddr,
    ) -> Self {
        self.settings.routed.push((device, network, mac, true));
        self
    }

    /// Passes the link's transport through `wrap` once it is open, so the
    /// node, its client and its server have the type `U`: for an owner
    /// that keeps several kinds of link in one type, such as an enum over
    /// [`AnyTransport`](bacnet_transport::any::AnyTransport). The link's
    /// handles are taken before the wrap, so [`Node::link`] keeps them.
    /// `wrap` must pass every [`TransportPort`] call through to the
    /// transport it is given.
    ///
    /// Call it before [`server`](Self::server). A server builder given
    /// first is typed for the unwrapped transport and cannot follow; the
    /// call still compiles, and [`build`](Self::build) refuses it, naming
    /// the order.
    pub fn map_transport<U, F>(self, wrap: F) -> NodeBuilder<Mapped<L, F>>
    where
        U: TransportPort + 'static,
        F: FnOnce(L::Transport) -> U + Send,
    {
        let mut settings = self.settings;
        settings.mapped_after_server |= self.server.is_some();
        NodeBuilder {
            link: Mapped::new(self.link, wrap),
            settings,
            server: None,
        }
    }

    /// Checks the settings, opens the link and returns the unstarted node.
    ///
    /// Every refusal that needs no I/O comes here, before the link is
    /// opened: a builder given neither [`device`](Self::device) nor
    /// [`silent_client`](Self::silent_client), or both; a Device setting
    /// beside `silent_client`; the request settings and the queue capacity;
    /// the link's own settings and its agreement with the identity; source
    /// Audit bindings the link can't take; and what the server builder may
    /// not bring. Only a BACnet/SC hub link then touches the network: it
    /// dials.
    ///
    /// The two-step form is for a caller that needs the unstarted node: to
    /// subscribe to a BACnet/SC link's events ([`Node::link`]) before the
    /// first connection, or to keep the database through a start that is
    /// refused before the link starts.
    ///
    /// # Errors
    ///
    /// A [`StartError`], which hands back the [`database`](Self::database)
    /// as it was given. A refused setting is [`Error::InvalidConfig`]; a
    /// dial that fails is the dial's error.
    pub async fn build(self) -> Result<Node<L::Transport>, StartError> {
        let (link, server, prepared) = self.prepare()?;
        // The link reads the node's facts before it returns its future.
        let opening = link.open(prepared.link_node());
        match Box::pin(opening).await {
            Ok(open) => {
                let (transport, handles) = node_build::open_parts(open);
                prepared.finish(transport, handles, server)
            }
            Err(error) => Err(prepared.refused(error)),
        }
    }

    /// [`build`](Self::build), then [`Node::start`]: the running node.
    ///
    /// # Errors
    ///
    /// What either refuses. The [`StartError`] hands back the database
    /// whenever the node could let go of it: the one given, or the stock
    /// one a start built before a refusal that ended it. A start that
    /// fails after the link started hands it back with the start's changes
    /// undone, or not at all while another handle holds it.
    pub async fn start(self) -> Result<Node<L::Transport>, StartError> {
        let mut node = self.build().await?;
        let started = Box::pin(node.start()).await;
        match started {
            Ok(()) => Ok(node),
            Err(refused) => {
                let (error, database) = refused.into_parts();
                // The node goes with this call, so it gives the database
                // up by `into_database`'s rule: a start refused before its
                // link started left it ready, with the database as given;
                // one that failed later stopped it, and a database the
                // stop's hand-back kept (still shared then) comes back only
                // through another hand-back, with the start's changes
                // undone, never as it is.
                let database = match database {
                    Some(database) => Some(database),
                    None => node.into_database().await.ok(),
                };
                Err(start_refused(error, database))
            }
        }
    }
}
