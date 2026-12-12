//! Python bindings for the BACnet/SC Hub.
//!
//! The hub is the central relay in a BACnet/SC (Secure Connect) topology.
//! It accepts TLS WebSocket connections from SC nodes and relays messages
//! between them per ASHRAE 135-2020 Annex AB.

use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyDict;
use tokio::sync::Mutex;

use bacnet_transport::sc::ScControlRateLimit;
use bacnet_transport::sc_hub::{
    ScHub, ScHubAdmissionDecision, ScHubAdmissionLimits, ScHubBroadcastRatePolicy,
    ScHubGracefulTimeouts, ScHubHandshakeTimeouts, ScHubProbePolicy, ScHubRegistrationKind,
    ScHubShutdownOutcome,
};
use bacnet_types::sc_port::ScHubFunctionStatus;
use bacnet_types::sync::MutexExt;

use crate::errors::to_py_err;

/// BACnet/SC Hub — relays messages between SC nodes over TLS WebSocket.
///
/// Usage:
/// ```python
/// hub = ScHub(
///     listen="127.0.0.1:0",
///     cert="server.pem",
///     key="server.key",
///     ca_cert="ca.pem",       # required trusted issuer CA for mTLS
///     vmac=b"\x00\x00\x00\x00\x00\x01",
///     device_uuid=provisioned_hub_uuid,  # caller's durable lifetime identity
/// )
/// await hub.start()
/// print(f"Hub listening on {await hub.url()}")
/// # ... hub relays SC traffic ...
/// print(await hub.status())
/// print(await hub.shutdown_gracefully())  # "graceful" or "forced"
/// ```
///
/// The hub also works as an async context manager, which starts on entry and
/// forcefully stops on exit:
///
/// ```python
/// async with ScHub(..., device_uuid=provisioned_hub_uuid) as hub:
///     ...
/// # hub is forcefully stopped here, even if the body raised
/// ```
///
/// Lifecycle: `stop()` is forceful and idempotent (repeated calls are safe).
/// `shutdown_gracefully()` seals admission first, then drives the
/// Disconnect-Request/Ack plus WebSocket close exchange within the configured
/// graceful bounds, returning `"graceful"` only when every peer completed the
/// exchange and `"forced"` otherwise. Both consume the running hub: afterwards
/// the hub reads as not started (`status()` and a second graceful shutdown
/// raise `RuntimeError`; `stop()` stays a safe no-op). Dropping the object
/// without awaiting close only requests forceful-seal cleanup on a running
/// runtime and cannot guarantee awaited close — always await `stop()`,
/// `shutdown_gracefully()`, or context-manager exit when cleanup matters.
///
/// Admission policy is a static string only (`"allow_all"` default,
/// `"deny_all"`, or `"deny_uuid_replacement"`); arbitrary Python callables are rejected.
/// Refusing UUID replacement is a local security policy before protocol acceptance,
/// not the default Annex AB known-UUID replacement behavior or identity proof. The native policy
/// runs synchronously under the Tokio registry mutex, where attaching the
/// GIL could deadlock, so no Python callback can be installed there.
#[pyclass(name = "ScHub", module = "rusty_bacnet")]
pub struct PyScHub {
    inner: Arc<Mutex<Option<ScHub>>>,
    /// The running hub's port view (#2852), kept beside `inner` so a lend
    /// never waits for a call that holds the hub across an await: set when
    /// a start stores the hub, cleared when a stop or shutdown takes it.
    /// Held only to copy or swap the `Arc`, never across an await or a call
    /// into Python.
    lent: Arc<StdMutex<Option<HubView>>>,
    config: HubConfig,
    address: Arc<Mutex<Option<String>>>,
}

/// What a Network Port is lent: the hub's read-only records.
type HubView = Arc<dyn ScHubFunctionStatus>;

#[derive(Clone, Copy)]
enum AdmissionPolicy {
    AllowAll,
    DenyAll,
    DenyUuidReplacement,
}

impl AdmissionPolicy {
    fn evaluate(self, kind: ScHubRegistrationKind) -> ScHubAdmissionDecision {
        match (self, kind) {
            (Self::DenyAll, _)
            | (
                Self::DenyUuidReplacement,
                ScHubRegistrationKind::SameUuidSameVmac | ScHubRegistrationKind::SameUuidMovedVmac,
            ) => ScHubAdmissionDecision::Deny,
            _ => ScHubAdmissionDecision::Allow,
        }
    }
}

/// Owned, validated hub startup configuration shared by `start` and `__aenter__`.
///
/// Everything here is validated in the constructor, before any file I/O or
/// bind: the async start path only reuses these values through the native
/// `with_*` chain into `start_with_tls_config`.
#[derive(Clone)]
struct HubConfig {
    listen: String,
    cert: String,
    key: String,
    ca_cert: String,
    vmac: [u8; 6],
    device_uuid: [u8; 16],
    admission_limits: ScHubAdmissionLimits,
    graceful_timeouts: ScHubGracefulTimeouts,
    handshake_timeouts: ScHubHandshakeTimeouts,
    admission_policy: AdmissionPolicy,
    probe_policy: ScHubProbePolicy,
    broadcast_rate: ScHubBroadcastRatePolicy,
    control_rate: ScControlRateLimit,
    relay_send_budget: Duration,
    certificate_bindings: Option<bacnet_transport::sc_hub::ScHubCertificateBindings>,
    /// The `key_exchange` policy (#2871), the `authentication` policy
    /// (#2872) and `peer_chain_limit` (#2891) of every accepted connection.
    tls: crate::tls::ScTlsSettings,
}

/// A call that needs the running hub, before its start or after its stop
/// (#2819): the hub starts again from either, so `state` is
/// `"not_running"`.
fn not_started() -> PyErr {
    crate::errors::lifecycle_error(
        bacnet_types::error::Lifecycle::NotRunning,
        "hub not started",
    )
}

impl HubConfig {
    /// Build the constrained native TLS policy, apply the validated bounds
    /// and static policy, and bind. Sync file reads happen here (at start),
    /// never in the constructor.
    async fn start(&self) -> PyResult<(ScHub, String)> {
        let mut server_tls =
            crate::tls::build_server_tls_config(&self.cert, &self.key, &self.ca_cert, self.tls)
                .map_err(to_py_err)?
                .with_admission_limits(self.admission_limits)
                .with_graceful_timeouts(self.graceful_timeouts)
                .with_probe_policy(self.probe_policy)
                .with_broadcast_rate_policy(self.broadcast_rate)
                .with_control_rate_limit(self.control_rate)
                .with_relay_send_budget(self.relay_send_budget)
                .map_err(to_py_err)?;
        if let Some(bindings) = &self.certificate_bindings {
            server_tls = server_tls.with_certificate_bindings(bindings.clone());
        }
        // One native policy consumes the locked classification; no registry
        // copies, Python callbacks or certificate-principal inference.
        let policy = self.admission_policy;
        server_tls =
            server_tls.with_admission_policy(move |input| policy.evaluate(input.registration));

        let hub = ScHub::start_with_tls_config(
            &self.listen,
            server_tls,
            self.vmac,
            self.device_uuid,
            self.handshake_timeouts,
        )
        .await
        .map_err(to_py_err)?;

        let addr = hub
            .local_addr()
            .ok_or_else(|| PyRuntimeError::new_err("hub has no local address"))?
            .to_string();
        Ok((hub, addr))
    }
}

impl PyScHub {
    /// The running hub's read-only view of its connections and refused
    /// requests, for a Network Port to serve (#2852); refused before
    /// `start()` and after `stop()`. Never waits: the view is kept apart
    /// from the hub, so a call that holds the hub (`status()`) doesn't
    /// hold up a lend. The view stays readable after a later stop, showing
    /// the records that hub kept, every connection ended; a hub started
    /// again keeps new records that this view does not follow.
    pub(crate) fn port_status(&self) -> PyResult<HubView> {
        // Copied out first: the refusal is built through Python.
        let view = self.lent.locked().clone();
        view.ok_or_else(not_started)
    }

    /// Binds a hub from `config` and stores it, its port view beside it.
    async fn begin(
        inner: &Mutex<Option<ScHub>>,
        lent: &StdMutex<Option<HubView>>,
        address: &Mutex<Option<String>>,
        config: &HubConfig,
    ) -> PyResult<()> {
        let (hub, addr) = config.start().await?;
        *address.lock().await = Some(addr);
        let mut held = inner.lock().await;
        *lent.locked() = Some(hub.port_status());
        *held = Some(hub);
        Ok(())
    }

    /// Takes the running hub out, its port view with it, and stops it; a
    /// hub not running is left alone.
    async fn end(inner: &Mutex<Option<ScHub>>, lent: &StdMutex<Option<HubView>>) {
        let mut held = inner.lock().await;
        let view = lent.locked().take();
        drop(view);
        if let Some(mut hub) = held.take() {
            hub.stop().await;
        }
    }
}

#[pymethods]
impl PyScHub {
    /// Create a new SC Hub.
    ///
    /// No I/O happens here: files are read and the socket is bound by
    /// `start()` (or `__aenter__`). Every argument below is validated now,
    /// before bind, in this order: `ca_cert` presence, VMAC length (the
    /// existing `RuntimeError`), reserved VMACs, `device_uuid`, admission
    /// limits, admission policy, graceful and handshake timeouts, probe policy,
    /// transit relay send budget, broadcast rates, the control-message rate,
    /// then certificate bindings.
    ///
    /// Args:
    ///     listen: Bind address, e.g. ``"127.0.0.1:0"`` for a random port.
    ///     cert: Path to server certificate PEM file.
    ///     key: Path to server private key PEM file.
    ///     ca_cert: Required nonempty path to trusted issuer CA PEM certificates.
    ///         Omitted, None, or empty values raise ValueError. The default only
    ///         preserves positional argument compatibility; it does not enable
    ///         server-auth-only TLS. Files are validated by start() before bind.
    ///     vmac: Hosting port's 6-byte VMAC, neither all zero nor all ff.
    ///     device_uuid: Required keyword-only nonzero 16-byte hosting device UUID.
    ///         Copied into owned storage. The caller must provision it before
    ///         deployment and durably reuse it for the device's lifetime. No UUID
    ///         generation, persistence, version/variant or certificate binding.
    ///         Identity errors precede file I/O; ca_cert presence is checked first.
    ///     max_clients: Keyword-only cap on simultaneously registered clients.
    ///         Zero or overflowing bounds raise ValueError (mirrors
    ///         `ScHubAdmissionLimits::new`); negative values raise OverflowError.
    ///     max_handshakes: Keyword-only cap on simultaneously unregistered
    ///         (handshake) connections. Same error mapping as `max_clients`.
    ///     max_handshakes_per_source: Keyword-only cap on unregistered
    ///         connections from one source address (default 8), checked first
    ///         at accept but only while the hub holds at least half of
    ///         `max_handshakes` of them: a burst from one site reaches a quiet
    ///         hub. One source holds at most the larger of half of
    ///         `max_handshakes` and this share, so when it is below
    ///         `max_handshakes` one host cannot fill the handshake slots. A
    ///         source is an IPv4 address (an IPv4-mapped IPv6
    ///         address counting as its IPv4 address), the /64 of an off-link
    ///         IPv6 address, or the whole address of a link-local peer or one
    ///         in the hub's own /64; hosts behind one NAT address share it. A
    ///         refused connection is dropped and counted in
    ///         ``status()["outcomes"]["source_handshake_accept_drops"]``.
    ///         Zero raises ValueError; a negative value raises OverflowError.
    ///     admission_policy: Keyword-only static policy, `"allow_all"`
    ///         (default), `"deny_all"`, or `"deny_uuid_replacement"`. The latter
    ///         refuses same-UUID same/moved-VMAC replacement before protocol
    ///         acceptance; different-UUID collisions retain the standard NAK.
    ///         Unknown strings raise ValueError;
    ///         non-strings (including Python callables) raise TypeError — no
    ///         Python callback can run under the native registry lock.
    ///     graceful_disconnect_ack_ms: Keyword-only per-peer budget for sending
    ///         Disconnect-Request and awaiting Disconnect-Ack (default 5000).
    ///     graceful_ws_close_ms: Keyword-only per-peer AB.7.5.5 close-handshake
    ///         budget (default 5000).
    ///     graceful_overall_ms: Keyword-only whole-drain bound, must cover ack
    ///         + close (default 15000). Out-of-range values raise ValueError
    ///         (mirrors `ScHubGracefulTimeouts::new`).
    ///     handshake_tls_ms: Keyword-only budget from TCP admission through the
    ///         TLS handshake (default 10000).
    ///     handshake_websocket_upgrade_ms: Keyword-only budget from TLS success
    ///         through WebSocket acceptance (default 10000).
    ///     handshake_connect_request_ms: Keyword-only budget from WebSocket
    ///         acceptance through Connect-Request registration (default 10000).
    ///         Out-of-range values raise ValueError (mirrors
    ///         `ScHubHandshakeTimeouts::new`).
    ///     probe_scan_interval_ms: Optional Hub probe scan interval (default 30000).
    ///     probe_idle_age_ms: Strictly exceeded idle age for a probe (default 60000).
    ///     probe_ack_age_ms: Strictly exceeded age from reservation, checked on
    ///         later scans (default 5000); not a hard ACK deadline.
    ///     probe_send_budget_ms: Sink acquisition plus send budget (default 5000).
    ///     probe_liveness_bound_ms: Strictly exceeded silence after an unanswered
    ///         probe before retirement (default 360000, at most 86400000). A
    ///         missed ACK alone does not retire a connector that sends anything
    ///         since the probe, such as its own Heartbeat-Request (#2141).
    ///         Probe values must be whole milliseconds in 1..=i64::MAX and
    ///         representable by the platform monotonic clock.
    ///         These local probes do not replace initiating-node keepalive.
    ///     broadcast_sender_burst: Broadcast burst per client certificate
    ///         (default 1024), shared by its reconnects and parallel
    ///         connections and by clients that share it (#2900).
    ///     broadcast_sender_per_second: Sender refill rate (default 128).
    ///     broadcast_global_burst: Whole-Hub broadcast burst (default 4096).
    ///     broadcast_global_per_second: Aggregate refill rate (default 512).
    ///         Rate fields must be in 1..=u64::MAX/1_000_000_000. Exhaustion
    ///         silently drops and increments the existing redacted counters.
    ///     control_rate_limit: ``(burst, per_second)``, the network-layer
    ///         messages each client certificate may have relayed back to back
    ///         and then each second (#2034); None (default) is the BACnet/SC
    ///         transports' 256 then 32 a second. The burst must be 1 to 4096
    ///         and the rate at least 1, else ValueError; a negative value
    ///         raises OverflowError. One over its certificate's budget is
    ///         dropped before relay, unicast or broadcast, spends no broadcast
    ///         budget, and counts in
    ///         ``status()["outcomes"]["control_rate_drops"]``. APDUs are never
    ///         charged. Reconnects and parallel connections under one
    ///         certificate share its budget.
    ///     certificate_bindings: Optional nonempty sequence of frozen
    ///         ScHubCertificateBinding groups. Mapped-only admission with offline
    ///         UUID/VMAC reservations; shape, ownership and local VMAC overlap
    ///         are checked synchronously. None retains CA-valid admission.
    ///     relay_send_budget_ms: Transit relay acquisition-plus-send
    ///         budget (default 5000), positive representable whole milliseconds.
    ///         Covers NPDU/opaque unicast, each concurrent broadcast recipient
    ///         and forwarded BVLC-Result; probe/control/cleanup/shutdown stay separate.
    ///         Timeout does not retire, retry, or send a fabricated Result.
    ///     key_exchange: The TLS key-exchange policy (default
    ///         "prefer-hybrid": hybrid post-quantum groups first, classical
    ///         ones still accepted). "classical-only" is for clients or
    ///         middleboxes known to mishandle the larger hybrid offer, never
    ///         an answer to one failed handshake. "hybrid-required" refuses a
    ///         client without a hybrid group and is outside the standard's
    ///         required profile. Any other name raises ValueError.
    ///     authentication: The TLS authentication policy (default
    ///         "any-supported": every signature algorithm the TLS library
    ///         supports). "ml-dsa-required" verifies ML-DSA-65 and ML-DSA-87
    ///         alone: it needs key_exchange="hybrid-required" (ValueError
    ///         otherwise) and an ML-DSA CA file, certificate and key
    ///         (start() fails otherwise), and it refuses every client that
    ///         has only the standard's required profile, counted in
    ///         ``status()["outcomes"]["authentication_refusals"]``. Any
    ///         other name raises ValueError.
    ///     peer_chain_limit: How many certificates a client may present, its
    ///         own included (default 4; 1 to 16). A longer chain is refused
    ///         before any of it is checked and counted in
    ///         ``status()["outcomes"]["peer_chain_refusals"]``. It counts
    ///         certificates, not bytes. Out of range raises ValueError;
    ///         a negative value raises OverflowError.
    #[new]
    #[pyo3(signature = (listen, cert, key, vmac, ca_cert=None, *, device_uuid=None, max_clients=256, max_handshakes=256, max_handshakes_per_source=8, admission_policy="allow_all", graceful_disconnect_ack_ms=5000, graceful_ws_close_ms=5000, graceful_overall_ms=15000, handshake_tls_ms=10000, handshake_websocket_upgrade_ms=10000, handshake_connect_request_ms=10000, probe_scan_interval_ms=30000, probe_idle_age_ms=60000, probe_ack_age_ms=5000, probe_send_budget_ms=5000, probe_liveness_bound_ms=360000, broadcast_sender_burst=1024, broadcast_sender_per_second=128, broadcast_global_burst=4096, broadcast_global_per_second=512, control_rate_limit=None, relay_send_budget_ms=5000, certificate_bindings=None, key_exchange="prefer-hybrid", peer_chain_limit=4, authentication="any-supported"))]
    fn new(
        listen: &str,
        cert: &str,
        key: &str,
        vmac: Vec<u8>,
        ca_cert: Option<String>,
        device_uuid: Option<Vec<u8>>,
        max_clients: usize,
        max_handshakes: usize,
        max_handshakes_per_source: usize,
        admission_policy: &str,
        graceful_disconnect_ack_ms: u64,
        graceful_ws_close_ms: u64,
        graceful_overall_ms: u64,
        handshake_tls_ms: u64,
        handshake_websocket_upgrade_ms: u64,
        handshake_connect_request_ms: u64,
        probe_scan_interval_ms: u64,
        probe_idle_age_ms: u64,
        probe_ack_age_ms: u64,
        probe_send_budget_ms: u64,
        probe_liveness_bound_ms: u64,
        broadcast_sender_burst: u64,
        broadcast_sender_per_second: u64,
        broadcast_global_burst: u64,
        broadcast_global_per_second: u64,
        control_rate_limit: Option<(u32, u32)>,
        relay_send_budget_ms: u64,
        certificate_bindings: Option<
            Vec<PyRef<'_, crate::hub_bindings::PyScHubCertificateBinding>>,
        >,
        key_exchange: &str,
        peer_chain_limit: usize,
        authentication: &str,
    ) -> PyResult<Self> {
        let key_exchange = crate::tls::key_exchange_arg("key_exchange", key_exchange)?;
        let tls = crate::tls::ScTlsSettings {
            key_exchange,
            authentication: crate::tls::authentication_arg(
                ("authentication", authentication),
                ("key_exchange", key_exchange),
            )?,
            peer_chain_limit: crate::tls::peer_chain_limit_arg(peer_chain_limit)?,
        };
        let ca_cert = ca_cert.filter(|path| !path.is_empty()).ok_or_else(|| {
            PyValueError::new_err("ca_cert must be a nonempty CA certificate path for mutual TLS")
        })?;
        if vmac.len() != 6 {
            return Err(PyRuntimeError::new_err("vmac must be exactly 6 bytes"));
        }
        let mut vmac_arr = [0u8; 6];
        vmac_arr.copy_from_slice(&vmac);
        if vmac_arr == [0; 6] || vmac_arr == [0xff; 6] {
            return Err(PyValueError::new_err(
                "vmac must not be UNKNOWN (all zero) or BROADCAST (all ff)",
            ));
        }
        let device_uuid: [u8; 16] = device_uuid
            .ok_or_else(|| PyValueError::new_err("device_uuid is required for ScHub"))?
            .try_into()
            .map_err(|_| PyValueError::new_err("device_uuid must be exactly 16 bytes"))?;
        if device_uuid == [0; 16] {
            return Err(PyValueError::new_err("device_uuid must not be all zero"));
        }
        let admission_limits =
            ScHubAdmissionLimits::new(max_clients, max_handshakes, max_handshakes_per_source)
                .map_err(|error| PyValueError::new_err(error.to_string()))?;
        let admission_policy = match admission_policy {
            "allow_all" => AdmissionPolicy::AllowAll,
            "deny_all" => AdmissionPolicy::DenyAll,
            "deny_uuid_replacement" => AdmissionPolicy::DenyUuidReplacement,
            _ => {
                return Err(PyValueError::new_err(
                    "admission_policy must be 'allow_all', 'deny_all' or 'deny_uuid_replacement'",
                ));
            }
        };
        let graceful_timeouts = ScHubGracefulTimeouts::new(
            Duration::from_millis(graceful_disconnect_ack_ms),
            Duration::from_millis(graceful_ws_close_ms),
            Duration::from_millis(graceful_overall_ms),
        )
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
        let handshake_timeouts = ScHubHandshakeTimeouts::new(
            Duration::from_millis(handshake_tls_ms),
            Duration::from_millis(handshake_websocket_upgrade_ms),
            Duration::from_millis(handshake_connect_request_ms),
        )
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
        let probe_policy = ScHubProbePolicy::new(
            Duration::from_millis(probe_scan_interval_ms),
            Duration::from_millis(probe_idle_age_ms),
            Duration::from_millis(probe_ack_age_ms),
            Duration::from_millis(probe_send_budget_ms),
        )
        .and_then(|policy| {
            policy.with_liveness_bound(Duration::from_millis(probe_liveness_bound_ms))
        })
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
        let relay_send_budget = Duration::from_millis(relay_send_budget_ms);
        bacnet_transport::sc_hub::ScHubTlsConfig::validate_relay_send_budget(relay_send_budget)
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        let broadcast_rate = ScHubBroadcastRatePolicy::new(
            broadcast_sender_burst,
            broadcast_sender_per_second,
            broadcast_global_burst,
            broadcast_global_per_second,
        )
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
        let control_rate = control_rate_limit
            .map_or_else(ScControlRateLimit::default, |(burst, per_second)| {
                ScControlRateLimit::new(burst, per_second)
            });
        control_rate
            .validate()
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        let certificate_bindings = crate::hub_bindings::bindings(certificate_bindings, vmac_arr)?;
        Ok(Self {
            inner: Arc::new(Mutex::new(None)),
            lent: Arc::default(),
            config: HubConfig {
                listen: listen.to_string(),
                cert: cert.to_string(),
                key: key.to_string(),
                ca_cert,
                vmac: vmac_arr,
                device_uuid,
                admission_limits,
                graceful_timeouts,
                handshake_timeouts,
                admission_policy,
                probe_policy,
                broadcast_rate,
                control_rate,
                relay_send_budget,
                certificate_bindings,
                tls,
            },
            address: Arc::new(Mutex::new(None)),
        })
    }

    /// Start the hub. Returns once the hub is listening.
    ///
    /// Credential files are loaded and the socket is bound here, applying the
    /// constructor-validated limits, static policy, and timeouts. Local TLS
    /// configuration failures raise `BacnetError`; repair the files and retry
    /// on the same hub.
    fn start<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        crate::logging_bridge::refresh_at_start(py);
        let inner = self.inner.clone();
        let lent = self.lent.clone();
        let config = self.config.clone();
        let address = self.address.clone();

        let future = async move { Self::begin(&inner, &lent, &address, &config).await };
        crate::py_async::future_into_py(py, crate::unit_result(future))
    }

    /// Stop the hub.
    ///
    /// Forceful local shutdown: seals admission and aborts workers without
    /// the Disconnect exchange. Idempotent — stopping a stopped or never
    /// started hub is a safe no-op.
    fn stop<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();
        let lent = self.lent.clone();
        let future = async move {
            Self::end(&inner, &lent).await;
            Ok(())
        };
        crate::py_async::future_into_py(py, crate::unit_result(future))
    }

    /// Shut the hub down gracefully, returning `"graceful"` or `"forced"`.
    ///
    /// Seals admission first, then drives the hub-initiated Disconnect-Request,
    /// awaited Disconnect-Ack, and AB.7.5.5 WebSocket close handshake per
    /// established peer within the configured graceful bounds, with a forceful
    /// fallback on expiry. Returns `"graceful"` only when every peer Ack was
    /// observed and the close handshake completed without timeout or abort;
    /// otherwise `"forced"`. Consumes the running hub like `stop()`: a second
    /// graceful shutdown raises `RuntimeError` (use `stop()` for an idempotent
    /// close). Cancelling this future leaves shutdown running; `stop()` stays
    /// safe to call afterwards.
    fn shutdown_gracefully<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();
        let lent = self.lent.clone();
        crate::py_async::future_into_py(py, async move {
            let mut hub = {
                let mut guard = inner.lock().await;
                let view = lent.locked().take();
                drop(view);
                guard.take().ok_or_else(not_started)?
            };
            let outcome = hub.shutdown_gracefully().await;
            Ok(match outcome {
                ScHubShutdownOutcome::Graceful => "graceful",
                ScHubShutdownOutcome::Forced => "forced",
            })
        })
    }

    /// Bounded hub snapshot: listener state, handshake/client counts, and
    /// deny/drop counters. Counts and kind labels only — no certificates,
    /// keys, VMAC maps, or payloads. Raises `RuntimeError` before start and
    /// after stop, like the server counter accessors.
    fn status<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();
        crate::py_async::future_into_py(py, async move {
            let snapshot = {
                let guard = inner.lock().await;
                let hub = guard.as_ref().ok_or_else(not_started)?;
                hub.status().await
            };
            // Owned snapshot only; the hub lock is released before touching
            // Python, and no await happens while the GIL is held.
            crate::py_async::attach(|py| {
                let dict = PyDict::new(py);
                dict.set_item("listening", snapshot.listening)?;
                dict.set_item("max_clients", snapshot.limits.max_clients)?;
                dict.set_item("max_handshakes", snapshot.limits.max_handshakes)?;
                dict.set_item(
                    "max_handshakes_per_source",
                    snapshot.limits.max_handshakes_per_source,
                )?;
                dict.set_item("client_count", snapshot.client_count)?;
                dict.set_item("handshake_count", snapshot.handshake_count)?;
                dict.set_item("admin_denied", snapshot.admin_denied)?;
                dict.set_item(
                    "broadcast_sender_exhausted",
                    snapshot.broadcast_drops.sender_exhausted,
                )?;
                dict.set_item(
                    "broadcast_global_exhausted",
                    snapshot.broadcast_drops.global_exhausted,
                )?;
                let outcomes = PyDict::new(py);
                outcomes.set_item("uuid_replacements", snapshot.outcomes.uuid_replacements)?;
                outcomes.set_item(
                    "vmac_collision_rejections",
                    snapshot.outcomes.vmac_collision_rejections,
                )?;
                outcomes.set_item(
                    "registered_capacity_rejections",
                    snapshot.outcomes.registered_capacity_rejections,
                )?;
                outcomes.set_item(
                    "source_handshake_accept_drops",
                    snapshot.outcomes.source_handshake_accept_drops,
                )?;
                outcomes.set_item(
                    "total_active_accept_drops",
                    snapshot.outcomes.total_active_accept_drops,
                )?;
                outcomes.set_item(
                    "handshake_accept_drops",
                    snapshot.outcomes.handshake_accept_drops,
                )?;
                outcomes.set_item("tls_timeouts", snapshot.outcomes.tls_timeouts)?;
                outcomes.set_item("websocket_timeouts", snapshot.outcomes.websocket_timeouts)?;
                outcomes.set_item(
                    "websocket_upgrade_refusals",
                    snapshot.outcomes.websocket_upgrade_refusals,
                )?;
                outcomes.set_item("connect_timeouts", snapshot.outcomes.connect_timeouts)?;
                outcomes.set_item("unicast_no_target", snapshot.outcomes.unicast_no_target)?;
                outcomes.set_item(
                    "unicast_target_limit",
                    snapshot.outcomes.unicast_target_limit,
                )?;
                outcomes.set_item(
                    "unicast_send_timeout",
                    snapshot.outcomes.unicast_send_timeout,
                )?;
                outcomes.set_item("unicast_send_error", snapshot.outcomes.unicast_send_error)?;
                outcomes.set_item(
                    "heartbeat_retirements",
                    snapshot.outcomes.heartbeat_retirements,
                )?;
                outcomes.set_item(
                    "key_exchange_refusals",
                    snapshot.outcomes.key_exchange_refusals,
                )?;
                outcomes.set_item(
                    "authentication_refusals",
                    snapshot.outcomes.authentication_refusals,
                )?;
                outcomes.set_item("peer_chain_refusals", snapshot.outcomes.peer_chain_refusals)?;
                outcomes.set_item("control_rate_drops", snapshot.outcomes.control_rate_drops)?;
                dict.set_item("outcomes", outcomes)?;
                // The policy in force and the registered sessions by the
                // kind of their key exchange (#2871).
                let policy = snapshot.key_exchange_policy;
                dict.set_item("key_exchange_policy", policy.as_str())?;
                dict.set_item(
                    "key_exchange_policy_note",
                    bacnet_ops::sc_report::policy_note_after(
                        policy,
                        snapshot.key_exchange_fips_fallback,
                    ),
                )?;
                dict.set_item(
                    "key_exchange_fips_fallback",
                    snapshot.key_exchange_fips_fallback,
                )?;
                // The authentication policy in force (#2872).
                let authentication = snapshot.authentication_policy;
                dict.set_item("authentication_policy", authentication.as_str())?;
                dict.set_item(
                    "authentication_policy_note",
                    bacnet_ops::sc_report::authentication_note(authentication),
                )?;
                dict.set_item("hybrid_sessions", snapshot.hybrid_sessions)?;
                dict.set_item("classical_sessions", snapshot.classical_sessions)?;
                Ok(dict.into_any().unbind())
            })
        })
    }

    /// What each registered client's TLS handshake negotiated: a list of
    /// dicts ordered by VMAC, one per client, so at most `max_clients`.
    /// Each has `vmac`, `device_uuid`, `peer_address` and `tls`, the same
    /// dict as `ScPeerInfo.tls`. Only `tls["leaf"]` describes
    /// authentication, and only the leaf certificate. Raises before start
    /// and after stop, as `status()` does.
    fn sessions<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();
        crate::py_async::future_into_py(py, async move {
            let sessions = {
                let guard = inner.lock().await;
                let hub = guard.as_ref().ok_or_else(not_started)?;
                hub.sessions().await
            };
            let report = bacnet_ops::sc_report::peer_sessions(sessions.iter().map(|session| {
                (
                    &session.vmac,
                    &session.device_uuid,
                    session.peer_address,
                    &*session.tls,
                )
            }));
            let json = serde_json::to_value(report).unwrap_or_default();
            crate::py_async::attach(|py| crate::high_level::json_to_py(py, &json))
        })
    }

    /// Start the hub on context-manager entry, returning the hub itself.
    ///
    /// Shares the `start()` path (same validated config, same `BacnetError`
    /// mapping). Entering an already-started hub returns it without rebinding.
    fn __aenter__<'py>(slf: Bound<'py, Self>, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        crate::logging_bridge::refresh_at_start(py);
        let self_ref = slf.clone().unbind();
        let inner = slf.borrow().inner.clone();
        let lent = slf.borrow().lent.clone();
        let config = slf.borrow().config.clone();
        let address = slf.borrow().address.clone();
        crate::py_async::future_into_py(py, async move {
            {
                let guard = inner.lock().await;
                if guard.is_some() {
                    return Ok(self_ref);
                }
            }
            Self::begin(&inner, &lent, &address, &config).await?;
            Ok(self_ref)
        })
    }

    /// Forcefully stop the hub on context-manager exit. Idempotent: exiting
    /// twice, or after an explicit `stop()`, is a safe no-op and never
    /// suppresses the body exception.
    #[pyo3(signature = (_exc_type=None, _exc_val=None, _exc_tb=None))]
    fn __aexit__<'py>(
        &self,
        py: Python<'py>,
        _exc_type: Option<Bound<'py, PyAny>>,
        _exc_val: Option<Bound<'py, PyAny>>,
        _exc_tb: Option<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();
        let lent = self.lent.clone();
        let future = async move {
            Self::end(&inner, &lent).await;
            Ok(())
        };
        crate::py_async::future_into_py(py, crate::unit_result(future))
    }

    /// The address the hub is listening on (e.g. ``"127.0.0.1:47900"``).
    ///
    /// Returns ``None`` before ``start()`` is called.
    fn address<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let address = self.address.clone();
        crate::py_async::future_into_py(py, async move {
            let guard = address.lock().await;
            Ok(guard.clone())
        })
    }

    /// The ``wss://`` URL for SC clients to connect to.
    ///
    /// Returns ``None`` before ``start()`` is called.
    fn url<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let address = self.address.clone();
        crate::py_async::future_into_py(py, async move {
            let guard = address.lock().await;
            let result: Option<String> = guard
                .as_ref()
                .map(|a| format!("wss://localhost:{}", a.rsplit(':').next().unwrap_or("0")));
            Ok(result)
        })
    }
}

#[cfg(test)]
#[path = "hub_lend_tests.rs"]
mod lend_tests;
