//! Post-ingress composition publishes each cleanup owner before fallible work.
use super::*;
impl<T: TransportPort + 'static> EndpointSession<T> {
    pub(super) fn start_roles(
        &mut self,
        receivers: bacnet_endpoint_core::endpoint_ingress::IngressReceivers,
        mut source_routes: Option<crate::source_audit::recipient::SourceRoutes>,
        source_database: Option<&mut ObjectDatabase>,
    ) -> Result<(), Error> {
        let egress = receivers.egress.clone();
        self.egress = Some(egress.clone());
        // Role registration shares ONE coordinator + ONE egress. No second
        // demultiplexer, no role-side Invoke-ID allocation: the client on
        // the session's seat and the source Audit's notification pool
        // reserve from `self.coordinator`. A full server's pool is its own, and the
        // source Audit sends through it (#2617): the server completes and
        // joins those records. A session with no server has a pool only for
        // its source Audit.
        let server_pool = self
            .server
            .as_ref()
            .map(|server| Arc::clone(server.notification_pool()));
        self.notifications = (server_pool.is_none() && self.source_audit_reporter.is_some())
            .then(|| NotificationTransactions::with_coordinator(Arc::clone(&self.coordinator)));
        let notifications = self.notifications.clone();
        let source_pool = server_pool.or_else(|| notifications.clone());
        let (source_audit, source_recipient) = if let Some(selected) = self.source_audit_reporter {
            use crate::source_audit::recipient::SourceLink;
            let mut routes = source_routes.take().expect("preflight routes");
            // The started link's facts: B/IP's bound broadcast endpoint, or
            // any other link's own MAC, with the egress's group rule (#2357).
            let (link, broadcast) = match receivers.bip_broadcast_endpoint {
                Some(broadcast) => (SourceLink::Bip(broadcast), *broadcast.ip()),
                None if routes.is_bip() => {
                    return Err(Error::unsupported(
                        "source Audit lost its B/IP capability at startup",
                    ));
                }
                None => {
                    let groups = egress.clone();
                    let groups = bacnet_transport::port::GroupDestinations::new(move |mac| {
                        groups.is_group_destination(mac)
                    });
                    let link = SourceLink::Other {
                        local: receivers.local_mac.clone(),
                        groups,
                    };
                    (link, std::net::Ipv4Addr::UNSPECIFIED)
                }
            };
            routes.finalize(link, egress.local_network_number().clone());
            let (source, recipient) = crate::source_audit::SourceAudit::new(
                Arc::clone(self.database.as_ref().expect("validated source database")),
                source_database.expect("the source database's guard"),
                selected,
                routes,
                broadcast,
                egress.clone(),
                source_pool.as_ref().expect("source worker owner"),
                self.client_config.max_apdu_length,
            )?;
            (Some(source), Some(recipient))
        } else {
            (None, None)
        };
        self.source_audit = source_audit.clone();
        self.source_recipient = source_recipient.clone();
        // A maximum APDU length no request can state is refused here, with
        // the start, not left for the first `client()` to find.
        bacnet_encoding::apdu::max_apdu_header_at_or_below(u32::from(
            self.client_config.max_apdu_length,
        ))?;

        // Routed source Audit bindings' routers, learned and replaced only
        // through the session's own router query (#2831), whose answers
        // come from the link's controls; each step waits the APDU timeout.
        // A check's Who-Is waits out the node's DeviceCommunicationControl.
        let routers = source_recipient
            .as_ref()
            .map(|runtime| Arc::clone(runtime.routes.routers()))
            .filter(|routers| !routers.is_empty());
        let ingress = self.ingress.as_ref();
        let link = ingress.and_then(EndpointIngress::started_network);
        self.router_task = routers.zip(link.clone()).map(|(routers, link)| {
            let learning = Arc::clone(routers.learning());
            let reports = receivers.router_reports.clone();
            let dcc = ingress.and_then(EndpointIngress::node_dcc);
            let wait = std::time::Duration::from_millis(self.config.apdu_timeout_ms);
            tokio::spawn(async move {
                let may_initiate = || !dcc.as_ref().is_some_and(|dcc| dcc.is_restricted());
                learning.run(&link, &reports, may_initiate, wait).await;
            })
        });
        // The node's one Number owner (#2839): it takes the number only from
        // the answers to the node's own What-Is-Network-Number, a seated
        // client's included, and a new one only after the router check,
        // which hears its answers among the link's router reports and waits
        // the APDU timeout. Its question and its router query go on the
        // started link, as router learning's do; its answers go through
        // the egress, as they always did.
        let numbers = receivers.network_controls.zip(link);
        self.network_number_task = numbers.map(|(mut controls, link)| {
            use bacnet_network::network_number::{NumberOwner, NumberWaits};
            let egress = egress.clone();
            let registration_lease = self.registered_port_lease.upgrade();
            // The store copies its state into the layer's number slot each
            // time it is read or changed, where the client and source
            // routes read it (#1403).
            let slot = egress.local_network_number().clone();
            let store = bacnet_server::network_number::NodeNumber::new(
                self.registered_network_port.map(|oid| {
                    (
                        Arc::clone(
                            self.database
                                .as_ref()
                                .expect("validated registered database"),
                        ),
                        oid,
                    )
                }),
                slot.clone(),
            );
            let wait = std::time::Duration::from_millis(self.config.apdu_timeout_ms);
            let mut owner = NumberOwner::new(
                store,
                slot.clone(),
                NumberWaits::for_node(wait),
                receivers.router_reports.clone(),
            );
            // A changed number may change whether the source recipient
            // resolves; its Reporter's health follows at once (#1461).
            let source = source_recipient.as_ref().map(Arc::downgrade);
            let database = self.database.as_ref().map(Arc::downgrade);
            // The client on the seat runs no owner of its own: it folds
            // its table when this one has published (#2617).
            let seat_number = receivers.seat_number.clone();
            tokio::spawn(async move {
                let _registration_lease = registration_lease;
                // A control, the answer a broadcast question left waiting
                // (#2597), or the close of a window of answers.
                while let Some(turn) = owner.next(&mut controls).await {
                    let before = slot.get();
                    let reply = owner.take(turn, &link).await;
                    if slot.get() != before {
                        seat_number.published();
                        let source = source.as_ref().and_then(std::sync::Weak::upgrade);
                        // Held across the lock wait below, so it goes off
                        // the runtime even when the task is aborted there
                        // (#1561).
                        let database = database
                            .as_ref()
                            .and_then(std::sync::Weak::upgrade)
                            .map(bacnet_server::caller_waits::HeldDatabase::new);
                        if let (Some(source), Some(database)) = (source, database) {
                            source.number_changed(&*database.read().await);
                        }
                    }
                    if let Some(npdu) = reply
                        && let Err(error) = egress.send_network_number_is(npdu.to_vec()).await
                    {
                        tracing::debug!(%error, "Network-Number-Is broadcast failed");
                    }
                }
            })
        });

        let (cancel_tx, cancel_rx) = oneshot::channel();
        let dispatch = DispatchParts {
            inbound: receivers.inbound_requests,
            terminal: receivers.terminal_or_segment,
            policy: receivers.policy_outcomes,
            notifications: notifications.clone(),
            coordinator: Arc::clone(&self.coordinator),
            shared: Arc::clone(&self.shared),
            local_network: egress.local_network_number().clone(),
        };
        let audit_lease = source_recipient
            .as_ref()
            .map(|runtime| Arc::clone(&runtime.owner));
        let registration_lease = self.registered_port_lease.upgrade();
        let task = tokio::spawn(async move {
            let _registration_lease = registration_lease;
            let _audit_lease = audit_lease;
            dispatch_loop(dispatch, cancel_rx).await
        });

        // Dispatch owns the three ingress receivers (single consumer); the
        // session retains one egress clone for the identity I-Am path while
        // the receiver halves move into dispatch. No second demultiplexer.
        self.egress = Some(egress);
        self.source_audit = source_audit;
        self.source_recipient = source_recipient;
        self.notifications = notifications;
        self.dispatch_task = Some(task);
        self.cancel_tx = Some(cancel_tx);
        Ok(())
    }
}
