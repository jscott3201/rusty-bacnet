//! Event notifications through this device's Notification Forwarder objects
//! (Clause 12.51).
//!
//! Two paths reach the forwarders. A ConfirmedEventNotification or
//! UnconfirmedEventNotification the server receives is offered to them as it
//! arrived. A notification one of this device's own objects generates is
//! offered when its Notification Class names this device's Device object as
//! a recipient, with that recipient's process identifier. Each forwarder that
//! takes the notification ([`forwarding_targets`]) sends it on to its
//! destinations, with only the process identifier changed, through the
//! server's one send path.
//!
//! A destination that names this device again hands the copy to the
//! forwarders that have not yet taken this notification, so forwarders can
//! chain within the device without a copy going round twice. Across such a
//! chain each destination (recipient, process identifier and confirmation)
//! gets one copy, however many forwarders name it.
//!
//! A received notification that no forwarder takes is still acknowledged
//! when it came confirmed; it counts in
//! [`EventNotificationCounters::received_not_forwarded`].
//!
//! One notification goes to at most [`MAX_FORWARDED_DESTINATIONS`]
//! destinations across every forwarder in such a chain, counting only the
//! copies the loop and route rules let through ([`ForwardingBudget`]); the
//! rest are dropped and counted in
//! [`EventNotificationCounters::forwarding_cap_dropped`]. A local
//! notification that names this device's Device object under several
//! process identifiers is one notification, with one cap.
//!
//! The loop rules that need a destination's route are applied as each copy is
//! sent ([`ForwardOrigin::admits`]). On a link of its own the server is one
//! node on one network, so a received notification arrives through Port_ID 0,
//! and its network is the local one. Once the server knows that network's
//! number, configured on the registered Network Port or learned from
//! Network-Number-Is with or without one, the send path reads it from the
//! network layer and turns a route naming it into a local route
//! ([`RecipientRoute::localize`]). The loop rules see that local route, and
//! the copy goes with no DNET.
//!
//! On a router's application port the server is on each of the router's
//! networks. A received notification then brings the router port it came in
//! on ([`RouterPort`]), whichever network its sender is on, and the rules take
//! that port's network as the local one (#3379). The routes stay as they are:
//! the port sends to its networks by number.

use super::event_recipient_route::{
    BroadcastStation, RecipientRoute, system_utc_recipient_filter_time,
};
use super::event_send::{AdmitsRoute, LaneEntry, LaneHandles, LanePayload, Settle};
use super::event_suppression::EventSuppression;
use super::*;
use bacnet_objects::notification_class::MAX_RECIPIENT_LIST_DESTINATIONS;
use bacnet_objects::notification_forwarder::{ForwardingInput, forwarding_targets};
use bacnet_objects::subscribed_recipients::MAX_SUBSCRIBED_RECIPIENTS;
use bacnet_services::alarm_event::ForwardedEventNotification;
use bacnet_types::constructed::BACnetRecipient;
use std::sync::atomic::AtomicUsize;

/// The Port_ID of the one network port a server on a link of its own receives
/// through: a node that does not route numbers its port 0 (Clause 12.51.11).
const RECEIVING_PORT: u8 = 0;

/// The most destinations one notification is forwarded to, across every
/// Notification Forwarder in this device that takes it: as many as one
/// forwarder's full Recipient_List and Subscribed_Recipients name, so no
/// single forwarder is cut short. It bounds how far one received notification
/// can multiply. Only copies that would be sent count: a destination the
/// loop rules refuse, whose route is skipped, or whose copy is too large is
/// not. Destinations naming this device's own Device object, which hand the
/// notification on within the device, do not count either. The destinations
/// past the cap count in [`EventNotificationCounters::forwarding_cap_dropped`].
pub const MAX_FORWARDED_DESTINATIONS: usize =
    MAX_RECIPIENT_LIST_DESTINATIONS + MAX_SUBSCRIBED_RECIPIENTS;

/// What is left of one notification's [`MAX_FORWARDED_DESTINATIONS`],
/// shared by every copy it makes. The send path takes room for a copy only
/// once the copy passed every rule and is about to go out. Its copies go out
/// from their destinations' lanes (#2537), so the warning for those past the
/// cap is logged once the last of them is gone.
pub(super) struct ForwardingBudget {
    remaining: AtomicUsize,
    dropped: AtomicUsize,
    suppressions: Arc<super::event_suppression::EventSuppressions>,
}

impl Drop for ForwardingBudget {
    fn drop(&mut self) {
        // One warning per interval for this server, with the capped
        // notifications since the last; the rest log at debug (#1950).
        let dropped = self.dropped();
        if dropped > 0 {
            warn_throttled!(
                self.suppressions.cap_warning,
                dropped,
                cap = MAX_FORWARDED_DESTINATIONS,
                "Event notification reached the forwarding cap; destinations dropped"
            );
        }
    }
}

impl ForwardingBudget {
    fn new(suppressions: &Arc<super::event_suppression::EventSuppressions>) -> Self {
        Self {
            remaining: AtomicUsize::new(MAX_FORWARDED_DESTINATIONS),
            dropped: AtomicUsize::new(0),
            suppressions: Arc::clone(suppressions),
        }
    }

    /// Take room for one more copy, or, when none is left, note it as
    /// dropped and return `false`. Each take is one atomic update, and no
    /// other memory is ordered by it, so relaxed ordering is enough, a copy
    /// that waited for its device's I-Am taking room from its own task
    /// included (#1368).
    pub(super) fn take(&self) -> bool {
        let taken = self
            .remaining
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
            .is_ok();
        if !taken {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
        taken
    }

    fn dropped(&self) -> usize {
        self.dropped.load(Ordering::Relaxed)
    }
}

/// How a notification reached this device's forwarders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ForwardOrigin {
    /// One of this device's own objects generated it.
    Local,
    /// It arrived from the network.
    Received(Reception),
}

/// The router port a notification came in on, for a server on a router's
/// application port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct RouterPort {
    /// The number of the network attached to the port.
    network: u16,
    /// The port's Port ID, counted from 1 in port order as the router's
    /// routing table gives it (Clause 6.4.7).
    id: u8,
}

impl RouterPort {
    /// The port on `ingress_network`, one of the networks `attached` to the
    /// router, in port order. `None` off a router.
    fn of(ingress_network: Option<u16>, attached: &[u16]) -> Option<Self> {
        let network = ingress_network?;
        let index = attached.iter().position(|&at| at == network)?;
        let id = u8::try_from(index + 1).ok()?;
        Some(Self { network, id })
    }
}

/// How a received notification arrived: how it was addressed, and the router
/// port it came in on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Reception {
    /// Sent to a broadcast or multicast address, so every node on the
    /// receiving network already has it.
    pub(super) group: bool,
    /// Sent by global broadcast.
    pub(super) global: bool,
    /// The router port it came in on; `None` on a link of the server's own.
    pub(super) port: Option<RouterPort>,
}

impl Reception {
    /// A notification addressed to this device alone, on a link of its own.
    pub(super) const UNICAST: Self = Self {
        group: false,
        global: false,
        port: None,
    };

    /// An unconfirmed request as the network layer saw it, on a transport
    /// `attached` to those networks ([`TransportPort::attached_networks`]).
    pub(super) fn of(received: &bacnet_network::layer::ReceivedApdu, attached: &[u16]) -> Self {
        Self {
            group: received.is_group,
            global: received.global_broadcast,
            port: RouterPort::of(received.ingress_network, attached),
        }
    }

    /// A confirmed request, always addressed to this device alone, that
    /// came in on `ingress_network`, one of the networks `attached`.
    pub(super) fn confirmed(ingress_network: Option<u16>, attached: &[u16]) -> Self {
        Self {
            port: RouterPort::of(ingress_network, attached),
            ..Self::UNICAST
        }
    }
}

/// Where a route takes a copy, as the loop rules see it. The local network is
/// the one the notification arrived from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// Every network, by global broadcast.
    Everywhere,
    /// Every node on the local network.
    LocalBroadcast,
    /// One node on the local network.
    LocalNode,
    /// A remote network, or a node on one.
    Elsewhere,
}

impl Reach {
    /// Classify `route` for a notification that came in on the router port
    /// `arrival`. On a link of the server's own, with none, the send path
    /// has already turned a route naming the local network's number into a
    /// local one ([`RecipientRoute::localize`]), so a route that still names
    /// a network names a remote one. On a router every network is named, and
    /// the port's own is the local one.
    fn of(route: &RecipientRoute, arrival: Option<RouterPort>) -> Self {
        let here = |network: u16| arrival.is_some_and(|port| port.network == network);
        let station = |mac: &[u8], one_station| {
            // One in a broadcast form there reaches every station.
            match arrival.and_then(|at| BroadcastStation::of(at.network, mac, one_station)) {
                Some(_) => Self::LocalBroadcast,
                None => Self::LocalNode,
            }
        };
        match route {
            RecipientRoute::GlobalBroadcast => Self::Everywhere,
            RecipientRoute::LocalBroadcast => Self::LocalBroadcast,
            RecipientRoute::LocalUnicast(_) | RecipientRoute::BoundLocalUnicast { .. } => {
                Self::LocalNode
            }
            RecipientRoute::RemoteBroadcast(network) if here(*network) => Self::LocalBroadcast,
            RecipientRoute::RemoteUnicast { network, mac } if here(*network) => station(mac, false),
            RecipientRoute::BoundRoutedUnicast {
                network,
                mac,
                one_station,
                ..
            } if here(*network) => station(mac, *one_station),
            _ => Self::Elsewhere,
        }
    }
}

impl ForwardOrigin {
    /// Whether a forwarded copy may take `route` (Clause 12.51). No copy goes
    /// by global broadcast. A received notification is not broadcast back onto
    /// the network it arrived from, and one that arrived by broadcast goes to
    /// no node on that network, since each already has it.
    fn admits(self, route: &RecipientRoute) -> bool {
        match (self, Reach::of(route, self.router_port())) {
            (_, Reach::Everywhere) => false,
            (ForwardOrigin::Local, _) => true,
            (ForwardOrigin::Received(_), Reach::LocalBroadcast) => false,
            (ForwardOrigin::Received(reception), Reach::LocalNode) => !reception.group,
            (ForwardOrigin::Received(_), Reach::Elsewhere) => true,
        }
    }

    fn receiving_port(self) -> Option<u8> {
        match self {
            ForwardOrigin::Local => None,
            ForwardOrigin::Received(_) => {
                Some(self.router_port().map_or(RECEIVING_PORT, |port| port.id))
            }
        }
    }

    fn router_port(self) -> Option<RouterPort> {
        match self {
            ForwardOrigin::Local => None,
            ForwardOrigin::Received(reception) => reception.port,
        }
    }
}

/// Split off the recipients that name `local_device`, returning their
/// distinct process identifiers.
fn take_local(
    recipients: &mut Vec<(BACnetRecipient, u32, bool)>,
    local_device: ObjectIdentifier,
) -> Vec<u32> {
    let mut local = Vec::new();
    recipients.retain(|(recipient, process_identifier, _)| {
        let is_local = *recipient == BACnetRecipient::Device(local_device);
        if is_local && !local.contains(process_identifier) {
            local.push(*process_identifier);
        }
        !is_local
    });
    local
}

impl<T: TransportPort + 'static> BACnetServer<T> {
    /// Push a notification this device generated, under `db`, the guard
    /// that built it, onto the lanes of the recipients its Notification
    /// Class selected (#2537). Recipients naming this device's own Device
    /// object take it through the local forwarders instead of the network.
    pub(super) fn push_local_notification(
        ctx: &EventDelivery<'_, T>,
        db: &ObjectDatabase,
        notification: EventNotificationRequest,
        mut recipients: Vec<(BACnetRecipient, u32, bool)>,
        mut settle: Option<&mut Settle>,
    ) {
        let local = take_local(&mut recipients, notification.initiating_device_identifier);
        let forwarded = if local.is_empty() {
            None
        } else {
            match ForwardedEventNotification::from_request(&notification) {
                Ok(forwarded) => Some(forwarded),
                Err(error) => {
                    warn!(%error, "Failed to encode EventNotification for local forwarding");
                    None
                }
            }
        };
        if !recipients.is_empty() {
            let payload = Arc::new(LanePayload::local(notification));
            let mut handles = LaneHandles::default();
            for (recipient, process_id, confirmed) in &recipients {
                let entry =
                    LaneEntry::new(&payload, *process_id, *confirmed, settle.as_deref_mut());
                Self::push_to_lane(ctx, recipient, entry, &mut handles);
            }
        }
        let Some(forwarded) = forwarded else {
            return;
        };
        // One notification, whatever number of process identifiers names
        // this device: one cap, and one copy per destination.
        let offered = local
            .into_iter()
            .map(|process_identifier| forwarded.retargeted(process_identifier))
            .collect();
        Self::forward_into_lanes(ctx, db, offered, ForwardOrigin::Local, settle);
    }

    /// Offer a received notification to this device's forwarders, under a
    /// read guard of the database, and push each copy they ask for onto its
    /// destination's lane ([`Self::forward_into_lanes`]). Returns once the
    /// copies are pushed; it never waits on or reports their delivery.
    pub(super) async fn forward_event_notification(
        ctx: &EventDelivery<'_, T>,
        offered: Vec<ForwardedEventNotification>,
        origin: ForwardOrigin,
    ) {
        let db = ctx.db.read().await;
        Self::forward_into_lanes(ctx, &db, offered, origin, None);
    }

    /// Offer one notification, as `offered` gives it to this device's
    /// forwarders (one entry per process identifier it reaches them under),
    /// read from `db`, and push each copy they ask for onto its destination's
    /// lane, up to [`MAX_FORWARDED_DESTINATIONS`] destinations in all, counted
    /// in `settle`.
    pub(super) fn forward_into_lanes(
        ctx: &EventDelivery<'_, T>,
        db: &ObjectDatabase,
        offered: Vec<ForwardedEventNotification>,
        origin: ForwardOrigin,
        mut settle: Option<&mut Settle>,
    ) {
        if matches!(origin, ForwardOrigin::Received(reception) if reception.global) {
            debug!("Forwarders ignore an event notification sent by global broadcast");
            return;
        }
        if ctx.comm_state.initiation_restricted() {
            return;
        }
        let mut taken = Vec::new();
        let mut sent: Vec<(BACnetRecipient, u32, bool)> = Vec::new();
        // Shared with every copy, in its lane or waiting for its device's
        // I-Am (#1368), each drawing on it when it goes out.
        let budget = Arc::new(ForwardingBudget::new(ctx.suppressions));
        let mut handles = LaneHandles::default();
        // A stack, so each entry's hand-offs within the device run before the
        // next entry; reversed so the entries run in the order given.
        let mut pending = offered;
        pending.reverse();
        let system_utc = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let (today, current_time) = match db.clock_frame() {
            Some(frame) if frame.is_valid_actual_datetime() => (
                frame
                    .day_of_week()
                    .expect("validated ClockFrame has a day of week"),
                frame.local_time,
            ),
            _ => system_utc_recipient_filter_time(system_utc),
        };
        while let Some(notification) = pending.pop() {
            let input = ForwardingInput {
                process_identifier: notification.process_identifier,
                to_state: notification.to_state,
                locally_initiated: origin == ForwardOrigin::Local,
                receiving_port: origin.receiving_port(),
                today,
                current_time: &current_time,
            };
            let targets = forwarding_targets(db, &input, &taken);
            if taken.is_empty()
                && targets.forwarders.is_empty()
                && matches!(origin, ForwardOrigin::Received(_))
            {
                debug!(
                    process_identifier = notification.process_identifier,
                    "No Notification Forwarder takes the received event notification"
                );
                ctx.suppressions
                    .record(EventSuppression::ReceivedNotForwarded);
            }
            taken.extend(targets.forwarders);
            let mut recipients = targets.recipients;
            for process_identifier in take_local(&mut recipients, ctx.device) {
                pending.push(notification.retargeted(process_identifier));
            }
            recipients.retain(|destination| !sent.contains(destination));
            if recipients.is_empty() {
                continue;
            }
            sent.extend(recipients.iter().cloned());
            let admits: AdmitsRoute = Arc::new(move |route: &RecipientRoute| origin.admits(route));
            let payload = Arc::new(LanePayload::forwarded(
                notification,
                admits,
                Arc::clone(&budget),
            ));
            for (recipient, process_id, confirmed) in &recipients {
                let entry =
                    LaneEntry::new(&payload, *process_id, *confirmed, settle.as_deref_mut());
                Self::push_to_lane(ctx, recipient, entry, &mut handles);
            }
        }
    }
}
