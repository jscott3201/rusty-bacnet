//! BACnetClient: high-level and low-level request APIs.
//!
//! The client owns a NetworkLayer, spawns an APDU dispatch task, and provides
//! methods for sending confirmed and unconfirmed BACnet requests.
//! Replies to inbound accepted-direct confirmed requests use the original sealed
//! response capability before any prompt channel, without address fallback on
//! retirement or invalid authority. This does not change outgoing transaction
//! correlation, retries or their segmented controls.

use std::collections::HashMap;
use std::net::Ipv4Addr;
#[cfg(feature = "ipv6")]
use std::net::Ipv6Addr;
use std::sync::Arc;
#[cfg(test)]
use std::time::Instant;

use bytes::{Bytes, BytesMut};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Duration;
#[cfg(test)]
use tokio::time::timeout;
use tracing::{debug, warn};

use bacnet_encoding::apdu::{
    self, AbortPdu, Apdu, ConfirmedRequest as ConfirmedRequestPdu, RejectPdu,
    SegmentAck as SegmentAckPdu, SimpleAck, encode_apdu, validate_max_apdu_length,
    validate_max_segments,
};
use bacnet_encoding::npdu::NpduAddress;
#[cfg(test)]
use bacnet_encoding::npdu::{Npdu, encode_npdu};
use bacnet_endpoint_core::coordinator::{CanonicalPeer, OutboundTransactionCoordinator};
use bacnet_network::layer::NetworkLayer;
use bacnet_npdu::NetworkPriority;
use bacnet_services::cov::CovNotificationRequest;
use bacnet_transport::any::AnyTransport;
use bacnet_transport::bbmd_lookup::BbmdResolver;
use bacnet_transport::bip::{BipMode, BipMulticast, BipTransport};
#[cfg(feature = "ipv6")]
use bacnet_transport::bip6::{Bip6ForeignDeviceConfig, Bip6Transport};
use bacnet_transport::port::{TransportPort, TransportProvenance};
use bacnet_transport::warn_throttle::WarnThrottle;
use bacnet_transport::warn_throttled;
use bacnet_types::MacAddr;
use bacnet_types::enums::{
    ConfirmedServiceChoice, RejectReason, Segmentation, UnconfirmedServiceChoice,
};
use bacnet_types::error::{Error, Lifecycle, Refusal, RemoteError};

use crate::discovery::{Change, DeviceTable, DiscoveredDevice, RoutedDeviceConfig};
use crate::segmentation::{
    SegmentReceiver, SegmentedPduType, duplicate_in_window, max_segment_payload, split_payload,
};
use crate::sync_mutex::SyncMutex;
use crate::tsm::{
    ProgressReceiver, RequestTimerExpiration, SegmentAckPhase, SegmentTimerExpiration,
    SegmentedResponseAdmission, TransactionOwner, TransactionProgress, Tsm, TsmConfig, TsmResponse,
};
#[cfg(test)]
use transaction_cleanup::{SegmentedCleanupHook, SegmentedPostWaitCleanupHook};
use transaction_cleanup::{TransactionCleanup, TransactionGuard};

mod sent_services;
pub use sent_services::SENT_SERVICES;

/// Default COV notification broadcast channel capacity.
pub const DEFAULT_COV_CHANNEL_CAPACITY: usize = 64;

/// Maximum COV notification broadcast channel capacity accepted at startup.
pub const MAX_COV_CHANNEL_CAPACITY: usize = 65_536;

/// Device discovery event broadcast channel capacity.
pub const DEVICE_EVENT_CHANNEL_CAPACITY: usize = 64;

/// Type of change observed in the device discovery table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceEventKind {
    /// An I-Am added a device to the discovery table: from a new address,
    /// or from a known one announcing another instance, after that
    /// address's old device is reported `Lost`. Also a routed station on
    /// this client's own network that became its local row when the client
    /// learned the network's number, after its routed row is reported
    /// `Lost` (#2572).
    Discovered,
    /// A later I-Am from the same address, for the same instance, refreshed
    /// its row.
    Updated,
    /// A device left the table: purged as stale, replaced at its address
    /// by a device announcing another instance, or, as a routed station on
    /// this client's own network, folded into its local row once the client
    /// learned the network's number.
    Lost,
}

/// Notification emitted when the client observes a device discovery change.
#[derive(Debug, Clone)]
pub struct DeviceEvent {
    /// The kind of discovery-table change.
    pub kind: DeviceEventKind,
    /// Snapshot of the device entry after discovery/update or before removal.
    pub device: DiscoveredDevice,
}

/// Notification that the addresses claiming one Device instance changed
/// while two or more claim it, or claimed it just before.
///
/// The discovery table keeps a row for every claimant (see
/// [`DeviceTable`]). A contest begins or grows when an I-Am from another
/// address claims the instance, and shrinks or ends when the purge removes a
/// claimant, a claimant announces another instance, or a routed row on this
/// client's own network folds into its local row. Each notice describes the
/// table after that change.
#[derive(Debug, Clone)]
pub struct DeviceCollisionEvent {
    /// The Device instance claimed.
    pub instance: u32,
    /// The rows that claim it now, ordered by address: two or more while
    /// the contest lasts, fewer once it has ended.
    pub claimants: Vec<DiscoveredDevice>,
}

/// Client configuration.
#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// Local interface to bind.
    pub interface: Ipv4Addr,
    /// UDP port (0 for ephemeral).
    pub port: u16,
    /// Directed broadcast address.
    pub broadcast_address: Ipv4Addr,
    /// B/IP only: bind the interface address itself, so transports on other
    /// addresses of this host can share the port (#1538). Off by default.
    /// Needs an explicit interface; with port 0 the system picks a port free
    /// on that address (#3153). See
    /// `BipTransport::set_share_port_by_address` for what changes. Only the
    /// B/IP builder reads it; a transport passed to `start` has its own.
    pub share_port_by_address: bool,
    /// B/IP and B/IPv6: share an explicitly requested port with other
    /// sockets on this host, as before #2366 (B/IP) and #2385 (B/IPv6). Off
    /// by default: the transport claims the port, so a second bind of it
    /// fails. See `BipTransport::set_share_wildcard_port` and
    /// `Bip6Transport::set_share_wildcard_port` for what sharing costs. Only
    /// the B/IP and B/IPv6 builders read it; a transport passed to `start`
    /// has its own.
    pub share_wildcard_port: bool,
    /// How this client's requests wait: the APDU timeout (default 6 s),
    /// the retries (default 3), the segment timeout and the pacing
    /// interval, checked at build by [`RequestSettings::validate`].
    ///
    /// The segment timeout (Clause 5.3) is how long a segmented request
    /// waits for each Segment-ACK before it sends its window again, and,
    /// four times over, how long a segmented answer may pause between
    /// segments. Unset, it is the APDU timeout. An endpoint node's
    /// client takes its Device's APDU_Segment_Timeout (#2617).
    ///
    /// The pacing interval is the least time from the latest confirmed
    /// request sent to a destination finishing (reply, error or
    /// cancellation) to the next being sent; while it is still
    /// outstanding, the next waits that long after it was sent. A waiting
    /// request checks again when it wakes; requests waiting together go one
    /// at a time, in no promised order. A request given up before it went
    /// leaves no trace. Zero (the default) sends at once. A slow device
    /// then serves its other clients between this client's requests,
    /// paging a log or polling alike (#1535). Behind a router, whose path
    /// lease every device on that network shares, the pause after a reply
    /// holds for requests made one after another only. The endpoint client
    /// takes the same setting from its session (#1542).
    pub requests: RequestSettings,
    /// Maximum APDU length this client accepts. Each confirmed request
    /// advertises the largest valid bucket at or below both this and the
    /// transport's limit at that moment, so it follows a limit that changes
    /// after start (#2086).
    pub max_apdu_length: u16,
    /// Maximum segments this client accepts (`None` = unspecified): what
    /// its requests state, and the most it keeps of one segmented answer or
    /// notification. Stated only while the client receives segments.
    ///
    /// Values 0 and 1 are invalid. Finite values between the BACnet wire
    /// encodings are conservatively rounded down (for example, 5 advertises 4).
    pub max_segments: Option<u8>,
    /// Which ways this client segments (default
    /// [`Segmentation::SEGMENTED_BOTH`]), as a Device's
    /// Segmentation_Supported says it (#2617).
    ///
    /// While it receives segments (SEGMENTED_BOTH or SEGMENTED_RECEIVE) its
    /// requests state that it accepts a segmented answer, and it reassembles
    /// a confirmed request its sender segments before it answers it
    /// (#2646); otherwise such a request's first segment draws an Abort
    /// (SEGMENTATION_NOT_SUPPORTED). While it transmits them (SEGMENTED_BOTH
    /// or SEGMENTED_TRANSMIT) it sends a request too long for one APDU as
    /// segments; otherwise such a request fails before anything is sent,
    /// with [`SegmentationError::LocalCannotTransmit`](bacnet_types::error::SegmentationError::LocalCannotTransmit).
    /// Any other value fails the build. An endpoint node's client takes
    /// its Device's.
    pub segmentation: Segmentation,
    /// Proposed window size for segmented transfers (1-127, default 1).
    /// A segmented request sends segment zero alone with it and takes the
    /// window from the answer; a peer that leaves segment zero unanswered
    /// for a segment timeout gets the whole first window at once from then
    /// on (#2742).
    pub proposed_window_size: u8,
    /// Whether a Complex-ACK completes a request whose service is
    /// acknowledged with a Simple-ACK, such as WriteProperty, as a success
    /// (default `false`: it fails the request with
    /// [`Error::UnexpectedAck`],
    /// #2721). Turn it on only for a device found in the field that
    /// answers such requests with a Complex-ACK, whose answer this client
    /// then takes as the success the device means. A Simple-ACK for a
    /// service whose answer carries data stays an error either way.
    pub accept_complex_ack_for_simple_services: bool,
}

/// Additional client startup options.
#[derive(Clone)]
pub struct ClientOptions {
    /// Capacity of the COV notification broadcast channel.
    ///
    /// Slow receivers lag once more than this many notifications arrive before
    /// they call `recv()`. The default preserves the historical fixed capacity
    /// of 64.
    pub cov_channel_capacity: usize,
    /// Capacity of the independent event notification broadcast channel (default 64).
    /// Slow receivers observe lag; valid confirmed notifications are still acknowledged.
    pub event_channel_capacity: usize,
    confirmed_cov_notification_ack_policy: ConfirmedCOVNotificationAckPolicy,
    /// See [`Self::with_node_dcc_override`].
    node_dcc_override: bool,
    /// See [`Self::with_request_records`].
    request_records: Option<Arc<dyn outcome::RequestSink>>,
    /// See [`Self::with_network_number`].
    network_number: NetworkNumberSource,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            interface: Ipv4Addr::UNSPECIFIED,
            port: 0xBAC0,
            broadcast_address: Ipv4Addr::BROADCAST,
            share_port_by_address: false,
            share_wildcard_port: false,
            requests: RequestSettings::new(),
            max_apdu_length: 1476,
            max_segments: None,
            segmentation: Segmentation::SEGMENTED_BOTH,
            proposed_window_size: 1,
            accept_complex_ack_for_simple_services: false,
        }
    }
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            cov_channel_capacity: DEFAULT_COV_CHANNEL_CAPACITY,
            event_channel_capacity: DEFAULT_EVENT_CHANNEL_CAPACITY,
            confirmed_cov_notification_ack_policy:
                cov_notifications::default_confirmed_cov_notification_ack_policy(),
            node_dcc_override: false,
            request_records: None,
            network_number: NetworkNumberSource::default(),
        }
    }
}

/// The client's TSM, its configuration made from the client's here, once,
/// at start. The client's stays the source: a request's wait reads its
/// timers from it, not from the TSM (#2896).
pub(crate) fn new_coordinated_tsm(
    config: &ClientConfig,
    coordinator: Arc<OutboundTransactionCoordinator>,
) -> Tsm {
    Tsm::new_coordinated(
        TsmConfig {
            segment_timeout: config.requests.segment_timeout(),
            accept_complex_ack_for_simple_services: config.accept_complex_ack_for_simple_services,
            dropped_request_hold: config.requests.apdu_timeout(),
        },
        coordinator,
    )
}

impl ClientOptions {
    /// Set the COV notification broadcast channel capacity.
    pub fn with_cov_channel_capacity(mut self, capacity: usize) -> Self {
        self.cov_channel_capacity = capacity;
        self
    }
}

/// Generic builder for BACnetClient with a pre-built transport. The
/// transport type defaults to [`AnyTransport`], as [`BACnetClient`]'s does.
pub struct ClientBuilder<T: TransportPort = AnyTransport> {
    config: ClientConfig,
    options: ClientOptions,
    transport: Option<T>,
}

impl<T: TransportPort + 'static> ClientBuilder<T> {
    /// Set the pre-built transport.
    pub fn transport(mut self, transport: T) -> Self {
        self.transport = Some(transport);
        self
    }

    /// Set APDU timeout in milliseconds.
    pub fn apdu_timeout_ms(mut self, ms: u64) -> Self {
        self.config.requests = self
            .config
            .requests
            .with_apdu_timeout(std::time::Duration::from_millis(ms));
        self
    }

    /// Set the maximum APDU length this client accepts.
    pub fn max_apdu_length(mut self, len: u16) -> Self {
        self.config.max_apdu_length = len;
        self
    }

    /// Set the COV notification broadcast channel capacity.
    pub fn cov_channel_capacity(mut self, capacity: usize) -> Self {
        self.options.cov_channel_capacity = capacity;
        self
    }

    /// Build and start the client.
    pub async fn build(self) -> Result<BACnetClient<T>, Error> {
        let transport = self
            .transport
            .ok_or(Error::invalid_config("transport not set on ClientBuilder"))?;
        BACnetClient::start_with_options(self.config, transport, self.options).await
    }
}

/// BIP-specific builder that constructs `BipTransport` from interface/port/broadcast fields.
pub struct BipClientBuilder {
    config: ClientConfig,
    options: ClientOptions,
    mode: BipMode,
    multicast: Option<BipMulticast>,
    /// See [`Self::release_previous_bbmd`].
    release_previous_bbmd: bool,
    /// See [`Self::bbmd_resolver`].
    bbmd_resolver: Option<Arc<dyn BbmdResolver>>,
}

impl BipClientBuilder {
    /// Make the client a B/IP-M node in `multicast`'s group (Annex J.8), or,
    /// with `None` (the default), not: its broadcasts, Who-Is among them,
    /// go to the group, and it takes broadcasts only from the group. Needs
    /// an explicit [`interface`](Self::interface), and a nonzero
    /// [`port`](Self::port) unless the group has its own. A multicast TTL of
    /// 1, the default, keeps the group's traffic on the local network. See
    /// [`BipTransport::set_multicast`]; `build()` fails on what it refuses.
    ///
    /// ```no_run
    /// use bacnet_client::client::BACnetClient;
    /// use bacnet_transport::bip::BipMulticast;
    /// use std::net::Ipv4Addr;
    /// # async fn example() -> Result<(), bacnet_types::error::Error> {
    /// let group = BipMulticast::new(Ipv4Addr::new(239, 255, 66, 1))?;
    /// let client = BACnetClient::bip_builder()
    ///     .interface(Ipv4Addr::new(192, 0, 2, 20))
    ///     .multicast(Some(group))
    ///     .build()
    ///     .await?;
    /// client.stop().await?;
    /// # Ok(()) }
    /// ```
    pub fn multicast(mut self, multicast: Option<BipMulticast>) -> Self {
        self.multicast = multicast;
        self
    }

    /// Set the B/IP mode: a normal node (the default), a foreign device or
    /// a BBMD (#938). `build()` starts the client locally; a foreign device
    /// doesn't wait for its BBMD to accept the registration. Poll
    /// [`BACnetClient::foreign_registration`] for how it went: `registered`,
    /// and the last attempt's outcome, a refusal included. Invalid TTL or
    /// renewal settings fail `build()` before any I/O.
    ///
    /// ```no_run
    /// use bacnet_client::client::BACnetClient;
    /// use bacnet_transport::bip::{BipMode, ForeignDeviceConfig};
    /// use std::{net::Ipv4Addr, time::Duration};
    /// # async fn example() -> Result<(), bacnet_types::error::Error> {
    /// let client = BACnetClient::bip_builder()
    ///     .port(0)
    ///     .mode(BipMode::Foreign(ForeignDeviceConfig {
    ///         bbmd: (Ipv4Addr::new(192, 0, 2, 10), 47808).into(),
    ///         ttl: 60, renewal_interval: Some(Duration::from_secs(20)),
    ///     }))
    ///     .build().await?;
    /// // A successful local start alone does not establish registration.
    /// let registration = client.foreign_registration()?;
    /// let (registered, last_attempt) = (registration.registered, registration.last_outcome);
    /// client.stop().await?;
    /// # Ok(()) }
    /// ```
    pub fn mode(mut self, mode: BipMode) -> Self {
        self.mode = mode;
        self
    }

    /// Set the local interface IP.
    pub fn interface(mut self, ip: Ipv4Addr) -> Self {
        self.config.interface = ip;
        self
    }

    /// Set the UDP port (0 for ephemeral).
    pub fn port(mut self, port: u16) -> Self {
        self.config.port = port;
        self
    }

    /// Set the directed broadcast address.
    ///
    /// If this is the interface's own address, no broadcast sent to it is
    /// heard on Windows: see
    /// [`BipTransport::new`](bacnet_transport::bip::BipTransport::new).
    pub fn broadcast_address(mut self, addr: Ipv4Addr) -> Self {
        self.config.broadcast_address = addr;
        self
    }

    /// Bind the interface address itself, so transports on other addresses of
    /// this host can share the port, each getting only its own unicast
    /// (#1538). Off by default, which binds `0.0.0.0`. Needs an explicit
    /// [`interface`](Self::interface), or `build` fails; with port 0 the
    /// system picks a port free on that address (#3153).
    /// See [`BipTransport::set_share_port_by_address`] for what changes.
    pub fn share_port_by_address(mut self, enabled: bool) -> Self {
        self.config.share_port_by_address = enabled;
        self
    }

    /// Share an explicitly requested port with other sockets on this host
    /// that bind it the same way (#2366). Off by default: the transport
    /// claims the port, and `build` fails when another socket holds it. With
    /// sharing on, unicast to the port reaches only one of the sockets on
    /// it. See [`BipTransport::set_share_wildcard_port`].
    pub fn share_wildcard_port(mut self, enabled: bool) -> Self {
        self.config.share_wildcard_port = enabled;
        self
    }

    /// Set APDU timeout in milliseconds.
    pub fn apdu_timeout_ms(mut self, ms: u64) -> Self {
        self.config.requests = self
            .config
            .requests
            .with_apdu_timeout(std::time::Duration::from_millis(ms));
        self
    }

    /// Set the maximum APDU length this client accepts.
    pub fn max_apdu_length(mut self, len: u16) -> Self {
        self.config.max_apdu_length = len;
        self
    }

    /// Set the COV notification broadcast channel capacity.
    pub fn cov_channel_capacity(mut self, capacity: usize) -> Self {
        self.options.cov_channel_capacity = capacity;
        self
    }
}

// ---------------------------------------------------------------------------
// Multi-device batch operation types
// ---------------------------------------------------------------------------

/// Default concurrency limit for multi-device batch operations.
const DEFAULT_BATCH_CONCURRENCY: usize = 32;

mod batch_debug;

/// A request to read a single property from a discovered device.
#[derive(Debug, Clone)]
pub struct DeviceReadRequest {
    /// Device instance number (must be in the device table).
    pub device_instance: u32,
    /// Object to read from.
    pub object_identifier: bacnet_types::primitives::ObjectIdentifier,
    /// Property to read.
    pub property_identifier: bacnet_types::enums::PropertyIdentifier,
    /// Optional array index.
    pub property_array_index: Option<u32>,
}

/// Result of a single-property read from a device within a batch.
pub struct DeviceReadResult {
    /// Zero-based position of this occurrence in the original request vector.
    pub request_index: usize,
    /// The device instance this result corresponds to.
    pub device_instance: u32,
    /// The read result (Ok = decoded ACK, Err = protocol/timeout error).
    pub result: Result<bacnet_services::read_property::ReadPropertyACK, Error>,
}

/// A request to read multiple properties from a discovered device (RPM).
#[derive(Debug, Clone)]
pub struct DeviceRpmRequest {
    /// Device instance number (must be in the device table).
    pub device_instance: u32,
    /// ReadAccessSpecifications to send in a single RPM.
    pub specs: Vec<bacnet_types::constructed::ReadAccessSpecification>,
}

/// Result of an RPM to a single device within a batch.
pub struct DeviceRpmResult {
    /// Zero-based position of this occurrence in the original request vector.
    pub request_index: usize,
    /// The device instance this result corresponds to.
    pub device_instance: u32,
    /// The RPM result.
    pub result: Result<bacnet_services::rpm::ReadPropertyMultipleACK, Error>,
}

/// A request to write a single property on a discovered device.
#[derive(Clone)]
pub struct DeviceWriteRequest {
    /// Device instance number (must be in the device table).
    pub device_instance: u32,
    /// Object to write to.
    pub object_identifier: bacnet_types::primitives::ObjectIdentifier,
    /// Property to write.
    pub property_identifier: bacnet_types::enums::PropertyIdentifier,
    /// Optional array index.
    pub property_array_index: Option<u32>,
    /// Encoded property value bytes.
    pub property_value: Vec<u8>,
    /// Optional write priority (1-16).
    pub priority: Option<u8>,
}

/// Result of a single-property write to a device within a batch.
#[derive(Debug)]
pub struct DeviceWriteResult {
    /// Zero-based position of this occurrence in the original request vector.
    pub request_index: usize,
    /// The device instance this result corresponds to.
    pub device_instance: u32,
    /// The write result (Ok = success, Err = protocol/timeout error).
    pub result: Result<(), Error>,
}

/// The receive-side promises this client puts in every confirmed request.
///
/// Clause 20.1.2.3 and Clause 20.1.2.4 let the responder choose a response
/// form the requester can receive, so the same values must bound what
/// the dispatch loop is willing to take back. Keeping the pair together stops
/// the two halves from drifting as they are threaded through dispatch.
#[derive(Debug, Clone, Copy)]
struct ResponseLimits {
    /// Clause 20.1.2.3 'segmented-response-accepted'.
    segmented_response_accepted: bool,
    /// Most segments this client will hold for one reassembly.
    max_reassembly_segments: usize,
}

/// In-progress segmented receive state.
struct SegmentedReceiveState {
    receiver: SegmentReceiver,
    owner: TransactionOwner,
    /// Provenance snapshot at session open (RB-07). Compared by value on
    /// every later segment; a conflicting context fails closed (abort).
    /// Expires with the session; SC disconnect drops the transport queue so
    /// no snapshot outlives its connection.
    provenance: TransportProvenance,
    /// Immediate MAC used to send SegmentAck/Abort PDUs.
    reply_mac: MacAddr,
    /// The peer's SNET/SADR when the segments arrive through a router; the
    /// reply's DNET/DADR, or the router takes the reply for itself instead
    /// of forwarding it (Clause 6.5.2.1).
    reply_network: Option<NpduAddress>,
    /// Next expected sequence number (for gap detection).
    expected_next_seq: u8,
    /// Last sequence number in the previously completed receive window; the
    /// first segment is one of its own.
    initial_sequence_number: u8,
    /// Last segment accepted in order.
    last_sequence_number: u8,
    /// Duplicates silently discarded in the current receive window.
    duplicate_count: u8,
    /// Segments taken in order since the last positive acknowledgement.
    ///
    /// By Clause 5.4.4.4 the window also begins anew after a negative one
    /// for a gap. This count goes on instead, on purpose (#3257): the client
    /// acknowledges where the window with the gap was to end, earlier than
    /// the clause has it. A device that follows the clause then sends a few
    /// segments twice, and the answer comes whole. A device that sends only
    /// the rest of its old window after the gap, or repeats that window by
    /// its timer, waits for an acknowledgement at just that place. Without
    /// it, the first loses time or the whole answer, and the second the
    /// whole answer.
    window_position: u8,
    /// Window size this session answers with, 1 to 127 (Clause 5.4.4.3).
    actual_window_size: u8,
    /// How many distinct segments have been stored.
    ///
    /// Monotonic, and deliberately not derived from `expected_next_seq`, which
    /// is a `u8` and wraps: Clause 20.1.5.4 makes sequence numbers modulo 256,
    /// so after 256 segments the counter returns to a slot already occupied.
    /// This is the only value that can tell 257 segments from 1.
    accepted_segments: usize,
}

/// Key for tracking in-progress segmented receives:
/// (correlation_mac, invoke_id, provenance).
///
/// Including the immutable provenance snapshot gives cross-peer isolation:
/// the same MAC via different trust contexts never shares a reassembly
/// session. A conflicting provenance for an otherwise identical key is a
/// fail-closed abort, not a merge (RB-07 compat mode: no policy change).
type SegKey = (MacAddr, u8, TransportProvenance);

/// Key for routing inbound SegmentACKs to in-flight segmented sends:
/// (correlation_mac, invoke_id).
///
/// Compat mode: provenance is threaded to the dispatch point but does not
/// gate SegmentACK delivery (RB-09 consumes it later).
type SegAckKey = (MacAddr, u8);

struct SegmentAckRoute {
    /// Which transaction the route is for, and no hold on it: the dispatch
    /// task takes a route out with its request's cleanup, and a request
    /// that ends after that task has leaves its route here, where it must
    /// not keep the transaction's owner alive (#3024).
    owner: crate::tsm::TransactionIdentity,
    sender: mpsc::Sender<SegmentAckPdu>,
}

/// BACnet client with low-level and high-level request APIs.
///
/// `T` is the transport the client runs over. It defaults to
/// [`AnyTransport`], the type the builders' `build_any()` methods return,
/// so `BACnetClient` alone names a client over any built-in transport;
/// `BACnetClient<BipTransport>` and the like name one over a concrete
/// transport.
///
/// # Dropping a request
///
/// Every confirmed call, typed or not, is a
/// [`confirmed_request`](Self::confirmed_request), and dropping its future
/// keeps the request's invoke ID out of the client's pool for one APDU
/// timeout (#3037). That pool is shared by every device, so a caller that
/// drops requests quickly can use it up: see that method's "Dropping the
/// future".
//
// A new field here must be considered in `source_audit::runner` (#2617),
// which builds from these fields the copy of a client that runs an audited
// request: the copy shares the state the request path must share (the TSM,
// the layer, the discovery table, the routed paths, the segment-ack routes,
// the cleanup channel) and keeps its own pacer and no task. The compiler
// only checks that every field is set there, not that it is shared rightly,
// and a field the request path reads but the copy gets wrong changes what
// an audited request does without failing a build.
pub struct BACnetClient<T: TransportPort = AnyTransport> {
    config: ClientConfig,
    network: Arc<NetworkLayer<T>>,
    tsm: Arc<SyncMutex<Tsm>>,
    /// The discovery table, with the asking for the network's number
    /// beside it (#2572).
    device_table: Arc<network_number::Discovery>,
    cov_tx: broadcast::Sender<CovEvent>,
    event_tx: broadcast::Sender<ReceivedEventNotification>,
    device_tx: broadcast::Sender<DeviceEvent>,
    device_collision_tx: broadcast::Sender<DeviceCollisionEvent>,
    i_have_tx: broadcast::Sender<ReceivedIHave>,
    network_report_tx: broadcast::Sender<bacnet_network::layer::ReceivedNetworkReport>,
    /// The routing-table query's state (#2612), behind one pointer to keep
    /// the client small.
    routing_query: Arc<routing_table::RoutingQueries>,
    /// The tasks the client owns, which its stop and its drop end; `None`
    /// in the copy that runs an audited request, which owns none. Behind
    /// one pointer, as the request path never reads it (#2637).
    tasks: Option<Box<lifecycle::OwnedTasks>>,
    /// Owner-qualified channels feeding SegmentACKs to in-flight segmented sends.
    ///
    /// Dispatch may hold [`Self::tsm`] while acquiring this lock so phase
    /// validation and delivery cannot race terminal completion. No path may
    /// acquire the locks in the opposite order.
    seg_ack_senders: Arc<SyncMutex<HashMap<SegAckKey, SegmentAckRoute>>>,
    cleanup_tx: mpsc::UnboundedSender<TransactionCleanup>,
    #[cfg(test)]
    segmented_post_wait_cleanup: Arc<SegmentedPostWaitCleanupHook>,
    #[cfg(test)]
    segmented_cleanup: Arc<SegmentedCleanupHook>,
    /// The dispatch task's decode-warning throttle, for tests to read.
    #[cfg(test)]
    decode_warning: Arc<WarnThrottle>,
    /// The dispatch task's response-warning throttle, for tests to read.
    #[cfg(test)]
    response_warning: Arc<WarnThrottle>,
    local_mac: MacAddr,
    routed_path_limits: Arc<RoutedPathLimits>,
    /// See [`Self::group_source_request_drops`].
    group_source_request_drops: Arc<std::sync::atomic::AtomicU64>,
    pacer: Arc<pacing::RequestPacer>,
    /// Where each request's record goes as it ends (#3149); `None`, the
    /// default, for a client that makes none.
    outcomes: Option<Arc<dyn outcome::RequestSink>>,
}

impl BACnetClient<BipTransport> {
    /// Create a BIP-specific builder with interface/port/broadcast fields.
    pub fn bip_builder() -> BipClientBuilder {
        BipClientBuilder {
            config: ClientConfig::default(),
            options: ClientOptions::default(),
            mode: BipMode::Normal,
            multicast: None,
            release_previous_bbmd: false,
            bbmd_resolver: None,
        }
    }
}

#[cfg(feature = "sc-tls")]
impl BACnetClient<bacnet_transport::sc::ScTransport<bacnet_transport::sc_tls::TlsWebSocket>> {
    /// Create an SC-specific builder that connects to a BACnet/SC hub.
    #[cfg_attr(docsrs, doc(cfg(feature = "sc-tls")))]
    pub fn sc_builder() -> ScClientBuilder {
        ScClientBuilder {
            config: ClientConfig::default(),
            options: ClientOptions::default(),
            hub_url: String::new(),
            failover_hub_url: None,
            tls_config: None,
            vmac: [0; 6],
            device_uuid: [0; 16],
            heartbeat_interval_ms: 30_000,
            heartbeat_timeout_ms: 60_000,
            connect_timeout_ms: 10_000,
            reconnect: None,
            npdu_admission_policy: bacnet_transport::sc::ScNpduAdmissionPolicy::default(),
        }
    }
}

/// SC-specific client builder.
///
/// Created by [`BACnetClient::sc_builder()`].  Requires the `sc-tls` feature.
#[cfg(feature = "sc-tls")]
#[cfg_attr(docsrs, doc(cfg(feature = "sc-tls")))]
pub struct ScClientBuilder {
    config: ClientConfig,
    options: ClientOptions,
    hub_url: String,
    failover_hub_url: Option<String>,
    tls_config: Option<bacnet_transport::sc_tls::ScNodeTlsConfig>,
    vmac: bacnet_transport::sc_frame::Vmac,
    device_uuid: [u8; 16],
    heartbeat_interval_ms: u64,
    heartbeat_timeout_ms: u64,
    connect_timeout_ms: u64,
    reconnect: Option<bacnet_transport::sc::ScReconnectConfig>,
    npdu_admission_policy: bacnet_transport::sc::ScNpduAdmissionPolicy,
}

#[cfg(feature = "sc-tls")]
impl ScClientBuilder {
    /// Set the hub WebSocket URL (e.g. `wss://hub.example.com/bacnet`).
    pub fn hub_url(mut self, url: &str) -> Self {
        self.hub_url = url.to_string();
        self
    }

    /// Set the validated local node TLS policy, shared across initial and
    /// reconnect attempts (including normal TLS resumption).
    ///
    /// ```
    /// use bacnet_client::client::{BACnetClient, ScClientBuilder};
    /// use bacnet_transport::sc_tls::ScNodeTlsConfig;
    /// fn configured(tls: ScNodeTlsConfig) -> ScClientBuilder {
    ///     BACnetClient::sc_builder().tls_config(tls)
    /// }
    /// ```
    ///
    /// ```compile_fail,E0308
    /// use bacnet_client::client::BACnetClient;
    /// fn raw(config: std::sync::Arc<tokio_rustls::rustls::ClientConfig>) {
    ///     let _ = BACnetClient::sc_builder().tls_config(config);
    /// }
    /// ```
    pub fn tls_config(mut self, config: bacnet_transport::sc_tls::ScNodeTlsConfig) -> Self {
        self.tls_config = Some(config);
        self
    }

    /// Set the local VMAC address.
    pub fn vmac(mut self, vmac: [u8; 6]) -> Self {
        self.vmac = vmac;
        self
    }

    /// Set the persistent BACnet/SC device UUID.
    pub fn device_uuid(mut self, uuid: [u8; 16]) -> Self {
        self.device_uuid = uuid;
        self
    }

    /// Set the APDU timeout in milliseconds.
    pub fn apdu_timeout_ms(mut self, ms: u64) -> Self {
        self.config.requests = self
            .config
            .requests
            .with_apdu_timeout(std::time::Duration::from_millis(ms));
        self
    }

    /// Set the COV notification broadcast channel capacity.
    pub fn cov_channel_capacity(mut self, capacity: usize) -> Self {
        self.options.cov_channel_capacity = capacity;
        self
    }

    /// Set the heartbeat interval in milliseconds (default 30 000).
    pub fn heartbeat_interval_ms(mut self, ms: u64) -> Self {
        self.heartbeat_interval_ms = ms;
        self
    }

    /// Set the heartbeat timeout in milliseconds (default 60 000).
    pub fn heartbeat_timeout_ms(mut self, ms: u64) -> Self {
        self.heartbeat_timeout_ms = ms;
        self
    }

    /// Set the connect timeout in milliseconds (default 10 000). It bounds
    /// each hub dial (host lookup, TCP, TLS and WebSocket upgrade), including the ones
    /// `build()` makes, and each Connect-Request handshake.
    pub fn connect_timeout_ms(mut self, ms: u64) -> Self {
        self.connect_timeout_ms = ms;
        self
    }

    /// Set the maximum queued, unconsumed NPDUs per ingress path and source.
    ///
    /// Defaults to 32. The accepted range is 1 through 256; checked before
    /// TLS lookup or dialing. The aggregate queue remains fixed at 256.
    pub fn npdu_per_origin_limit(mut self, limit: usize) -> Self {
        self.npdu_admission_policy.per_origin_limit = limit;
        self
    }

    /// Set the per-source limit on inbound network-layer messages (default
    /// [`ScControlRateLimit::default`](bacnet_transport::sc::ScControlRateLimit::default),
    /// #518, #1969); see
    /// [`ScTransport::with_control_rate_limit`](bacnet_transport::sc::ScTransport::with_control_rate_limit).
    /// Checked with the NPDU quota before TLS lookup or dialing.
    pub fn control_rate_limit(mut self, limit: bacnet_transport::sc::ScControlRateLimit) -> Self {
        self.npdu_admission_policy.control_rate = limit;
        self
    }

    /// Set the failover hub WebSocket URL, dialled with the same TLS policy
    /// when the primary hub cannot be reached (Annex AB.5.2).
    ///
    /// Requires [`reconnect`](Self::reconnect): building with a failover
    /// hub and no reconnect configuration fails before any dial. Both URLs
    /// are checked (scheme, host) before dialling.
    ///
    /// [`build`](Self::build) starts on the failover hub when the primary
    /// cannot be dialled or refuses the first Connect-Request. After a lost
    /// connection, each reconnect round tries the primary and then the
    /// failover hub. While on the failover hub it keeps trying the
    /// primary and returns to it when it can. Follow it through
    /// `connection_events()` and `connection_status()` on
    /// [`BACnetClient::transport`].
    pub fn failover_hub_url(mut self, url: &str) -> Self {
        self.failover_hub_url = Some(url.to_string());
        self
    }

    /// Enable automatic reconnection with the given configuration.
    ///
    /// After a lost connection, each reconnect round waits its backoff
    /// (exponential, from `initial_delay_ms` up to `max_delay_ms`), then
    /// dials the primary hub and, if that fails, the failover hub when one is
    /// set. `max_retries` bounds the rounds; `None` keeps going. Required by
    /// [`failover_hub_url`](Self::failover_hub_url).
    pub fn reconnect(mut self, config: bacnet_transport::sc::ScReconnectConfig) -> Self {
        self.reconnect = Some(config);
        self
    }

    fn validate_identity(&self) -> Result<(), Error> {
        match self.vmac {
            bacnet_transport::sc_frame::UNKNOWN_VMAC => Err(Error::invalid_config(
                "SC client builder: vmac must not be the reserved unknown VMAC",
            )),
            bacnet_transport::sc_frame::BROADCAST_VMAC => Err(Error::invalid_config(
                "SC client builder: vmac must not be the reserved broadcast VMAC",
            )),
            _ if self.device_uuid == [0; 16] => Err(Error::invalid_config(
                "SC client builder: device_uuid is required and must not be all zero",
            )),
            _ => Ok(()),
        }
    }

    /// This node's own settings on a transport the hub dialer made, or on
    /// one over a test socket.
    fn sc_settings<W: bacnet_transport::sc::WebSocketPort>(
        &self,
        transport: bacnet_transport::sc::ScTransport<W>,
    ) -> bacnet_transport::sc::ScTransport<W> {
        transport
            .with_device_uuid(self.device_uuid)
            .with_npdu_per_origin_limit(self.npdu_admission_policy.per_origin_limit)
            .with_control_rate_limit(self.npdu_admission_policy.control_rate)
            .with_heartbeat_interval_ms(self.heartbeat_interval_ms)
            .with_heartbeat_timeout_ms(self.heartbeat_timeout_ms)
            .with_connect_timeout_ms(self.connect_timeout_ms)
    }

    #[cfg(test)]
    pub(crate) async fn build_with_websocket_for_test<
        W: bacnet_transport::sc::WebSocketPort + 'static,
    >(
        self,
        ws: W,
    ) -> Result<BACnetClient<bacnet_transport::sc::ScTransport<W>>, Error> {
        self.validate()?;
        let transport = self.sc_settings(bacnet_transport::sc::ScTransport::new(ws, self.vmac));
        BACnetClient::start_with_options(self.config, transport, self.options).await
    }
}

fn max_apdu_bucket_at_or_below(limit: u16) -> Option<u16> {
    bacnet_encoding::apdu::max_apdu_header_at_or_below(u32::from(limit)).ok()
}

/// Called for every request: the refusal is built out of line, so this
/// stays small enough to inline (#1833).
fn cap_max_apdu_to_transport(configured: u16, transport_limit: u16) -> Result<u16, Error> {
    let limit = configured.min(transport_limit);
    max_apdu_bucket_at_or_below(limit).ok_or_else(|| no_apdu_bucket(transport_limit))
}

#[cold]
#[inline(never)]
fn no_apdu_bucket(transport_limit: u16) -> Error {
    let label = "transport max-APDU-length {} leaves no valid BACnet APDU bucket";
    Error::InvalidConfig(Refusal::new(label).with_value(u64::from(transport_limit)))
}

pub(crate) mod attempts;
mod audit;
#[cfg(feature = "ipv6")]
mod builder_bip6;
#[cfg(feature = "ipv6")]
pub use builder_bip6::Bip6ClientBuilder;
mod builder_build;
mod builder_options;
mod cov;
mod cov_notifications;
mod cov_renewal;
mod data_attributes;
use data_attributes::Attributes;
pub use data_attributes::WithDataAttributes;
mod device_events;
mod device_mgmt;
mod discovery;
mod dispatch;
mod dispatch_context;
mod dispatch_turn;
mod inbound_replies;
use inbound_replies::InboundReply;
mod event_notifications;
mod file_list;
pub(crate) mod first_window;
mod i_have;
mod lifecycle;
mod messages;
mod network_number_source;
pub use network_number_source::NetworkNumberSource;
mod network_reports;
mod object_mgmt;
pub mod outcome;
pub(crate) mod pacing;
mod property;
mod read_range;
mod receive_end;
pub use receive_end::ReceiveEnd;
pub(crate) mod request_reassembly;
mod requests;
mod response_admission;
mod route_checks;
mod routed_path_limits;
mod routed_path_listing;
mod routing_table;
mod seat;
pub use seat::SeatedClientBuilder;
mod segmentation;
mod segmentation_abort;
mod segmentation_context;
mod segmented_receive;
mod segmented_request;
mod send_checks;
pub use send_checks::RemoteBroadcast;
mod service;
pub(crate) mod source_audit;
pub(crate) mod source_audit_targets;
mod station;
mod summaries;
mod transaction_cleanup;
mod transaction_peer;
mod transport_access;
mod write_group;
use requests::answered_by_peer;
pub(crate) use routed_path_limits::check_routed_unicast;
use routed_path_limits::{RoutedPathLease, RoutedPathLimits, forwarded_npci_len};
pub(crate) use transaction_peer::TransactionPeer;

pub use bacnet_network::layer::RoutingTableEntry;
pub use bacnet_types::request_settings::RequestSettings;
pub use cov::CovPropertySubscription;
pub use cov_notifications::{
    ConfirmedCOVNotificationAckPolicy, ConfirmedCOVNotificationResponse, CovEvent,
    CovNotificationDelivery, ReceivedCOVNotification, ReceivedCOVNotificationMultiple,
};
pub use cov_renewal::{
    DueRenewal, ManagedCovSubscription, ManagedCovSubscriptionEvent, ManagedCovSubscriptionOptions,
    RenewalTurn, RenewalTurns, RenewalWait,
};
pub use event_notifications::{
    DEFAULT_EVENT_CHANNEL_CAPACITY, EventNotificationDelivery, MAX_EVENT_CHANNEL_CAPACITY,
    ReceivedEventNotification,
};
pub use i_have::{I_HAVE_CHANNEL_CAPACITY, MAX_I_HAVE_REPLIES, ReceivedIHave, collect_answers};
pub use network_reports::{DiscoveredRouter, NETWORK_REPORT_CHANNEL_CAPACITY};
pub use routed_path_limits::DEFAULT_ROUTED_PATH_MAX_NPDU;
pub use routed_path_listing::{RoutedPathLimit, RoutedPathLimitSource};
pub use routing_table::{
    DEFAULT_ROUTING_TABLE_MAX_ENTRIES, RoutingTable, RoutingTableError, RoutingTableWait,
};
use station::ConfirmedTarget;
pub use station::{Broadcast, Station, ToStation};

#[cfg(test)]
mod ack_kind_tests;
#[cfg(test)]
mod acknowledge_alarm_tests;
#[cfg(test)]
mod answer_path_tests;
#[cfg(test)]
mod answer_refresh_tests;
#[cfg(test)]
mod audit_tests;
#[cfg(test)]
mod batch_tests;
#[cfg(test)]
mod broadcast_mac_tests;
#[cfg(test)]
mod builder_options_tests;
#[cfg(test)]
mod confirmed_request_dispatch_tests;
#[cfg(test)]
mod coordinator_tests;
#[cfg(test)]
mod cov_multiple_notification_tests;
#[cfg(test)]
mod cov_notification_tests;
#[cfg(test)]
mod cov_renewal_routed_tests;
#[cfg(test)]
mod cov_renewal_tests;
#[cfg(test)]
mod cov_tests;
#[cfg(test)]
mod device_events_tests;
#[cfg(test)]
mod device_identity_tests;
#[cfg(test)]
mod discovery_reserve_tests;
#[cfg(test)]
mod dispatch_turn_tests;
#[cfg(test)]
mod event_notification_tests;
#[cfg(test)]
pub(crate) mod fake_device;
#[cfg(test)]
mod future_size_tests;
#[cfg(test)]
mod group_source_request_tests;
#[cfg(test)]
mod list_error_tests;
#[cfg(test)]
mod list_validation_tests;
#[cfg(test)]
mod pacing_tests;
#[cfg(test)]
mod peer_max_apdu_tests;
#[cfg(test)]
mod peer_segmentation_tests;
#[cfg(test)]
mod rb07_provenance_tests;
#[cfg(test)]
mod read_range_tests;
#[cfg(test)]
mod request_timer_tests;
#[cfg(test)]
mod response_correlation_tests;
#[cfg(test)]
mod routed_max_apdu_tests;
#[cfg(test)]
mod routed_path_answered_tests;
#[cfg(test)]
mod routed_path_change_tests;
#[cfg(test)]
mod routed_path_floor_tests;
#[cfg(test)]
mod routed_path_limit_tests;
#[cfg(test)]
mod routed_path_listing_tests;
#[cfg(test)]
mod routed_path_no_hold_tests;
#[cfg(test)]
mod routed_path_record_tests;
#[cfg(test)]
mod routed_reply_tests;
#[cfg(all(test, feature = "sc-tls"))]
mod sc_builder_tests;
#[cfg(test)]
mod sc_max_apdu_tests;
#[cfg(test)]
mod segmentation_retransmit_tests;
#[cfg(test)]
mod segmented_receive_duplicate_tests;
#[cfg(test)]
mod segmented_receive_lifecycle_tests;
#[cfg(test)]
mod segmented_request_ordering_tests;
#[cfg(test)]
mod segmented_request_state_tests;
#[cfg(test)]
mod segmented_response_admission_tests;
#[cfg(test)]
mod segmented_response_capacity_tests;
#[cfg(test)]
mod segmented_timeout_tests;
#[cfg(test)]
mod sent_services_tests;
#[cfg(test)]
mod structured_error_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod transport_access_tests;
#[cfg(test)]
mod typed_error_wire_tests;
#[cfg(test)]
mod typed_wire_tests;
#[cfg(test)]
mod wpm_validation_tests;
#[cfg(test)]
mod write_priority_tests;

impl<T: TransportPort + 'static> BACnetClient<T> {
    /// Create a generic builder that accepts a pre-built transport, such as
    /// an MS/TP port. A serial port opened with `TokioSerialPort::open` (the
    /// `serial` feature) takes the place of the in-memory line here; give
    /// the [`MstpConfig`](bacnet_transport::mstp::MstpConfig) the port's
    /// baud rate, which its timers follow.
    ///
    /// ```
    /// use bacnet_client::client::BACnetClient;
    /// use bacnet_transport::mstp::{LoopbackSerial, MstpConfig, MstpTransport};
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), bacnet_types::error::Error> {
    /// let (serial, _line) = LoopbackSerial::pair();
    /// let config = MstpConfig {
    ///     this_station: 1,
    ///     max_master: 127,
    ///     baud_rate: 76_800,
    ///     ..MstpConfig::default()
    /// };
    /// let client = BACnetClient::generic_builder()
    ///     .transport(MstpTransport::new(serial, config))
    ///     .build()
    ///     .await?;
    /// client.stop().await?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn generic_builder() -> ClientBuilder<T> {
        ClientBuilder {
            config: ClientConfig::default(),
            options: ClientOptions::default(),
            transport: None,
        }
    }
}

#[cfg(test)]
mod number_tests;

mod network_number;
