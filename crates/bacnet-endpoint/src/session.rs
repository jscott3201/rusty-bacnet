//! The node: one owner of a link, with one ingress and a shared coordinator.
//!
//! [`Node`] is the type; [`NodeBuilder`] makes one over a link spec
//! ([`Node::builder`]), the only way to make one (#2617).
//!
//! Lifecycle lives here ONLY: the session's client and server stop with it,
//! and neither can stop the link.
//!
//! # Lifecycle
//!
//! [`NodeBuilder::build`] owns the link's transport without starting it.
//! The owner drives [`start`](Node::start) once, then
//! [`stop`](Node::stop) once; both take `&mut self` so only the
//! owner can drive them. `Drop` aborts dispatch/ingress/role work without
//! orphaning, but `stop()` remains the graceful path that joins termination
//! and reports the [`SessionExit`].
//!
//! # Cancellation and drop
//!
//! The session's client ([`client`](Node::client)) is a
//! [`BACnetClient`](bacnet_client::client::BACnetClient): a request whose
//! caller goes away is cancelled and its invoke ID released, as on any
//! client. A source-audited request is the session's once it is admitted,
//! before anything is sent, so dropping its caller does not cancel it.
//! `stop()` stops the server first, whose own stop settles its
//! objects' saves, or hands that to a task while the database is held (see
//! [`stop`](Node::stop)), then seals admission, joins dispatch
//! and owned workers, and stops ingress. Undelivered audit records may be
//! lost on shutdown. A client kept past the stop, or past the session's
//! drop, fails each call. A drop ends the link too, the client still alive
//! or not (#2617): it aborts the transport, which lets go of its sockets
//! without a goodbye and without waiting.
//!
//! The session keeps its object database through `stop()` and lets go of it
//! when it drops; a start refused once the link has started hands it back
//! instead ([`start`](Node::start), #2766). Every holder of the
//! database (the session, its server, the source Audit runtime and the
//! session's tasks) lets go through
//! [`drop_database_off_runtime`], so whichever goes last, in async code the
//! objects and any durable saves they wait for drop on Tokio's blocking pool,
//! not on a runtime worker (#1561).
//!
//! ```compile_fail,E0596
//! // Lifecycle is owner-exclusive: `stop` takes `&mut self`, so a shared
//! // borrow cannot drive shutdown.
//! # use bacnet_transport::loopback::LoopbackTransport;
//! # use bacnet_endpoint::Node;
//! # fn forbidden(session: &Node<LoopbackTransport>) {
//! session.stop();
//! # }
//! ```
//!
//! # Thread safety
//!
//! [`Node`] is `Send` when its transport is `Send`: the dispatch
//! task, channels, and shared counters are all `Send`-owned. Shared `&self`
//! borrows (`client`, `server`, counters, `broadcast_i_am`) are safe because
//! lifecycle mutation is owner-exclusive (`&mut`) or via atomics and short
//! synchronous locks.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use bacnet_client::client::ClientConfig;
use bacnet_encoding::apdu::Apdu;
use bacnet_endpoint_core::coordinator::{
    AdmissionOutcome, CoordinatorError, LeaseOwner, OutboundTransactionCoordinator,
};
use bacnet_endpoint_core::endpoint_ingress::{EndpointIngress, PolicyOutcome, PolicyReason};
use bacnet_network::layer::ReceivedApdu;
use bacnet_network::network_number::LocalNetworkNumber;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::traits::BACnetObject;
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::error::{self, Error, Refusal};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
pub use bacnet_types::request_settings::RequestSettings;
use bacnet_types::sync::MutexExt;
use tokio::sync::{RwLock, mpsc, oneshot};
use tokio::task::JoinHandle;

#[path = "node_build.rs"]
mod node_build;
#[path = "node_builder.rs"]
mod node_builder;
pub use node_builder::NodeBuilder;
#[path = "node_counters.rs"]
mod node_counters;
pub use node_counters::NodeCounters;
#[path = "source_profile.rs"]
mod source_profile;
pub(crate) use source_profile::RoutedBindings;
#[path = "session_seat.rs"]
mod seat;
#[path = "session_server_seat.rs"]
mod server_seat;
pub use server_seat::read_only_server;
#[path = "source_reporter.rs"]
pub(crate) mod source_reporter;
#[path = "session_start.rs"]
mod startup;

mod frame_observation;
#[path = "registered_port.rs"]
mod registered_port;

/// The refusal [`NodeBuilder::build`] and [`Node::start`] return,
/// which hands back the object database (#2766). It is the server
/// builders' type, re-exported so a caller need not name `bacnet_server`.
pub use bacnet_server::server::StartError;
use bacnet_server::server::{
    __endpoint_NotificationTransactions as NotificationTransactions,
    __endpoint_start_refused as start_refused, drop_database_off_runtime,
};

/// How many runtime turns a refused start waits, after its cleanup, for
/// work it began to let go of the database (#2766).
const HAND_BACK_TURNS: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lifecycle {
    Ready = 0,
    Running = 1,
    Stopped = 2,
    Stopping = 3,
}

/// The invoke IDs a node's pool keeps for the client and for the server
/// (#2617): each role the node runs keeps a reserve the other can't take,
/// [`REQUESTER_RESERVE`] (128) for the client and, on a node with a Device
/// (`serves`), [`NOTIFICATION_RESERVE`] (64) for the server's confirmed
/// notifications and its runs' requests. Beyond its reserve either borrows
/// what the other's doesn't keep, so a silent client may take the whole
/// pool, and with both roles the client holds at most 192 and the server
/// 128. A client request refused an ID fails at once; the server's work
/// waits for one.
///
/// [`REQUESTER_RESERVE`]: bacnet_endpoint_core::coordinator::REQUESTER_RESERVE
/// [`NOTIFICATION_RESERVE`]: bacnet_endpoint_core::coordinator::NOTIFICATION_RESERVE
fn invoke_id_reserves(serves: bool) -> (usize, usize) {
    use bacnet_endpoint_core::coordinator::{NOTIFICATION_RESERVE, REQUESTER_RESERVE};
    (
        REQUESTER_RESERVE,
        if serves { NOTIFICATION_RESERVE } else { 0 },
    )
}

/// A node's tuning, from its builder ([`NodeBuilder::queue_capacity`],
/// [`NodeBuilder::requests`], [`NodeBuilder::max_apdu_length`] and
/// [`NodeBuilder::accept_complex_ack_for_simple_services`]), checked by
/// [`NodeBuilder::build`].
#[derive(Clone, Debug)]
pub(crate) struct NodeConfig {
    /// The bounded capacity of each ingress queue and of the egress
    /// channel.
    pub(crate) queue_capacity: usize,
    /// How the node's requests wait, which the client and the server both
    /// use.
    pub(crate) requests: RequestSettings,
    /// The client's largest APDU: 480 by default, the identity's once one
    /// is composed, resolved against the link at start.
    pub(crate) max_apdu_length: u16,
    /// Whether the client takes a Complex-ACK for a service acknowledged
    /// with a Simple-ACK as a success, as
    /// [`ClientConfig::accept_complex_ack_for_simple_services`] says for
    /// `BACnetClient` (#2721).
    pub(crate) accept_complex_ack_for_simple_services: bool,
}

impl Default for NodeConfig {
    fn default() -> Self {
        Self {
            queue_capacity: 256,
            requests: RequestSettings::new(),
            max_apdu_length: 480,
            accept_complex_ack_for_simple_services: false,
        }
    }
}

/// Snapshot of policy-outcome ownership (session-owned, bounded).
///
/// The session counts every classifier/policy outcome instead of dropping it
/// silently, and ingress counts by class what a full queue had no room for
/// (#2635). Sampled via [`policy_counters`](Node::policy_counters).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PolicyCountersSnapshot {
    /// Ingress classifier outcomes owned by the session.
    pub ingress_policy: u64,
    /// Inbound requests with no server role (client-only).
    pub no_server_role: u64,
    /// Answers that matched a lease whose role was not there to take them,
    /// such as one for a client that has just gone; the lease is released.
    /// The session's own queue sees an answer only when no seat takes it.
    pub no_client_role: u64,
    /// Terminal responses no lease claimed (unknown/peer/service/policy).
    pub unclaimed_terminal: u64,
    /// Unconfirmed requests past their share of the full request queue
    /// (see [`NodeBuilder::queue_capacity`]).
    pub unconfirmed_full_drops: u64,
    /// Confirmed requests for the session's own roles that its full request
    /// queue had no room for; none was answered, and the requester's retry
    /// is its recovery. One for the client (its COV notification, or any
    /// on a silent client) that the client's seat refuses is
    /// counted in [`client_seat_counters`](Node::client_seat_counters)
    /// instead.
    pub confirmed_full_drops: u64,
    /// Answers and segments the full answer queue had no room for; an
    /// answer to the session's own request then ends by its timeout.
    pub answer_full_drops: u64,
    /// Refused APDUs (malformed, unknown PDU type, a confirmed request from
    /// a group address) the full policy queue had no room for.
    pub policy_full_drops: u64,
}

struct PolicyCounters {
    ingress_policy: u64,
    no_server_role: u64,
    no_client_role: u64,
    unclaimed_terminal: u64,
}

struct SessionShared {
    /// A short synchronous lock, never held across an await, so sampling
    /// never waits on the dispatch task. A Tokio mutex here went to a
    /// sampler that was not polled again, and the dispatch task then waited
    /// for it for good (#2759).
    counters: std::sync::Mutex<PolicyCounters>,
}

impl SessionShared {
    fn counters(&self) -> std::sync::MutexGuard<'_, PolicyCounters> {
        self.counters.locked()
    }
}

/// One node on one link: a device that serves and asks on one address, or
/// a silent client. [`NodeBuilder`] makes one ([`Node::builder`]).
///
/// Owns ONE [`EndpointIngress`], the shared [`OutboundTransactionCoordinator`],
/// its server and its client's seat, policy-outcome ownership, timers,
/// egress and termination. Start-once/stop-once; `Drop` aborts without
/// orphaning.
///
/// A [`DeviceIdentity`](crate::identity::DeviceIdentity) is the single
/// source for I-Am + Device readback + role limits when composed via
/// [`NodeBuilder::device`]. A silent client
/// ([`NodeBuilder::silent_client`]) has none and keeps the 480 default of
/// [`NodeBuilder::max_apdu_length`] unless told otherwise.
///
/// ```no_run
/// use bacnet_endpoint::link::Prebuilt;
/// use bacnet_endpoint::{DeviceIdentity, Node};
/// use bacnet_transport::loopback::LoopbackTransport;
///
/// # #[tokio::main]
/// # async fn main() -> Result<(), bacnet_types::error::Error> {
/// let (transport, _peer) = LoopbackTransport::pair(vec![0x01], vec![0x02]);
/// let mut node = Node::builder(Prebuilt::new(transport))
///     .device(DeviceIdentity::new(1001, 42)?)
///     .start()
///     .await?;
/// assert!(node.is_running());
/// node.stop().await?;
/// # Ok(())
/// # }
/// ```
///
/// `T` defaults to [`AnyTransport`](bacnet_transport::any::AnyTransport), so
/// `Node` alone names a node over any built-in transport; `Node<BipTransport>`
/// and the like name one over a concrete transport, as the builders return.
pub struct Node<T: TransportPort + 'static = bacnet_transport::any::AnyTransport> {
    shared: Arc<SessionShared>,
    coordinator: Arc<OutboundTransactionCoordinator>,
    ingress: Option<EndpointIngress<T>>,
    /// The source Audit's pool of notifications on a session with no
    /// server; beside a server, its pool is the server's.
    notifications: Option<Arc<NotificationTransactions>>,
    /// The full server's builder until start ([`NodeBuilder::server`], or
    /// the standalone default), then the server until stop (#2617), and
    /// the error its stop gave.
    server_builder: Option<bacnet_server::server::ServerBuilder<T>>,
    server: Option<bacnet_server::server::BACnetServer<T>>,
    server_stop_error: Option<Error>,
    /// Held while a start that built the server is unfinished: the server
    /// takes no request until it goes, at the start's end or at stop.
    server_gate: Option<oneshot::Sender<()>>,
    dispatch_task: Option<JoinHandle<SessionExit>>,
    network_number_task: Option<JoinHandle<()>>,
    /// The checks of the routed source Audit bindings' routers (#2831).
    router_task: Option<JoinHandle<()>>,
    cancel_tx: Option<oneshot::Sender<()>>,
    lifecycle: AtomicU8,
    /// The node was given a Device: it runs a server beside its client,
    /// and its pool keeps a reserve for each. `false` on a silent client.
    serves: bool,
    #[allow(dead_code)]
    config: NodeConfig,
    client_config: ClientConfig,
    database: Option<Arc<RwLock<ObjectDatabase>>>,
    /// Marks the database as served while the session runs, which fixes
    /// its claimed Protocol_Revision (#2846); a server role holds its own.
    serving: Option<bacnet_objects::database::ServingInternal>,
    /// Where the Device the session builds keeps what peers write to it
    /// ([`NodeBuilder::device_storage_path`], #2730).
    device_storage_path: Option<std::path::PathBuf>,
    source_audit_reporter: Option<ObjectIdentifier>,
    source_audit: Option<Arc<crate::source_audit::SourceAudit>>,
    pub(crate) source_audit_bindings: Vec<(ObjectIdentifier, std::net::SocketAddrV4)>,
    pub(crate) source_audit_link_bindings: Vec<(ObjectIdentifier, bacnet_types::MacAddr)>,
    pub(crate) source_audit_routed_bindings: RoutedBindings,
    source_recipient: Option<Arc<crate::source_audit::recipient::SourceRecipient>>,
    stop_exit: Option<Result<SessionExit, Error>>,
    ingress_stopped: bool,
    identity: Option<crate::identity::DeviceIdentity>,
    local_receive_capacity: u16,
    /// The link's kind, or each link of the router ports a router's
    /// application port stands on, which limit the Protocol_Revision a
    /// device on them may claim (#2846).
    data_links: Vec<bacnet_types::data_link::DataLink>,
    /// The link's VMAC when the link is BACnet/SC itself, which the
    /// identity's BACnet/SC ports must carry (#2852).
    sc_vmac: Option<bacnet_types::MacAddr>,
    bip_local_address: Option<std::net::SocketAddrV4>,
    registered_network_port: Option<ObjectIdentifier>,
    registered_port_lease: std::sync::Weak<()>,
    egress: Option<bacnet_endpoint_core::endpoint_ingress::EndpointEgress>,
    /// What the link gave beside its transport as it was opened: a B/IP
    /// link's BVLC status and table reader, the frame tap, MS/TP's
    /// counters, the BACnet/SC link monitor. Empty for a transport that
    /// came with none.
    link: bacnet_transport::link::LinkHandles,
}

/// Terminal state of the session dispatch task.
///
/// Returned by [`stop`](Node::stop): either an explicit stop won
/// the race, or all dispatch receivers closed, as they do when the ingress
/// classifier ends (its input closed).
#[derive(Debug)]
pub enum SessionExit {
    /// Explicit `stop()` won the race.
    Cancelled,
    /// Dispatch receivers all closed.
    ReceiversClosed,
}

impl<T: TransportPort + 'static> Node<T> {
    /// The unstarted node over `transport`, with the handles its link gave:
    /// what [`NodeBuilder`] composes once its checks have passed. `serves`
    /// for a node with a Device, whose server runs beside its client.
    fn compose(
        transport: T,
        handles: bacnet_transport::link::LinkHandles,
        serves: bool,
        config: NodeConfig,
    ) -> Self {
        let (requester, notification) = invoke_id_reserves(serves);
        let coordinator = Arc::new(OutboundTransactionCoordinator::with_reserves(
            requester,
            notification,
        ));
        let client_config = ClientConfig {
            requests: config.requests,
            max_apdu_length: config.max_apdu_length,
            accept_complex_ack_for_simple_services: config.accept_complex_ack_for_simple_services,
            ..ClientConfig::default()
        };
        let local_receive_capacity = transport.local_receive_apdu_capacity();
        let data_links = transport
            .data_link()
            .into_iter()
            .chain(transport.attached_data_links().iter().copied())
            .collect();
        let sc_vmac = (transport.data_link() == Some(bacnet_types::data_link::DataLink::Sc))
            .then(|| bacnet_types::MacAddr::from_slice(transport.local_mac()));
        // Answers to the session's own leases come before answers no lease
        // holds when the answer queue runs short (#2635).
        let ingress = EndpointIngress::new(transport, config.queue_capacity)
            .with_coordinator(Arc::clone(&coordinator));
        Self {
            local_receive_capacity,
            data_links,
            sc_vmac,
            shared: Arc::new(SessionShared {
                counters: std::sync::Mutex::new(PolicyCounters {
                    ingress_policy: 0,
                    no_server_role: 0,
                    no_client_role: 0,
                    unclaimed_terminal: 0,
                }),
            }),
            coordinator,
            ingress: Some(ingress),
            notifications: None,
            server_builder: None,
            server: None,
            server_stop_error: None,
            server_gate: None,
            dispatch_task: None,
            network_number_task: None,
            router_task: None,
            cancel_tx: None,
            lifecycle: AtomicU8::new(Lifecycle::Ready as u8),
            serves,
            config,
            client_config,
            database: None,
            serving: None,
            device_storage_path: None,
            source_audit_reporter: None,
            source_audit: None,
            source_audit_bindings: Vec::new(),
            source_audit_link_bindings: Vec::new(),
            source_audit_routed_bindings: Vec::new(),
            source_recipient: None,
            stop_exit: None,
            ingress_stopped: false,
            identity: None,
            bip_local_address: None,
            registered_network_port: None,
            registered_port_lease: std::sync::Weak::new(),
            egress: None,
            link: handles,
        }
    }

    /// Composes the single Device identity, at the build: it overrides the
    /// 480 default of the client's largest APDU, and the client follows the
    /// identity's segmentation (see [`client`](Self::client)); timers and
    /// retries stay the node's request settings. The start resolves the
    /// ceiling against the owned link. An absent database requests stock
    /// generation; a database given is preserved and its selected Device
    /// must match the resolved identity.
    fn set_identity(&mut self, identity: crate::identity::DeviceIdentity) {
        self.client_config.max_apdu_length = identity.max_apdu_length();
        self.config.max_apdu_length = identity.max_apdu_length();
        crate::identity::apply_segmentation(&identity, &mut self.client_config);
        self.identity = Some(identity);
    }

    /// Starts ingress, roles and the single dispatch consumer once.
    ///
    /// Start-once: a second call returns [`Error::State`] with
    /// [`AlreadyStarted`](bacnet_types::error::Lifecycle::AlreadyStarted)
    /// without binding again. Takes `&mut self` so only the owner can start.
    /// Source-profile validation runs before lifecycle consumption or ingress
    /// startup; its errors leave the session ready for correction and retry.
    /// Profile initialization errors after ingress starts cancel and join ingress
    /// before returning, leaving the session terminal. Canceling that cleanup
    /// leaves a stopping session whose teardown can resume with [`stop`](Self::stop).
    ///
    /// A refusal is a [`StartError`], which `?` turns into [`Error`]. One
    /// that ends the session, once the link has started (a link that won't
    /// start, a registered Network Port it can't publish, a server build or
    /// a source Audit installation the started link refuses), hands back
    /// the database (#2766): the one [`NodeBuilder::database`] gave, or the
    /// stock one the start built from the identity. The
    /// session's cleanup has let go of every other handle on it by then, a
    /// server the start built included. It comes back with what a start
    /// sets and the next start sets again:
    ///
    /// - the identity's Device bound as the local Device;
    /// - a registered Network Port the start published put back as it was
    ///   configured, so the next start reserves it again;
    /// - a source Audit Reporter the start installed taken out again;
    /// - once the start gave it to its server, what [`StartError`] lists for
    ///   a server's start on a seat, with the outputs that start drove
    ///   released: a Load Control's application is told to stop, and the
    ///   object keeps its request.
    ///
    /// A refusal after the server was built (a source Audit installation
    /// the started link refuses) comes once that server has run, until the
    /// cleanup stopped it, with its requests held for the start's end. Its
    /// periodic work may have had its first pass by then, and the database
    /// keeps what that pass did, as a server's start and stop leave it: a
    /// Schedule's value written to its Present_Value and the properties it
    /// references, a Trend Log's records, the event transitions a first
    /// sweep confirmed, whose notifications went out on the link.
    ///
    /// [`can_start`](Self::can_start) tells what a refusal without a
    /// database means. `true`: it came before the link started, and the
    /// session keeps the database, ready to correct and start again.
    /// `false`: the session had already started, or this start ended it
    /// while something it began still held the database a few runtime
    /// turns after its cleanup; the session keeps the database then too,
    /// and lets go of it off the runtime as it drops. A start cancelled
    /// after the link started also leaves the database with the session.
    pub async fn start(&mut self) -> Result<(), StartError> {
        let kept = |error| start_refused(error, None);
        let again = || {
            kept(Error::state(
                error::Lifecycle::AlreadyStarted,
                "endpoint session cannot be started more than once",
            ))
        };
        if self.lifecycle.load(Ordering::Acquire) != Lifecycle::Ready as u8 {
            return Err(again());
        }
        let source_routes = self.prepare_start().await.map_err(kept)?;
        // The preflight marked the database served, under the guard that
        // bound its Device (#2846): a start cancelled at any later point
        // leaves a running session that holds the mark. A refusal below
        // lets go of it.
        if self.lifecycle.compare_exchange(
            Lifecycle::Ready as u8,
            Lifecycle::Running as u8,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) != Ok(Lifecycle::Ready as u8)
        {
            self.serving = None;
            return Err(again());
        }
        if let Err(error) = self.start_link(source_routes).await {
            // Keep cleanup ownership in self before awaiting. Cancellation leaves
            // Stopping plus intact joins; stop/Drop can still finish teardown.
            let _ = self.stop().await;
            self.serving = None;
            return Err(start_refused(error, self.hand_back_database().await));
        }
        Ok(())
    }

    /// Whether [`start`](Self::start) may run: before the first start, and
    /// after a start refused before its link started, which leaves the
    /// session ready to correct and start again. `false` once a start has
    /// begun the link, through stop and after it, so after a refused start
    /// it tells a refusal the session can retry from one that ended it
    /// (#2766).
    pub fn can_start(&self) -> bool {
        self.lifecycle.load(Ordering::Acquire) == Lifecycle::Ready as u8
    }

    /// The database of a start the session's stop has just ended (#2766):
    /// once every other handle has gone, it comes out of its lock with what
    /// the start began undone. The stop has joined the session's own work,
    /// so it waits at most [`HAND_BACK_TURNS`] runtime turns for anything
    /// that still holds a handle; a handle shared past them stays with the
    /// session, which lets go of it off the runtime as it drops. The
    /// database stays in the session until it is taken, so a start
    /// cancelled here leaves it there too.
    async fn hand_back_database(&mut self) -> Option<ObjectDatabase> {
        for _ in 0..HAND_BACK_TURNS {
            if self
                .database
                .as_ref()
                .is_none_or(|db| Arc::strong_count(db) == 1)
            {
                break;
            }
            tokio::task::yield_now().await;
        }
        let db = self.database.take()?;
        match Arc::try_unwrap(db) {
            Ok(db) => {
                let mut db = db.into_inner();
                db.undo_refused_start_internal();
                Some(db)
            }
            Err(shared) => {
                self.database = Some(shared);
                None
            }
        }
    }

    /// Stops dispatch, roles and ingress once; joins termination.
    ///
    /// Returns the dispatch [`SessionExit`]. A canceled stop retains its joins
    /// and sealed membership protection; a later call finishes teardown. Calling before
    /// `start()` returns [`Error::State`] with
    /// [`NotRunning`](bacnet_types::error::Lifecycle::NotRunning), and once
    /// stopped with [`Closed`](bacnet_types::error::Lifecycle::Closed). Takes
    /// `&mut self` so only the owner can stop.
    ///
    /// The session's server ([`NodeBuilder::server`], or the standalone
    /// default) is stopped first, while the link is still up, as
    /// [`BACnetServer::stop`](bacnet_server::server::BACnetServer::stop)
    /// describes, and its stop error, if any, is this call's. Only the
    /// server stages saves on the session's database. Its stop joins its
    /// work, waits up to 5 s for local writes dropped with their stage still
    /// held to let go of it, then settles the objects' forgotten staged
    /// writes and waits for their saves: storage that stalls keeps this call
    /// pending, and completion does not certify backend success or
    /// power-loss durability.
    ///
    /// Settling needs the database's guard. If any guard is held at that
    /// moment, the application's or even a background reader's brief one,
    /// the server hands the settling to a task that runs once the guard is
    /// free, and nothing waits for that task's saves, so this call can return
    /// before storage holds what the objects serve. It still waits for the
    /// guard where an Audit Reporter is taken out under it (the session's
    /// source Reporter, or the server's own Audit Reporters), but the
    /// settling has been handed off by then. A runtime that shuts down
    /// before that task runs drops it, and storage is then put back only as
    /// the objects are dropped: a process that exits without running
    /// destructors can lose it. Let go of every guard first where storage
    /// must be settled when this returns.
    ///
    /// The stopped server has let go of its database handle when this call
    /// returns (#2766), but for settling handed to a task as above, which
    /// holds one until it has run.
    ///
    /// A [`client`](Self::client) still alive doesn't hold the
    /// stop up (#2617): its tasks end, the link stops, and its requests
    /// after that fail with the transport's stopped error; dropping it later
    /// changes nothing. The database remains attached after termination.
    pub async fn stop(&mut self) -> Result<SessionExit, Error> {
        let state = self.lifecycle.load(Ordering::Acquire);
        if state != Lifecycle::Running as u8 && state != Lifecycle::Stopping as u8 {
            return Err(self.not_running());
        }
        self.lifecycle
            .store(Lifecycle::Stopping as u8, Ordering::Release);
        for slot in [&mut self.network_number_task, &mut self.router_task] {
            if let Some(task) = slot.as_mut() {
                task.abort();
                let _ = task.await;
            }
            *slot = None;
        }
        if let Some(source) = &self.source_audit {
            source.close();
        }
        self.stop_server().await;
        // Closing the pool aborts its workers, an audited request's runner
        // among them; the join below waits for each. Beside a server the
        // pool is the server's, which its stop above closed and joined.
        if let Some(notifications) = &self.notifications {
            notifications.close();
        }
        if let Some(cancel) = self.cancel_tx.take() {
            let _ = cancel.send(());
        }
        if self.stop_exit.is_none() {
            self.stop_exit = Some(match self.dispatch_task.as_mut() {
                // A dispatch task that panicked or was aborted: the session
                // is shut for good, as every stopped one is.
                Some(task) => task.await.map_err(|join| {
                    Error::State(
                        error::Lifecycle::Closed,
                        Refusal::text(format!("endpoint session dispatch failed: {join}")),
                    )
                }),
                None => Ok(SessionExit::ReceiversClosed),
            });
            self.dispatch_task.take();
        }
        if let Some(notifications) = &self.notifications {
            while let Some(result) = notifications.join_next().await {
                NotificationTransactions::observe(Some(result));
            }
        }
        if !self.ingress_stopped {
            let stopped = match self.ingress.as_mut() {
                Some(ingress) => ingress.stop().await.map(drop),
                None => Ok(()),
            };
            match stopped {
                // The seats have closed and the link takes no more frames,
                // so the invoke IDs a seated client's ended requests still
                // held go back now (#3024), not at their timers. A link
                // whose stop failed may still send: there the timers stand.
                Ok(()) => self.coordinator.link_stopped(),
                Err(error) => {
                    if self.stop_exit.as_ref().is_some_and(Result::is_ok) {
                        self.stop_exit = Some(Err(error));
                    }
                }
            }
            self.ingress_stopped = true;
        }
        // The owner remains in the session through every await. The DB barrier
        // observes completed synchronous commits; queued source readers recheck
        // the sealed weak sink after taking this guard and cannot reenter it.
        if let Some(runtime) = &self.source_recipient {
            runtime.uninstall(
                &mut *self
                    .database
                    .as_ref()
                    .expect("source database")
                    .write()
                    .await,
            );
        }
        self.source_recipient.take();
        self.source_audit.take();
        self.notifications.take();
        self.serving = None;
        self.lifecycle
            .store(Lifecycle::Stopped as u8, Ordering::Release);
        let exit = self.stop_exit.take().expect("joined dispatch");
        match self.server_stop_error.take() {
            Some(error) if exit.is_ok() => Err(error),
            _ => exit,
        }
    }

    /// Samples policy-outcome ownership counters.
    ///
    /// Every classifier/policy outcome is counted, never silently dropped,
    /// and so is every APDU a full queue had no room for. A sample takes a
    /// short synchronous lock the dispatch task also takes, never held
    /// across an await, so it never waits on that task (#2759).
    pub fn policy_counters(&self) -> PolicyCountersSnapshot {
        let drops = self
            .ingress
            .as_ref()
            .map(EndpointIngress::full_drop_counters)
            .unwrap_or_default();
        let counters = self.shared.counters();
        PolicyCountersSnapshot {
            ingress_policy: counters.ingress_policy,
            no_server_role: counters.no_server_role,
            no_client_role: counters.no_client_role,
            unclaimed_terminal: counters.unclaimed_terminal,
            unconfirmed_full_drops: drops.unconfirmed_full_drops,
            confirmed_full_drops: drops.confirmed_full_drops,
            answer_full_drops: drops.answer_full_drops,
            policy_full_drops: drops.policy_full_drops,
        }
    }

    /// Samples the shared outbound lease count. It includes the invoke IDs
    /// of the requests a seated client's stop or drop ended, for one APDU
    /// timeout after each request's end or until this session stops,
    /// whichever comes first (#3024).
    ///
    /// Returns `usize::MAX` only when the coordinator lock is poisoned
    /// (internal invariant violation surfaced honestly, never hidden).
    pub fn active_leases(&self) -> usize {
        self.coordinator.active_count().unwrap_or(usize::MAX)
    }

    /// Shares the device-wide coordinator, for the crate's own tests.
    #[cfg(test)]
    pub(crate) fn coordinator(&self) -> Arc<OutboundTransactionCoordinator> {
        Arc::clone(&self.coordinator)
    }

    /// Borrows the composed identity.
    pub fn identity(&self) -> Option<&crate::identity::DeviceIdentity> {
        self.identity.as_ref()
    }

    /// Actual announced B/IP address after successful startup.
    /// Absent before publication, while stopping, after stop, or for other links.
    pub fn bip_local_address(&self) -> Option<std::net::SocketAddrV4> {
        (self.is_running() && self.egress.as_ref().is_some_and(|egress| egress.is_open()))
            .then_some(self.bip_local_address)
            .flatten()
    }

    /// What the node's link gives beside its transport. Each is a handle on
    /// the transport's own state, readable in any state of the node, after
    /// its stop included, and `None` on a link that has no such thing. A
    /// transport the caller built ([`Prebuilt`](bacnet_transport::link::Prebuilt))
    /// has those its spec was given.
    ///
    /// - `bip`, on a B/IP link: how its foreign-device registration is going
    ///   (#938), in any mode (whether it holds a live lease, the time left on
    ///   it, the last attempt's result and outcome, a BBMD's refusal
    ///   included), and the reader of a BBMD's two tables, its BDT and its
    ///   FDT, through the node's own socket (#2612), beside the roles'
    ///   traffic. A table read fails as one before start does while the node
    ///   is stopped. It only reads; the table writes stay on the transport.
    /// - `frame_tap`: the link's frame tap, which [`frames`](Self::frames)
    ///   subscribes to.
    /// - `mstp`, on an MS/TP link: the transport's counters (#958).
    /// - `sc`, on a BACnet/SC link: the hub connection's events and status
    ///   (#1946). Subscribe to its events before [`start`](Self::start) to
    ///   see the first connection, and through every reconnect and failover
    ///   the transport makes after.
    pub fn link(&self) -> &bacnet_transport::link::LinkHandles {
        &self.link
    }

    /// The node's counters in one sample: what its classifier did with
    /// what no role took, and what each role's seat was handed and
    /// dropped.
    pub fn counters(&self) -> NodeCounters {
        NodeCounters {
            classifier: self.policy_counters(),
            client_seat: self.client_seat_counters(),
            server_seat: self.server_seat_counters(),
        }
    }

    /// Takes the objects out of a node that is not running, to build the
    /// next one over them: a node starts once, so a device that runs again
    /// is a new node with this database.
    ///
    /// After a [`stop`](Self::stop) the database comes back as the run left
    /// it, with what the start began undone as for a refused start
    /// ([`start`](Self::start)): the outputs it drove are released and a
    /// registered Network Port it published is put back as configured, so
    /// the next start reserves it again. Before any start, and after one
    /// refused before the link started, it comes back as it was given.
    ///
    /// # Errors
    ///
    /// The node itself, when it is running or stopping, when it has no
    /// database (a silent client, or a node that would have built a stock
    /// one at its start), or when something else still holds the database:
    /// a handle the application cloned from the server, or the settling
    /// of saves a stop handed to a task ([`stop`](Self::stop)). Let go of
    /// the handle, or let that task run, and call it again.
    // The node itself is what a refusal returns, so the caller keeps it.
    #[allow(clippy::result_large_err)]
    pub async fn into_database(mut self) -> Result<ObjectDatabase, Self> {
        let state = self.lifecycle.load(Ordering::Acquire);
        let database = if state == Lifecycle::Stopped as u8 {
            self.hand_back_database().await
        } else if state == Lifecycle::Ready as u8 {
            self.take_unshared_database()
        } else {
            None
        };
        database.ok_or(self)
    }

    /// Returns true while the session dispatch is running.
    pub fn is_running(&self) -> bool {
        self.lifecycle.load(Ordering::Acquire) == Lifecycle::Running as u8
    }

    /// The state a call that needs the session running finds it in instead,
    /// from its own lifecycle (#1833): not started yet, which it can be, a
    /// stop under way, or stopped for good, as a session starts once.
    pub(crate) fn not_running_state(&self) -> error::Lifecycle {
        match self.lifecycle.load(Ordering::Acquire) {
            state if state == Lifecycle::Ready as u8 => error::Lifecycle::NotRunning,
            state if state == Lifecycle::Stopping as u8 => error::Lifecycle::Stopping,
            _ => error::Lifecycle::Closed,
        }
    }

    /// The refusal of a call that needs the session running, in
    /// [`not_running_state`](Self::not_running_state).
    pub(crate) fn not_running(&self) -> Error {
        Error::state(self.not_running_state(), "endpoint session is not running")
    }

    /// Broadcasts an I-Am consistent with the composed identity.
    ///
    /// Missing-identity path: errors without sending (no invented device).
    /// Present-identity path: encodes [`encode_iam_apdu`](crate::identity::encode_iam_apdu)
    /// and sends one local-broadcast Unconfirmed-Request via the session
    /// egress. Field-for-field identical to the server discovery I-Am built
    /// from [`server_config`](crate::identity::server_config).
    /// Transport-dependent: B/IP reaches the local subnet broadcast; SC
    /// relays via the hub as a broadcast NPDU. Fails with [`Error::State`]
    /// when the session is not running, with [`Error::InvalidConfig`] for a
    /// session with no identity or database, and with
    /// [`Error::InitiationDisabled`] while the session's
    /// server ([`NodeBuilder::server`]) holds a DeviceCommunicationControl
    /// DISABLE_INITIATION: this I-Am answers no Who-Is (Clause 16.1).
    pub async fn broadcast_i_am(&self) -> Result<(), Error> {
        let identity = self.identity.as_ref().ok_or(Error::invalid_config(
            "endpoint I-Am requires a composed identity",
        ))?;
        if self
            .ingress
            .as_ref()
            .and_then(EndpointIngress::node_dcc)
            .is_some_and(|dcc| dcc.is_restricted())
        {
            return Err(Error::InitiationDisabled { sent: false });
        }
        let egress = self.egress.as_ref().ok_or_else(|| self.not_running())?;
        if !self.is_running() {
            return Err(self.not_running());
        }
        let database = self.database.as_ref().ok_or(Error::invalid_config(
            "endpoint I-Am has no Device database",
        ))?;
        // The guard covers only this check, never the send below (#2199),
        // and is never waited for in the caller's task (#2772): with the
        // database busy, a task of the session's waits and checks.
        let held = bacnet_server::caller_waits::HeldDatabase::new(Arc::clone(database));
        let device = identity.device_oid();
        let is_present = move |db: &ObjectDatabase| {
            db.get(&device)
                .is_some_and(|object| object.object_identifier() == device)
        };
        let check = async move { is_present(&*held.read().await) };
        let pool = match &self.server {
            Some(server) => Some(Arc::clone(server.notification_pool())),
            None => self.notifications.clone(),
        };
        // The session's pool, or the server's beside one, which the stop
        // closes; without either, the runtime, as the task ends once its
        // caller has its answer or has gone.
        let host = move |task: bacnet_server::caller_waits::CallerTask| {
            let Ok(runtime) = tokio::runtime::Handle::try_current() else {
                return Err(task);
            };
            // A pool the stop closed drops the task, and its caller hears
            // of that from the task's end.
            match pool {
                Some(pool) => {
                    let _ = pool.spawn(task);
                }
                None => drop(runtime.spawn(task)),
            }
            Ok(())
        };
        let checked = bacnet_server::caller_waits::for_caller(host, check, |present| present).await;
        let present = match checked {
            Some(present) => present,
            // Its runtime, or the pool a stop closed, dropped the task
            // before it checked: check here.
            None => is_present(&*database.read().await),
        };
        if !present {
            return Err(Error::invalid_config("endpoint I-Am Device is absent"));
        }
        let apdu = crate::identity::encode_iam_apdu(identity)?;
        egress
            .send_apdu(
                apdu,
                bacnet_endpoint_core::endpoint_ingress::EndpointApduDestination::LocalBroadcast,
                false,
                bacnet_npdu::NetworkPriority::Normal,
                Vec::new(),
            )
            .await
    }
}

#[cfg(test)]
#[path = "source_reporter_tests.rs"]
mod source_reporter_tests;

impl<T: TransportPort + 'static> Drop for Node<T> {
    fn drop(&mut self) {
        // Synchronous abort path: never orphan dispatch/ingress/role work.
        // `stop()` remains the graceful path; Drop only seals + aborts. The
        // ingress, dropped after this, aborts the link through the layer the
        // client may still share (#2617), so no live client keeps it up.
        for task in [&self.network_number_task, &self.router_task]
            .into_iter()
            .flatten()
        {
            task.abort();
        }
        if let Some(source) = self.source_audit.take() {
            source.close();
        }
        if let Some(notifications) = self.notifications.take() {
            notifications.close();
        }
        if let Some(cancel) = self.cancel_tx.take() {
            let _ = cancel.send(());
        }
        if let Some(task) = self.dispatch_task.take() {
            task.abort();
        }
        // The server's own drop aborts its work and lets go of the node's
        // DeviceCommunicationControl hold.
        drop(self.server.take());
        // Aborts the link, here and not with the fields, so that what a
        // seated client's ended requests held can go back (#3024): an
        // aborted link sends nothing more.
        drop(self.ingress.take());
        self.coordinator.link_stopped();
        // The session's own handle, kept through stop(), goes off the
        // runtime if it is the last (#1561). Every other endpoint holder
        // (the server, source Audit, the aborted tasks' handles) lets go the
        // same way when it drops, whichever goes last.
        if let Some(db) = self.database.take() {
            drop(drop_database_off_runtime(db));
        }
    }
}

struct DispatchParts {
    inbound: mpsc::Receiver<ReceivedApdu>,
    terminal: mpsc::Receiver<ReceivedApdu>,
    policy: mpsc::Receiver<PolicyOutcome>,
    notifications: Option<Arc<NotificationTransactions>>,
    coordinator: Arc<OutboundTransactionCoordinator>,
    shared: Arc<SessionShared>,
    /// The layer's network number, which the session's Number owner
    /// publishes; answers relayed with it as SNET match like direct ones.
    local_network: LocalNetworkNumber,
}

#[path = "session_dispatch.rs"]
mod dispatch;
use dispatch::{DispatchEvent, handle_ingress_policy, handle_terminal, next_event};

async fn dispatch_loop(mut parts: DispatchParts, mut cancel: oneshot::Receiver<()>) -> SessionExit {
    // One consumer retains all receivers and joins; cancellation stays first.
    let mut next = 0;
    loop {
        let event = tokio::select! {
            biased;
            _ = &mut cancel => return SessionExit::Cancelled,
            event = next_event(&mut parts, &mut next) => event,
        };
        match event {
            DispatchEvent::Worker(joined) => NotificationTransactions::observe(Some(joined)),
            DispatchEvent::Inbound(received) => handle_inbound(&parts.shared, received),
            DispatchEvent::Terminal(received) => handle_terminal(&mut parts, received),
            DispatchEvent::Policy(outcome) => handle_ingress_policy(&parts.shared, outcome),
            DispatchEvent::Closed => return SessionExit::ReceiversClosed,
        }
    }
}

/// A request in the session's own request queue, which no server takes: the
/// session has no server role, or its server's seat is gone (#2617). It is
/// counted (`no_server_role`), and its one-use reply sender is released
/// without sending, as a full queue's drop releases one.
fn handle_inbound(shared: &SessionShared, received: ReceivedApdu) {
    shared.counters().no_server_role += 1;
    drop(received.reply_tx);
}

#[cfg(test)]
#[path = "source_read_tests.rs"]
mod source_read_tests;

#[cfg(test)]
#[path = "registered_port_bip6_tests.rs"]
mod registered_port_bip6_tests;
#[cfg(test)]
#[path = "registered_port_lifetime_tests.rs"]
mod registered_port_lifetime_tests;
#[cfg(test)]
#[path = "registered_port_wire_tests.rs"]
mod registered_port_wire_tests;

#[cfg(test)]
#[path = "network_number_tests.rs"]
mod network_number_tests;

/// The in-memory link the tests run on under paused time (#2293, #2298).
#[cfg(test)]
#[path = "../tests/support/bus_port.rs"]
mod bus_port;

/// Waits on paused time that fail at their limit instead of hanging (#2293).
#[cfg(test)]
#[path = "../tests/support/eventually.rs"]
mod eventually;

/// Reruns a test whose closing rebind loses the freed port to another
/// process (#1419).
#[cfg(test)]
#[path = "../tests/support/port_retry.rs"]
mod port_retry;

#[cfg(test)]
#[path = "local_network_tests.rs"]
mod local_network_tests;

#[cfg(test)]
#[path = "client_pacing_tests.rs"]
mod client_pacing_tests;

#[cfg(test)]
#[path = "claim_on_link_tests.rs"]
mod claim_on_link_tests;

#[path = "device_identity.rs"]
mod device_identity;
