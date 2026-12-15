//! SC Python endpoint owner: one hub connection above both roles.
//!
//! A private lifecycle owner orders connection preparation and session teardown.
//! The single `device_uuid` parameter feeds both the transport dial and the
//! composed `DeviceIdentity` — no split identities. The hub link's events and
//! status come from the session's link monitor (#1946).

use std::sync::Arc;

use std::time::Duration;

use bacnet_endpoint::identity::DeviceIdentity;
use bacnet_endpoint::link::ScHubLink;
use bacnet_endpoint::{Node, RequestSettings};
use bacnet_transport::any::AnyTransport;
use bacnet_transport::sc::{ScHubDialer, ScLinkMonitor, ScReconnectConfig};
use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyDict;

use crate::app_transport::AppTransport;
use crate::endpoint::common::{
    PendingObject, build_pending_boxes, parse_segmentation, pending_group,
};
use crate::errors::to_py_err;
use crate::node::Lifecycle;
use crate::node::Running;
use crate::node::identity::{
    build_database, build_identity, not_running, owner_error, parse_device_uuid, with_sc_port,
};
use crate::sc_events::{FirstScEvents, PyScEventIterator, PyScLinkStatus};
use crate::types::{PyReadAccessSpec, PySegmentation};

/// Owned, validated SC endpoint startup configuration (no I/O here).
#[derive(Clone)]
struct ScEndpointConfig {
    hub_url: String,
    vmac: [u8; 6],
    device_uuid: [u8; 16],
    ca_cert: String,
    client_cert: String,
    client_key: String,
    heartbeat_interval_ms: u64,
    heartbeat_timeout_ms: u64,
    identity: DeviceIdentity,
    queue_capacity: usize,
    min_request_interval_ms: u64,
    /// The full server's keywords (#2617).
    server: super::server_role::ServerKeywords,
    /// The source Audit Reporter keywords, if any (#2357).
    source_audit: Option<crate::node::source_audit::SourceAuditKeywords>,
    /// The `reconnect` keyword's policy, if any (#1946).
    reconnect: Option<ScReconnectConfig>,
    /// The `sc_failover_hub` URL, if any; needs `reconnect`.
    failover_hub: Option<String>,
    /// The `sc_connect_timeout_ms` bound, if given; the dialer's 10 s if not.
    connect_timeout_ms: Option<u64>,
    /// The `sc_key_exchange` policy (#2871), `sc_authentication` policy
    /// (#2872), `sc_peer_chain_limit` (#2891), `sc_hub_name_check` and
    /// `sc_hub_key_pins` (#2855) of every hub dial.
    tls: crate::tls::ScNodeTlsSettings,
}

impl ScEndpointConfig {
    /// Dial the hub through the shared SC hub dialer and compose the session,
    /// keeping an event receiver subscribed before the lifecycle starts it.
    async fn prepare(
        self,
        objects: Vec<PendingObject>,
        first_events: Arc<FirstScEvents>,
    ) -> PyResult<Running> {
        let config = self;
        let tls_config = crate::tls::build_client_tls_config(
            Some(config.ca_cert.as_str()),
            Some(config.client_cert.as_str()),
            Some(config.client_key.as_str()),
            &config.tls,
        )
        .map_err(|e| PyRuntimeError::new_err(format!("TLS config error: {e}")))?;
        let boxes = build_pending_boxes(&objects)?;
        let mut db = build_database(&config.identity, boxes, config.server.device_storage())?;
        if let Some(source) = &config.source_audit {
            source.provision(&config.identity, &mut db)?;
        }
        let mut hubs = ScHubDialer::new(&config.hub_url, tls_config);
        if let Some(url) = &config.failover_hub {
            hubs = hubs.failover_url(url);
        }
        if let Some(ms) = config.connect_timeout_ms {
            hubs = hubs.connect_timeout_ms(ms);
        }
        let mut link = ScHubLink::new(hubs, config.vmac, config.device_uuid).heartbeat(
            Duration::from_millis(config.heartbeat_interval_ms),
            Duration::from_millis(config.heartbeat_timeout_ms),
        );
        if let Some(reconnect) = config.reconnect.clone() {
            link = link.reconnect(reconnect);
        }
        let requests = RequestSettings::new()
            .with_min_request_interval(Duration::from_millis(config.min_request_interval_ms));
        let mut builder = Node::builder(link)
            .queue_capacity(config.queue_capacity)
            .requests(requests)
            .database(db)
            .device(config.identity.clone());
        if let Some(source) = &config.source_audit {
            builder = source.select(
                builder,
                |_| None,
                |mac| <[u8; 6]>::try_from(mac.as_slice()).ok(),
            );
        }
        // The next start builds the objects again (#2766).
        let session = Box::pin(
            builder
                .map_transport(crate::app_transport::AppTransport::from)
                .server(config.server.builder())
                .build(),
        )
        .await
        .map_err(|refused| to_py_err(refused.into()))?;
        // Subscribed before the lifecycle starts the session, so the first
        // connection_events() call sees the first connected (#1908).
        if let Some(link) = &session.link().sc {
            first_events.keep(link.connection_events());
        }
        Ok(Running::new(session))
    }
}

/// SC endpoint: one hub connection that both initiates and executes.
///
/// The `device_uuid` is the single durable lifetime identity (Annex AB.1.5.3):
/// it dials the hub AND syncs into DEVICE_UUID. Provision once, reuse for the
/// device lifetime. No generation or persistence is provided.
///
/// Lifecycle mirrors `BipEndpoint` (one running session, joined close, context
/// manager). BIPv6/Ethernet have no endpoint owner.
#[pyclass(name = "ScEndpoint", module = "rusty_bacnet")]
pub struct PyScEndpoint {
    lifecycle: Lifecycle<Running, PendingObject>,
    config: ScEndpointConfig,
    /// Each start's receiver for the first `connection_events()` call; the
    /// next start replaces one nobody took.
    first_events: Arc<FirstScEvents>,
}

/// The started session's hub link; RuntimeError before start or after close.
async fn sc_link(session: &tokio::sync::RwLock<Option<Running>>) -> PyResult<ScLinkMonitor> {
    session
        .read()
        .await
        .as_ref()
        .and_then(|session| session.link().sc.clone())
        .ok_or_else(|| not_running("endpoint not started — use 'async with' or await start()"))
}

impl PyScEndpoint {
    fn push_pending(&self, obj: PendingObject) -> PyResult<()> {
        super::common::register_pending(&self.lifecycle, &self.config.identity, obj)
    }

    fn vmac_hex(&self) -> String {
        bacnet_ops::format::sc_port::vmac_text(&self.config.vmac)
    }
}

super::builders::endpoint_builders!(PyScEndpoint);

#[pymethods]
impl PyScEndpoint {
    /// Create an SC endpoint (no I/O; validated before dial).
    ///
    /// Args:
    ///     device_instance / device_name / vendor_id: Single identity source
    ///         (vendor default 555 preserves the old hardcoded value).
    ///     sc_hub: Hub `wss://` URL (required).
    ///     sc_vmac: 6-byte VMAC, neither all zero nor all ff.
    ///     sc_device_uuid: Required keyword-only nonzero 16-byte durable UUID
    ///         (single source for transport + DEVICE_UUID).
    ///     sc_ca_cert / sc_client_cert / sc_client_key: Required nonempty
    ///         paths for mutual TLS (presence validated now, files read at start).
    ///     sc_heartbeat_interval_ms / sc_heartbeat_timeout_ms: Heartbeat timing
    ///         (defaults 30000/60000; interval 3000..=300000, timeout>interval).
    ///     network_number / network_port_instance: SC port entry (instance 2
    ///         by convention). Its Network_Type reads 64, a proprietary
    ///         value, below protocol revision 24, and SECURE_CONNECT from 24.
    ///         Its MAC_Address is the VMAC the link connected with, which a
    ///         hub's duplicate refusal can change (#2852).
    ///     operational_certificate_file / issuer_certificate_files /
    ///         certificate_signing_request_file: Keyword-only (default
    ///         None), the File instances the port's certificate rows name
    ///         (#2852): one, a pair and one, all four distinct; each left out
    ///         keeps its default, 4194299, (4194300, 4194301) and 4194302.
    ///         The Files themselves come with protocol revision 24.
    ///     max_apdu / segmentation / apdu_segment_timeout_ms / device name:
    ///         Identity knobs (same defaults as BIP). The raw receive ceiling
    ///         resolves against the SC link before Device construction or
    ///         dialing.
    ///     queue_capacity: Bounded queue capacity (must be >0, default 256;
    ///         a full queue drops and counts, see `status()`'s
    ///         `*_full_drops`). The APDU timeout and retries stay at
    ///         the node default, 6000 ms and 3; the SC builder exposes no
    ///         timer override by design.
    ///     read_work_limit: The server's ReadPropertyMultiple budget of result
    ///         rows (must be >0, default 256), as on `BipEndpoint`.
    ///     min_request_interval_ms: Least time between the client role's
    ///         confirmed requests to one destination (default 0, no pacing;
    ///         at most 3600000), as for `BACnetClient`.
    ///     on_reinitialize / after_reinitialize / reinit_password: Execute
    ///         ReinitializeDevice, as `BACnetServer`'s keywords of the same
    ///         names do (#1566).
    ///     mutation_policy / cov_policy / time_sync_policy: Keyword-only
    ///         (default None), as on `BipEndpoint` (#2617): without
    ///         `mutation_policy` the server is read-only, and without
    ///         `time_sync_policy` time synchronization is off.
    ///     device_storage_path: Keyword-only (default None), as on
    ///         `BipEndpoint` (#2730).
    ///     source_audit_reporter / audit_recipient / audit_device_bindings:
    ///         Keyword-only, as on `BipEndpoint` (#2348, #2357), each binding
    ///         address a VMAC as `local_address()` gives it
    ///         (`"xx:xx:xx:xx:xx:xx"`) or as twelve hex digits, or a routed
    ///         `"network:0xMAC[:one-station]"` or `RoutedTarget` (#2371, #2738). An address
    ///         `audit_recipient` takes another node's VMAC: never the
    ///         broadcast or all-zero VMAC or this endpoint's own.
    ///     protocol_revision: Keyword-only (#2846). The Protocol_Revision the
    ///         Device claims: 22 (default), 23 or 24, but no higher than 23 on
    ///         BACnet/SC for now (#2852); any other is a
    ///         ValueError naming those. The Device's Protocol_Revision and
    ///         Protocol_Object_Types_Supported follow it.
    ///     reconnect / sc_failover_hub / sc_connect_timeout_ms: Keyword-only
    ///         (default None), named and checked as on `BACnetClient`
    ///         (#1946): an `ScReconnect` to redial a lost hub, a failover
    ///         hub's URL (needs `reconnect`), and a bound of at least 1 ms
    ///         on each hub dial and Connect-Request (default 10000).
    #[new]
    #[pyo3(signature = (
        device_instance,
        sc_hub,
        sc_vmac,
        sc_ca_cert,
        sc_client_cert,
        sc_client_key,
        *,
        sc_device_uuid,
        device_name="BACnet Device",
        vendor_id=555,
        sc_heartbeat_interval_ms=30000,
        sc_heartbeat_timeout_ms=60000,
        network_number=0,
        network_port_instance=2,
        operational_certificate_file=None,
        issuer_certificate_files=None,
        certificate_signing_request_file=None,
        max_apdu=1476,
        segmentation=None,
        apdu_segment_timeout_ms=5000,
        protocol_revision=22,
        queue_capacity=256,
        read_work_limit=256,
        min_request_interval_ms=0,
        on_reinitialize=None,
        after_reinitialize=None,
        reinit_password=None,
        mutation_policy=None,
        cov_policy=None,
        time_sync_policy=None,
        device_storage_path=None,
        source_audit_reporter=None,
        audit_recipient=None,
        audit_device_bindings=None,
        reconnect=None,
        sc_failover_hub=None,
        sc_connect_timeout_ms=None,
        sc_key_exchange="prefer-hybrid",
        sc_peer_chain_limit=4,
        sc_hub_name_check="required",
        sc_hub_key_pins=None,
        sc_authentication="any-supported"
    ))]
    fn new(
        device_instance: u32,
        sc_hub: &str,
        sc_vmac: Vec<u8>,
        sc_ca_cert: &str,
        sc_client_cert: &str,
        sc_client_key: &str,
        sc_device_uuid: Vec<u8>,
        device_name: &str,
        vendor_id: u16,
        sc_heartbeat_interval_ms: u64,
        sc_heartbeat_timeout_ms: u64,
        network_number: u32,
        network_port_instance: u32,
        operational_certificate_file: Option<u32>,
        issuer_certificate_files: Option<(u32, u32)>,
        certificate_signing_request_file: Option<u32>,
        max_apdu: u16,
        segmentation: Option<PySegmentation>,
        apdu_segment_timeout_ms: u64,
        protocol_revision: i128,
        queue_capacity: usize,
        read_work_limit: usize,
        min_request_interval_ms: u64,
        on_reinitialize: Option<&Bound<'_, PyAny>>,
        after_reinitialize: Option<&Bound<'_, PyAny>>,
        reinit_password: Option<String>,
        mutation_policy: Option<&Bound<'_, PyAny>>,
        cov_policy: Option<&Bound<'_, PyDict>>,
        time_sync_policy: Option<&Bound<'_, PyDict>>,
        device_storage_path: Option<String>,
        source_audit_reporter: Option<crate::types::PyObjectIdentifier>,
        audit_recipient: Option<&Bound<'_, PyAny>>,
        audit_device_bindings: Option<
            Vec<(
                crate::types::PyObjectIdentifier,
                crate::node::source_audit::BindingAddress,
            )>,
        >,
        reconnect: Option<PyRef<'_, crate::sc_reconnect::PyScReconnect>>,
        sc_failover_hub: Option<String>,
        sc_connect_timeout_ms: Option<u64>,
        sc_key_exchange: &str,
        sc_peer_chain_limit: usize,
        sc_hub_name_check: &str,
        sc_hub_key_pins: Option<Vec<String>>,
        sc_authentication: &str,
    ) -> PyResult<Self> {
        let key_exchange = crate::tls::key_exchange_arg("sc_key_exchange", sc_key_exchange)?;
        let tls = crate::tls::ScNodeTlsSettings {
            tls: crate::tls::ScTlsSettings {
                key_exchange,
                authentication: crate::tls::authentication_arg(
                    ("sc_authentication", sc_authentication),
                    ("sc_key_exchange", key_exchange),
                )?,
                peer_chain_limit: crate::tls::peer_chain_limit_arg(sc_peer_chain_limit)?,
            },
            hub_name_check: crate::tls::hub_name_check_arg(sc_hub_name_check)?,
            hub_key_pins: crate::tls::hub_key_pins_arg(sc_hub_key_pins.unwrap_or_default())?,
        };
        let server = super::server_role::ServerKeywords::parse(
            mutation_policy,
            read_work_limit,
            cov_policy,
            time_sync_policy,
            on_reinitialize,
            after_reinitialize,
            reinit_password,
        )?
        .with_device_storage_path(device_storage_path)?;
        if queue_capacity == 0 {
            return Err(PyValueError::new_err(
                "queue_capacity must be greater than zero",
            ));
        }
        let min_request_interval_ms =
            crate::client::parse_min_request_interval_ms(min_request_interval_ms)?;
        crate::sc_reconnect::hub_options(
            "sc",
            reconnect.is_some(),
            sc_failover_hub.as_deref(),
            sc_connect_timeout_ms,
        )?;
        // Credential presence first (mirrors hub/client ordering).
        crate::tls::required_sc_credentials(
            (!sc_ca_cert.is_empty()).then_some(sc_ca_cert),
            (!sc_client_cert.is_empty()).then_some(sc_client_cert),
            (!sc_client_key.is_empty()).then_some(sc_client_key),
        )
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
        // VMAC: length is RuntimeError (hub parity), reservation ValueError.
        if sc_vmac.len() != 6 {
            return Err(PyRuntimeError::new_err("sc_vmac must be exactly 6 bytes"));
        }
        let mut vmac = [0u8; 6];
        vmac.copy_from_slice(&sc_vmac);
        if vmac == [0; 6] || vmac == [0xff; 6] {
            return Err(PyValueError::new_err(
                "sc_vmac must not be UNKNOWN (all zero) or BROADCAST (all ff)",
            ));
        }
        let uuid = parse_device_uuid(Some(sc_device_uuid), true, "sc_device_uuid")?;
        // Heartbeat range without hub I/O (mirrors ScTransport validation).
        if !(3_000..=300_000).contains(&sc_heartbeat_interval_ms) {
            return Err(PyValueError::new_err(format!(
                "sc_heartbeat_interval_ms must be 3000..=300000, got {sc_heartbeat_interval_ms}"
            )));
        }
        if sc_heartbeat_timeout_ms <= sc_heartbeat_interval_ms {
            return Err(PyValueError::new_err(format!(
                "sc_heartbeat_timeout_ms must exceed interval, got interval={sc_heartbeat_interval_ms} timeout={sc_heartbeat_timeout_ms}"
            )));
        }
        let segmentation = parse_segmentation(segmentation);
        let identity = build_identity(
            device_instance,
            device_name,
            vendor_id,
            max_apdu,
            segmentation,
            apdu_segment_timeout_ms,
            uuid,
            (protocol_revision, true),
        )?
        .resolve(
            bacnet_transport::sc::ScTransport::<
                bacnet_transport::sc_tls::TlsWebSocket,
            >::LOCAL_RECEIVE_APDU_CAPACITY,
        )
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
        let profile = crate::sc_identity::port_profile(
            operational_certificate_file,
            issuer_certificate_files,
            certificate_signing_request_file,
        )?;
        let identity = with_sc_port(
            identity,
            network_port_instance,
            network_number,
            vmac,
            profile,
        )?;
        let source_audit = crate::node::source_audit::SourceAuditKeywords::parse(
            source_audit_reporter,
            audit_recipient,
            audit_device_bindings,
            device_instance,
            crate::node::source_audit::AuditLink::Sc(vmac),
            server.decides_mutations(),
        )?;
        Ok(Self {
            lifecycle: Lifecycle::new(),
            config: ScEndpointConfig {
                hub_url: sc_hub.to_string(),
                vmac,
                device_uuid: uuid,
                ca_cert: sc_ca_cert.to_string(),
                client_cert: sc_client_cert.to_string(),
                client_key: sc_client_key.to_string(),
                heartbeat_interval_ms: sc_heartbeat_interval_ms,
                heartbeat_timeout_ms: sc_heartbeat_timeout_ms,
                identity,
                queue_capacity,
                min_request_interval_ms,
                server,
                source_audit,
                reconnect: reconnect.map(|options| options.config.clone()),
                failover_hub: sc_failover_hub,
                connect_timeout_ms: sc_connect_timeout_ms,
                tls,
            },
            first_events: Arc::default(),
        })
    }

    /// Test seam: pending registration count (drained by successful start;
    /// restored on failed/cancelled start).
    #[doc(hidden)]
    fn _pending_registration_count(&self) -> PyResult<usize> {
        Ok(self.lifecycle.pending_count())
    }

    /// Add a Group object (before start); its Present_Value is rebuilt from
    /// `members` on each read, one result per member, in order.
    ///
    /// `members` takes the `read_property_multiple` spec shape,
    /// `(object_id, [(property_id, array_index), ...])`. A member listing no
    /// properties, or a group's Present_Value, is a ValueError naming its
    /// position and the rule; any property identifier is taken.
    #[pyo3(signature = (instance, name, members=None))]
    fn add_group(
        &self,
        instance: u32,
        name: &str,
        members: Option<Vec<PyReadAccessSpec>>,
    ) -> PyResult<()> {
        self.push_pending(pending_group(instance, name, members))
    }

    /// Start after lifecycle admission. A second explicit start fails.
    fn start<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        crate::logging_bridge::refresh_at_start(py);
        let lifecycle = self.lifecycle.clone();
        let config = self.config.clone();
        let first_events = Arc::clone(&self.first_events);
        config.server.bind_event_loop(py)?;
        crate::py_async::future_into_py(py, async move {
            lifecycle
                .start(false, |objects| config.prepare(objects, first_events))
                .await
                .map_err(owner_error)?;
            crate::py_async::attach(|py| Ok(py.None()))
        })
    }

    /// Join earlier admitted startup and teardown; safe before start and twice.
    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let lifecycle = self.lifecycle.clone();
        crate::py_async::future_into_py(py, async move {
            lifecycle.close().await.map_err(owner_error)?;
            crate::py_async::attach(|py| Ok(py.None()))
        })
    }

    /// Start on context entry, or reuse the already running node.
    fn __aenter__<'py>(slf: Bound<'py, Self>, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        crate::logging_bridge::refresh_at_start(py);
        let self_ref = slf.clone().unbind();
        let (lifecycle, config, first_events) = {
            let borrowed = slf.borrow();
            (
                borrowed.lifecycle.clone(),
                borrowed.config.clone(),
                Arc::clone(&borrowed.first_events),
            )
        };
        config.server.bind_event_loop(py)?;
        crate::py_async::future_into_py(py, async move {
            lifecycle
                .start(true, |objects| config.prepare(objects, first_events))
                .await
                .map_err(owner_error)?;
            Ok(self_ref)
        })
    }

    /// Await joined cleanup without suppressing the context body exception.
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

    /// The `BACnetClient` on this endpoint's hub connection (#2617), as
    /// `BipEndpoint.client()` gives one: the same object while it runs, a
    /// fresh one once its `stop()` has finished, its reads and writes
    /// audited with `source_audit_reporter`. It starts after the hub link is up, so its
    /// `connection_events()` begins at that call, after the first
    /// `connected`: read the link's state now with its
    /// `connection_status()`, or this endpoint's `connection_events()`,
    /// whose first call holds the events from the start.
    fn client<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let client = crate::node::running::client(py, self.lifecycle.session.clone(), "sc")?;
        crate::py_async::future_into_py(py, client)
    }

    /// The `BACnetServer` the endpoint's node runs on its hub
    /// connection (#2617), as `BipEndpoint.server()` gives one.
    fn server<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let server = crate::node::running::server(
            self.lifecycle.session.clone(),
            "sc",
            self.config.identity.clone(),
        );
        crate::py_async::future_into_py(py, server)
    }

    /// VMAC hex for this SC node (validated startup config).
    fn local_address<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let addr = self.vmac_hex();
        crate::py_async::future_into_py(py, async move { Ok(addr) })
    }

    /// Bounded snapshot (same keys as BIP; transport "sc").
    fn status<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.lifecycle.session.clone();
        let config = self.config.clone();
        crate::py_async::future_into_py(py, async move {
            let snapshot = {
                let guard = inner.read().await;
                let session = guard
                    .as_ref()
                    .ok_or_else(|| not_running("endpoint not started"))?;
                let counters = session.policy_counters();
                let leases = session.active_leases();
                let running = session.is_running();
                (counters, leases, running, session.seat_counts())
            };
            crate::py_async::attach(|py| {
                let dict = PyDict::new(py);
                dict.set_item("is_running", snapshot.2)?;
                dict.set_item("device_instance", config.identity.instance())?;
                dict.set_item("vendor_id", config.identity.vendor_id())?;
                dict.set_item("max_apdu", config.identity.max_apdu_length())?;
                dict.set_item("transport", "sc")?;
                dict.set_item(
                    "local_address",
                    bacnet_ops::format::sc_port::vmac_text(&config.vmac),
                )?;
                dict.set_item("active_leases", snapshot.1)?;
                dict.set_item("ingress_policy", snapshot.0.ingress_policy)?;
                dict.set_item("no_server_role", snapshot.0.no_server_role)?;
                dict.set_item("no_client_role", snapshot.0.no_client_role)?;
                dict.set_item("unclaimed_terminal", snapshot.0.unclaimed_terminal)?;
                dict.set_item("unconfirmed_full_drops", snapshot.0.unconfirmed_full_drops)?;
                dict.set_item("confirmed_full_drops", snapshot.0.confirmed_full_drops)?;
                dict.set_item("answer_full_drops", snapshot.0.answer_full_drops)?;
                dict.set_item("policy_full_drops", snapshot.0.policy_full_drops)?;
                dict.set_item(
                    "number_control_full_drops",
                    snapshot.0.number_control_full_drops,
                )?;
                snapshot.3.add_to(&dict)?;
                Ok(dict.into_any().unbind())
            })
        })
    }

    /// Subscribe to the hub-connector events (#1946): an async iterator of
    /// `ScEvent`, as `BACnetClient.connection_events()` gives. The first call
    /// after a start gets the events since the node was built, from its
    /// first `connected` (#1908); each later call gets the events from that
    /// call on. Iteration ends when the endpoint closes. Raises RuntimeError
    /// before start or after close.
    fn connection_events<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.lifecycle.session.clone();
        let first_events = Arc::clone(&self.first_events);
        crate::py_async::future_into_py(py, async move {
            let link = sc_link(&inner).await?;
            Ok(PyScEventIterator::new(
                first_events
                    .take()
                    .unwrap_or_else(|| link.connection_events()),
            ))
        })
    }

    /// A snapshot of the hub link (#1946), as `BACnetClient.connection_status()`
    /// gives: state, active hub, hub VMAC and heartbeat timing, without
    /// network I/O. Raises RuntimeError before start or after close.
    fn connection_status<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.lifecycle.session.clone();
        crate::py_async::future_into_py(py, async move {
            Ok(PyScLinkStatus(sc_link(&inner).await?.connection_status()))
        })
    }

    /// Observe the accepted active SC Hub without network I/O, as
    /// `BACnetClient.sc_peer_info()` does (#2889). Returns None while the
    /// hub link is down; raises RuntimeError before start or after close.
    /// The frozen result is historical and does not keep the endpoint alive.
    fn sc_peer_info<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.lifecycle.session.clone();
        crate::py_async::future_into_py(py, async move {
            let info = {
                let guard = inner.read().await;
                // The session's server runs on the endpoint's one link.
                let Some(AnyTransport::Sc(transport)) = guard
                    .as_ref()
                    .and_then(|session| session.server())
                    .and_then(|server| server.transport())
                    .and_then(AppTransport::link)
                else {
                    return Err(not_running(
                        "endpoint not started — use 'async with' or await start()",
                    ));
                };
                transport.hub_peer_info().await
            };
            // No lifecycle lease or runtime object crosses the Python return.
            Ok(info.map(crate::sc_peer::PyScPeerInfo))
        })
    }

    /// Broadcast one I-Am via the hub relay.
    fn broadcast_i_am<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.lifecycle.session.clone();
        let future = async move {
            let guard = inner.read().await;
            let session = guard.as_ref().ok_or_else(|| {
                not_running("endpoint not started — use 'async with' or await start()")
            })?;
            session.broadcast_i_am().await.map_err(to_py_err)?;
            Ok(())
        };
        crate::py_async::future_into_py(py, crate::unit_result(future))
    }

    /// Device instance from the single identity (no I/O).
    #[getter]
    fn device_instance(&self) -> u32 {
        self.config.identity.instance()
    }

    /// Vendor identifier from the single identity (no I/O).
    #[getter]
    fn vendor_id(&self) -> u16 {
        self.config.identity.vendor_id()
    }

    /// The Protocol_Revision the device claims, from the single identity
    /// (no I/O): the constructor's `protocol_revision` (#2846).
    #[getter]
    fn protocol_revision(&self) -> u16 {
        self.config.identity.protocol_revision().get()
    }

    fn __repr__(&self) -> String {
        format!(
            "ScEndpoint(device={}, vmac={})",
            self.config.identity.instance(),
            self.vmac_hex()
        )
    }
}
