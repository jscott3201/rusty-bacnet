//! What a start takes from a Python `BACnetServer`, and the steps a
//! standalone server's `start()` and a node's start share (#2617).
//!
//! [`BACnetServer::start_plan`] reads the server's settings when a start is
//! asked for. [`StartPlan::take`] reads the Audit configuration (recipient,
//! Reporters, Audit Log parents, bindings and sink) all at once, under the
//! registrations' lock that the configuration calls take too, makes the
//! checks a start makes before it takes the registrations, gives the
//! Reporters and Audit Logs added since the last run their configured
//! settings, and takes the registrations ([`StartClaim`]). A configuration
//! call made before the take applies to the run; one made after it is
//! refused until the run ends. The [`TakenStart`] then gives
//! the Device its Audit recipient, the Rust server builder its Audit
//! routes, sink and settings, and fills the database; a refused build
//! hands the database back to [`TakenStart::take_back`], and dropping the
//! start gives back what it took. [`TakenStart::publish`] ends a start that
//! succeeded.
//!
//! Only the objects are a run's own: the configuration stays the server's,
//! in force for the next start and open to change between runs (lead
//! decision, 2026-12-15). After a stop the program adds its objects again.
//!
//! A standalone server takes its plan in `start()` itself. A node takes it
//! in its own start's preparation, once its lifecycle has admitted the
//! start: a node that runs takes nothing.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use bacnet_objects::audit::ObjectAuditPolicy;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::traits::BACnetObject;
use bacnet_server::server::{self, ServerBuilder};
use bacnet_transport::port::TransportPort;
use bacnet_types::constructed::BACnetRecipient;
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::protocol_revision::ProtocolRevision;
use bacnet_types::sync::MutexExt;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use super::audit_configuration::{self, AuditNotificationSink, AuditSettings};
use super::start_claim::{StartCells, StartClaim};
use super::{BACnetServer, ForwarderSaveCounterEntry, ServerSettings, already_started};

/// What one start reads from its `BACnetServer`: the cells it takes the
/// registrations from, and the configuration they are checked against.
pub(crate) struct StartPlan {
    cells: StartCells,
    started: Arc<AtomicBool>,
    live_forwarder_save_counters: Arc<std::sync::Mutex<Vec<ForwarderSaveCounterEntry>>>,
    /// The server's Audit configuration, read by [`take`](Self::take).
    audit: Arc<std::sync::Mutex<AuditSettings>>,
    settings: ServerSettings,
    /// The event loop `after_reinitialize` is to be bound to, read when the
    /// start was asked for and bound once its checks pass.
    event_loop: Option<Py<PyAny>>,
    device_instance: u32,
    /// The Reporter a node's `source_audit_reporter` names.
    source_reporter: Option<ObjectIdentifier>,
    /// The B/IP broadcast address a recipient is checked against, `None`
    /// on other links; `Err` when the configured one doesn't parse, which
    /// only a recipient check reports.
    bip_broadcast: Result<Option<std::net::Ipv4Addr>, ()>,
}

/// A start that has taken the registrations: see the module docs.
pub(crate) struct TakenStart {
    claim: StartClaim,
    started: Arc<AtomicBool>,
    live_forwarder_save_counters: Arc<std::sync::Mutex<Vec<ForwarderSaveCounterEntry>>>,
    audit_notification_sink: Option<AuditNotificationSink>,
    audit_reporters: Option<server::AuditReportersConfig>,
    device_bindings: Vec<server::DeviceBinding>,
    recipient: Option<BACnetRecipient>,
    audit_recipient_policy: ObjectAuditPolicy,
    settings: ServerSettings,
    event_loop: Option<Py<PyAny>>,
}

impl BACnetServer {
    /// What a start of this server takes and checks, read now, in the call
    /// that asks for the start: it reads the running event loop, which
    /// [`TakenStart::bind_event_loop`] binds `after_reinitialize` to once
    /// the start's checks have passed.
    pub(crate) fn start_plan(&self, py: Python<'_>) -> PyResult<StartPlan> {
        let event_loop = self.settings.running_loop(py)?;
        let bip_broadcast = if self.transport_type == "bip" {
            self.broadcast_address
                .parse::<std::net::Ipv4Addr>()
                .map(Some)
                .map_err(drop)
        } else {
            Ok(None)
        };
        Ok(StartPlan {
            cells: StartCells {
                pending_objects: Arc::clone(&self.pending_objects),
                pending_forwarder_save_counters: Arc::clone(&self.pending_forwarder_save_counters),
                start_in_flight: Arc::clone(&self.start_in_flight),
            },
            started: Arc::clone(&self.started),
            live_forwarder_save_counters: Arc::clone(&self.forwarder_save_counters),
            audit: Arc::clone(&self.audit),
            settings: self.settings.clone(),
            event_loop,
            device_instance: self.device_instance,
            source_reporter: self.source_reporter,
            bip_broadcast,
        })
    }
}

impl StartPlan {
    /// Refuse a start while another holds the registrations or the server
    /// runs, as `start()` raises.
    pub(crate) fn check_not_started(&self) -> PyResult<()> {
        if self.cells.start_in_flight.load(Ordering::Acquire) {
            return Err(already_started("start() is already in progress"));
        }
        if self.started.load(Ordering::Acquire) {
            return Err(already_started(
                "cannot start() — server is already running",
            ));
        }
        Ok(())
    }

    /// Check what the start is about to take and take it, under the
    /// registrations' lock: the Audit notification sink and Reporters
    /// against the objects added, `source` (the Reporter a node's
    /// `source_audit_reporter` names, `None` on a standalone server) and
    /// the settings it was added with, the Audit recipient they need, each
    /// forwarding Audit Log's parent, and `more` (a standalone server's
    /// registered port). The Audit Logs and Reporters added get their
    /// configured parents and settings, which they already have unless
    /// they were added again after a stop. A refusal here takes nothing.
    pub(crate) fn take(
        self,
        more: impl FnOnce(&[Box<dyn BACnetObject + Send>]) -> PyResult<()>,
    ) -> PyResult<TakenStart> {
        let pending_objects = Arc::clone(&self.cells.pending_objects);
        let mut pending = pending_objects.locked();
        self.check_not_started()?;
        // The Audit configuration as it stands now: a call before this
        // point applies to the run, and one after it is refused, since it
        // takes the same lock and then finds the start in flight.
        let audit = self.audit.locked().clone();
        if let Some(sink) = audit.notification_sink {
            sink.validate(&pending)?;
        }
        super::reporter_settings::check_source_added(&pending, self.source_reporter)?;
        if let Some(profile) = &audit.reporters {
            for reporter in &profile.reporters {
                audit_configuration::pending_audit_reporter_index(&pending, *reporter)?;
            }
            let recipient = audit.recipient.as_ref().ok_or_else(|| {
                PyValueError::new_err(
                    "target Audit requires configure_audit_recipient before start",
                )
            })?;
            let broadcast = self
                .bip_broadcast
                .map_err(|()| PyValueError::new_err("invalid configured broadcast address"))?;
            audit_configuration::validate_audit_recipient(
                recipient,
                self.device_instance,
                broadcast,
                "recipient",
            )?;
        }
        audit_configuration::apply_audit_log_parents(&mut pending, &audit.log_parents)?;
        for object in pending.iter() {
            if object
                .audit_log()
                .and_then(|log| log.forwarding())
                .is_some()
            {
                audit_configuration::pending_audit_log_index(&pending, object.object_identifier())?;
            }
        }
        more(&pending)?;
        audit_configuration::apply_reporters(&mut pending, &audit.reporter_configs)?;
        // Taken under the registrations' lock, with the forwarders they
        // belong to. The last fallible step: nothing is taken until it has
        // passed.
        let forwarder_save_counters =
            std::mem::take(&mut *self.cells.pending_forwarder_save_counters.locked());
        let claim = StartClaim::take(self.cells, &mut pending, forwarder_save_counters);
        Ok(TakenStart {
            claim,
            started: self.started,
            live_forwarder_save_counters: self.live_forwarder_save_counters,
            audit_notification_sink: audit.notification_sink,
            audit_reporters: audit.reporters,
            device_bindings: audit.device_bindings.into_values().collect(),
            recipient: audit.recipient,
            audit_recipient_policy: audit.recipient_policy,
            settings: self.settings,
            event_loop: self.event_loop,
        })
    }
}

impl TakenStart {
    /// The target Audit recipient the server was configured with, if any.
    #[cfg(test)]
    pub(crate) fn recipient(&self) -> Option<&BACnetRecipient> {
        self.recipient.as_ref()
    }

    /// Bind `after_reinitialize` to the event loop the start was asked for
    /// on: called once the start's checks have passed, so a start refused
    /// beside a running owner leaves that owner's loop.
    pub(crate) fn bind_event_loop(&mut self, py: Python<'_>) {
        if let Some(event_loop) = self.event_loop.take() {
            self.settings.bind_event_loop(py, event_loop);
        }
    }

    /// Give `device` the target Audit recipient and the Audit policy it
    /// serves beside it, when the server was configured with one.
    pub(crate) fn provision(
        &self,
        device: &mut bacnet_objects::device::DeviceAuthority<'_>,
    ) -> Result<(), Error> {
        if let Some(recipient) = &self.recipient {
            device.provision_audit_recipient(recipient.clone())?;
            device.set_audit_policy(self.audit_recipient_policy);
        }
        Ok(())
    }

    /// `builder` with the server's Audit Reporters and device bindings, its
    /// Audit notification sink and its settings. Call it before
    /// [`fill_database`](Self::fill_database): a binding the builder
    /// refuses leaves the registrations to be given back.
    pub(crate) fn builder<T: TransportPort + 'static>(
        &self,
        mut builder: ServerBuilder<T>,
    ) -> PyResult<ServerBuilder<T>> {
        if let Some(profile) = self.audit_reporters.clone() {
            builder = builder.audit_reporters(profile);
        }
        for binding in &self.device_bindings {
            builder = builder
                .device_binding(binding.clone())
                .map_err(|error| PyValueError::new_err(error.to_string()))?;
        }
        if let Some(sink) = self.audit_notification_sink {
            builder = builder.audit_notification_sink(sink.object_id);
        }
        let audit_allow_all = self
            .audit_notification_sink
            .is_some_and(|sink| sink.allow_all);
        Ok(self.settings.apply(builder, audit_allow_all))
    }

    /// What the open of a BACnet/SC link needs of this start, whose server
    /// `builder` builds: see [`StartClaim::sc_ports`].
    pub(crate) fn sc_port_start<'a>(
        &self,
        builder: &'a ServerBuilder<crate::app_transport::AppTransport>,
        built: &Vec<Box<dyn BACnetObject + Send>>,
        claimed: ProtocolRevision,
    ) -> crate::sc_port::ScPortStart<'a> {
        crate::sc_port::ScPortStart {
            builder,
            claimed,
            ports: self.claim.sc_ports(built, claimed),
        }
    }

    /// The database the start serves: see [`StartClaim::fill_database`].
    pub(crate) fn fill_database(
        &mut self,
        built: Vec<Box<dyn BACnetObject + Send>>,
        claimed: ProtocolRevision,
    ) -> Result<ObjectDatabase, Error> {
        self.claim.fill_database(built, claimed)
    }

    /// See [`StartClaim::take_back`].
    pub(crate) fn take_back(&mut self, database: ObjectDatabase) {
        self.claim.take_back(database);
    }

    /// The flag that says the server runs, which a node's close clears.
    pub(crate) fn started_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.started)
    }

    /// End a start whose server runs: its forwarders' save counters are
    /// the running server's, and `add_*` and `start()` refuse until the
    /// server stops. Call it with nothing fallible left.
    pub(crate) fn publish(mut self) {
        *self.live_forwarder_save_counters.locked() = self.claim.take_forwarder_save_counters();
        self.started.store(true, Ordering::Release);
    }
}
