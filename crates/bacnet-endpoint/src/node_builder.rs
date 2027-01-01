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
        let defaults = NodeConfig::default();
        Self {
            identity: None,
            silent: false,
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
    /// [`device_storage_path`](ServerBuilder::device_storage_path) does,
    /// with the same rules for a missing, damaged or unwritable file. The
    /// start builds that Device when no database was given. Refused beside
    /// a [`database`](Self::database), whose Device brings its own storage.
    /// A builder given to [`server`](Self::server) takes no path of its
    /// own: the node builds its Device. Peers write to it only through a
    /// server whose policy lets them; [`read_only_server`] lets none.
    pub fn device_storage_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.settings.set_device_storage_path(path.into());
        self
    }

    /// Names the Network Port object, already in the identity and the
    /// database, that stands for the node's own B/IP or B/IPv6 link, in
    /// whichever mode the transport runs (normal, foreign device or BBMD):
    /// an IPV4 port for B/IP, an IPV6 one for B/IPv6. Declaring a port in
    /// the identity does not register it.
    ///
    /// The start requires a matching concrete interface, identity entry and
    /// database snapshot, reserves the port, and publishes the actual
    /// address, UDP port and MAC (a B/IPv6 link's VMAC, from the served
    /// Device's instance, #2057) before the server takes requests.
    /// [`build`](Self::build) refuses it on any other kind of link, an
    /// MS/TP or BACnet/SC one among them, before the link is opened; a
    /// [`Prebuilt`](bacnet_transport::link::Prebuilt) transport that names
    /// no kind is refused by the start.
    ///
    /// ```no_run
    /// use std::net::Ipv6Addr;
    ///
    /// use bacnet_endpoint::link::Bip6Link;
    /// use bacnet_endpoint::{DeviceIdentity, Node};
    /// use bacnet_types::{enums::ObjectType, primitives::ObjectIdentifier};
    ///
    /// # async fn example() -> Result<(), bacnet_types::error::Error> {
    /// let identity = DeviceIdentity::new(1234, 42)?.with_bip6_port(1, 6, Ipv6Addr::LOCALHOST, 0)?;
    /// let port = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 1)?;
    /// // The VMAC comes from the Device instance (Clause H.7.2).
    /// let mut node = Node::builder(Bip6Link::new(Ipv6Addr::LOCALHOST, 0))
    ///     .device(identity)
    ///     .registered_network_port(port)
    ///     .start()
    ///     .await?; // Port 1 now serves the bound address and VMAC.
    /// node.stop().await?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn registered_network_port(mut self, oid: ObjectIdentifier) -> Self {
        self.settings.registered_network_port = Some(oid);
        self
    }

    /// The settings of the node's server: its policies, budgets, handlers,
    /// COV policy, device bindings and clock.
    ///
    /// A node with a Device always runs a full
    /// [`BACnetServer`](bacnet_server::server::BACnetServer) on its link:
    /// one transport, one address, one pool of invoke IDs, beside its
    /// client. Without this call it is the standalone default, what
    /// [`BACnetServer::generic_builder`](bacnet_server::server::BACnetServer::generic_builder)
    /// builds: peers may write, create and delete, and time synchronization
    /// is accepted. Pass [`read_only_server`] for a node whose peers only
    /// read, discover and subscribe to COV. The node owns the server;
    /// [`Node::server`] borrows it while the node runs, and [`Node::stop`]
    /// stops it first.
    ///
    /// It is the server a transport of its own gives, with every service,
    /// policy and counter that one has, and `builder`'s settings as given:
    /// its policies (a builder with none lets any peer write, create and
    /// delete, as a standalone server does; one from [`read_only_server`]
    /// lets none), budgets, handlers, COV policy, device bindings and clock
    /// zone. It serves the node's database, which the node hands it at
    /// start ([`database`](Self::database), or a stock one built from the
    /// identity).
    ///
    /// **One device.** The node has one set of device settings, and the
    /// server serves them as the node's Device:
    ///
    /// - the node's [`DeviceIdentity`], resolved to the link. A builder
    ///   identity that is not the default is compared with it as the link
    ///   serves both (after each is resolved to the link) and leaving out
    ///   the service list, which the full server builds itself: one that
    ///   differs otherwise is refused;
    /// - APDU_Timeout and Number_Of_APDU_Retries are those of the node's
    ///   [`requests`](Self::requests) (default 6 s and 3), which the client
    ///   uses and the server's confirmed notifications use too. A builder
    ///   that set other values, or a database whose Device declares others,
    ///   is refused; a Device that declares the object model's defaults
    ///   (6000 ms and 3, as one built from an identity does) is given the
    ///   node's;
    /// - Protocol_Services_Supported lists what the node's client executes
    ///   (I-Am, I-Have, both COV notifications) beside the server's
    ///   services (Clause 12.11.14);
    /// - Segmentation_Supported, Max_Segments_Accepted and
    ///   APDU_Segment_Timeout are the identity's, and both roles do what
    ///   they say: the server reassembles segmented requests and segments
    ///   its answers as the identity allows, and the [`Node::client`]
    ///   follows it too, reassembling a segmented COV notification of
    ///   either form when the identity receives segments (#2646);
    /// - a registered Network Port
    ///   ([`registered_network_port`](Self::registered_network_port)) is the
    ///   node's to reserve and publish, and the server serves it for
    ///   wildcard reads; written values take effect through the builder's
    ///   ReinitializeDevice handler.
    ///
    /// **Refused by [`build`](Self::build)**, before the link is opened,
    /// handing back the database: a builder with a transport, a database
    /// (give it to the node), a registered Network Port or a Device storage
    /// path (name either on the node) of its own; and, beside a
    /// [`source_audit_reporter`](Self::source_audit_reporter), a builder
    /// with Audit Reporters of its own (the Device has one Audit recipient)
    /// or one that decides no mutations: give it a policy whose
    /// [`decides_mutations`](bacnet_server::ServerPolicy::decides_mutations)
    /// is `true`, or [`MutationPolicy::DenyAll`](bacnet_server::mutation::MutationPolicy::DenyAll),
    /// so that no peer rewrites the Device's Audit_Notification_Recipient
    /// by default. `decides_mutations` is `true` unless a policy says
    /// otherwise, and so is `authorize_mutation`: a policy of your own that
    /// overrides neither passes this check and lets any peer rewrite the
    /// recipient. Decide the recipient write in `authorize_mutation`.
    ///
    /// **Refused by [`Node::start`]**, before the link starts, leaving the
    /// node ready to start again with its database: device settings that
    /// contradict the node's as above, and a builder whose settings a
    /// server's start would refuse, which the node checks as the server
    /// will get them (policies and budgets, device bindings, Audit
    /// Reporters and their routes, the Device's segment timeout).
    ///
    /// One check needs the started link, and comes after it: target Audit's
    /// recipient as the started link sees it, an Address that names this
    /// network by its number or a group address only the bound link
    /// reveals. Its refusal ends the node, and the start's [`StartError`]
    /// hands back the database (#2766).
    ///
    /// **Source Audit beside the server.** The node's source Audit sends its
    /// records through the server's pool of notifications, which completes
    /// and joins them; the server reports each ReinitializeDevice it
    /// accepts to the node's Reporter, which records it with its requester.
    /// A peer's write of the Device's Audit_Notification_Recipient that the
    /// policy allows is recorded with its requester as the source.
    ///
    /// **From the first request.** The server's seat is attached as the
    /// link starts, before its first request is classified, and the server
    /// takes what waits there once the node's start is done, so no request
    /// goes unanswered while the server builds. A start that fails after
    /// the server is built stops it; one cancelled there leaves it holding
    /// what waits, unanswered, until [`Node::stop`] or drop. A server build
    /// that fails ends the node, whose start hands the database back; one
    /// cancelled drops it.
    ///
    /// **Who answers what.** The server answers every confirmed request but
    /// a confirmed COV notification of either form, which is the client's;
    /// a ConfirmedEventNotification is the server's to acknowledge, and the
    /// client hears a copy. It hears every unconfirmed request (Who-Is
    /// among them), as the client does. While no [`Node::client`] is
    /// attached, the server answers a confirmed COV notification itself, as
    /// the client's default policy would (#3029): it acknowledges one that
    /// decodes, counts it in
    /// [`ServerSeatCounters::unclaimed_cov_notifications`](bacnet_endpoint_core::seat::ServerSeatCounters::unclaimed_cov_notifications)
    /// and drops it, and rejects one that doesn't as the client does. The
    /// Device lists the service either way. Once a client is attached, it
    /// takes them.
    ///
    /// **A server that falls behind.** The node never waits for it: what
    /// its seat's queue has no room for is dropped and counted in
    /// [`Node::counters`], and the client's traffic goes on. The queue is
    /// as deep as the node's request queue
    /// ([`queue_capacity`](Self::queue_capacity)). Unconfirmed requests
    /// fill at most half of it, confirmed requests all but its last
    /// quarter, and answers to the server's own requests all of it. Past
    /// the queue, the server's own admission
    /// ([`RequestAdmissionPolicy`](bacnet_server::server::RequestAdmissionPolicy))
    /// refuses work its handlers have no room for.
    ///
    /// **One pool of invoke IDs.** The server and the client lease from the
    /// node's one pool of 256, in which each role keeps a reserve the other
    /// can't take (#2617). The server always finds 64 for its confirmed
    /// notifications (COV, event and Audit, the source Audit's records
    /// among them) and the requests its runs make, and may hold 128; the
    /// client always finds 128 and may hold 192. Past its share, each piece
    /// of the server's work does what it does when the pool is empty: an
    /// event notification waits for an ID, a COV notification's
    /// subscription waits for an ID to come back and is then looked at
    /// again, an Audit record is counted lost or kept for a retry. A
    /// waiting event notification is passed over by the client only while
    /// the server holds its reserve or more. A client request refused an ID
    /// fails at once.
    ///
    /// **DeviceCommunicationControl binds the node.** The standard has it
    /// bind the whole device (Clause 16.1). While the server holds a
    /// DISABLE_INITIATION it accepted, the node initiates nothing but I-Am
    /// answers to Who-Is and audit notifications, and nothing is sent: the
    /// server holds its own requests and notifications, and its
    /// [`broadcast_i_am`](bacnet_server::server::BACnetServer::broadcast_i_am)
    /// fails with a SERVICES / COMMUNICATION_DISABLED [`Error::Remote`], as
    /// on a standalone server; the [`Node::client`]'s requests and
    /// unconfirmed sends and the node's own [`Node::broadcast_i_am`] fail
    /// with [`Error::InitiationDisabled`] and `sent: false`. A client
    /// request already waiting ends with `sent: true` when its retry falls
    /// due. Answers, and network-layer messages, still go. It ends when the
    /// control's duration runs out, on an ENABLE or an accepted WARMSTART
    /// or COLDSTART ReinitializeDevice, or when the server stops or is
    /// dropped. A client its operator started with
    /// [`ClientOptions::with_node_dcc_override`](bacnet_client::client::ClientOptions::with_node_dcc_override)
    /// keeps initiating; the node logs a warning then.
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
    /// requests to one destination (default 6 s, 3 and no pacing).
    ///
    /// The pacing interval is measured as
    /// [`ClientConfig::requests`](bacnet_client::client::ClientConfig::requests)
    /// says for `BACnetClient` (#1542). Only new confirmed requests wait: a
    /// retry keeps its request's turn, and replies, notifications and
    /// unconfirmed requests go at once. Stopping or dropping the node ends
    /// a wait at once with the shutdown error.
    ///
    /// A node with a Device takes its segment timeout from its identity:
    /// one set here must equal it. A silent client uses the one set here,
    /// or its APDU timeout. [`build`](Self::build) refuses what
    /// [`RequestSettings::validate`] refuses.
    pub fn requests(mut self, settings: RequestSettings) -> Self {
        self.settings.requests = settings;
        self
    }

    /// The largest APDU a silent client accepts (default 480).
    /// [`build`](Self::build) refuses one below 50, the least any request
    /// can state, and refuses this on a node with a Device, which takes its
    /// identity's ([`DeviceIdentity::with_max_apdu`]).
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

    /// The bounded capacity of each of the node's ingress queues (requests,
    /// answers, policy outcomes) and of its egress channel (default 256, as
    /// deep as the network layer's own receive queue in front of them).
    /// Zero is refused.
    ///
    /// What finds a queue full is dropped and counted by class
    /// ([`Node::counters`]); a full queue never ends the node (#2635). Each
    /// queue keeps a reserve, a quarter of it and at least one slot from a
    /// capacity of two up: unconfirmed requests may not take the request
    /// queue's, which stays for confirmed requests, and answers no lease
    /// holds may not take the answer queue's, which stays for answers to
    /// the node's own requests. A capacity of 1 keeps no reserve, so there
    /// one Who-Is can shut out a confirmed request. Under a flood of stray
    /// answers, then, the node's own answers keep 64 slots at the default
    /// capacity, and 4 at 16. A [`Node::client`]'s answers don't use this
    /// queue but its seat's, which has tiers of its own.
    ///
    /// A queued item takes a slot of at most 192 octets (176 to 184 on a
    /// 64-bit target today) plus its NPDU or APDU (B/IP copies each NPDU to
    /// its own size; at most about 1.5 KB). At the default the four queues
    /// hold at most about 1.7 MB together, and a request queue full of
    /// I-Ams about 50 KB. Tokio allocates slots in blocks of 32 as a queue
    /// first fills, so an idle node holds next to none of it.
    ///
    /// A request that finds no room gets no answer, and an answer that
    /// finds none ends its request by timeout: peers and clients with long
    /// APDU timeouts or no retries pay one timeout for each. Raise this
    /// capacity, and the retries of [`requests`](Self::requests), where
    /// bursts are expected.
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
    ///
    /// The built-in Device must have a typed Audit recipient provision, even
    /// at Audit_Level NONE. Device choices use the builder's route bindings
    /// ([`source_audit_device_binding`](Self::source_audit_device_binding)
    /// and the routed ones); direct Address choices need no binding. On a
    /// router's application port a link address names no station of any one
    /// network: a provisioned one is refused at build, and a write of one at
    /// run time is refused.
    /// Monitored_Objects must be absent. A standalone `BACnetClient` reports
    /// no source Audit.
    ///
    /// [`Node::start`] requires a concrete built-in local Device
    /// ([`ObjectDatabase::local_device`]: the lowest instance when the
    /// database holds several, which the start requires to be the
    /// identity's) and one selected Reporter capability with no
    /// conflicting source Reporter. Those checks change no source flags and
    /// leave the node ready to start again; a failure after the link has
    /// started joins the start's cleanup. A start that succeeds installs
    /// the Device recipient's mutation owner and the source projection
    /// without sending traffic. Device and Reporter membership is protected
    /// until the owned frames quiesce, and the private adapter forwards the
    /// original object's behavior once it is sealed or released.
    ///
    /// ```compile_fail,E0603
    /// use bacnet_endpoint::node::source_reporter::SourceReporter;
    /// ```
    ///
    /// ```no_run
    /// use std::net::{Ipv4Addr, SocketAddrV4};
    ///
    /// use bacnet_endpoint::link::BipLink;
    /// use bacnet_endpoint::{DeviceIdentity, Node, read_only_server};
    /// use bacnet_objects::{audit::AuditReporterObject, traits::BACnetObject};
    /// use bacnet_types::{constructed::BACnetRecipient, enums::ObjectType, primitives::ObjectIdentifier};
    ///
    /// # async fn example() -> Result<(), bacnet_types::error::Error> {
    /// let identity = DeviceIdentity::new(123, 42)?;
    /// let mut db = identity.build_database()?;
    /// let logger = ObjectIdentifier::new(ObjectType::DEVICE, 999)?;
    /// db.get_mut(&identity.device_oid()).unwrap().device_authority().unwrap()
    ///     .provision_audit_recipient(BACnetRecipient::Device(logger))?;
    /// let reporter = AuditReporterObject::new(1, "Source configuration")?;
    /// let reporter_oid = reporter.object_identifier();
    /// db.add(Box::new(reporter))?;
    /// let mut node = Node::builder(BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST))
    ///     .device(identity)
    ///     .database(db)
    ///     .server(read_only_server())
    ///     .source_audit_reporter(reporter_oid)
    ///     .source_audit_device_binding(logger, SocketAddrV4::new(Ipv4Addr::LOCALHOST, 47808))
    ///     .start()
    ///     .await?; // The start sends no audit traffic.
    /// node.stop().await?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn source_audit_reporter(mut self, reporter: ObjectIdentifier) -> Self {
        self.settings.source_audit_reporter = Some(reporter);
        self
    }

    /// Binds a Device to `peer`, a station on the node's link, for source
    /// Audit delivery to that Device: a socket address on B/IP, a VMAC on
    /// BACnet/SC or B/IPv6, a station number on MS/TP. Route data only:
    /// provision the recipient on the Device itself. Several bindings may
    /// resolve the old and the new Device choice.
    ///
    /// [`build`](Self::build) refuses a binding without a
    /// [`source_audit_reporter`](Self::source_audit_reporter), which it
    /// would only route for, a peer that is no direct unicast destination
    /// on the link (the node's own address, a broadcast or group one, SC's
    /// all-zero VMAC) and a repeated or non-Device identifier, with
    /// SERVICES / SERVICE_REQUEST_DENIED for the peer and an error naming
    /// the Device otherwise. A link that knows its own address only once it
    /// has started ([`Prebuilt`](bacnet_transport::link::Prebuilt),
    /// B/IPv6) is checked as far as it is known, and again by the start: a
    /// B/IPv6 binding to the node's own VMAC starts, and the Reporter reads
    /// CONFIGURATION_ERROR. On a router's application port every such
    /// binding is refused with [`Error::InvalidConfig`], since the port is
    /// on each of the router's networks: bind the Device by its network
    /// with
    /// [`source_audit_routed_device_binding`](Self::source_audit_routed_device_binding).
    pub fn source_audit_device_binding(mut self, device: ObjectIdentifier, peer: L::Peer) -> Self {
        self.settings.bindings.push((device, L::peer_mac(&peer)));
        self
    }

    /// Binds a Device behind a router, on `network` at `mac` there, for
    /// source Audit delivery to that Device (#2371), on any link, IPv4 B/IP
    /// included. Its records go with DNET/DADR through the router that
    /// reaches `network`, which the node learns only from its own router
    /// query (Who-Is-Router-To-Network), when the same one router alone
    /// answers two of its queries a minute apart (#2831); until then they
    /// go with the link's broadcast MAC (Clause 6.5.3). A delivery through
    /// that router that is lost forgets nothing: it starts the node's check
    /// of the router, and two checks a minute apart replace it. A confirmed
    /// record's answer comes back through the router, naming `network` and
    /// `mac` as its source. A failed delivery counts and sets the
    /// Reporter's Reliability as a direct one does. Once the node's own
    /// network number is `network`, the binding is a direct one to `mac` on
    /// the link, by the link's unicast rule.
    ///
    /// `mac` is in the format of `network`'s link, which may differ from
    /// this one's, so only its length is checked: 1 to 18 octets, what a
    /// DADR carries. [`build`](Self::build) refuses network 0 (an address's
    /// name for the local network), the global network 65535, an empty or
    /// longer MAC, a non-Device or wildcard identifier, a Device bound
    /// twice, here or by
    /// [`source_audit_device_binding`](Self::source_audit_device_binding),
    /// and a binding without a
    /// [`source_audit_reporter`](Self::source_audit_reporter). Route data
    /// only: provision the recipient on the Device itself.
    ///
    /// A `mac` that is a broadcast or group form on its network (the one
    /// octet `0xFF`, two octets starting `0x00` or `0xFF`, three of `0xFF`,
    /// or six starting `FF:FF:FF:FF`; [`bacnet_npdu::RemoteBroadcast`]) is
    /// taken, with a warning at start: a Reporter sending unconfirmed
    /// records reaches it, one sending confirmed records has no route to it
    /// (#2732). Where that address is one station on its network, bind it
    /// with
    /// [`source_audit_routed_one_station_binding`](Self::source_audit_routed_one_station_binding)
    /// instead.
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
    /// with the address marked one station (#2738): an explicit opt-in for
    /// a Device at an address that is a broadcast or group form on some
    /// links and a station on others. A Reporter sending confirmed records
    /// then reaches the one octet `0xFF` (station 255 on ARCNET) and two
    /// octets starting `0x00` or `0xFF` (a gateway's virtual network
    /// numbering its stations in two octets), but not `0x0000` or `0xFFFF`;
    /// three and six octets are judged as unmarked
    /// ([`bacnet_npdu::RemoteBroadcast`] has the table). The mark only
    /// lifts: the one octet `0x00` has a confirmed route either way, and an
    /// ARCNET network's broadcast there is not caught.
    /// [`build`](Self::build) refuses what it refuses of an unmarked
    /// binding.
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
    /// dials, after the stored set of the node's BACnet/SC port, read from
    /// the storage the [`server`](Self::server) builder was given
    /// ([`sc_port_persistence`](ServerBuilder::sc_port_persistence)), is in
    /// force on it (#2852). A set that can't be read or is refused refuses
    /// the build before any connection, and so does a claim of protocol
    /// revision 24 without what it needs there: that storage, the server
    /// builder's ReinitializeDevice handler, a link that reconnects and
    /// whose timers are whole seconds, one operational certificate with at
    /// most two CA certificates, and a key that can sign the port's signing
    /// request.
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
        if let Err(error) = Box::pin(prepared.restore_sc_port(&link, server.as_deref())).await {
            return Err(prepared.refused(error));
        }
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
