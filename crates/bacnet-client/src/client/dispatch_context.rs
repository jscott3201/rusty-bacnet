//! Parameter bundles for the inbound APDU dispatcher (#902).

use super::routed_path_limits::Sending;
use super::*;

/// What a reply, or a control of one of this client's own transactions, is
/// sent with. Its senders take it by reference: one pointer in each of their
/// futures.
pub(super) struct ReplyLink<'a, T: TransportPort + 'static> {
    /// Network layer used to send it.
    pub(super) network: &'a Arc<NetworkLayer<T>>,
    /// The routed paths, each with the request open through it: which
    /// station a routed device's answer must come through (#2831), and
    /// where a frame through a router is noted (#3244).
    pub(super) paths: &'a Arc<RoutedPathLimits>,
}

impl<T: TransportPort + 'static> ReplyLink<'_, T> {
    /// Note a frame about to go to `router`, when it goes on to
    /// `destination` from there ([`RoutedPathLimits::sending_other`]).
    pub(super) fn sending(
        &self,
        router: &[u8],
        destination: Option<&NpduAddress>,
    ) -> Option<Sending<'_>> {
        destination.map(|to| self.paths.sending_other(Some(router), to.network))
    }
}

/// Shared client state the dispatcher reads and notifies.
pub(super) struct DispatchContext<'a, T: TransportPort + 'static> {
    /// Transaction state machine.
    pub(super) tsm: &'a Arc<SyncMutex<Tsm>>,
    /// Discovered-device table.
    pub(super) device_table: &'a Arc<network_number::Discovery>,
    /// The network layer and the routed paths, which replies are sent with.
    pub(super) link: ReplyLink<'a, T>,
    /// Broadcast channel for COV notifications.
    pub(super) cov_tx: &'a broadcast::Sender<CovEvent>,
    /// Broadcast channel for event notifications.
    pub(super) event_tx: &'a broadcast::Sender<ReceivedEventNotification>,
    /// How confirmed COV notifications are acknowledged.
    pub(super) confirmed_cov_ack_policy: &'a ConfirmedCOVNotificationAckPolicy,
    /// Broadcast channel for device discovery events.
    pub(super) device_tx: &'a broadcast::Sender<DeviceEvent>,
    /// Broadcast channel for device address collision events.
    pub(super) device_collision_tx: &'a broadcast::Sender<DeviceCollisionEvent>,
    /// Broadcast channel for received I-Haves.
    pub(super) i_have_tx: &'a broadcast::Sender<ReceivedIHave>,
    /// Routes for SegmentAcks awaiting an outgoing segmented request.
    pub(super) seg_ack_senders: &'a Arc<SyncMutex<HashMap<SegAckKey, SegmentAckRoute>>>,
    /// The client's throttle on warnings for received APDUs and service
    /// requests that fail to decode (#1950).
    pub(super) decode_warning: &'a WarnThrottle,
    /// The client's throttle on warnings for responses it refuses: segments
    /// it aborts or NAKs, and acknowledgments for another service (#1950).
    pub(super) response_warning: &'a WarnThrottle,
}

/// Where an inbound APDU came from and how to reply to it.
pub(super) struct InboundApdu<'a> {
    /// Immediate MAC the APDU arrived from.
    pub(super) source_mac: &'a [u8],
    /// The peer's SNET/SADR when the APDU arrived through a router.
    pub(super) source_network: &'a Option<NpduAddress>,
    /// Transport provenance snapshot for this APDU.
    pub(super) provenance: TransportProvenance,
    /// Complete original response context for an accepted request.
    pub(super) response_route: bacnet_network::response_route::ResponseRoute,
    /// Whether the APDU was addressed to a group (broadcast or multicast).
    pub(super) is_group: bool,
    /// Channel for handing a reply to the transport, when it supplied one.
    pub(super) reply_tx: Option<oneshot::Sender<Bytes>>,
}

/// Where an answer came from and the transaction it answers: what each of
/// the dispatcher's answer functions takes (#2558). Built in the arm that
/// calls one, from the values `dispatch_apdu` already holds.
pub(super) struct AnswerSource<'a> {
    /// Immediate MAC the APDU arrived from.
    pub(super) source_mac: &'a [u8],
    /// The peer's SNET/SADR when the APDU arrived through a router.
    pub(super) source_network: &'a Option<NpduAddress>,
    /// Transport provenance snapshot for this APDU.
    pub(super) provenance: TransportProvenance,
    /// TSM key MAC of the transaction the answer belongs to.
    pub(super) tsm_mac: MacAddr,
    /// Canonical identity of the answering peer.
    pub(super) canonical_peer: CanonicalPeer,
}
