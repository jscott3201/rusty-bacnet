//! The full `BACnetServer` the node builds on its own link (#2617).
use super::*;
use bacnet_endpoint_core::host::{NodeDevice, SeatParts as _};
use bacnet_endpoint_core::seat::{ServerSeat, ServerSeatCounters};
use bacnet_server::host::NodeLink;
use bacnet_server::host::{NodeSeatedServerBuilder as _, NodeServerBuilder as _};
use bacnet_server::mutation::MutationTarget;
use bacnet_server::policy::FnPolicy;
use bacnet_server::server::{BACnetServer, ServerBuilder};

/// Where the node's source Audit is, once it is: the seated server's
/// observer of accepted ReinitializeDevice requests reads it.
pub(super) type SourceSlot =
    Arc<std::sync::OnceLock<std::sync::Weak<crate::source_audit::SourceAudit>>>;

impl<T: TransportPort + 'static> Node<T> {
    /// Borrows the node's server: the one [`NodeBuilder::server`] gave,
    /// or the standalone default. `Some` from the start that built it until
    /// a [`stop`](Self::stop) has stopped it: a start that failed after
    /// building it, or a stop, has stopped it too, while a cancelled start
    /// or stop leaves it `Some` until the next stop. `None` before start
    /// and on a silent client. For another task, clone what it needs from
    /// it ([`database`](BACnetServer::database), an `Arc`).
    pub fn server(&self) -> Option<&BACnetServer<T>> {
        self.server.as_ref()
    }

    /// What ingress handed to the full server's seat, what it dropped
    /// because the server had left its queue full, and the confirmed COV
    /// notifications the server acknowledged while no client was attached
    /// (#3029).
    pub fn server_seat_counters(&self) -> ServerSeatCounters {
        self.ingress
            .as_ref()
            .map(EndpointIngress::server_seat_counters)
            .unwrap_or_default()
    }

    /// The node's device settings, which a seated server serves. A node
    /// with a server was given a Device, and so can always ask: its Device
    /// lists the services its client executes (Clause 12.11.14).
    fn node_device(&self) -> NodeDevice {
        NodeDevice {
            client: true,
            client_max_apdu_length: self.client_config.max_apdu_length,
            apdu_timeout: self.config.requests.apdu_timeout(),
            apdu_retries: self.config.requests.apdu_retries(),
        }
    }

    /// Refuse, once [`prepare_identity`](Self::prepare_identity) resolved
    /// the identity and made the database, a server builder the server's
    /// build would refuse without the started link: device settings that
    /// contradict the node's, and whatever every server start checks of
    /// its settings, as the seat will give them. What the builder may not
    /// bring at all was refused by [`NodeBuilder::build`]. The link is still
    /// unstarted, so the node stays ready to retry with its database.
    pub(super) async fn check_server_settings(&self) -> Result<(), Error> {
        let (Some(builder), Some(identity)) = (&self.server_builder, &self.identity) else {
            return Ok(());
        };
        // The guard first: nothing borrowed from the link is held across a
        // wait, so the start stays `Send`.
        let mut db = match &self.database {
            Some(db) => Some(db.write().await),
            None => None,
        };
        let ingress = self.ingress.as_ref().ok_or_else(missing_ingress)?;
        let is_group = |mac: &[u8]| ingress.is_group_destination(mac);
        let link = NodeLink {
            capacity: self.local_receive_capacity,
            is_group: &is_group,
            bip_broadcast: ingress.bip_broadcast_endpoint(),
            attached_networks: ingress.attached_networks(),
        };
        builder.check_node(identity, self.node_device(), &link, db.as_deref_mut())
    }

    /// The start after its preflight ([`start`](Self::start)): the link,
    /// with the full server's seat attached before its first request is
    /// classified, the registered port, the server, then the roles. The
    /// server takes its requests once all of it is done (#2617).
    pub(super) async fn start_link(
        &mut self,
        source_routes: Option<crate::source_audit::recipient::SourceRoutes>,
    ) -> Result<(), Error> {
        let ingress = self.ingress.as_mut().ok_or_else(missing_ingress)?;
        let sc_status = ingress.sc_port_status();
        // Routed source Audit bindings' routers learn from what comes from
        // their networks, whichever role takes it (#2371).
        if let Some(routers) = source_routes
            .as_ref()
            .map(|routes| Arc::clone(routes.routers()))
            .filter(|routers| !routers.is_empty())
        {
            ingress.observe_sources(Arc::new(move |received| routers.observe(received)));
        }
        let (receivers, seat) = match self.server_builder {
            Some(_) => {
                let coordinator = Arc::clone(&self.coordinator);
                let (receivers, seat) = ingress.start_with_server_seat(coordinator).await?;
                (receivers, Some(seat))
            }
            None => (ingress.start().await?, None),
        };
        #[cfg(test)]
        start_pause(|pauses| pauses.after_link).await;
        self.publish_registered_port(
            (
                receivers.link().bip_port.clone(),
                receivers.link().bip6_port.clone(),
            ),
            receivers.link().egress.local_network_number(),
        )
        .await?;
        self.publish_sc_ports(sc_status).await?;
        let source = SourceSlot::default();
        if let Some(mut seat) = seat {
            seat.parts_mut().node = Some(self.node_device());
            self.build_server(seat, &source).await?;
        }
        #[cfg(test)]
        start_pause(|pauses| pauses.after_build).await;
        let bip_local_address = receivers.link().bip_local_address;
        // Source Audit installs itself under the database's guard, which a
        // started server may be holding a moment.
        let database = self
            .source_audit_reporter
            .and(self.database.as_ref().map(Arc::clone));
        let mut guard = match &database {
            Some(database) => Some(database.write().await),
            None => None,
        };
        let started = self.start_roles(receivers, source_routes, guard.as_deref_mut());
        drop(guard);
        started?;
        if let Some(audit) = &self.source_audit {
            let _ = source.set(Arc::downgrade(audit));
        }
        // The server takes its requests from here on. A start that failed
        // or was cancelled before this leaves them held until stop.
        self.server_gate = None;
        self.bip_local_address = bip_local_address;
        Ok(())
    }

    /// Build the server on `seat` from the node's builder, handing it
    /// the node's database, which the node then shares. The server
    /// takes nothing from its seat while the node holds its gate
    /// (`server_gate`), which the start lets go of once it is done, and a
    /// stop otherwise. `source` is where its observer of accepted
    /// ReinitializeDevice requests finds the node's source Audit.
    pub(super) async fn build_server(
        &mut self,
        seat: ServerSeat<T>,
        source: &SourceSlot,
    ) -> Result<(), Error> {
        let builder = self.server_builder.take().expect("checked server builder");
        let identity = self.identity.clone().expect("checked identity");
        let builder = match self.database.take() {
            Some(db) => match Arc::try_unwrap(db) {
                Ok(db) => builder.database(db.into_inner()),
                Err(db) => {
                    self.database = Some(db);
                    // Another holder keeps the database the server takes.
                    return Err(Error::limit_reached("endpoint database is shared at start"));
                }
            },
            None => builder,
        };
        let (gate, held) = oneshot::channel();
        let mut seated = builder
            .seat(seat)
            .node_identity(identity)
            .hold_requests_until(held);
        if let Some(oid) = self.registered_network_port {
            seated = seated.node_registered_port(oid);
        }
        if self.source_audit_reporter.is_some() {
            // The node's Reporter records an accepted reset, backup or
            // restore step with its requester (#1564). Weak, so the server
            // never keeps the source alive.
            let source = Arc::clone(source);
            seated = seated.on_accepted_reinitialize(Arc::new(move |db, operation, requester| {
                if let Some(source) = source.get().and_then(std::sync::Weak::upgrade) {
                    source.device_operation(db, operation, Some(requester));
                }
            }));
        }
        // A refused build hands the database back (#2752), and the node
        // holds it again: the refused start's cleanup gives it to the
        // caller (#2766).
        let server = match seated.build().await {
            Ok(server) => server,
            Err(refused) => {
                let (error, db) = refused.into_parts();
                self.database = db.map(|db| Arc::new(RwLock::new(db)));
                return Err(error);
            }
        };
        self.database = Some(Arc::clone(server.database()));
        self.server = Some(server);
        self.server_gate = Some(gate);
        Ok(())
    }

    /// Stop the full server, first: its work joins and its saves settle
    /// while the link is still up. Kept through a cancelled stop, whose
    /// next call stops it again; its error is the stop's. A server still
    /// held by an unfinished start stops without taking what it holds.
    /// Stopped, it gives its handle on the database back once its tasks
    /// have let go of theirs, rather than from a task of its drop, so a
    /// refused start's cleanup leaves the node the only handle (#2766).
    pub(super) async fn stop_server(&mut self) {
        if let Some(server) = self.server.as_mut() {
            if let Err(error) = server.stop().await {
                self.server_stop_error.get_or_insert(error);
            }
            if let Some(server) = self.server.take() {
                // The node keeps its own handle: this one just goes. The
                // node's server is always seated, so it hands its handle back.
                if let Ok(database) = server.into_database().await {
                    drop(drop_database_off_runtime(database));
                }
            }
        }
        self.server_gate = None;
    }
}

/// The read-only full server (#2617): a stance to pass to
/// [`NodeBuilder::server`] for a node whose peers may only read, discover
/// and subscribe, where the node's default is the standalone server, which
/// lets peers write. The Python endpoints build their server from it unless
/// given a `mutation_policy`.
/// Peers read, discover and subscribe to COV; no peer writes, creates or
/// deletes. Each covered mutation but the
/// three COV subscriptions is denied (SERVICES / SERVICE_REQUEST_DENIED,
/// skipped for an inbound WriteGroup), and time synchronization, local and
/// UTC (Clauses 16.7 and 16.8), is ignored. Everything the server's other
/// defaults deny (DeviceCommunicationControl, ReinitializeDevice without a
/// handler, LifeSafetyOperation, Audit notifications) stays denied. The
/// policy allows the SubscribeCOV family. What it doesn't decide keeps
/// the server's defaults and is executed for any peer: AcknowledgeAlarm
/// (Clause 13.5), received event notifications, which Notification
/// Forwarder objects pass on, a received I-Am, and text messages (Clauses
/// 16.5 and 16.6). With time synchronization off, Protocol_Services_Supported
/// lists neither TimeSynchronization nor UTCTimeSynchronization, as for any
/// server whose `TimeSyncPolicy` is disabled (Clause 12.11.14).
///
/// It is an ordinary builder: set budgets, handlers, a COV policy and the
/// rest on it as on any. A later `policy` call replaces the stance's
/// policy, and a `time_sync_policy` call its time synchronization setting.
pub fn read_only_server<T: TransportPort + 'static>() -> ServerBuilder<T> {
    BACnetServer::generic_builder()
        .policy(
            FnPolicy::new()
                .inline()
                .mutation(|context| read_only_allows(&context.target)),
        )
        .time_sync_policy(bacnet_server::server::TimeSyncPolicy {
            enabled: false,
            ..Default::default()
        })
}

/// Whether the read-only stance of [`read_only_server`] lets a peer make
/// this mutation: true for SubscribeCOV, SubscribeCOVProperty and
/// SubscribeCOVPropertyMultiple, false for every other target (a write, a
/// create, a delete, a list change, a file write, a WriteGroup Channel).
/// A target added to [`MutationTarget`] later is refused until it is named
/// here. `read_only_server`'s policy asks it, and so does any other server
/// that takes the same stance, such as a Python server given
/// `mutation_policy="read_only"`.
#[inline]
pub fn read_only_allows(target: &MutationTarget) -> bool {
    matches!(
        target,
        MutationTarget::SubscribeCov(_)
            | MutationTarget::SubscribeCovProperty(_)
            | MutationTarget::SubscribeCovPropertyMultiple(_)
    )
}

/// A node without its ingress, which it keeps from `new` to its drop, so
/// this is never met: one without it could never run again (#1833).
pub(super) fn missing_ingress() -> Error {
    Error::state(
        bacnet_types::error::Lifecycle::Closed,
        "endpoint node ingress owner is missing",
    )
}

/// Pauses a test puts into a start (#2617), to widen the windows the start
/// must keep closed: right after the link starts, and right after the
/// server is built.
#[cfg(test)]
#[derive(Clone, Copy, Default)]
pub(crate) struct StartPauses {
    pub(crate) after_link: std::time::Duration,
    pub(crate) after_build: std::time::Duration,
}

#[cfg(test)]
tokio::task_local! {
    /// The pauses of the start this task runs, when a test sets them.
    pub(crate) static START_PAUSES: StartPauses;
}

#[cfg(test)]
async fn start_pause(which: fn(&StartPauses) -> std::time::Duration) {
    let pause = START_PAUSES.try_with(which).unwrap_or_default();
    if !pause.is_zero() {
        tokio::time::sleep(pause).await;
    }
}

#[cfg(test)]
#[path = "node_server_tests.rs"]
pub(super) mod tests;

#[cfg(test)]
#[path = "node_blocked_policy_tests.rs"]
mod blocked_policy_tests;

#[cfg(test)]
#[path = "node_held_save_tests.rs"]
mod held_save_tests;
