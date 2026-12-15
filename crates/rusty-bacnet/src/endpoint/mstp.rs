//! MS/TP Python endpoint owner: one serial owner above both roles.
//!
//! A private lifecycle owner admits serial acquisition exactly once per session
//! and retains startup/teardown across cancelled Python waiters.

use std::time::Duration;

use bacnet_endpoint::identity::DeviceIdentity;
use bacnet_endpoint::link::MstpLink;
use bacnet_endpoint::{Node, RequestSettings};
use bacnet_transport::mstp::{Echo, MstpConfig, SerialPort};
use bacnet_transport::mstp_serial::{SerialConfig, TokioSerialPort};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyDict;

use crate::endpoint::common::{
    PendingObject, build_pending_boxes, parse_segmentation, pending_group,
};
use crate::errors::to_py_err;
use crate::mstp_py::MstpTiming;
use crate::node::Lifecycle;
use crate::node::Running;
use crate::node::identity::{
    build_database, build_identity, not_running, owner_error, parse_device_uuid,
};
use crate::types::{PyReadAccessSpec, PySegmentation};

/// The largest `max_apdu` the link carries, which the identity may
/// advertise: 480 with standard frames, 1476 with extended ones.
fn mstp_max_apdu(extended_frames: bool) -> u16 {
    MstpConfig {
        extended_frames,
        ..MstpConfig::default()
    }
    .max_apdu_length()
}

/// The link over `serial` whose transport takes `link`.
fn link_builder<S: SerialPort>(serial: S, link: &MstpConfig) -> MstpLink<S> {
    MstpLink::from_config(serial, link.clone())
}

/// The link configuration an endpoint's keywords describe.
fn link_config(
    mac: u8,
    max_master: u8,
    max_info_frames: u8,
    baud: u32,
    extended_frames: bool,
    timing: MstpTiming,
) -> MstpConfig {
    timing.apply(MstpConfig {
        this_station: mac,
        max_master,
        max_info_frames,
        baud_rate: baud,
        extended_frames,
        ..MstpConfig::default()
    })
}

/// Owned, validated MS/TP endpoint startup configuration (no I/O here).
#[derive(Clone)]
struct MstpEndpointConfig {
    serial_port: String,
    #[cfg(test)]
    serial_opener: Option<lifecycle_tests::SerialOpener>,
    baud: u32,
    mac: u8,
    max_master: u8,
    max_info_frames: u8,
    /// Extended frames (Types 32 and 33) on the link, and APDUs of up to
    /// 1476 (#1663).
    extended_frames: bool,
    /// What the port hears while it sends, from `mstp_echo` and
    /// `mstp_echo_grace_ms`, checked at construction (#1663).
    echo: Echo,
    /// The transmit-latency pad and the host timeouts, checked at
    /// construction.
    timing: MstpTiming,
    identity: DeviceIdentity,
    queue_capacity: usize,
    apdu_timeout_ms: u64,
    apdu_retries: u8,
    min_request_interval_ms: u64,
    /// The full server's keywords (#2617).
    server: super::server_role::ServerKeywords,
    /// The source Audit Reporter keywords, if any (#2357).
    source_audit: Option<crate::node::source_audit::SourceAuditKeywords>,
}

#[cfg(test)]
#[path = "mstp_lifecycle_tests.rs"]
mod lifecycle_tests;
#[cfg(test)]
#[path = "mstp_options_tests.rs"]
mod options_tests;
#[cfg(test)]
type EndpointSerial = lifecycle_tests::TestSerial;
#[cfg(not(test))]
type EndpointSerial = TokioSerialPort;

impl MstpEndpointConfig {
    /// The link configuration the keywords describe, as the builder will
    /// make it.
    fn link(&self) -> MstpConfig {
        link_config(
            self.mac,
            self.max_master,
            self.max_info_frames,
            self.baud,
            self.extended_frames,
            self.timing,
        )
    }

    /// Open the serial port, declaring the echo the keywords asked for, so
    /// the declared echo can't be lost between the two.
    fn open_serial(&self) -> PyResult<EndpointSerial> {
        let serial_config = SerialConfig {
            port_name: self.serial_port.clone(),
            baud_rate: self.baud,
        };
        // A port that doesn't open is BacnetTransportError (#1833).
        #[cfg(not(test))]
        let serial = TokioSerialPort::open(&serial_config).map_err(crate::errors::to_py_err)?;
        #[cfg(test)]
        let serial = match &self.serial_opener {
            Some(open) => open(&serial_config)?,
            None => lifecycle_tests::TestSerial::Real(
                TokioSerialPort::open(&serial_config).map_err(crate::errors::to_py_err)?,
            ),
        };
        Ok(serial.with_echo(self.echo))
    }

    async fn prepare(self, objects: Vec<PendingObject>) -> PyResult<Running> {
        let config = self;
        let serial = config.open_serial()?;
        let boxes = build_pending_boxes(&objects)?;
        let mut db = build_database(&config.identity, boxes, config.server.device_storage())?;
        if let Some(source) = &config.source_audit {
            source.provision(&config.identity, &mut db)?;
        }
        let requests = RequestSettings::new()
            .with_apdu_timeout(Duration::from_millis(config.apdu_timeout_ms))
            .with_apdu_retries(config.apdu_retries)
            .with_min_request_interval(Duration::from_millis(config.min_request_interval_ms));
        let mut builder = Node::builder(link_builder(serial, &config.link()))
            .queue_capacity(config.queue_capacity)
            .requests(requests)
            .database(db)
            .device(config.identity.clone());
        if let Some(source) = &config.source_audit {
            builder = source.select(builder, |_| None, |mac| mac.first().copied());
        }
        // The serial port is boxed into the link a standalone MS/TP client
        // has, so the session's full client is a Python `BACnetClient`'s.
        let session = Box::pin(
            builder
                .map_transport(|transport| {
                    crate::app_transport::AppTransport::from(
                        bacnet_transport::any::AnyTransport::from(transport),
                    )
                })
                .server(config.server.builder())
                .build(),
        )
        .await
        // The next start builds the objects again (#2766).
        .map_err(|refused| to_py_err(refused.into()))?;
        Ok(Running::new(session))
    }
}

/// MS/TP endpoint: one serial owner that both initiates and executes.
///
/// Simulator + bench guidance from the Rust builder applies: proofs run over
/// loopback serial in Rust; this binding opens a real serial device via
/// `TokioSerialPort` like the current wrappers. Timing qualification is RB-26.
///
/// Lifecycle mirrors `BipEndpoint`. BIPv6/Ethernet have no endpoint owner.
#[pyclass(name = "MstpEndpoint", module = "rusty_bacnet")]
pub struct PyMstpEndpoint {
    lifecycle: Lifecycle<Running, PendingObject>,
    config: MstpEndpointConfig,
}

impl PyMstpEndpoint {
    fn push_pending(&self, obj: PendingObject) -> PyResult<()> {
        super::common::register_pending(&self.lifecycle, &self.config.identity, obj)
    }
}

super::builders::endpoint_builders!(PyMstpEndpoint);

#[pymethods]
impl PyMstpEndpoint {
    /// Create an MS/TP endpoint (no I/O; validated before open).
    ///
    /// Args:
    ///     device_instance / device_name / vendor_id: Single identity source.
    ///     serial_port: Serial device path (required).
    ///     mstp_baud: One of 9600/19200/38400/57600/76800/115200.
    ///     mstp_mac / mstp_max_master / mstp_max_info_frames: Addressing
    ///         (mac <= max_master, both <=127, info frames >=1).
    ///     max_apdu: Raw receive ceiling, at least 50 bytes and no more than
    ///         480, or 1476 with ``mstp_extended_frames=True``. Request headers
    ///         use the largest supported code that does not exceed it.
    ///     segmentation / apdu_segment_timeout_ms / device_uuid: Identity
    ///         knobs, as for BIP (the segment timeout keyword-only; UUID
    ///         zeros allowed; stored into DEVICE_UUID).
    ///     protocol_revision: Keyword-only (#2846). The Protocol_Revision the
    ///         Device claims: 22 (default), 23 or 24; any other is a
    ///         ValueError naming those. The Device's Protocol_Revision and
    ///         Protocol_Object_Types_Supported follow it.
    ///     queue_capacity / apdu_timeout_ms / apdu_retries: Node tuning
    ///         (queue_capacity default 256; a full queue drops and counts,
    ///         see `status()`'s `*_full_drops`). The APDU timeout and
    ///         retries (default 6000 ms and 3) time the client role's
    ///         requests.
    ///     read_work_limit: Keyword-only. The server's ReadPropertyMultiple
    ///         budget of result rows (must be >0, default 256), as on
    ///         `BipEndpoint`.
    ///     min_request_interval_ms: Keyword-only (default 0, no pacing; at
    ///         most 3600000). Least time between the client role's confirmed
    ///         requests to one destination, as for `BACnetClient`.
    ///     mstp_extended_frames: Keyword-only (default False). Extended
    ///         frames (Types 32 and 33, NPDUs of up to 1497 octets), which
    ///         lift the APDU bound from 480 to 1476, as for `BACnetClient`.
    ///     mstp_echo / mstp_echo_grace_ms: Keyword-only (default False and
    ///         None). The adapter returns every octet the station sends, and
    ///         how long after a frame its echo may still arrive (None: 40 ms),
    ///         as for `BACnetClient`. A grace of 0, or one without
    ///         ``mstp_echo=True``, is a ValueError here.
    ///     mstp_transmit_latency_pad_ms / mstp_usage_timeout_ms /
    ///         mstp_reply_timeout_ms: Keyword-only (default None, the
    ///         transport's own: a 4 ms pad on Windows and none elsewhere,
    ///         35 ms and 300 ms), as for `BACnetClient`. A pad over 15 ms, or
    ///         a timeout outside 20-35 ms or 255-300 ms, is a ValueError
    ///         here.
    ///     on_reinitialize / after_reinitialize / reinit_password:
    ///         Keyword-only. Execute ReinitializeDevice, as `BACnetServer`'s
    ///         keywords of the same names do (#1566).
    ///     mutation_policy / cov_policy / time_sync_policy: Keyword-only
    ///         (default None), as on `BipEndpoint` (#2617): without
    ///         `mutation_policy` the server is read-only, and without
    ///         `time_sync_policy` time synchronization is off.
    ///     device_storage_path: Keyword-only (default None), as on
    ///         `BipEndpoint` (#2730).
    ///     source_audit_reporter / audit_recipient / audit_device_bindings:
    ///         Keyword-only, as on `BipEndpoint` (#2348, #2357), each binding
    ///         address a station in decimal digits (`"2"`), as
    ///         `local_address()` gives it, or a routed `"network:0xMAC[:one-station]"` or
    ///         `RoutedTarget` (#2371, #2738). An address `audit_recipient` takes
    ///         another station: never 255 or this endpoint's own.
    #[new]
    #[pyo3(signature = (
        device_instance,
        serial_port,
        device_name="BACnet Device",
        vendor_id=555,
        mstp_baud=38400,
        mstp_mac=1,
        mstp_max_master=127,
        mstp_max_info_frames=1,
        max_apdu=480,
        segmentation=None,
        device_uuid=None,
        queue_capacity=256,
        apdu_timeout_ms=6000,
        apdu_retries=3,
        *,
        apdu_segment_timeout_ms=5000,
        protocol_revision=22,
        read_work_limit=256,
        min_request_interval_ms=0,
        mstp_extended_frames=false,
        mstp_echo=false,
        mstp_echo_grace_ms=None,
        mstp_transmit_latency_pad_ms=None,
        mstp_usage_timeout_ms=None,
        mstp_reply_timeout_ms=None,
        on_reinitialize=None,
        after_reinitialize=None,
        reinit_password=None,
        mutation_policy=None,
        cov_policy=None,
        time_sync_policy=None,
        device_storage_path=None,
        source_audit_reporter=None,
        audit_recipient=None,
        audit_device_bindings=None
    ))]
    fn new(
        device_instance: u32,
        serial_port: &str,
        device_name: &str,
        vendor_id: u16,
        mstp_baud: u32,
        mstp_mac: u8,
        mstp_max_master: u8,
        mstp_max_info_frames: u8,
        max_apdu: u16,
        segmentation: Option<PySegmentation>,
        device_uuid: Option<Vec<u8>>,
        queue_capacity: usize,
        apdu_timeout_ms: u64,
        apdu_retries: u8,
        apdu_segment_timeout_ms: u64,
        protocol_revision: i128,
        read_work_limit: usize,
        min_request_interval_ms: u64,
        mstp_extended_frames: bool,
        mstp_echo: bool,
        mstp_echo_grace_ms: Option<u32>,
        mstp_transmit_latency_pad_ms: Option<u32>,
        mstp_usage_timeout_ms: Option<u32>,
        mstp_reply_timeout_ms: Option<u32>,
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
    ) -> PyResult<Self> {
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
        let apdu_timeout_ms = crate::client::parse_apdu_timeout_ms(apdu_timeout_ms)?;
        // Early addressing/baud validation without opening (ValueError).
        crate::mstp_py::validate_mstp_config(
            Some(serial_port),
            mstp_baud,
            mstp_mac,
            mstp_max_master,
            mstp_max_info_frames,
        )?;
        let echo = crate::mstp_py::port_echo(mstp_echo, mstp_echo_grace_ms)?;
        let timing = MstpTiming {
            transmit_latency_pad_ms: mstp_transmit_latency_pad_ms,
            usage_timeout_ms: mstp_usage_timeout_ms,
            reply_timeout_ms: mstp_reply_timeout_ms,
        };
        crate::mstp_py::check_config(&link_config(
            mstp_mac,
            mstp_max_master,
            mstp_max_info_frames,
            mstp_baud,
            mstp_extended_frames,
            timing,
        ))?;
        let bound = mstp_max_apdu(mstp_extended_frames);
        if max_apdu > bound {
            let hint = if mstp_extended_frames {
                ""
            } else {
                " (mstp_extended_frames=True carries up to 1476)"
            };
            return Err(PyValueError::new_err(format!(
                "max_apdu {max_apdu} exceeds MS/TP transport bound {bound}{hint}"
            )));
        }
        let segmentation = parse_segmentation(segmentation);
        let uuid = parse_device_uuid(device_uuid, false, "device_uuid")?;
        let identity = build_identity(
            device_instance,
            device_name,
            vendor_id,
            max_apdu,
            segmentation,
            apdu_segment_timeout_ms,
            uuid,
            (protocol_revision, false),
        )?;
        let source_audit = crate::node::source_audit::SourceAuditKeywords::parse(
            source_audit_reporter,
            audit_recipient,
            audit_device_bindings,
            device_instance,
            crate::node::source_audit::AuditLink::Mstp(mstp_mac),
            server.decides_mutations(),
        )?;
        Ok(Self {
            lifecycle: Lifecycle::new(),
            config: MstpEndpointConfig {
                serial_port: serial_port.to_string(),
                #[cfg(test)]
                serial_opener: None,
                baud: mstp_baud,
                mac: mstp_mac,
                max_master: mstp_max_master,
                max_info_frames: mstp_max_info_frames,
                extended_frames: mstp_extended_frames,
                echo,
                timing,
                identity,
                queue_capacity,
                apdu_timeout_ms,
                apdu_retries,
                min_request_interval_ms,
                server,
                source_audit,
            },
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
        config.server.bind_event_loop(py)?;
        crate::py_async::future_into_py(py, async move {
            lifecycle
                .start(false, |objects| config.prepare(objects))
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
        let (lifecycle, config) = {
            let borrowed = slf.borrow();
            (borrowed.lifecycle.clone(), borrowed.config.clone())
        };
        config.server.bind_event_loop(py)?;
        crate::py_async::future_into_py(py, async move {
            lifecycle
                .start(true, |objects| config.prepare(objects))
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

    /// The `BACnetClient` on this endpoint's serial link (#2617), as
    /// `BipEndpoint.client()` gives one: the same object while it runs, a
    /// fresh one once its `stop()` has finished, its reads and writes
    /// audited with `source_audit_reporter`. Its requests wait for this
    /// node's token as the server role's answers do.
    fn client<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let client = crate::node::running::client(py, self.lifecycle.session.clone(), "mstp")?;
        crate::py_async::future_into_py(py, client)
    }

    /// The `BACnetServer` the endpoint's node runs on its serial link
    /// (#2617), as `BipEndpoint.server()` gives one. Its answers wait for
    /// this node's token as the client's requests do.
    fn server<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let server = crate::node::running::server(
            self.lifecycle.session.clone(),
            "mstp",
            self.config.identity.clone(),
        );
        crate::py_async::future_into_py(py, server)
    }

    /// Station MAC as a decimal string (validated startup config).
    fn local_address<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let addr = self.config.mac.to_string();
        crate::py_async::future_into_py(py, async move { Ok(addr) })
    }

    /// Bounded snapshot (same keys as BIP; transport "mstp").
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
                dict.set_item("transport", "mstp")?;
                dict.set_item("local_address", config.mac.to_string())?;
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

    /// Broadcast one I-Am (MS/TP local broadcast).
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
            "MstpEndpoint(device={}, station={})",
            self.config.identity.instance(),
            self.config.mac
        )
    }
}
