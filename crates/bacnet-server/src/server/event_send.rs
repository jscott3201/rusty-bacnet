//! The one EventNotification send path: each notification this server
//! originates, and each copy its Notification Forwarders send on, waits in
//! its destination's lane (#2537) and reaches it through
//! [`BACnetServer::send_to_recipient`].

use super::binding_probes::{DeviceLookup, LookupMiss, LookupStart, can_look_for};
use super::device_bindings::{BindingFreshness, DeviceResolution};
use super::event_forwarding::ForwardingBudget;
use super::event_recipient_route::{
    ConfirmedRecipientRoute, ConfirmedRouteRefusal, RecipientRoute, answers_from,
};
use super::event_suppression::EventSuppression;
use super::notification_transactions::{Attempt, NotificationReserveError, run_attempts};
use super::*;
use bacnet_device_core::event::network_priority;
use bacnet_types::constructed::BACnetRecipient;

#[path = "event_lanes.rs"]
mod lanes;
#[cfg(test)]
pub(super) use lanes::lanes_drained;
pub(super) use lanes::{
    LaneEntry, LaneHandles, LanePayload, LaneState, Settle, join_sealed, lanes, made_lanes,
    settled, settled_by,
};

/// Why a confirmed notification ended at an attempt with nothing sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Withdrawal {
    /// DeviceCommunicationControl restricts initiation (#1327): not counted.
    InitiationRestricted,
    /// The Device recipient's observed binding expired before this attempt
    /// (#1371): counted in `device_recipient_unbound`.
    BindingLapsed,
}

/// APDU header octets before the service request of an unsegmented
/// Confirmed-Request (type, segmentation limits, invoke ID, service choice)
/// and of an Unconfirmed-Request (type, service choice).
const CONFIRMED_HEADER_LEN: usize = 4;
const UNCONFIRMED_HEADER_LEN: usize = 2;

/// The service request a notification sends to one process identifier.
pub(super) type EncodeFor<'a> = &'a (dyn Fn(u32) -> Result<Bytes, Error> + Send + Sync);

/// Whether a notification may take a resolved route. Shared by the copies a
/// notification's lanes send.
pub(super) type AdmitsRoute = Arc<dyn Fn(&RecipientRoute) -> bool + Send + Sync>;

/// Which send to one recipient [`BACnetServer::send_on_route`] makes.
#[derive(Clone, Copy)]
enum Pass<'r> {
    /// The first. A Device recipient's binding is read again should a
    /// confirmed one wait for an invoke ID (#2569).
    First(Option<&'r BACnetRecipient>),
    /// The second, once a Device recipient's binding lapsed or moved while
    /// the first waited for an invoke ID: that wait was counted, so another
    /// is not, and the binding is not read again.
    Rebound,
}

/// One event notification on its way to its recipients.
pub(super) struct OutboundNotification<'a> {
    /// The notification class, named in diagnostics.
    pub(super) notification_class: u32,
    /// The event priority, which sets the NPDU priority of every send and
    /// retry (Clause 13.2.5.4).
    pub(super) priority: u8,
    /// The request for each destination's process identifier.
    pub(super) encode_for: EncodeFor<'a>,
    /// Routes the notification may take. A refused route is skipped and not
    /// counted; the server's own notifications admit every route.
    pub(super) admits: AdmitsRoute,
    /// The forwarding cap a forwarded copy draws on, once it has passed
    /// every other check; `None` for the server's own notifications.
    pub(super) budget: Option<Arc<ForwardingBudget>>,
}

impl<T: TransportPort + 'static> BACnetServer<T> {
    /// Send `outbound` to `recipient`, confirmed or not as it asks: its
    /// destination's lane's next entry (#2537). A recipient whose route
    /// cannot carry the notification is skipped and counted in
    /// [`EventNotificationCounters`].
    ///
    /// A Device recipient the server holds no fresh binding for is looked
    /// for first ([`Self::device_route`]), which holds its lane.
    ///
    /// For a confirmed notification it returns a receiver that resolves once
    /// the notification's first attempt is handed to the network, or once it
    /// ends without one. One that finds every invoke ID leased waits here
    /// for one to come back, which holds its lane (#2537); a Device
    /// recipient's binding is read again after that wait (#2569).
    pub(super) async fn send_to_recipient(
        ctx: &EventDelivery<'_, T>,
        outbound: &OutboundNotification<'_>,
        recipient: &BACnetRecipient,
        process_id: u32,
        confirmed: bool,
    ) -> Option<oneshot::Receiver<()>> {
        let class = outbound.notification_class;
        let route = Self::recipient_route(ctx, recipient, class).await?;
        let rebind = matches!(recipient, BACnetRecipient::Device(_)).then_some(recipient);
        let pass = Pass::First(rebind);
        Self::send_on_route(ctx, outbound, route, process_id, confirmed, pass).await
    }

    /// `recipient`'s route, localized, or `None` when its device's look
    /// ended with nothing to send or count ([`Self::device_route`]).
    async fn recipient_route(
        ctx: &EventDelivery<'_, T>,
        recipient: &BACnetRecipient,
        notification_class: u32,
    ) -> Option<RecipientRoute> {
        let network = ctx.network;
        // Read without the database lock (#1298).
        let local_network = network.local_network_number().get();
        // The link's own broadcast routes an Address recipient; any group
        // address takes no binding and no confirmed request (#1493).
        let is_link_broadcast = |mac: &[u8]| network.transport().is_broadcast_mac(mac);
        let is_group = |mac: &[u8]| network.transport().is_group_destination(mac);
        let route = match recipient {
            BACnetRecipient::Address(address) => {
                RecipientRoute::resolve_address(address, is_link_broadcast)
            }
            BACnetRecipient::Device(identifier) => {
                let class = notification_class;
                match Self::device_route(ctx, recipient, *identifier, class).await {
                    Some(resolution) => RecipientRoute::from_device_resolution(resolution),
                    None => return None,
                }
            }
        }
        // A recipient on this network by number is sent to as a local one
        // (#1299).
        .localize(local_network, is_link_broadcast, is_group);
        Some(route)
    }

    /// The freshness of `recipient`'s binding now, when it still routes as
    /// `route`, the route its confirmed notification waited for an invoke ID
    /// on; `None` when the binding lapsed, moved or went meanwhile (#2569).
    /// Reads the table only: no Who-Is.
    async fn rebound(
        ctx: &EventDelivery<'_, T>,
        recipient: &BACnetRecipient,
        route: &RecipientRoute,
    ) -> Option<BindingFreshness> {
        let BACnetRecipient::Device(device) = recipient else {
            return None;
        };
        let network = ctx.network;
        let is_link_broadcast = |mac: &[u8]| network.transport().is_broadcast_mac(mac);
        let is_group = |mac: &[u8]| network.transport().is_group_destination(mac);
        let now = runtime_clock::now();
        let resolution = ctx
            .device_bindings
            .read()
            .await
            .resolve_at(device, now, is_group);
        let local_network = network.local_network_number().get();
        RecipientRoute::from_device_resolution(resolution)
            .localize(local_network, is_link_broadcast, is_group)
            .rebound_freshness(route)
    }

    /// Send `outbound` again to `recipient`, a Device recipient whose binding
    /// lapsed or moved while its confirmed notification waited for an invoke
    /// ID, the ID given back (#2569): its device is looked for as at a first
    /// send, a Who-Is when the table holds no fresh binding, and the route
    /// found goes through every check again, so a new address is checked
    /// for a broadcast form (#2732). Once only: should it wait for an ID
    /// again, it goes on the route it waited on. The forwarding cap a
    /// forwarded copy drew on is not drawn on again.
    fn send_rebound<'a>(
        ctx: EventDelivery<'a, T>,
        outbound: &'a OutboundNotification<'a>,
        recipient: &'a BACnetRecipient,
        process_id: u32,
    ) -> std::pin::Pin<Box<dyn Future<Output = Option<oneshot::Receiver<()>>> + Send + 'a>> {
        Box::pin(async move {
            let again = OutboundNotification {
                notification_class: outbound.notification_class,
                priority: outbound.priority,
                encode_for: outbound.encode_for,
                admits: Arc::clone(&outbound.admits),
                budget: None,
            };
            let route = Self::recipient_route(&ctx, recipient, again.notification_class).await?;
            Self::send_on_route(&ctx, &again, route, process_id, true, Pass::Rebound).await
        })
    }

    /// The binding to send to `device`, the Device recipient whose lane is
    /// `recipient`'s, or `None` when nothing is sent and nothing more is
    /// counted. With no fresh binding the server looks for the device with a
    /// targeted Who-Is ([`DeviceLookup`], #1368), and the lane waits here,
    /// this notification at its head and the later ones behind it, until the
    /// I-Am binds the device or the probe's wait (the APDU timeout, a minute
    /// at most) runs out (#2537). The table starts the probe under the guard
    /// it finds no binding under, so an I-Am can't land unseen between the
    /// two. A device that stays silent drops every notification waiting for
    /// it, each counted once in `device_recipient_unbound`; one that may not
    /// be looked for keeps its resolution, which the route's skip counts.
    /// Nothing is sent or counted when DCC restricts initiation by the end.
    async fn device_route(
        ctx: &EventDelivery<'_, T>,
        recipient: &BACnetRecipient,
        device: ObjectIdentifier,
        notification_class: u32,
    ) -> Option<DeviceResolution> {
        let lookup = DeviceLookup {
            network: ctx.network,
            bindings: ctx.device_bindings,
            comm_state: ctx.comm_state,
            wait: Duration::from_millis(ctx.retry_timeout_ms),
        };
        let resolution = lookup.resolve(device).await;
        if !can_look_for(device, &resolution) {
            return Some(resolution);
        }
        let wait = match lookup.start(device).await {
            LookupStart::Resolved(resolution) => return Some(resolution),
            LookupStart::NotLooking => return Some(resolution),
            LookupStart::Disabled => return None,
            LookupStart::Waiting(wait) => wait,
        };
        wait.answered().await;
        if ctx.comm_state.initiation_restricted() {
            return None;
        }
        match lookup.found(device).await {
            Ok(resolution) => Some(resolution),
            Err(LookupMiss::Disabled) => None,
            Err(LookupMiss::Undiscovered) => {
                // Those behind it waited for the same I-Am, and this one
                // `found()` decides for them all: an I-Am that lands between
                // the miss and the drop still drops them.
                let behind = lanes::drop_waiting(ctx.notification_transactions, recipient);
                for _ in 0..=behind {
                    ctx.suppressions
                        .record(EventSuppression::DeviceRecipientUnbound);
                }
                warn!(
                    notification_class,
                    %device,
                    dropped = behind + 1,
                    "Skipping Device recipient: its device didn't answer a Who-Is"
                );
                None
            }
        }
    }

    /// Send `outbound` to one recipient, `process_id`, along `route`, its
    /// resolved and localized route, confirmed or not as it asks: the second
    /// half of [`Self::send_to_recipient`]. For a confirmed one whose worker
    /// started, a receiver that resolves once its first attempt is handed to
    /// the network. `pass` says which send this is ([`Pass`]).
    async fn send_on_route(
        ctx: &EventDelivery<'_, T>,
        outbound: &OutboundNotification<'_>,
        route: RecipientRoute,
        process_id: u32,
        confirmed: bool,
        pass: Pass<'_>,
    ) -> Option<oneshot::Receiver<()>> {
        let &EventDelivery {
            db: _,
            network,
            comm_state,
            learned_routers,
            notification_transactions,
            device_bindings: _,
            suppressions,
            retry_timeout_ms,
            local_apdu_capacity,
            device: _,
        } = ctx;
        let notification_class = outbound.notification_class;
        let network_priority = network_priority(outbound.priority);
        let is_group = |mac: &[u8]| network.transport().is_group_destination(mac);

        // A route that can't carry this notification is skipped and
        // counted (#1160); the remaining destinations are still served.
        if let Some(skip) = route.skip(confirmed, notification_class) {
            suppressions.record(skip);
            return None;
        }
        // A confirmed one goes to one device, never to a group address
        // such as a multicast one, nor to a broadcast or group form on
        // another network, where an unconfirmed one may still go. Both are
        // counted with the confirmed broadcast recipients (#1493, #2732).
        let confirmed_route = if confirmed {
            match route.clone().into_confirmed(is_group) {
                Ok(confirmed_route) => Some(confirmed_route),
                Err(ConfirmedRouteRefusal::GroupNextHop) => {
                    suppressions.record(EventSuppression::ConfirmedBroadcastRecipient);
                    warn!(
                        notification_class,
                        "Recipient requests confirmed notifications at a group address; \
                         a confirmed request goes to one device, skipping"
                    );
                    return None;
                }
                Err(ConfirmedRouteRefusal::RemoteBroadcast(station)) => {
                    suppressions.record(EventSuppression::ConfirmedBroadcastRecipient);
                    warn_throttled!(
                        suppressions.broadcast_warning,
                        notification_class,
                        recipient = %station,
                        "Recipient requests confirmed notifications at a broadcast or group \
                         address on its network; a confirmed request goes to one device, skipping"
                    );
                    return None;
                }
                // `skip` let only unicast routes through, so this means
                // the route classification changed: fail closed.
                Err(ConfirmedRouteRefusal::NotOneDevice) => {
                    warn!(
                        notification_class,
                        "Confirmed notification route is unusable"
                    );
                    return None;
                }
            }
        } else {
            None
        };
        // A forwarded notification keeps off the routes Clause 12.51's
        // loop rules close to it. That is configured behaviour, not a
        // failed delivery, so nothing is counted.
        if !(outbound.admits)(&route) {
            debug!(
                notification_class,
                "Forwarding rule keeps the notification off this route"
            );
            return None;
        }

        // Cannot fail for a notification that reached this loop: a local
        // transition's payload and message text were validated when it
        // was committed, and a forwarded copy only swaps the process
        // identifier of a request that already decoded. See
        // `EventNotificationCounters` for why nothing counts it.
        let service_bytes = match (outbound.encode_for)(process_id) {
            Ok(bytes) => bytes,
            Err(e) => {
                warn!(error = %e, "Failed to encode EventNotification");
                return None;
            }
        };
        // Notifications go unsegmented, so one longer than the local APDU
        // capacity is not sent; a forwarded copy of a notification that
        // arrived segmented is the usual case. It is checked before an
        // invoke ID is reserved.
        let header = if confirmed {
            CONFIRMED_HEADER_LEN
        } else {
            UNCONFIRMED_HEADER_LEN
        };
        let capacity = usize::try_from(local_apdu_capacity).unwrap_or(usize::MAX);
        if header + service_bytes.len() > capacity {
            suppressions.record(EventSuppression::ApduTooLarge);
            warn!(
                notification_class,
                length = header + service_bytes.len(),
                capacity,
                "EventNotification is longer than the local APDU capacity; not sent"
            );
            return None;
        }
        // A forwarded copy that would go out draws on its notification's
        // cap (#1259); one past the cap is dropped and counted.
        if outbound
            .budget
            .as_ref()
            .is_some_and(|budget| !budget.take())
        {
            suppressions.record(EventSuppression::ForwardingCapDropped);
            return None;
        }

        if let Some(ConfirmedRecipientRoute {
            canonical_peer,
            local_target,
            remote,
            freshness,
            ..
        }) = confirmed_route
        {
            // With every invoke ID leased, the notification waits here for
            // one, counted once, so its lane holds and the destination's
            // later entries stay behind it (#2537), and behind the other
            // destinations' notifications that waited first (#2563).
            // Should DCC restrict initiation meanwhile, the first attempt
            // withdraws it, uncounted.
            // A second pass's wait was counted with the first's (#2569).
            let (mut waited, rebind) = match pass {
                Pass::First(rebind) => (false, rebind),
                Pass::Rebound => (true, None),
            };
            let counted = waited;
            let reservation = notification_transactions.reserve_waiting(
                canonical_peer,
                ConfirmedServiceChoice::CONFIRMED_EVENT_NOTIFICATION,
                || {
                    waited = true;
                    if !counted {
                        suppressions.record(EventSuppression::ConfirmedWaitedForInvokeId);
                    }
                    debug!("Every invoke ID is leased; the EventNotification waits for one");
                },
            );
            let (operation, result_rx) = match reservation.await {
                Ok(reservation) => reservation,
                // Stopping closes the adapter, which is not a delivery
                // failure, so it is not counted.
                Err(NotificationReserveError::Closed) => {
                    debug!("Server stopping; confirmed EventNotification not sent");
                    return None;
                }
                // The transaction state can lease no ID at all, poisoned by
                // a panic or out of generations, so nothing would end a
                // wait: dropped, and said, at most once per interval.
                Err(error) => {
                    warn_throttled!(
                        lanes::lane_state(notification_transactions).unleasable(),
                        %error,
                        "No confirmed transaction for an EventNotification; dropped"
                    );
                    return None;
                }
            };
            // A Device binding may have lapsed or moved during the wait: the
            // notification goes on the binding as it is now, its current
            // lifetime checked from here on, or is looked for again (#2569).
            let freshness = match rebind.filter(|_| waited) {
                Some(recipient) => match Box::pin(Self::rebound(ctx, recipient, &route)).await {
                    Some(now) => Some(now),
                    None => {
                        drop((operation, result_rx));
                        if let BACnetRecipient::Device(device) = recipient {
                            debug!(
                                %device,
                                "The Device recipient's binding lapsed or moved while its \
                                 EventNotification waited for an invoke ID; looking again"
                            );
                        }
                        return Self::send_rebound(*ctx, outbound, recipient, process_id).await;
                    }
                },
                None => freshness,
            };
            let id = operation.invoke_id();

            let pdu = Apdu::ConfirmedRequest(ConfirmedRequestPdu {
                segmented: false,
                more_follows: false,
                segmented_response_accepted: false,
                max_segments: None,
                max_apdu_length: apdu::max_apdu_header_at_or_below(local_apdu_capacity)
                    .expect("validated local APDU capacity"),
                invoke_id: id,
                sequence_number: None,
                proposed_window_size: None,
                service_choice: ConfirmedServiceChoice::CONFIRMED_EVENT_NOTIFICATION,
                service_request: service_bytes,
            });

            let mut buf = BytesMut::new();
            encode_apdu(&mut buf, &pdu).expect("valid APDU encoding");

            let network = Arc::clone(network);
            let comm_state = Arc::clone(comm_state);
            let learned_routers = Arc::clone(learned_routers);
            let suppressions = Arc::clone(suppressions);
            let timeout = Duration::from_millis(retry_timeout_ms);
            let apdu_retries = notification_transactions.retries();
            // Dropped once the first attempt is handed off, or ends with
            // none, which lets the lane go on (#2537).
            let (first_attempt, handed_off) = oneshot::channel::<()>();
            let mut first_attempt = Some(first_attempt);
            notification_transactions.spawn(async move {
                // An address recipient's network's known router, which the
                // first attempt goes through (#2831).
                let learned = match &remote {
                    Some((dnet, _, None)) => learned_routers.router(*dnet),
                    _ => None,
                };
                let path = operation.path();
                // Whether the first attempt went out through that router:
                // only then is a retry, or no answer, its silence.
                let through_sent = std::sync::atomic::AtomicBool::new(false);
                let result = run_attempts(operation, result_rx, timeout, apdu_retries, |attempt| {
                    let first_attempt = first_attempt.take();
                    // DCC and the binding's lifetime are checked
                    // before every attempt, the first and each retry,
                    // and either ends the notification there, its
                    // invoke ID freed (#1327, #1371).
                    let withdrawn = if comm_state.initiation_restricted() {
                        Some(Withdrawal::InitiationRestricted)
                    } else if freshness.is_some_and(|freshness| {
                        !freshness.permits_attempt_at(tokio::time::Instant::now())
                    }) {
                        Some(Withdrawal::BindingLapsed)
                    } else {
                        None
                    };
                    let network = Arc::clone(&network);
                    let learned_routers = Arc::clone(&learned_routers);
                    let buf = buf.clone();
                    let local_target = local_target.clone();
                    let remote = remote.clone();
                    let learned = learned.clone();
                    let (path, through_sent) = (&path, &through_sent);
                    async move {
                        let _first_attempt = first_attempt;
                        if let Some(withdrawal) = withdrawn {
                            return Attempt::Withdrawn(withdrawal);
                        }
                        let send_result = match (local_target, remote) {
                            (Some(target), None) => {
                                network
                                    .send_apdu(&buf, &target, true, network_priority)
                                    .await
                            }
                            (None, Some((dnet, dadr, configured_router))) => {
                                // A Device binding keeps its fixed next hop for
                                // each permitted attempt. An address recipient's
                                // first attempt goes through the network's known
                                // router, its retries by local broadcast. With
                                // none known, the learner asks which router
                                // reaches the network; a first retry says the
                                // known one stayed silent, which starts a check
                                // of it and forgets nothing (#2831).
                                let mut via_learned = false;
                                let router = match (configured_router, &learned, attempt) {
                                    (Some(router), _, _) => Some(router),
                                    (None, Some(router), 0) => {
                                        via_learned = true;
                                        Some(router.clone())
                                    }
                                    (None, Some(silent), 1) => {
                                        if through_sent.load(Ordering::Relaxed) {
                                            learned_routers.silent(dnet, silent, &dadr);
                                        }
                                        None
                                    }
                                    (None, None, 0) => {
                                        learned_routers.unrouted(dnet);
                                        None
                                    }
                                    (None, _, _) => None,
                                };
                                // Before the send: only an answer arriving from
                                // there completes the attempt (#2831).
                                path.through(answers_from(
                                    &network,
                                    dnet,
                                    &dadr,
                                    router.as_deref(),
                                ));
                                match router {
                                    Some(router_mac) => {
                                        let sent = network
                                            .send_apdu_routed(
                                                &buf,
                                                dnet,
                                                &dadr,
                                                &router_mac,
                                                true,
                                                network_priority,
                                            )
                                            .await;
                                        if via_learned && sent.is_ok() {
                                            through_sent.store(true, Ordering::Relaxed);
                                        }
                                        sent
                                    }
                                    None => {
                                        network
                                            .send_apdu_routed_via_local_broadcast(
                                                &buf,
                                                dnet,
                                                &dadr,
                                                true,
                                                network_priority,
                                            )
                                            .await
                                    }
                                }
                            }
                            _ => unreachable!("confirmed route validated before spawn"),
                        };
                        match &send_result {
                            Ok(()) => {
                                debug!(invoke_id = id, attempt, "Confirmed EventNotification sent")
                            }
                            Err(error) => warn!(
                                %error,
                                attempt, "Confirmed EventNotification send failed"
                            ),
                        }
                        match send_result {
                            Ok(()) => Attempt::Sent,
                            Err(_) => Attempt::NotSent,
                        }
                    }
                })
                .await;
                match result.map(NotificationWorkerResult::from) {
                    Ok(NotificationWorkerResult::Ack) => {
                        debug!(invoke_id = id, "EventNotification acknowledged");
                    }
                    Ok(NotificationWorkerResult::Error(_)) => {
                        suppressions.record(EventSuppression::ConfirmedRejected);
                        warn!(invoke_id = id, "EventNotification rejected by recipient");
                    }
                    Ok(NotificationWorkerResult::Exhausted) => {
                        // With no retry to say so, the one attempt through a
                        // known router that stayed silent starts its check
                        // here (#2831).
                        if apdu_retries == 0
                            && through_sent.load(Ordering::Relaxed)
                            && let (Some(silent), Some((dnet, dadr, None))) = (&learned, &remote)
                        {
                            learned_routers.silent(*dnet, silent, dadr);
                        }
                        suppressions.record(EventSuppression::ConfirmedUnanswered);
                        warn!(
                            invoke_id = id,
                            "EventNotification failed after {} retries", apdu_retries
                        );
                    }
                    Ok(NotificationWorkerResult::Closed) => {}
                    // Held back by DCC, as a notification it stops before
                    // the first send is: not counted, and not sent again
                    // once initiation is enabled.
                    Err(Withdrawal::InitiationRestricted) => debug!(
                        invoke_id = id,
                        "EventNotification withdrawn: DCC restricts initiation"
                    ),
                    // The device's observed binding ran out before a retry
                    // (a first attempt that waited for its invoke ID read
                    // the binding again, #2569): the server no longer holds
                    // an address for it, as when the first send finds none,
                    // so it counts where that skip does.
                    Err(Withdrawal::BindingLapsed) => {
                        suppressions.record(EventSuppression::DeviceRecipientUnbound);
                        warn!(
                            invoke_id = id,
                            "EventNotification withdrawn: the recipient's observed \
                             binding expired before an attempt"
                        );
                    }
                }
            });
            Some(handed_off)
        } else {
            let pdu = Apdu::UnconfirmedRequest(UnconfirmedRequestPdu {
                service_choice: UnconfirmedServiceChoice::UNCONFIRMED_EVENT_NOTIFICATION,
                service_request: service_bytes,
            });

            let mut buf = BytesMut::new();
            encode_apdu(&mut buf, &pdu).expect("valid APDU encoding");

            let send_result = match &route {
                RecipientRoute::LocalUnicast(mac) => {
                    network.send_apdu(&buf, mac, false, network_priority).await
                }
                RecipientRoute::BoundLocalUnicast { mac, .. } => {
                    network.send_apdu(&buf, mac, false, network_priority).await
                }
                RecipientRoute::LocalBroadcast => {
                    network.broadcast_apdu(&buf, false, network_priority).await
                }
                // Carries DNET with DLEN zero, so routers forward it
                // onto the remote network as a broadcast there.
                RecipientRoute::RemoteBroadcast(net) => {
                    network
                        .broadcast_to_network(&buf, *net, false, network_priority)
                        .await
                }
                // Carries DNET 0xFFFF, which routers forward to every
                // reachable network. `broadcast_to_network` rejects that
                // DNET, so it needs its own send.
                RecipientRoute::GlobalBroadcast => {
                    network
                        .broadcast_global_apdu(&buf, false, network_priority)
                        .await
                }
                // DNET/DADR name the recipient; the link DA is the local
                // broadcast because this non-routing device keeps no
                // router table (Clause 6.5.3's unknown-router form).
                RecipientRoute::RemoteUnicast { network: net, mac } => {
                    network
                        .send_apdu_routed_via_local_broadcast(
                            &buf,
                            *net,
                            mac,
                            false,
                            network_priority,
                        )
                        .await
                }
                RecipientRoute::BoundRoutedUnicast {
                    network: net,
                    mac,
                    router,
                    ..
                } => {
                    network
                        .send_apdu_routed(&buf, *net, mac, router, false, network_priority)
                        .await
                }
                // Skipped by `RecipientRoute::skip` above.
                RecipientRoute::ContradictoryGlobal
                | RecipientRoute::UnknownDevice
                | RecipientRoute::StaleDevice
                | RecipientRoute::InvalidDevice => return None,
            };

            if let Err(e) = send_result {
                suppressions.record(EventSuppression::UnconfirmedSendFailed);
                warn!(
                    error = %e,
                    "Failed to send unconfirmed EventNotification"
                );
            }
            None
        }
    }
}
