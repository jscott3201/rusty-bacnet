//! Opt-in direct-connection listener (accept side, Refs #615).
//!
//! Disabled by default: no socket is bound unless [`DirectListener::start`]
//! runs. Enabled, the listener binds, accepts TLS peers with node
//! operational credentials, selects only the direct subprotocol, runs the
//! Connect-Request into Connect-Accept exchange with the existing hub
//! validation, and delivers inbound direct NPDUs as [`ReceivedNpdu`].
//!
//! Source grounding paraphrases the local Standard 135-2020 Annex AB as
//! located through prior direct slices (Annex AB, printed pp1377-1410): a
//! direct connection is established with the direct subprotocol upgrade
//! followed by the Connect identity and length exchange before NPDU
//! traffic, and the initiating peer waits for the matching Accept under its
//! existing connect wait. Only the request plus accept exchange is required
//! inbound. A direct WebSocket carries unicast NPDUs with both address
//! parameters omitted after the handshake; initiation and re-initiation
//! timing stays a local matter. TLS uses the same operational-certificate
//! policy as the dial path with the roles reversed (explicit CA trust,
//! mandatory peer verification, TLS 1.3 only). Peers without a trusted
//! operational certificate fail the TLS handshake before any BACnet
//! exchange. Response messages are never answered, per the response rule.
//!
//! Owner-local bounds (not wire conformance): at most
//! [`DIRECT_ACCEPT_MAX_ESTABLISHED_PEERS`] established accepted peers, the
//! same number of pending handshakes and twice that many physical sockets,
//! and at most [`DIRECT_ACCEPT_MAX_HANDSHAKES_PER_SOURCE`] pending
//! handshakes from one source address (#2914). TCP accepts beyond
//! per-source, pending or physical capacity are dropped. Each connection must
//! complete its Connect handshake within the configured connect timeout (a
//! pending socket never waits on the idle bound) and, once established, is
//! closed after [`DIRECT_ACCEPT_IDLE_TIMEOUT`] without a BVLC frame from the
//! peer by default. No hub, failover, discovery, or dial-out behavior changes.

use std::net::SocketAddr;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use crate::sc::direct_membership::{
    Claim, DirectMembership, DirectRole, DirectSession, Membership, Refusal,
};
use crate::sc::failed_requests::RequestFailure;
use bacnet_types::enums::{ErrorClass, ErrorCode};
use bacnet_types::error::Error;
use bytes::{Bytes, BytesMut};
use futures_util::StreamExt;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tracing::{debug, warn};

use crate::io_context::context;
use crate::port::ReceivedNpdu;
use crate::sc::npdu_admission::{
    SC_NPDU_QUEUE_CAPACITY, ScNpduAdmission, ScNpduAdmissionPolicy, ScNpduDropCounts,
};
use crate::sc_frame::{
    BACNET_SC_DIRECT_SUBPROTOCOL, ScFunction, ScMessage, Vmac, decode_sc_message,
    encode_sc_message, validate_connect_request,
};
use crate::warn_throttle::WarnThrottle;

use super::ScNodeTlsConfig;
use super::pending_handshakes::{PendingHandshakes, PendingSlot};

/// Default maximum established accepted direct peers (owner-local bound).
/// Pending handshakes are separately capped at this limit, and physical
/// accepted sockets (including retiring generations) at twice this limit.
pub const DIRECT_ACCEPT_MAX_ESTABLISHED_PEERS: usize = 16;

/// Default cap on pending handshakes from one source address (#2914),
/// applied always. One host holds at most a quarter of the default
/// [`DIRECT_ACCEPT_MAX_ESTABLISHED_PEERS`] pending slots; a node's direct
/// peers rarely share an address. Set it with
/// [`DirectAcceptConfig::with_max_handshakes_per_source`], which says what
/// a source is.
pub const DIRECT_ACCEPT_MAX_HANDSHAKES_PER_SOURCE: usize = 4;

/// Default idle bound for an established accepted direct connection
/// (owner-local policy, #2133): 360 seconds.
///
/// A connection whose peer sends no binary (BVLC) frame for this long is
/// closed with a normal Close. The peer's own WebSocket Pings, and Pongs it
/// was not asked for, don't count, and neither does what this side writes
/// (#2954): a dead peer cannot keep its
/// place because this node still sends to it. A live initiator this node
/// keeps sending to has no reason to probe. So this node asks a peer it has
/// written to and not heard from since, once, at half the bound or at the
/// first write after that: it sends a Heartbeat-Request and a WebSocket
/// Ping, and a peer that answers either stays connected. Any BVLC frame
/// restarts the bound, and so does a Pong while that Ping is unanswered,
/// whatever its payload.
///
/// Keeping the link alive is the initiating peer's job (Annex AB.6.3):
/// it probes with Heartbeat-Request once its heartbeat timeout passes without
/// a BVLC message from us. AB.6.3 holds a fixed heartbeat timeout to at most
/// 300 seconds and requires a configurable one to support at least 3 to 300
/// seconds, so this default covers every fixed value and the whole range a
/// configurable timer must offer, plus 60 seconds of margin. The margin covers
/// the gap between the last frame we handled and the last one the initiator
/// handled, plus scheduling and network delay. For an initiator configured
/// above 300 seconds, raise it with [`DirectAcceptConfig::with_idle_timeout`].
///
/// Cost: an idle peer may hold its established slot and its socket for up to
/// six minutes. The listener's caps still bound that at
/// [`DIRECT_ACCEPT_MAX_ESTABLISHED_PEERS`] established peers and twice that
/// many physical sockets by default
/// ([`DirectAcceptConfig::with_max_established_peers`]). Sockets that haven't
/// finished the Connect handshake are bounded by the connect timeout instead,
/// never by this value.
pub const DIRECT_ACCEPT_IDLE_TIMEOUT: Duration = Duration::from_secs(360);

/// NPDU receive channel capacity for the listener.
///
/// The hub transport's capacity, which the shared admission checks; delivery
/// uses `try_send` and drops on full with a throttled warning, never blocking
/// the accept loop.
const DIRECT_ACCEPT_NPDU_CHANNEL_CAPACITY: usize = SC_NPDU_QUEUE_CAPACITY;

/// Default Connect-handshake wait for an accepted peer (owner-local).
const DIRECT_ACCEPT_DEFAULT_CONNECT_TIMEOUT_MS: u64 = 10_000;

/// Largest connect wait `start` accepts, as for the hub's handshake stages.
const DIRECT_ACCEPT_MAX_CONNECT_TIMEOUT: Duration = Duration::from_secs(300);

/// Largest idle bound `start` accepts. Deadlines are later computed as
/// "now + bound", so a cap far below the clock's range keeps that from
/// overflowing however long the process runs.
const DIRECT_ACCEPT_MAX_IDLE_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);

/// Opt-in direct-listener configuration (default off: no listener exists).
///
/// Construct with [`DirectAcceptConfig::new`] and pass to
/// [`DirectListener::start`]. The local VMAC must be neither all-zero nor
/// broadcast and the device UUID must be nonzero; startup rejects reserved
/// identity before binding, like the hub transport.
#[derive(Clone, Debug)]
pub struct DirectAcceptConfig {
    bind_addr: SocketAddr,
    local_vmac: Vmac,
    device_uuid: [u8; 16],
    pub(super) tls: ScNodeTlsConfig,
    connect_timeout: Duration,
    idle_timeout: Duration,
    max_established_peers: usize,
    max_handshakes_per_source: usize,
    npdu_admission_policy: ScNpduAdmissionPolicy,
    max_bvlc_length: u16,
    max_apdu_length: u16,
    /// The port configuration each accept takes its TLS configuration
    /// from, in place of `tls`, when built by [`Self::for_port`] (#2852).
    pub(super) port: Option<super::ScPortTls>,
}

impl DirectAcceptConfig {
    pub(crate) fn matches_identity(&self, vmac: Vmac, uuid: [u8; 16]) -> bool {
        self.local_vmac == vmac && self.device_uuid == uuid
    }

    /// Configure an opt-in direct listener.
    ///
    /// `bind_addr` is the local TCP address to bind (e.g.
    /// `127.0.0.1:0` for a loopback test port). `local_vmac` and
    /// `device_uuid` are advertised in Connect-Accept exactly as
    /// configured; the caller provisions and durably reuses the UUID.
    /// `tls` supplies both the server identity and the mandatory
    /// operational-client trust.
    pub fn new(
        bind_addr: SocketAddr,
        local_vmac: Vmac,
        device_uuid: [u8; 16],
        tls: ScNodeTlsConfig,
    ) -> Self {
        Self {
            bind_addr,
            local_vmac,
            device_uuid,
            tls,
            connect_timeout: Duration::from_millis(DIRECT_ACCEPT_DEFAULT_CONNECT_TIMEOUT_MS),
            idle_timeout: DIRECT_ACCEPT_IDLE_TIMEOUT,
            max_established_peers: DIRECT_ACCEPT_MAX_ESTABLISHED_PEERS,
            max_handshakes_per_source: DIRECT_ACCEPT_MAX_HANDSHAKES_PER_SOURCE,
            npdu_admission_policy: ScNpduAdmissionPolicy::default(),
            max_bvlc_length: crate::sc_limits::DEFAULT_MAX_BVLC_LENGTH,
            max_apdu_length: crate::sc_limits::LOCAL_RECEIVE_NPDU_CAPACITY,
            port: None,
        }
    }

    /// Set the Connect-handshake wait (builder-style; default 10 seconds).
    ///
    /// Each handshake stage (TLS, WebSocket upgrade, Connect-Request) gets
    /// this long, and it also bounds each send on an established link.
    /// [`DirectListener::start`] rejects zero and values above 300 seconds
    /// before binding.
    pub fn with_connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }

    /// Set the idle bound for an established connection (builder-style;
    /// default [`DIRECT_ACCEPT_IDLE_TIMEOUT`], 360 seconds).
    ///
    /// The link closes after this long without a binary (BVLC) frame from
    /// the peer; this node's own writes don't extend it (see
    /// [`DIRECT_ACCEPT_IDLE_TIMEOUT`]). [`DirectListener::start`] rejects zero and values
    /// above one day before binding.
    ///
    /// Raise it for an initiator whose heartbeat timeout is set above 300
    /// seconds, which Annex AB.6.3 doesn't forbid for a configurable timer.
    /// A value under 300 seconds is allowed as a deliberate local choice
    /// (for example, to reclaim sockets faster on a small device), but it
    /// costs interoperability: an initiator whose heartbeat timeout is longer
    /// gets dropped whenever the link goes quiet and must reconnect. A longer
    /// value keeps idle peers' slots and sockets for longer; the
    /// established-peer and physical-socket caps still bound the total. The
    /// Connect handshake has its own bound,
    /// [`with_connect_timeout`](Self::with_connect_timeout).
    pub fn with_idle_timeout(mut self, timeout: Duration) -> Self {
        self.idle_timeout = timeout;
        self
    }

    /// Set the established accepted-peer limit M (builder-style).
    ///
    /// Pending handshakes are bounded by M; physical sockets, including
    /// retiring replacements, by 2M. Startup rejects overflow before binding.
    ///
    /// Values above zero are honored; zero is replaced with one so the
    /// listener can always make progress for its first peer.
    pub fn with_max_established_peers(mut self, max: usize) -> Self {
        self.max_established_peers = max.max(1);
        self
    }

    /// Set the cap on pending handshakes from one source address
    /// (builder-style; default [`DIRECT_ACCEPT_MAX_HANDSHAKES_PER_SOURCE`],
    /// 4; #2914).
    ///
    /// A source is an IPv4 address (an IPv4-mapped IPv6 address counting
    /// as its IPv4 address), the /64 of an off-link IPv6 address, or the
    /// whole address of an on-link IPv6 peer: link-local, or in the /64 of
    /// the listener address it connected to. A connection holds its place
    /// from TCP accept, through TLS, the WebSocket upgrade and the Connect
    /// exchange, until it is established or ends. Unlike the hub's, this
    /// cap applies always and is checked before the others, so one host
    /// without a certificate cannot take more than its share of the few
    /// pending slots. Hosts behind one NAT address, or in one off-link /64,
    /// share it. A value at or above the established-peer limit leaves only
    /// that cap on pending handshakes. [`DirectListener::start`] rejects
    /// zero before binding.
    pub fn with_max_handshakes_per_source(mut self, max: usize) -> Self {
        self.max_handshakes_per_source = max;
        self
    }

    /// Set the per-origin queued-NPDU quota (builder-style).
    ///
    /// Defaults to 32 per peer VMAC in the 256-item listener queue, as on the
    /// hub path (#1712). [`DirectListener::start`] validates
    /// the limit before binding and rejects zero or above-capacity values;
    /// the aggregate cap stays the fixed channel capacity. The peer VMAC is
    /// a scheduling key, never identity.
    pub fn with_npdu_per_origin_limit(mut self, limit: usize) -> Self {
        self.npdu_admission_policy.per_origin_limit = limit;
        self
    }

    /// Set the per-peer limit on inbound network-layer messages
    /// (builder-style; default [`ScControlRateLimit::default`](crate::sc::ScControlRateLimit::default), #518).
    /// Each verified peer certificate has one budget, whatever VMAC it uses
    /// and however often it reconnects. A message over budget is dropped silently and counted in
    /// `control_rate_drops`; APDUs are never charged. [`DirectListener::start`]
    /// validates it before binding.
    pub fn with_control_rate_limit(mut self, limit: crate::sc::ScControlRateLimit) -> Self {
        self.npdu_admission_policy.control_rate = limit;
        self
    }
}

/// Opt-in direct-connection listener.
///
/// Created by [`DirectListener::start`]; dropping aborts the accept loop
/// and signals accepted connections to close. Use [`DirectListener::stop`]
/// to await accept-loop cleanup. Accepted NPDUs arrive on the returned
/// channel as [`ReceivedNpdu`] with `source_mac` set to the peer VMAC
/// learned in its Connect-Request and `link_layer_group` always false
/// (direct connections carry unicast only).
pub struct DirectListener {
    local_addr: SocketAddr,
    accept_task: Option<JoinHandle<()>>,
    shutdown: watch::Sender<bool>,
    active: Arc<AtomicUsize>,
    #[cfg(test)]
    pending: Arc<PendingHandshakes>,
    /// Shared with a node switch's outbound peers; [`Self::sessions`] lists
    /// only the accepted ones.
    pub(super) membership: Arc<DirectMembership>,
    npdu_admission: Arc<ScNpduAdmission>,
}

/// Invalidate registrations even if the accept task is cancelled before its
/// first poll, exits unexpectedly, or unwinds. No separate monitor task.
struct ListenerStopped(watch::Sender<bool>);

impl Drop for ListenerStopped {
    fn drop(&mut self) {
        self.0.send_replace(true);
    }
}

impl DirectListener {
    pub(crate) fn shutdown_signal(&self) -> watch::Sender<bool> {
        self.shutdown.clone()
    }

    pub(crate) fn shutdown_status(&self) -> watch::Receiver<bool> {
        self.shutdown.subscribe()
    }

    /// Start an opt-in direct listener.
    ///
    /// Binds `config.bind_addr`, begins accepting direct peers on a
    /// background task, and returns the listener plus the inbound NPDU
    /// receiver. No hub, failover, discovery, or dial-out state changes.
    /// Without this call no socket exists and inbound direct dials are
    /// refused, preserving current default behavior bit-for-bit.
    pub async fn start(
        config: DirectAcceptConfig,
    ) -> Result<(Self, mpsc::Receiver<ReceivedNpdu>), Error> {
        Self::start_shared(config, Arc::new(DirectMembership::default())).await
    }

    pub(crate) async fn start_shared(
        config: DirectAcceptConfig,
        membership: Arc<DirectMembership>,
    ) -> Result<(Self, mpsc::Receiver<ReceivedNpdu>), Error> {
        let refused = |label| Err(Error::invalid_config(label));
        if config.max_established_peers.checked_mul(2).is_none() {
            return refused("direct accepted-peer limit overflows physical socket capacity");
        }
        membership.accepts_up_to(config.max_established_peers);
        if let Some(port) = &config.port {
            port.bind_direct(&membership);
        }
        if config.max_handshakes_per_source == 0 {
            return refused("direct accept handshakes per source must be nonzero");
        }
        if config.device_uuid == [0; 16] {
            return refused("direct accept device UUID is all-zero");
        }
        if config.local_vmac == [0; 6] || config.local_vmac == [0xFF; 6] {
            return refused("direct accept VMAC is zero or broadcast");
        }
        config.npdu_admission_policy.validate()?;
        super::key_exchange::warn_at_start("direct listener", config.tls.key_exchange());
        super::authentication::warn_at_start("direct listener", config.tls.authentication_policy());
        validate_timeout(
            "connect",
            config.connect_timeout,
            DIRECT_ACCEPT_MAX_CONNECT_TIMEOUT,
        )?;
        validate_timeout("idle", config.idle_timeout, DIRECT_ACCEPT_MAX_IDLE_TIMEOUT)?;
        let npdu_admission = Arc::new(ScNpduAdmission::new(config.npdu_admission_policy));
        let listener = TcpListener::bind(config.bind_addr)
            .await
            .map_err(|e| Error::Transport(context(e, "direct accept bind failed")))?;
        let local_addr = listener.local_addr().map_err(|e| {
            Error::Transport(context(e, "direct accept could not read local address"))
        })?;
        let (npdu_tx, npdu_rx) = mpsc::channel(DIRECT_ACCEPT_NPDU_CHANNEL_CAPACITY);
        let (shutdown, shutdown_rx) = watch::channel(false);
        let active = Arc::new(AtomicUsize::new(0));
        // A hard cap per source: it applies from the first pending
        // handshake (#2914).
        let pending = Arc::new(PendingHandshakes::new(
            config.max_handshakes_per_source,
            config.max_established_peers,
            0,
        ));
        let task = tokio::spawn(accept_loop(AcceptLoop {
            listener,
            config,
            shutdown: shutdown_rx,
            active: Arc::clone(&active),
            stopped: ListenerStopped(shutdown.clone()),
            pending: Arc::clone(&pending),
            shared: ListenerShared {
                npdu_tx,
                npdu_admission: Arc::clone(&npdu_admission),
                membership: Arc::clone(&membership),
                warnings: Arc::default(),
            },
        }));
        debug!("BACnet/SC direct listener on {local_addr}");
        Ok((
            Self {
                local_addr,
                accept_task: Some(task),
                shutdown,
                active,
                #[cfg(test)]
                pending,
                membership,
                npdu_admission,
            },
            npdu_rx,
        ))
    }

    /// The address the listener is bound to.
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Physical accepted sockets, including pending and retiring generations.
    /// May reach twice the configured established accepted-peer limit.
    pub fn active_connections(&self) -> usize {
        self.active.load(Ordering::Relaxed)
    }

    /// Read this listener's NPDU drop counts, including after [`Self::stop`].
    ///
    /// Count-only and saturating: per-origin fairness drops, aggregate-full
    /// drops, and closed-receiver drops in Closed > fairness > Full order.
    /// No per-VMAC statistics or wire response is created.
    pub fn npdu_drop_counts(&self) -> ScNpduDropCounts {
        self.npdu_admission.drop_counts()
    }

    /// Stop admission and await accept-loop cleanup.
    ///
    /// Each established connection gets a Disconnect-Request and a close
    /// with 1000, within a one-second grace, and is then dropped whether or
    /// not they went out (#2520). The Disconnect-ACK and the answering close
    /// are not awaited. A connection still in its handshake is dropped.
    pub async fn stop(&mut self) {
        self.shutdown.send_replace(true);
        if let Some(task) = self.accept_task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for DirectListener {
    fn drop(&mut self) {
        self.shutdown.send_replace(true);
        if let Some(task) = self.accept_task.take() {
            task.abort();
        }
    }
}

/// A zero connect wait would refuse every peer and a zero idle bound would
/// close every link at once; the caps keep "now + timeout" deadlines,
/// computed in every connection task, far from overflowing.
fn validate_timeout(name: &str, timeout: Duration, max: Duration) -> Result<(), Error> {
    if timeout.is_zero() || timeout > max {
        return Err(Error::InvalidConfig(bacnet_types::error::Refusal::text(
            format!("direct accept {name} timeout must be above zero and at most {max:?}"),
        )));
    }
    Ok(())
}

#[allow(clippy::result_large_err)]
fn direct_subprotocol_response(
    request: &tokio_tungstenite::tungstenite::handshake::server::Request,
    mut response: tokio_tungstenite::tungstenite::handshake::server::Response,
) -> Result<
    tokio_tungstenite::tungstenite::handshake::server::Response,
    tokio_tungstenite::tungstenite::handshake::server::ErrorResponse,
> {
    let offered = request
        .headers()
        .get("Sec-WebSocket-Protocol")
        .and_then(|v| v.to_str().ok())
        .map(|s| {
            s.split(',')
                .any(|p| p.trim() == BACNET_SC_DIRECT_SUBPROTOCOL)
        })
        .unwrap_or(false);
    if !offered {
        return Err(tokio_tungstenite::tungstenite::http::Response::builder()
            .status(tokio_tungstenite::tungstenite::http::StatusCode::BAD_REQUEST)
            .body(Some(format!(
                "BACnet/SC direct requires WebSocket subprotocol {BACNET_SC_DIRECT_SUBPROTOCOL}"
            )))
            .expect("static WebSocket error response is valid"));
    }
    response.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        BACNET_SC_DIRECT_SUBPROTOCOL
            .parse()
            .expect("static direct subprotocol is a valid header value"),
    );
    Ok(response)
}

/// Everything the accept loop owns for the life of the listener.
struct AcceptLoop {
    listener: TcpListener,
    config: DirectAcceptConfig,
    shutdown: watch::Receiver<bool>,
    active: Arc<AtomicUsize>,
    /// Signals listener stop to the handle when the loop ends.
    stopped: ListenerStopped,
    pending: Arc<PendingHandshakes>,
    shared: ListenerShared,
}

async fn accept_loop(state: AcceptLoop) {
    let AcceptLoop {
        listener,
        config,
        mut shutdown,
        active,
        stopped: _stopped,
        pending,
        shared,
    } = state;
    let mut peers = tokio::task::JoinSet::new();
    loop {
        let accepted = tokio::select! {
            biased;
            _ = shutdown.changed() => break,
            Some(_) = peers.join_next(), if !peers.is_empty() => continue,
            accepted = listener.accept() => accepted,
        };
        let (tcp, peer_addr) = match accepted {
            Ok(v) => v,
            Err(e) => {
                warn!("direct accept error: {e}");
                continue;
            }
        };
        let sockets = (&active, config.max_established_peers * 2);
        // The local address tells an on-link IPv6 peer from an off-link one.
        let peer = (peer_addr, tcp.local_addr().ok().map(|local| local.ip()));
        let Some((pending_guard, guard)) =
            admission::admit(&pending, sockets, peer, &shared.warnings)
        else {
            (shared.membership).request_failed(peer_addr, None, RequestFailure::AT_CAPACITY);
            drop(tcp);
            continue;
        };
        // The TLS budget runs from admission, as at the hub, not from the
        // task's first poll.
        let tls_deadline = tokio::time::Instant::now() + config.connect_timeout;
        crate::sc_tls::disable_nagle(&tcp);
        let peer_config = config.clone();
        let peer_shared = shared.clone();
        let mut peer_shutdown = shutdown.clone();
        let peer_active = Arc::clone(&active);
        peers.spawn(async move {
            let _guard = guard;
            let _active = peer_active;
            let established = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let serve = serve_connection(
                tcp,
                (peer_addr, tls_deadline),
                peer_config,
                peer_shared,
                (
                    pending_guard,
                    Arc::clone(&established),
                    peer_shutdown.clone(),
                ),
            );
            tokio::pin!(serve);
            tokio::select! {
                biased;
                _ = raised(&mut peer_shutdown) => {},
                _ = &mut serve => return,
            }
            // An established link sees the shutdown too and sends its
            // Disconnect-Request and close; one still in its handshake is
            // dropped (#2520).
            if established.load(Ordering::Acquire) {
                let _ = tokio::time::timeout(crate::sc::CLOSE_GRACE, serve).await;
            }
        });
    }
    drop(listener);
    // Established links say goodbye within the close grace (#2520).
    let goodbyes = async { while peers.join_next().await.is_some() {} };
    let _ = tokio::time::timeout(crate::sc::CLOSE_GRACE, goodbyes).await;
    peers.shutdown().await;
}

// The chain comes only from rustls after a successful verifying handshake.
pub(super) fn verified_leaf_sha256(
    chain: Option<&[rustls::pki_types::CertificateDer<'_>]>,
) -> Option<[u8; 32]> {
    let leaf = chain?.first()?;
    Some(
        aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, leaf.as_ref())
            .as_ref()
            .try_into()
            .expect("SHA-256 output length"),
    )
}

/// The verified leaf certificate, parsed once per connection for the
/// provenance of everything the peer sends (#1965).
fn verified_leaf_certificate(
    chain: Option<&[rustls::pki_types::CertificateDer<'_>]>,
) -> crate::port::LeafCertificate {
    chain
        .and_then(<[_]>::first)
        .map_or_else(Default::default, |leaf| {
            crate::port::LeafCertificate::verified(Arc::new(super::ScPeerCertificate::new(
                leaf.as_ref(),
            )))
        })
}

// Each stage's future is boxed, once per connection, as in the hub's
// serve_connection: unboxed, the TLS accept, the tokio-tungstenite upgrade and
// the peer loop all put their whole futures in this debug-build frame (#953).
async fn serve_connection(
    tcp: tokio::net::TcpStream,
    (peer_addr, tls_deadline): (SocketAddr, tokio::time::Instant),
    config: DirectAcceptConfig,
    shared: ListenerShared,
    (pending, established, shutdown): (
        PendingSlot,
        Arc<std::sync::atomic::AtomicBool>,
        watch::Receiver<bool>,
    ),
) {
    let ListenerShared {
        npdu_tx,
        npdu_admission,
        membership,
        warnings,
    } = shared;
    // The port's accept setting is off: the connection closes unanswered
    // (#2852).
    let Some((tls, trust)) = config.tls_now() else {
        return;
    };
    // The first cause kept for this attempt stands (#2852).
    let first = crate::sc::failed_requests::FirstFailure::default();
    let failed = |failure| {
        if first.take() {
            membership.request_failed(peer_addr, None, failure);
        }
    };
    let accept = super::direct_tls_accept::accept(
        &tls,
        tcp,
        (peer_addr, tls_deadline),
        &warnings.connection,
        &failed,
    );
    let Some((tls_stream, mut session)) = accept.await else {
        return;
    };
    session.trust = trust;
    // The principal the TLS accept took from the verified leaf: this
    // connection's identity, and the holder of what it claims (#2954).
    let leaf_sha256 = session.principal.leaf_sha256();
    let certificate = verified_leaf_certificate(tls_stream.get_ref().1.peer_certificates());
    let ws_stream = match super::boxed(|| {
        tokio::time::timeout(
            config.connect_timeout,
            tokio_tungstenite::accept_hdr_async_with_config(
                tls_stream,
                direct_subprotocol_response,
                Some(crate::sc_limits::websocket(config.max_bvlc_length as usize)),
            ),
        )
    })
    .await
    {
        Ok(Ok(ws)) => ws,
        Ok(Err(e)) => {
            crate::warn_throttled!(
                warnings.connection,
                "direct WebSocket upgrade failed for {peer_addr}: {e}"
            );
            return failed(RequestFailure::UPGRADE_FAILED);
        }
        Err(_) => {
            debug!("direct WebSocket upgrade timed out for {peer_addr}");
            return failed(RequestFailure::UPGRADE_TIMEOUT);
        }
    };
    let (mut write, mut read) = ws_stream.split();
    let recorder = (&membership, &first);
    let handshake = bounded_handshake(&mut write, &mut read, &config, session, recorder, &warnings);
    let Some((member, _limits)) = super::boxed(|| handshake).await else {
        return;
    };
    drop(pending);
    established.store(true, Ordering::Release);
    let identity = crate::port::DirectScIdentity::verified(leaf_sha256, member.generation);
    // Socket task owns retirement even if a short-lived send admission holds
    // another strong reference. Capabilities themselves keep only a Weak.
    let _retire = RetireMember(&member);
    let response = crate::port::DirectResponse::new(&member, identity);
    let provenance = crate::port::TransportProvenance::verified_direct_peer(identity, certificate);
    let mut responses = member.take_writes();
    super::boxed(|| {
        serve_npdu_loop(
            &mut write,
            &mut read,
            &config,
            AdmittedDirectPeer {
                address: peer_addr,
                member: &member,
                provenance,
                response,
                warnings: &warnings,
                shutdown,
            },
            &npdu_tx,
            &npdu_admission,
            &mut responses,
        )
    })
    .await;
}

/// [`serve_handshake`] within the connect wait. When the wait runs out the
/// end is an orderly one, 1000, as the hub's (#2520), and the attempt is
/// kept as a timeout unless the handshake had already kept why it refused
/// the request (it was still writing the NAK). This bound fires before the
/// handshake's own on its first frame.
async fn bounded_handshake<W>(
    write: &mut W,
    read: &mut W::Read,
    config: &DirectAcceptConfig,
    session: DirectSession,
    (membership, first): (
        &Arc<DirectMembership>,
        &crate::sc::failed_requests::FirstFailure,
    ),
    warnings: &DirectWarnings,
) -> Option<(Arc<Membership>, (u16, u16))>
where
    W: DirectWs,
{
    let peer_addr = session.peer_address;
    let handshake = serve_handshake(write, read, config, session, (membership, first), warnings);
    match tokio::time::timeout(config.connect_timeout, handshake).await {
        Ok(outcome) => outcome,
        Err(_) => {
            debug!("direct handshake timed out for {peer_addr}");
            if first.take() {
                membership.request_failed(peer_addr, None, RequestFailure::CONNECT_TIMEOUT);
            }
            socket::close_with(write, Some(crate::sc::CLOSE_NORMAL)).await;
            None
        }
    }
}

async fn serve_handshake<W>(
    write: &mut W,
    read: &mut W::Read,
    config: &DirectAcceptConfig,
    session: DirectSession,
    (membership, first): (
        &Arc<DirectMembership>,
        &crate::sc::failed_requests::FirstFailure,
    ),
    warnings: &DirectWarnings,
) -> Option<(Arc<Membership>, (u16, u16))>
where
    W: DirectWs,
{
    let peer_addr = session.peer_address;
    let failed_as = |claimed, failure| {
        if first.take() {
            membership.request_failed(peer_addr, claimed, failure);
        }
    };
    let failed = |failure| failed_as(None, failure);
    let data = match tokio::time::timeout(config.connect_timeout, read.next_data()).await {
        Ok(Some(Ok(DirectFrame::Binary(data)))) => data,
        Ok(Some(Ok(_))) => {
            crate::warn_throttled!(
                warnings.connection,
                "direct non-binary frame from {peer_addr}, closing with 1003"
            );
            failed(RequestFailure::NOT_A_CONNECT_REQUEST);
            socket::refuse_non_binary(write).await;
            return None;
        }
        Ok(Some(Err(e))) => {
            crate::warn_throttled!(
                warnings.connection,
                "direct handshake recv error from {peer_addr}: {e}"
            );
            failed(RequestFailure::RECEIVE_ERROR);
            return None;
        }
        Ok(None) => return None,
        Err(_) => {
            debug!("direct handshake timed out for {peer_addr}");
            failed(RequestFailure::CONNECT_TIMEOUT);
            socket::close_with(write, Some(crate::sc::CLOSE_NORMAL)).await;
            return None;
        }
    };
    // From here each refusal closes: 1000 after a refusal NAK, no status
    // for the peer's fault, as the hub's refusals do (#2520).
    if data.len() > config.max_bvlc_length as usize {
        crate::warn_throttled!(
            warnings.connection,
            "direct handshake frame exceeds local Max-BVLC-Length, closing {peer_addr}"
        );
        failed(RequestFailure::NOT_A_CONNECT_REQUEST);
        socket::close_with(write, None).await;
        return None;
    }
    let msg = match decode_sc_message(&data) {
        Ok(msg) => msg,
        Err(e) => {
            crate::warn_throttled!(
                warnings.connection,
                "direct handshake decode error from {peer_addr}: {e}"
            );
            failed(RequestFailure::NOT_A_CONNECT_REQUEST);
            socket::close_with(write, None).await;
            return None;
        }
    };
    if msg.function != ScFunction::ConnectRequest {
        debug!("direct handshake expected Connect-Request from {peer_addr}, closing");
        failed(RequestFailure::NOT_A_CONNECT_REQUEST);
        socket::close_with(write, None).await;
        return None;
    }
    if let Err(nak) = validate_connect_request(&msg, &data) {
        // The claimed VMAC and UUID of a malformed request are not read.
        let code = crate::sc_frame::connect_message_error(&msg).unwrap_or(ErrorCode::OTHER);
        failed(RequestFailure::malformed((ErrorClass::COMMUNICATION, code)));
        if let Some(nak) = nak {
            let _ = write.send_data(&nak).await;
        }
        socket::close_with(write, None).await;
        return None;
    }
    let mut peer_vmac = [0u8; 6];
    peer_vmac.copy_from_slice(&msg.payload[0..6]);
    let mut peer_uuid = [0; 16];
    peer_uuid.copy_from_slice(&msg.payload[6..22]);
    let claim = Claim {
        uuid: peer_uuid,
        vmac: peer_vmac,
        holder: Some(session.principal),
    };
    let reservation = match membership.reserve(
        claim,
        config.device_uuid,
        config.local_vmac,
        DirectRole::Accepted,
        config.max_established_peers,
    ) {
        Ok(reservation) => reservation,
        Err(refusal) => {
            if refusal == Refusal::OtherHolder {
                crate::warn_throttled!(
                    warnings.connection,
                    "direct peer {peer_addr} ({:?}) refused: it claims Device UUID {:032x}, \
                     which another certificate holds",
                    session.principal,
                    u128::from_be_bytes(peer_uuid)
                );
            }
            failed_as(
                Some((peer_vmac, peer_uuid)),
                RequestFailure::refused(refusal_error(refusal)),
            );
            let nak = admission_nak(msg.message_id, refusal);
            let mut buf = BytesMut::new();
            encode_sc_message(&mut buf, &nak);
            if write.send_data(&buf).await.is_ok() {
                socket::close_with(write, Some(crate::sc::CLOSE_NORMAL)).await;
            }
            return None;
        }
    };
    let accept = build_connect_accept(msg.message_id, config);
    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &accept);
    if write.send_data(&buf).await.is_err() {
        return None;
    }
    debug!("direct handshake accepted {peer_addr} vmac={peer_vmac:02x?}");
    // No await between successful Accept and publication: cancellation cannot
    // expose a successful but unregistered contender at this boundary.
    Some((
        reservation.with_session(session).commit_with_limits(
            (
                u16::from_be_bytes([msg.payload[22], msg.payload[23]]),
                u16::from_be_bytes([msg.payload[24], msg.payload[25]]),
            ),
            config.connect_timeout,
        ),
        (
            u16::from_be_bytes([msg.payload[22], msg.payload[23]]),
            u16::from_be_bytes([msg.payload[24], msg.payload[25]]),
        ),
    ))
}

/// Immutable context for this task, never looked up again by claimed VMAC.
struct AdmittedDirectPeer<'a> {
    address: SocketAddr,
    member: &'a Membership,
    /// Verified identity and leaf certificate, built once for the connection.
    provenance: crate::port::TransportProvenance,
    response: crate::port::DirectResponse,
    warnings: &'a DirectWarnings,
    /// The listener's shutdown: an orderly end, as a retirement is (#2520).
    shutdown: watch::Receiver<bool>,
}

/// The throttles on one listener's warnings about its peers (#1950), shared
/// by all its connections, so a peer that floods bad frames or reconnects
/// over and over warns once per
/// [`WARNING_INTERVAL`](crate::warn_throttle::WARNING_INTERVAL) for each,
/// and the rest log at debug.
#[derive(Debug, Default)]
pub(super) struct DirectWarnings {
    /// Connections refused, or lost before the handshake completed.
    pub(super) connection: WarnThrottle,
    /// Frames dropped, and reads failed, on established connections.
    pub(super) frame: WarnThrottle,
}

/// What every connection of one listener shares.
#[derive(Clone)]
struct ListenerShared {
    npdu_tx: mpsc::Sender<ReceivedNpdu>,
    npdu_admission: Arc<ScNpduAdmission>,
    membership: Arc<DirectMembership>,
    warnings: Arc<DirectWarnings>,
}

struct RetireMember<'a>(&'a Membership);
impl Drop for RetireMember<'_> {
    fn drop(&mut self) {
        self.0.retire();
    }
}

use crate::sc::direct_receive::{DirectMuDecision, direct_must_understand_decision};
fn direct_npdu(msg: &ScMessage, config: &DirectAcceptConfig) -> Option<Bytes> {
    crate::sc::direct_receive::direct_npdu(msg, config.max_apdu_length)
}

#[path = "direct_response_loop.rs"]
mod response_loop;
use response_loop::serve_npdu_loop;

#[path = "direct_socket.rs"]
mod socket;

#[path = "direct_handshake_replies.rs"]
mod replies;
use replies::{admission_nak, build_connect_accept, refusal_error};

#[path = "direct_admission.rs"]
mod admission;
use socket::{DirectFrame, DirectWs, DirectWsRead, raised};

#[cfg(test)]
#[path = "direct_accept_tests.rs"]
pub(crate) mod direct_accept_tests;

#[cfg(test)]
#[path = "rb08_direct_accept_provenance_tests.rs"]
mod rb08_direct_accept_provenance_tests;

#[cfg(test)]
#[path = "rb11_direct_accept_fairness_tests.rs"]
mod rb11_direct_accept_fairness_tests;
