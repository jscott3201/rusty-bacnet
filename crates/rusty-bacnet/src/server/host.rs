//! Where a Python `BACnetServer`'s running server lives (#2617).
//!
//! A standalone server owns its Rust server: `start()` publishes it and
//! `stop()` takes it. An endpoint's server, from `await endpoint.server()`,
//! is the one the endpoint's node owns: each call borrows it through the
//! endpoint's node lock, a read guard held for the call as a standalone
//! server's own read guard is. The endpoint's `close()` takes that lock
//! whole, so it waits for the calls in flight, and the calls after it find
//! no server and raise. A call holds no Python: the bindings attach only
//! once it has returned. The handle names the run it came from, so one
//! kept past a close never reaches a later start's server, and holds the
//! node weakly, so it never keeps a dropped endpoint's node alive.

use std::sync::{Arc, Weak};

use bacnet_types::error::Lifecycle;
use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use tokio::sync::{OwnedRwLockReadGuard, RwLock, RwLockReadGuard};

use crate::app_transport::AppTransport;
use crate::node::Running;

/// The Rust server a Python `BACnetServer` calls.
type Server = bacnet_server::server::BACnetServer<AppTransport>;

/// What a Python `BACnetServer`'s calls reach their server through.
#[derive(Clone)]
pub(crate) enum ServerHost {
    /// A standalone server's own, which its `start()` publishes.
    Own(Arc<RwLock<Option<Server>>>),
    /// An endpoint's, borrowed per call from its node (#2617).
    Endpoint(SeatedHost),
    /// A node's (`node.server`), borrowed per call from whichever run of
    /// the node is current (#2617): the one object serves every start.
    Node(Weak<RwLock<Option<Running>>>),
}

/// An endpoint's node, and the run of it whose server this is: a server
/// handed out before a close never reaches the server of a later start.
/// Weak, so a server kept past its endpoint keeps no node alive: the
/// endpoint dropped without a close drops its node as before.
#[derive(Clone)]
pub(crate) struct SeatedHost {
    pub(crate) session: Weak<RwLock<Option<Running>>>,
    pub(crate) run: u64,
}

/// A read guard of the server's host, held for one call. An endpoint's is
/// `None` once the endpoint is gone.
pub(crate) enum HostGuard<'a> {
    Own(RwLockReadGuard<'a, Option<Server>>),
    Endpoint(Option<OwnedRwLockReadGuard<Option<Running>>>, u64),
    Node(Option<OwnedRwLockReadGuard<Option<Running>>>),
}

impl ServerHost {
    /// A standalone server's host, empty until its `start()`.
    pub(crate) fn own() -> Self {
        Self::Own(Arc::new(RwLock::new(None)))
    }

    /// Whether this is an endpoint's server, which takes no objects of
    /// its own.
    pub(crate) fn is_seated(&self) -> bool {
        matches!(self, Self::Endpoint(_))
    }

    /// Whether this is a node's server.
    pub(crate) fn is_node(&self) -> bool {
        matches!(self, Self::Node(_))
    }

    /// A standalone server's own slot, for its `start()` and `stop()`; an
    /// endpoint's or a node's server refuses `what` with a RuntimeError.
    pub(crate) fn owned(&self, what: &str) -> PyResult<Arc<RwLock<Option<Server>>>> {
        match self {
            Self::Own(inner) => Ok(Arc::clone(inner)),
            Self::Endpoint(_) => Err(seated_refusal(what)),
            Self::Node(_) => Err(node_refusal(what)),
        }
    }

    /// Share the host for one call. An endpoint's waits while the endpoint
    /// starts or closes, as a standalone server's waits for its `stop()`.
    pub(crate) async fn read(&self) -> HostGuard<'_> {
        match self {
            Self::Own(inner) => HostGuard::Own(inner.read().await),
            Self::Endpoint(seated) => {
                let guard = match seated.session.upgrade() {
                    Some(session) => Some(session.read_owned().await),
                    None => None,
                };
                HostGuard::Endpoint(guard, seated.run)
            }
            Self::Node(session) => {
                let guard = match session.upgrade() {
                    Some(session) => Some(session.read_owned().await),
                    None => None,
                };
                HostGuard::Node(guard)
            }
        }
    }
}

impl HostGuard<'_> {
    /// The running server, or the `BacnetStateError` its call raises
    /// without one (#2819).
    pub(crate) fn server(&self) -> PyResult<&Server> {
        match self {
            // A standalone server starts again after its stop.
            Self::Own(guard) => guard.as_ref().ok_or_else(|| {
                crate::errors::lifecycle_error(Lifecycle::NotRunning, "server not started")
            }),
            Self::Endpoint(guard, run) => guard
                .as_deref()
                .and_then(Option::as_ref)
                .and_then(|running| running.server_of_run(*run))
                .ok_or_else(endpoint_closed),
            Self::Node(guard) => guard
                .as_deref()
                .and_then(Option::as_ref)
                .and_then(|running| running.server())
                .ok_or_else(node_not_running),
        }
    }

    /// The running node a node's or an endpoint's server is on, or the
    /// error its call raises without one.
    fn running(&self) -> PyResult<&Running> {
        match self {
            Self::Own(_) => unreachable!("a standalone server runs on no node"),
            Self::Endpoint(guard, _) => guard
                .as_deref()
                .and_then(Option::as_ref)
                .ok_or_else(endpoint_closed),
            Self::Node(guard) => guard
                .as_deref()
                .and_then(Option::as_ref)
                .ok_or_else(node_not_running),
        }
    }

    /// Record a reset the application makes for its own reasons (#1837):
    /// a standalone server through its target Audit Reporters, an
    /// endpoint's through the node's source Reporter, the one the
    /// endpoint's server reports its peers' resets through (#2617); with
    /// none, nothing. The server must run, as for any other call.
    pub(crate) async fn report_device_reset_local(&self) -> PyResult<()> {
        let server = self.server()?;
        match self {
            Self::Own(_) => server
                .report_device_reset_local()
                .await
                .map_err(crate::errors::to_py_err),
            Self::Endpoint(..) | Self::Node(_) => self
                .running()?
                .report_device_reset_local()
                .await
                .map_err(crate::errors::to_py_err),
        }
    }
}

/// A node's server outside a run of its node: before the node's start,
/// after its close, or once the node is gone.
fn node_not_running() -> PyErr {
    crate::errors::lifecycle_error(
        Lifecycle::NotRunning,
        "this server is its node's, and the node is not running: start the node with \
         'await node.start()' or 'async with node'",
    )
}

/// An endpoint's server after the endpoint's close (or its drop): that
/// run's server never starts again.
fn endpoint_closed() -> PyErr {
    crate::errors::lifecycle_error(
        Lifecycle::Closed,
        "the endpoint this server came from is closed, and its server stopped with it; \
         after a restart, await endpoint.server() for the new one",
    )
}

impl super::BACnetServer {
    /// The `BACnetServer` `await endpoint.server()` returns (#2617): the
    /// server the endpoint's node owns, on a `transport` link (`"bip"`,
    /// `"sc"` or `"mstp"`), whose addresses `local_address()` formats as a
    /// standalone server on that link does. It is started already, so the
    /// methods that configure a server before its start refuse, as on a
    /// running standalone server; the endpoint's constructor and `add_*`
    /// calls configure it. The settings a standalone server's start reads
    /// keep their defaults here, unused; `protocol_revision` reads the
    /// endpoint identity's claim.
    pub(crate) fn seated(
        host: SeatedHost,
        transport: &str,
        identity: &bacnet_objects::DeviceIdentity,
    ) -> Self {
        let mut server = Self::unconfigured(ServerHost::Endpoint(host), identity.instance());
        server.protocol_revision = identity.protocol_revision();
        server.transport_type = transport.to_string();
        // Started for good: what a standalone server's start reads is
        // refused here, its configuration calls included.
        server
            .started
            .store(true, std::sync::atomic::Ordering::Release);
        server
    }

    /// `node.server` (#2617): the server a node's runs borrow, on the
    /// node's `link`, for its Device `identity`. It takes `add_*` calls
    /// before each start, checked against the Device and against
    /// `reserved`, the objects each start builds beside it, and starts with
    /// `settings`. Its `start()` and `stop()` raise RuntimeError.
    pub(crate) fn for_node(
        session: std::sync::Weak<RwLock<Option<Running>>>,
        link: &crate::node::NodeLink,
        identity: &bacnet_objects::DeviceIdentity,
        settings: super::ServerSettings,
        reserved: Vec<(bacnet_types::enums::ObjectType, u32, String)>,
        source_reporter: Option<bacnet_types::primitives::ObjectIdentifier>,
    ) -> Self {
        let mut server = Self::unconfigured(ServerHost::Node(session), identity.instance());
        server.protocol_revision = identity.protocol_revision();
        server.transport_type = link.transport().to_string();
        server.device_name = identity.name().to_string();
        server.segmentation_supported = identity.segmentation();
        server.apdu_segment_timeout_ms = identity.apdu_segment_timeout_ms();
        if let Some(broadcast) = link.bip_broadcast() {
            server.broadcast_address = broadcast.to_string();
        }
        // What `add_sc_network_port` gives the port it adds.
        server.sc_vmac = link.sc_vmac().map(|vmac| vmac.to_vec());
        server.settings = settings;
        server.reserved = reserved;
        server.source_reporter = source_reporter;
        server
    }

    /// The host this server's calls go through, for the tests that hold a
    /// call open.
    #[cfg(test)]
    pub(crate) fn host_for_test(&self) -> &ServerHost {
        &self.inner
    }

    /// A server on `host` with every start setting at its default.
    pub(crate) fn unconfigured(host: ServerHost, device_instance: u32) -> Self {
        use std::sync::atomic::AtomicBool;
        Self {
            registered_network_port: None,
            source_reporter: None,
            inner: host,
            device_instance,
            protocol_revision: bacnet_types::protocol_revision::ProtocolRevision::DEFAULT,
            segmentation_supported: bacnet_types::enums::Segmentation::SEGMENTED_BOTH,
            apdu_segment_timeout_ms: 5000,
            device_name: String::new(),
            transport_type: "bip".into(),
            interface: std::net::Ipv4Addr::UNSPECIFIED,
            port: 0,
            broadcast_address: String::new(),
            share_port_by_address: false,
            share_wildcard_port: false,
            bip_mode: Default::default(),
            bip6_foreign: None,
            multicast: None,
            sc_hub: None,
            sc_vmac: None,
            sc_device_uuid: [0; 16],
            sc_npdu_admission_policy: Default::default(),
            sc_ca_cert: None,
            sc_client_cert: None,
            sc_client_key: None,
            sc_heartbeat_interval_ms: None,
            sc_heartbeat_timeout_ms: None,
            sc_reconnect: None,
            sc_tls: Default::default(),
            ipv6_interface: None,
            mstp: crate::mstp_py::MstpOptions {
                serial_port: None,
                baud: 38_400,
                mac: 1,
                max_master: 127,
                max_info_frames: 1,
                extended_frames: false,
                echo: false,
                echo_grace_ms: None,
                timing: crate::mstp_py::MstpTiming::default(),
            },
            settings: super::ServerSettings::default(),
            device_storage: None,
            audit: Default::default(),
            start_in_flight: Arc::new(AtomicBool::new(false)),
            started: Arc::new(AtomicBool::new(false)),
            pending_objects: Arc::new(std::sync::Mutex::new(Vec::new())),
            pending_forwarder_save_counters: Arc::new(std::sync::Mutex::new(Vec::new())),
            forwarder_save_counters: Arc::new(std::sync::Mutex::new(Vec::new())),
            router: None,
            reserved: Vec::new(),
        }
    }
}

/// What a node's server refuses (`call`, its `start()` or `stop()`): its
/// node starts and stops it.
fn node_refusal(call: &str) -> PyErr {
    PyRuntimeError::new_err(format!(
        "{call} refused: this BACnetServer is a node's, which starts it with the node's \
         start() and stops it with the node's close()"
    ))
}

/// What an endpoint's server refuses (`call`, its `start()` or `stop()`):
/// its endpoint starts and stops it.
fn seated_refusal(call: &str) -> PyErr {
    PyRuntimeError::new_err(format!(
        "{call} refused: this BACnetServer is the endpoint's, which starts it with \
         its own start and stops it with its close()"
    ))
}
