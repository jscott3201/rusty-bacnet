//! `BACnetNode` (#2617, design note §8): one link, a full client and, with
//! a Device, a full server, built on `bacnet_endpoint::Node` as the
//! endpoint classes are.
//!
//! The node owns two Python objects for its whole life: `node.client`, a
//! `BACnetClient` each start fills with the Rust node's client, and
//! `node.server`, a `BACnetServer` that takes `add_*` calls before a start
//! and borrows the running node's server for its other calls. A start
//! takes the server's objects and settings ([`crate::server::StartPlan`])
//! and builds a new Rust node from them; a close stops that node. The
//! objects a start took are its own: after a close the program adds
//! objects again before the next start, and what peers wrote during the
//! run goes with it. A refused start gives them back.
//!
//! The constructors, one per link, are in [`super::links`].

use std::sync::Arc;

use bacnet_endpoint::identity::DeviceIdentity;
use bacnet_endpoint::link::LinkSpec;
use bacnet_endpoint::{NodeBuilder, StartError};
use bacnet_objects::object_profile::FileTagsPersistence;
use bacnet_objects::traits::BACnetObject;
use bacnet_server::host::NodeServerBuilder;
use bacnet_server::server::ServerBuilder;
use pyo3::exceptions::PyTypeError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyTuple};

use super::keywords::RequestKeywords;
use super::links::NodeLink;
use super::running::{NodeStart, Session};
use super::source_audit::SourceAuditKeywords;
use super::{Lifecycle, Running, not_running};
use crate::app_transport::AppTransport;
use crate::client::{BACnetClient, ClientInner, Owner, SeatSettings};
use crate::errors::to_py_err;
use crate::server::{BACnetServer, StartPlan, TakenStart};

#[cfg(test)]
#[path = "class_tests.rs"]
mod tests;

/// A node's Device: its identity and what its start builds with it.
#[derive(Clone)]
pub(crate) struct NodeDevice {
    pub(crate) identity: DeviceIdentity,
    pub(crate) registered_network_port: Option<bacnet_types::primitives::ObjectIdentifier>,
    pub(crate) device_storage: Option<FileTagsPersistence>,
    pub(crate) source_audit: Option<SourceAuditKeywords>,
}

/// What every start of a node builds from, validated at construction.
#[derive(Clone)]
pub(crate) struct NodeConfig {
    pub(crate) link: NodeLink,
    /// `None` on a silent node.
    pub(crate) device: Option<NodeDevice>,
    pub(crate) requests: RequestKeywords,
    pub(crate) accept_complex_ack_for_simple_services: bool,
}

/// One BACnet node on one link: a full client, and with a Device a full
/// server, on one address. Made by `BACnetNode.bip(...)`, `.ipv6(...)`,
/// `.sc(...)`, `.mstp(...)` or, on a `BACnetRouter`, `.router(...)`.
#[pyclass(name = "BACnetNode", module = "rusty_bacnet", frozen)]
pub struct PyBACnetNode {
    lifecycle: Lifecycle<Running, ()>,
    pub(super) config: NodeConfig,
    client: Arc<Py<BACnetClient>>,
    client_state: ClientInner,
    seat: SeatSettings,
    /// `None` on a silent node.
    server: Option<Py<BACnetServer>>,
}

impl PyBACnetNode {
    /// The node on `config`, with its client and, given a Device, its
    /// server, whose `add_*` calls are checked against the objects each
    /// start builds beside the Device: its Network Ports.
    pub(crate) fn new(
        py: Python<'_>,
        config: NodeConfig,
        server: Option<crate::server::ServerSettings>,
        seat: SeatSettings,
    ) -> PyResult<Self> {
        let lifecycle = Lifecycle::new();
        let transport = config.link.transport();
        let client = Py::new(py, BACnetClient::seated(transport, Owner::Node))?;
        let client_state = client.borrow(py).state();
        let server = match (&config.device, server) {
            (Some(device), Some(settings)) => {
                let reserved = built_objects(&device.identity)?;
                Some(Py::new(
                    py,
                    BACnetServer::for_node(
                        Arc::downgrade(&lifecycle.session),
                        &config.link,
                        &device.identity,
                        settings,
                        reserved,
                        device.source_audit.as_ref().map(|source| source.reporter()),
                    ),
                )?)
            }
            _ => None,
        };
        Ok(Self {
            lifecycle,
            config,
            client: Arc::new(client),
            client_state,
            seat,
            server,
        })
    }

    /// The future a start awaits, `reenter` for `async with`, which takes
    /// a running node as it is. The server's settings are read here; its
    /// Audit configuration and objects when the start takes them
    /// ([`StartPlan::take`], in `Prepare::run`), so a configuration call
    /// made in between applies to the run.
    fn start_future<'py>(&self, py: Python<'py>, reenter: bool) -> PyResult<Prepare> {
        crate::logging_bridge::refresh_at_start(py);
        let plan = match &self.server {
            Some(server) => {
                let plan = server.borrow(py).start_plan(py)?;
                if !reenter {
                    plan.check_not_started()?;
                }
                Some(plan)
            }
            None => None,
        };
        Ok(Prepare {
            config: self.config.clone(),
            plan,
            client: Arc::clone(&self.client),
            state: Arc::clone(&self.client_state),
            seat: self.seat.clone(),
        })
    }

    /// Whether the node has a Device.
    fn device(&self) -> Option<&DeviceIdentity> {
        self.config.device.as_ref().map(|device| &device.identity)
    }
}

/// Every object a start builds beside the registrations: the Device and its
/// Network Ports, as `(type, instance, name)`, which `add_*` calls on the
/// node's server may not repeat.
fn built_objects(
    identity: &DeviceIdentity,
) -> PyResult<Vec<(bacnet_types::enums::ObjectType, u32, String)>> {
    let db = super::identity::build_database(identity, Vec::new(), None)?;
    Ok(db
        .into_objects()
        .iter()
        .map(|object| {
            let oid = object.object_identifier();
            (
                oid.object_type(),
                oid.instance_number(),
                object.object_name().to_string(),
            )
        })
        .collect())
}

/// What a start of a node with a Device serves: the database, and the
/// server builder with the server's settings.
pub(crate) type Served = (
    bacnet_objects::database::ObjectDatabase,
    ServerBuilder<AppTransport>,
);

/// One start's preparation: what it builds the Rust node from.
struct Prepare {
    config: NodeConfig,
    plan: Option<StartPlan>,
    client: Arc<Py<BACnetClient>>,
    state: ClientInner,
    seat: SeatSettings,
}

impl Prepare {
    /// Build the Rust node: take the server's objects and settings, check
    /// them and the Device they will stand beside, open the link, then put
    /// the objects in the database and build the node over both.
    ///
    /// A configuration fault is refused before the link opens, so it dials
    /// no hub, opens no serial port and leaves a router's application port
    /// parked. What the Rust node's build and start
    /// check without I/O is checked by then: at construction (the queue, the
    /// request settings, `max_apdu`, the revision and the registered port
    /// against the link, the source Audit bindings), in
    /// [`StartPlan::take`] (the Audit configuration against the objects),
    /// and in [`check_server`] (the server's settings). What could not work
    /// with the node's source Audit Reporter was refused by its own call on
    /// the server. The Rust node checks them
    /// all again. Its checks of the database find nothing more: each `add_*`
    /// call held its object to the claimed revision and to the link's VMAC.
    ///
    /// What a claim of revision 24 needs on a BACnet/SC link is checked
    /// inside its open, ahead of the dial, and so is the certificate set
    /// the server's storage holds, which the link then dials under (Decision
    /// (lead, 2026-12-16)): [`crate::sc_port::open`], on the ports among
    /// the objects still held here.
    ///
    /// Opening a BACnet/SC link waits for its hub, and a router's may wait
    /// for the router, so the objects go in the database only after it:
    /// until then a start that fails, or that a cancelled call or a
    /// `close()` drops, still has each object and gives it back. Nothing
    /// after it waits, and a refusal there gives them back from the
    /// database, but a router's port, once taken, is spent.
    async fn run(self) -> PyResult<Running> {
        let Self {
            config,
            plan,
            client,
            state,
            seat,
        } = self;
        config.link.probe()?;
        let (mut server, checked) = match (&config.device, plan) {
            (Some(device), Some(plan)) => {
                let mut taken = plan.take(|_| Ok(()))?;
                // The server's Audit routes and settings first: a binding
                // refused here leaves the objects to be given back.
                let builder =
                    taken.builder(bacnet_server::server::BACnetServer::generic_builder())?;
                let own = device_objects(device, &taken)?;
                check_server(&config, device, &builder).map_err(to_py_err)?;
                // Only a start that passed these checks points
                // after_reinitialize at its event loop; a running node's
                // second start, or `async with`, never gets here.
                crate::py_async::attach(|py| {
                    taken.bind_event_loop(py);
                    Ok(())
                })?;
                (Some(taken), Some((device, own, builder)))
            }
            _ => (None, None),
        };
        // The last step that waits, and the first that reads a TLS file,
        // dials or opens a serial port.
        let instance = config
            .device
            .as_ref()
            .map(|device| device.identity.instance());
        let start = match (&server, &checked) {
            (Some(taken), Some((device, own, builder))) => {
                Some(taken.sc_port_start(builder, own, device.identity.protocol_revision()))
            }
            _ => None,
        };
        let link = config.link.open(instance, start).await?;
        let served = match (&mut server, checked) {
            (Some(taken), Some((device, own, builder))) => {
                let database = taken
                    .fill_database(own, device.identity.protocol_revision())
                    .map_err(crate::server::refused_object)?;
                Some((database, builder))
            }
            _ => None,
        };
        let session = match link.build(&config, served).await {
            Ok(session) => session,
            Err(refused) => {
                let (error, database) = refused.into_parts();
                if let (Some(taken), Some(database)) = (server.as_mut(), database) {
                    taken.take_back(database);
                }
                return Err(to_py_err(error));
            }
        };
        // Subscribed before the node starts, so the client's first
        // connection_events() call sees the first connected (#1908).
        let first_sc_events = session
            .link()
            .sc
            .as_ref()
            .map(|link| link.connection_events());
        Ok(Running::for_node(
            session,
            NodeStart {
                server,
                client,
                state,
                settings: seat,
                first_sc_events,
            },
        ))
    }
}

/// Make the Rust node's own check of a server `builder` beside `device`,
/// which its start makes once the link is open, before it opens: the
/// password and handler rules, the policies and the budgets, with the
/// node's timing. No database is given: [`Prepare::run`] says why that
/// leaves nothing out.
fn check_server(
    config: &NodeConfig,
    device: &NodeDevice,
    builder: &ServerBuilder<AppTransport>,
) -> Result<(), bacnet_types::error::Error> {
    let requests = config.requests.settings(false);
    let node = bacnet_endpoint_core::host::NodeDevice {
        client: true,
        client_max_apdu_length: device.identity.max_apdu_length(),
        apdu_timeout: requests.apdu_timeout(),
        apdu_retries: requests.apdu_retries(),
    };
    let link = bacnet_server::host::NodeLink {
        capacity: config.link.capacity(device.identity.instance()),
        // Asked of device bindings' addresses, which only a B/IP server
        // has: that node's start asks its link before it binds.
        is_group: &|_| false,
        bip_broadcast: None,
    };
    builder.check_node(&device.identity, node, &link, None)
}

/// The objects a start of a node with `device` builds itself, which the
/// server's go beside in the database: the Device and its Network Ports.
/// The Device carries its Audit recipient: the source Audit Reporter's, or
/// the server's own, which a node with a source Reporter refuses.
fn device_objects(
    device: &NodeDevice,
    taken: &TakenStart,
) -> PyResult<Vec<Box<dyn BACnetObject + Send>>> {
    let mut base = super::identity::build_database(
        &device.identity,
        Vec::new(),
        device.device_storage.as_ref(),
    )?;
    if let Some(source) = &device.source_audit {
        source.provision(&device.identity, &mut base)?;
    }
    if let Some(mut authority) = base
        .get_mut(&device.identity.device_oid())
        .and_then(|object| object.device_authority())
    {
        taken.provision(&mut authority).map_err(to_py_err)?;
    }
    Ok(base
        .into_objects()
        .into_iter()
        .map(|object| -> Box<dyn BACnetObject + Send> { object })
        .collect())
}

/// Put the settings every link shares on `builder`, then open the link:
/// the Rust node for one start. `select` adds the link's source Audit
/// routes.
pub(crate) async fn open<L>(
    builder: NodeBuilder<L>,
    config: &NodeConfig,
    served: Option<Served>,
    select: impl FnOnce(NodeBuilder<L>, &SourceAuditKeywords) -> NodeBuilder<L>,
) -> Result<Session, StartError>
where
    L: LinkSpec,
    AppTransport: From<L::Transport>,
{
    let silent = config.device.is_none();
    let mut builder = builder
        .queue_capacity(config.requests.queue_capacity)
        .requests(config.requests.settings(silent))
        .accept_complex_ack_for_simple_services(config.accept_complex_ack_for_simple_services);
    let mut server = None;
    match &config.device {
        None => {
            builder = builder
                .silent_client()
                .max_apdu_length(config.requests.max_apdu);
        }
        Some(device) => {
            builder = builder.device(device.identity.clone());
            if let Some((database, settings)) = served {
                builder = builder.database(database);
                server = Some(settings);
            }
            if let Some(oid) = device.registered_network_port {
                builder = builder.registered_network_port(oid);
            }
            if let Some(source) = &device.source_audit {
                builder = select(builder, source);
            }
        }
    }
    // The server builder is typed by the transport it runs on: the link's
    // is put behind `AppTransport` first.
    let builder = builder.map_transport(AppTransport::from);
    let builder = match server {
        Some(server) => builder.server(server),
        None => builder,
    };
    Box::pin(builder.build()).await
}

/// What a node's start or close failed with, as
/// [`owner_error`](super::owner_error) words it.
fn node_error(error: super::lifecycle::LifecycleError<PyErr>) -> PyErr {
    super::owner_error("node", error)
}

#[pymethods]
impl PyBACnetNode {
    /// Refused: a node is made by its link's constructor,
    /// `BACnetNode.bip(...)`, `.ipv6(...)`, `.sc(...)`, `.mstp(...)` or
    /// `.router(...)`.
    #[new]
    #[pyo3(signature = (*_args, **_kwargs))]
    fn py_new(_args: &Bound<'_, PyTuple>, _kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<Self> {
        Err(PyTypeError::new_err(
            "BACnetNode is made by its link's constructor: BACnetNode.bip(...), \
             BACnetNode.ipv6(...), BACnetNode.sc(...), BACnetNode.mstp(...) or \
             BACnetNode.router(...)",
        ))
    }

    /// The node's `BACnetClient`, the same object for the node's life. Its
    /// calls raise BacnetStateError before `start()` and after `close()`;
    /// its own `async with` and `stop()` raise RuntimeError, since the node
    /// starts and stops it.
    #[getter]
    fn client(&self, py: Python<'_>) -> Py<BACnetClient> {
        self.client.clone_ref(py)
    }

    /// The node's `BACnetServer`, the same object for the node's life, or
    /// None on a silent node. Objects are added to it before `start()`;
    /// its other calls raise BacnetStateError until the node runs. Its own
    /// `start()` and `stop()` raise RuntimeError.
    #[getter]
    fn server(&self, py: Python<'_>) -> Option<Py<BACnetServer>> {
        self.server.as_ref().map(|server| server.clone_ref(py))
    }

    /// Start the node: take the objects added to `node.server`, build the
    /// node on its link and start both roles. A second start while it runs
    /// raises BacnetStateError; after `close()` it starts again with the
    /// objects added since.
    fn start<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let prepare = self.start_future(py, false)?;
        let lifecycle = self.lifecycle.clone();
        crate::py_async::future_into_py(py, async move {
            lifecycle
                .start(false, move |_| prepare.run())
                .await
                .map_err(node_error)?;
            crate::py_async::attach(|py| Ok(py.None()))
        })
    }

    /// Stop both roles and release the link; safe before start and twice.
    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let lifecycle = self.lifecycle.clone();
        crate::py_async::future_into_py(py, async move {
            lifecycle.close().await.map_err(node_error)?;
            crate::py_async::attach(|py| Ok(py.None()))
        })
    }

    /// Start on context entry, or take the node as it runs.
    fn __aenter__<'py>(slf: Bound<'py, Self>, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let prepare = slf.get().start_future(py, true)?;
        let lifecycle = slf.get().lifecycle.clone();
        let node = slf.unbind();
        crate::py_async::future_into_py(py, async move {
            lifecycle
                .start(true, move |_| prepare.run())
                .await
                .map_err(node_error)?;
            Ok(node)
        })
    }

    /// Close on context exit, without suppressing the body's exception.
    #[pyo3(signature = (_exc_type=None, _exc_val=None, _exc_tb=None))]
    fn __aexit__<'py>(
        &self,
        py: Python<'py>,
        _exc_type: Option<Bound<'py, PyAny>>,
        _exc_val: Option<Bound<'py, PyAny>>,
        _exc_tb: Option<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.close(py)
    }

    /// The node's address while it runs: `"ip:port"` on B/IP, the VMAC as
    /// `"bip6:0x..."` on B/IPv6 and as `"xx:xx:xx:xx:xx:xx"` on BACnet/SC,
    /// the station on MS/TP, and on a router its `"ip:port"` on its first
    /// port. BacnetStateError before start and after close.
    fn local_address<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let session = self.lifecycle.session.clone();
        let link = self.config.link.clone();
        let state = Arc::clone(&self.client_state);
        crate::py_async::future_into_py(py, async move {
            let guard = session.read().await;
            let running = guard
                .as_ref()
                .ok_or_else(|| not_running("node not started"))?;
            link.local_address(running, &state)
                .await
                .ok_or_else(|| not_running("node is not active"))
        })
    }

    /// Bounded snapshot: liveness, identity, link, leases and the node's
    /// counters, as a `NodeStatus` dict. `device_instance` and `vendor_id`
    /// are None on a silent node. BacnetStateError before start and after
    /// close.
    fn status<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let session = self.lifecycle.session.clone();
        let link = self.config.link.clone();
        let state = Arc::clone(&self.client_state);
        let identity = self.device().cloned();
        let max_apdu = identity.as_ref().map_or(
            self.config.requests.max_apdu,
            DeviceIdentity::max_apdu_length,
        );
        crate::py_async::future_into_py(py, async move {
            let snapshot = {
                let guard = session.read().await;
                let running = guard
                    .as_ref()
                    .ok_or_else(|| not_running("node not started"))?;
                let address = link
                    .local_address(running, &state)
                    .await
                    .ok_or_else(|| not_running("node is not active"))?;
                (
                    running.policy_counters(),
                    running.active_leases(),
                    running.is_running(),
                    address,
                    running.seat_counts(),
                )
            };
            crate::py_async::attach(|py| {
                let (counters, leases, running, address, seat) = snapshot;
                let dict = PyDict::new(py);
                dict.set_item("is_running", running)?;
                dict.set_item(
                    "device_instance",
                    identity.as_ref().map(DeviceIdentity::instance),
                )?;
                dict.set_item(
                    "vendor_id",
                    identity.as_ref().map(DeviceIdentity::vendor_id),
                )?;
                dict.set_item("max_apdu", max_apdu)?;
                dict.set_item("transport", link.transport())?;
                dict.set_item("local_address", address)?;
                dict.set_item("active_leases", leases)?;
                dict.set_item("ingress_policy", counters.ingress_policy)?;
                dict.set_item("no_server_role", counters.no_server_role)?;
                dict.set_item("no_client_role", counters.no_client_role)?;
                dict.set_item("unclaimed_terminal", counters.unclaimed_terminal)?;
                dict.set_item("unconfirmed_full_drops", counters.unconfirmed_full_drops)?;
                dict.set_item("confirmed_full_drops", counters.confirmed_full_drops)?;
                dict.set_item("answer_full_drops", counters.answer_full_drops)?;
                dict.set_item("policy_full_drops", counters.policy_full_drops)?;
                dict.set_item(
                    "number_control_full_drops",
                    counters.number_control_full_drops,
                )?;
                seat.add_to(&dict)?;
                Ok(dict.into_any().unbind())
            })
        })
    }

    /// Broadcast one I-Am for the node's Device. BacnetStateError when the
    /// node isn't running; BacnetError on a silent node, which has no
    /// Device.
    fn broadcast_i_am<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let session = self.lifecycle.session.clone();
        let future = async move {
            let guard = session.read().await;
            let running = guard.as_ref().ok_or_else(|| {
                not_running("node not started — use 'async with' or await start()")
            })?;
            running.broadcast_i_am().await.map_err(to_py_err)?;
            Ok(())
        };
        crate::py_async::future_into_py(py, crate::unit_result(future))
    }

    /// The Device's instance, or None on a silent node.
    #[getter]
    fn device_instance(&self) -> Option<u32> {
        self.device().map(DeviceIdentity::instance)
    }

    /// The Device's vendor identifier, or None on a silent node.
    #[getter]
    fn vendor_id(&self) -> Option<u16> {
        self.device().map(DeviceIdentity::vendor_id)
    }

    /// The Protocol_Revision the Device claims, or None on a silent node.
    #[getter]
    fn protocol_revision(&self) -> Option<u16> {
        self.device()
            .map(|identity| identity.protocol_revision().get())
    }

    fn __repr__(&self) -> String {
        let device = self.device().map_or_else(
            || "silent".to_string(),
            |identity| format!("device={}", identity.instance()),
        );
        format!(
            "BACnetNode.{}({device}, {})",
            self.config.link.transport(),
            self.config.link.describe()
        )
    }
}
