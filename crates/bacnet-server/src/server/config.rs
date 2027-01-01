use super::*;
use crate::ServerPolicy;
use crate::mutation::MutationPolicy;
use bacnet_device_core::read::ReadPropertyMultipleBudget;

/// Server configuration.
#[derive(Clone)]
pub struct ServerConfig {
    /// Explicit concrete Network Port for one owned B/IP transport, in
    /// NORMAL, FOREIGN or BBMD mode (a BBMD that also registers as a foreign
    /// device is refused at start). None leaves configured objects unbound
    /// and receiving-port wildcard unavailable.
    pub registered_network_port: Option<ObjectIdentifier>,
    /// Optional target Audit Reporter profile. Its recipient is provisioned on
    /// the built-in Device and becomes writable while the runtime is installed.
    pub audit_reporters: Option<AuditReportersConfig>,
    /// Per-service GetAlarmSummary database scan and encoded response limits.
    pub get_alarm_summary_budget: GetAlarmSummaryBudget,
    /// Local complete-response limits for GetEnrollmentSummary.
    pub get_enrollment_summary_budget: GetEnrollmentSummaryBudget,
    /// Local AtomicReadFile raw-count and complete service-ACK limits.
    pub atomic_read_file_budget: AtomicReadFileBudget,
    /// Local AtomicWriteFile payload admission limits.
    pub atomic_write_file_budget: AtomicWriteFileBudget,
    /// ReadRange directional page item and logical service-byte limits.
    pub read_range_budget: ReadRangeBudget,
    /// GetEventInformation database admission and strict response-page limits.
    pub get_event_information_budget: GetEventInformationBudget,
    /// Per-service RPM work and encoded response limits (finite by default).
    pub read_property_multiple_budget: ReadPropertyMultipleBudget,
    /// Local interface to bind.
    pub interface: Ipv4Addr,
    /// UDP port (default 0xBAC0 = 47808).
    pub port: u16,
    /// Directed broadcast address.
    pub broadcast_address: Ipv4Addr,
    /// B/IP only: bind the interface address itself, so devices on other
    /// addresses of this host can share the port (#1538). Off by default.
    /// Needs an explicit interface; with port 0 the system picks a port free
    /// on that address (#3153). See
    /// `BipTransport::set_share_port_by_address` for what changes. Only the
    /// B/IP builder reads it; a transport passed to `start` has its own.
    pub share_port_by_address: bool,
    /// B/IP only: share an explicitly requested port with other sockets on
    /// this host, as before #2366. Off by default: the transport claims the
    /// port, so a second bind of it fails. See
    /// `BipTransport::set_share_wildcard_port` for what sharing costs. Only
    /// the B/IP builder reads it; a transport passed to `start` has its own
    /// (on B/IPv6, `Bip6Transport::set_share_wildcard_port`, #2385).
    pub share_wildcard_port: bool,
    /// Device declarations shared by stock objects, discovery and active limits.
    /// Startup resolves its receive ceiling against the owned transport. An
    /// explicitly supplied selected Device must match; an empty database may
    /// later add this same OID, but never rebinds the runtime to another Device.
    pub device: bacnet_objects::DeviceIdentity,
    /// APDU timeout in ms of confirmed COV and event notifications and of the
    /// WriteProperty a Command action sends to another device (default
    /// 3000 ms): how long each attempt waits for the reply once its send has
    /// completed, before the next retry. The transport bounds the send itself.
    /// It is also the base of the COV hold-off after a failed confirmed report,
    /// one full retry cycle: this timeout times the attempts (#896).
    ///
    /// It also caps how long a change's COV notifications wait for its event
    /// notifications to be handed off (#889, #2537), past which they go and
    /// the wait is counted in
    /// [`EventNotificationCounters::cov_wait_expired`](crate::server::EventNotificationCounters::cov_wait_expired),
    /// for a peer's write, a local write, a local authorization, the
    /// intrinsic-reporting sweep and the Staging plan a start-up or local
    /// write starts. On a server with a transport of its own it is this
    /// setting, not the Device's APDU_Timeout property (which defaults to
    /// 6000 ms), that times them. On a node's seat both are the node's
    /// APDU timeout, the session's `apdu_timeout_ms` (#2617).
    ///
    /// Starting a server with 0 fails, with an error naming this field:
    /// every report's deadline would be the instant it begins. Any other
    /// value is accepted, but a very small one makes the timing tight. A
    /// report's deadline, the hold-off after a failed one and the cutoff
    /// at which its worker ends all shrink with the timeout, and a worker
    /// delayed on a loaded host, by the COV table's lock for example, can
    /// outlive its deadline, so the table treats a report still being sent
    /// as abandoned (#2412). Keep it well above how long a loaded host
    /// takes to answer.
    pub cov_retry_timeout_ms: u64,
    /// How many times a confirmed request the server initiates is sent
    /// again after `cov_retry_timeout_ms` passes with no answer: COV and
    /// event notifications, and the writes and reads its Command and Channel
    /// objects make in other devices (default 3, Clause 12.11.29's suggested
    /// Number_Of_APDU_Retries). A server on a node's seat takes the node's
    /// (#2617).
    pub notification_retries: u8,
    /// Opt-in inbound time-sync restrictions; default allows all, with no step cap.
    pub time_sync_policy: TimeSyncPolicy,
    /// Optional fast, nonblocking observer invoked after the clock changes.
    /// A panic is caught (with unwind builds); the change stands and ingress
    /// continues. This callback cannot authorize or roll back synchronization.
    pub on_time_sync: Option<Arc<dyn Fn(TimeSyncData) + Send + Sync>>,
    /// Optional ReinitializeDevice handler, called with the requester's
    /// [`ReinitializeContext`] once the request passes its password and state
    /// checks. Without it every such request is refused with
    /// SERVICES / SERVICE_REQUEST_DENIED.
    ///
    /// The rules are on [`ReinitializeHandler`]. In short: the SimpleACK goes
    /// out only after the handler returns, so register any restart with
    /// [`ReinitializeContext::after_reply`] rather than restarting inline; it
    /// runs once the reply has been handed to the transport (#1565), and
    /// never for a refusal. The handler runs synchronously with the
    /// object database write-locked, so keep it quick and hand slow work to a
    /// task; its database edits skip the COV, event and Audit work of
    /// [`BACnetServer::write_local`], so apply changes that need it there
    /// afterwards. Without [`reinit_password`](Self::reinit_password) any peer
    /// reaches it, and neither [`mutation_policy`](Self::mutation_policy) nor
    /// [`policy`](Self::policy) covers this service, so restrict sources
    /// through the context. Refuse
    /// with [`Error::protocol`]: a panic or an [`Error::reject`] is answered
    /// SERVICES / OTHER.
    pub on_reinitialize: Option<ReinitializeHandler>,
    /// Storage for the certificates and direct-connect settings activated
    /// on this server's BACnet/SC port (#2852; default: none). A
    /// BACnet/SC port takes changes only on a server with both this and
    /// [`on_reinitialize`](Self::on_reinitialize): an activation saves
    /// what it puts into effect here, durably, before it takes effect, and
    /// with no storage a written value could not survive a restart. A server
    /// whose BACnet/SC port claims revision 24 is refused at its start
    /// without it, and with storage that can never make a save durable. See
    /// [`ScPortPersistence`](bacnet_objects::network_port::ScPortPersistence).
    pub sc_port_persistence: Option<Arc<dyn bacnet_objects::network_port::ScPortPersistence>>,
    /// Local mutation authorization mode (default: permissive). SC mTLS channel/peer
    /// authentication is not service authorization. See [`MutationPolicy`].
    /// `DenyAll` denies every covered mutation without asking
    /// [`policy`](Self::policy), each Channel write of an inbound WriteGroup
    /// included, counted in `BACnetServer::mutation_decision_counters` (#1319).
    /// Denials mutate nothing and write no audit log.
    pub mutation_policy: MutationPolicy,
    /// The application's authorization decisions (default: none). See
    /// [`ServerPolicy`] for what it decides, each method's default and the
    /// direct-SC principal its contexts carry. `None` behaves as those
    /// defaults: covered mutations are allowed (without being decoded for
    /// authorization first), and LifeSafetyOperation and both
    /// AuditNotification services are denied.
    pub policy: Option<Arc<dyn ServerPolicy>>,
    /// Exactly one explicitly configured Audit Log notification sink.
    ///
    /// Absence is fail-closed; the server never selects a sink by database
    /// iteration order. Storing a notification also needs
    /// [`policy`](Self::policy) to authorize it.
    /// A built-in AuditLogObject configured with `set_member_of` also forwards
    /// record-changing accepted batches once, after commit, to that parent using
    /// a configured DeviceBinding. No backlog, retries, or durable send progress.
    pub audit_notification_sink: Option<ObjectIdentifier>,
    /// Optional password required for DeviceCommunicationControl.
    pub dcc_password: Option<String>,
    /// Local DCC authorization. Supplying a password alone does not enable DCC.
    pub dcc_policy: DccPolicy,
    /// Optional exact claimed-source restriction, valid only with RequirePassword.
    pub dcc_source_restriction: Option<DccSourceRestriction>,
    /// Optional global DISABLE_INITIATION budget; does not enable DCC authorization.
    pub dcc_disable_rate_limit: Option<DccDisableRateLimit>,
    /// Optional password required for ReinitializeDevice. A start refuses
    /// it without [`on_reinitialize`](Self::on_reinitialize), which every
    /// accepted request needs: the password would never be compared.
    pub reinit_password: Option<String>,
    /// The throttle on wrong DeviceCommunicationControl and
    /// ReinitializeDevice passwords, per source and for the whole server
    /// (#2915). Always on; see [`PasswordThrottle`] for its defaults and
    /// why its global bucket can lock an operator out during an attack.
    pub password_throttle: PasswordThrottle,
    /// Enable periodic fault detection / reliability evaluation.
    /// When true, the server invokes every object's opt-in, object-owned
    /// reliability evaluation hook every 10 seconds. Stock objects currently
    /// inherit the no-op default. A Reliability a hook changes commits the
    /// event transition it causes in the same pass, as a write does.
    ///
    /// This governs reliability evaluation only. Event Enrollment evaluation
    /// is configured separately via [`enable_event_enrollment`](Self::enable_event_enrollment).
    pub enable_fault_detection: bool,
    /// Enable periodic Event Enrollment evaluation (default `true`).
    ///
    /// When true, the server re-reads the property each Event Enrollment object
    /// names in its `Object_Property_Reference` and applies the configured event
    /// algorithm. Startup: the task is spawned by [`start`](BACnetServer::start)
    /// and its first pass runs immediately, then once per interval. Shutdown:
    /// [`stop`](BACnetServer::stop) aborts it and awaits the abort.
    ///
    /// This switch governs the evaluation task; it is not the per-object
    /// `Event_Detection_Enable` property of ASHRAE 135-2020 Clause 13.2.2.1.
    /// Setting it false stops evaluation without performing the reset that
    /// clause requires of a disabled detector (`Event_State` to NORMAL, with the
    /// corresponding timestamp and acknowledgment state), so a device carrying
    /// active enrollments will hold whatever state it last detected.
    ///
    /// Evaluation is a no-op on databases holding no Event Enrollment objects,
    /// so the default is on.
    ///
    /// Successful enabled transitions commit `Event_State`,
    /// `Acked_Transitions`, and `Event_Time_Stamps` atomically and are then
    /// routed through the shared EventNotification sender. Event Enrollment
    /// message text remains intentionally absent, and exact event-specific
    /// notification values are deferred to the payload projection work.
    pub enable_event_enrollment: bool,
    /// Interval in seconds between Event Enrollment evaluation passes (default 10).
    ///
    /// This is a sampling cadence with no basis in ASHRAE 135-2020, which
    /// prescribes no evaluation frequency and leaves acquisition of a monitored
    /// value a local matter (Clause 12.12). It is not the `Time_Delay` of an
    /// event algorithm, which is how long a condition must persist before a
    /// transition is indicated (Clause 13.3) — a coarse interval delays
    /// detection and can miss a condition that both appears and clears between
    /// two passes.
    ///
    /// A value of `0` is clamped to one second. Ignored when
    /// [`enable_event_enrollment`](Self::enable_event_enrollment) is false.
    pub event_enrollment_interval_secs: u64,
    /// Discovery rate-limiting and duplicate suppression policy.
    pub discovery_policy: DiscoveryPolicy,
    /// COV quota, rate accounting, and notification work budget policy.
    pub cov_policy: CovPolicy,
    /// Positive independent top-level request handler limits.
    pub request_admission_policy: RequestAdmissionPolicy,
    /// The application's CreateObject constructors (default: none), each
    /// making its type creatable or standing in for the built-in one. See
    /// [`ObjectTypeRegistry::register`] for which types it takes and how a
    /// constructor must behave: it runs with the database write-locked.
    pub object_types: ObjectTypeRegistry,
    /// Whether a peer may write the Device's UTC_Offset and
    /// Daylight_Savings_Status (#2395). Off by default: both are then
    /// read-only on the wire, as Clause 12.11 permits. On, a write moves
    /// the Device clock as
    /// [`set_clock_zone`](super::BACnetServer::set_clock_zone) does, and
    /// is audited like any other write. Off, a half a peer wrote that the
    /// Device's Tags storage still holds is left there unapplied, with a
    /// warning at start. A clockless server has neither property, so this
    /// changes nothing there.
    pub clock_zone_writable: bool,
    /// The file that keeps what peers write to the Device a builder builds
    /// (#2730): see [`ServerBuilder::device_storage_path`], which sets it.
    /// Only the builders read it, when they build the Device from
    /// [`device`](Self::device); a start that finds it still set, beside a
    /// database the application gave, is refused, since that database's
    /// Device brings its own storage. `None` by default: such writes then
    /// last until the server stops.
    pub device_storage_path: Option<std::path::PathBuf>,
}

impl std::fmt::Debug for ServerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerConfig")
            .field("audit_reporters", &self.audit_reporters)
            .field("get_alarm_summary_budget", &self.get_alarm_summary_budget)
            .field(
                "get_enrollment_summary_budget",
                &self.get_enrollment_summary_budget,
            )
            .field("atomic_read_file_budget", &self.atomic_read_file_budget)
            .field("atomic_write_file_budget", &self.atomic_write_file_budget)
            .field("read_range_budget", &self.read_range_budget)
            .field(
                "get_event_information_budget",
                &self.get_event_information_budget,
            )
            .field(
                "read_property_multiple_budget",
                &self.read_property_multiple_budget,
            )
            .field("interface", &self.interface)
            .field("port", &self.port)
            .field("broadcast_address", &self.broadcast_address)
            .field("share_port_by_address", &self.share_port_by_address)
            .field("share_wildcard_port", &self.share_wildcard_port)
            .field("device", &self.device)
            .field("cov_retry_timeout_ms", &self.cov_retry_timeout_ms)
            .field("notification_retries", &self.notification_retries)
            .field("time_sync_policy", &self.time_sync_policy)
            .field("mutation_policy", &self.mutation_policy)
            .field(
                "on_time_sync",
                &self.on_time_sync.as_ref().map(|_| "<callback>"),
            )
            .field(
                "on_reinitialize",
                &self.on_reinitialize.as_ref().map(|_| "<callback>"),
            )
            .field("policy", &self.policy.as_ref().map(|_| "<policy>"))
            .field(
                "sc_port_persistence",
                &self.sc_port_persistence.as_ref().map(|_| "<storage>"),
            )
            .field("audit_notification_sink", &self.audit_notification_sink)
            .field("dcc_password", &self.dcc_password.as_ref().map(|_| "***"))
            .field("dcc_policy", &self.dcc_policy)
            .field("dcc_source_restriction", &self.dcc_source_restriction)
            .field("dcc_disable_rate_limit", &self.dcc_disable_rate_limit)
            .field(
                "reinit_password",
                &self.reinit_password.as_ref().map(|_| "***"),
            )
            .field("password_throttle", &self.password_throttle)
            .field("enable_fault_detection", &self.enable_fault_detection)
            .field("enable_event_enrollment", &self.enable_event_enrollment)
            .field(
                "event_enrollment_interval_secs",
                &self.event_enrollment_interval_secs,
            )
            .field("discovery_policy", &self.discovery_policy)
            .field("cov_policy", &self.cov_policy)
            .field("request_admission_policy", &self.request_admission_policy)
            .field("object_types", &self.object_types)
            .field("clock_zone_writable", &self.clock_zone_writable)
            .field("device_storage_path", &self.device_storage_path)
            .finish()
    }
}

impl ServerConfig {
    /// Refuse a zero `cov_retry_timeout_ms`, whose confirmed reports would
    /// have a deadline equal to their start (#2412). No other value is
    /// refused.
    pub(crate) fn validate_cov_retry_timeout(&self) -> Result<(), bacnet_types::error::Error> {
        if self.cov_retry_timeout_ms == 0 {
            return Err(bacnet_types::error::Error::invalid_config(
                "cov_retry_timeout_ms is 0; it must be at least 1 millisecond",
            ));
        }
        Ok(())
    }

    /// The installed policy, if it decides mutations
    /// ([`ServerPolicy::decides_mutations`]). `None` takes the no-policy
    /// path: allowed without decoding for authorization.
    pub(crate) fn mutation_decider(&self) -> Option<&Arc<dyn ServerPolicy>> {
        self.policy
            .as_ref()
            .filter(|policy| policy.decides_mutations())
    }

    /// The policy asked about each change to a BACnet/SC port (#2852), the
    /// one rule for the gate and the PICS: the installed policy, when it
    /// decides such changes and [`MutationPolicy`] lets writes reach it.
    /// `None` refuses every change unasked.
    pub(crate) fn sc_port_change_decider(&self) -> Option<&Arc<dyn ServerPolicy>> {
        let reached = self.mutation_policy == crate::mutation::MutationPolicy::Permissive;
        (self.policy.as_ref()).filter(|policy| reached && policy.decides_sc_port_changes())
    }

    /// How the COV table times confirmed notifications: this config's retry
    /// timeout and the server's retries, which the notification workers use.
    pub(crate) fn cov_flight_timing(&self) -> bacnet_device_core::cov::FlightTiming {
        bacnet_device_core::cov::FlightTiming::new(
            bacnet_time::Duration::from_millis(self.cov_retry_timeout_ms),
            self.notification_retries,
        )
    }

    /// The storage this server's start probes and its activations save
    /// to (#2852): its `sc_port_persistence`, when it also answers
    /// ReinitializeDevice. Without both, no BACnet/SC port takes changes.
    pub(crate) fn sc_port_storage(
        &self,
    ) -> Option<&Arc<dyn bacnet_objects::network_port::ScPortPersistence>> {
        self.on_reinitialize
            .as_ref()
            .and(self.sc_port_persistence.as_ref())
    }

    /// The one rule for whether this server puts changes to its BACnet/SC
    /// ports into effect (#2852, design note §6.6): it answers
    /// ReinitializeDevice, has storage ([`sc_port_storage`](Self::sc_port_storage)),
    /// and `probed`, its start's save of each port that can take a change,
    /// saved them all. `None` when no port can take one: then nothing was
    /// saved, and nothing is activated.
    pub(crate) fn sc_port_activation(
        &self,
        probed: Option<Result<(), (ObjectIdentifier, Error)>>,
    ) -> crate::sc_port_change::ScPortActivation {
        use crate::sc_port_change::ScPortActivation;
        if self.sc_port_storage().is_none() {
            return ScPortActivation::NotConfigured;
        }
        match probed {
            None => ScPortActivation::NoPortTakesChanges,
            Some(Ok(())) => ScPortActivation::Activates,
            Some(Err((port, error))) => ScPortActivation::StorageRefused {
                port,
                error: error.to_string(),
            },
        }
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            device: bacnet_objects::DeviceIdentity::default(),
            registered_network_port: None,
            audit_reporters: None,
            interface: Ipv4Addr::UNSPECIFIED,
            read_property_multiple_budget: ReadPropertyMultipleBudget::default(),
            get_alarm_summary_budget: GetAlarmSummaryBudget::default(),
            get_enrollment_summary_budget: GetEnrollmentSummaryBudget::default(),
            atomic_read_file_budget: AtomicReadFileBudget::default(),
            atomic_write_file_budget: AtomicWriteFileBudget::default(),
            read_range_budget: ReadRangeBudget::default(),
            get_event_information_budget: GetEventInformationBudget::default(),
            port: 0xBAC0,
            broadcast_address: Ipv4Addr::BROADCAST,
            share_port_by_address: false,
            share_wildcard_port: false,
            cov_retry_timeout_ms: 3000,
            notification_retries: super::DEFAULT_APDU_RETRIES,
            time_sync_policy: TimeSyncPolicy::default(),
            on_time_sync: None,
            on_reinitialize: None,
            sc_port_persistence: None,
            mutation_policy: MutationPolicy::default(),
            policy: None,
            audit_notification_sink: None,
            dcc_password: None,
            dcc_policy: DccPolicy::default(),
            dcc_source_restriction: None,
            dcc_disable_rate_limit: None,
            reinit_password: None,
            password_throttle: PasswordThrottle::default(),
            enable_fault_detection: false,
            enable_event_enrollment: true,
            event_enrollment_interval_secs: 10,
            discovery_policy: DiscoveryPolicy::default(),
            cov_policy: CovPolicy::default(),
            request_admission_policy: RequestAdmissionPolicy::default(),
            object_types: ObjectTypeRegistry::default(),
            clock_zone_writable: false,
            device_storage_path: None,
        }
    }
}

impl<T: TransportPort + 'static> ServerBuilder<T> {
    /// Select local mutation authorization (default: [`MutationPolicy::Permissive`]).
    /// SC mTLS channel/peer authentication is not service authorization.
    pub fn mutation_policy(mut self, policy: MutationPolicy) -> Self {
        self.config.mutation_policy = policy;
        self
    }

    /// Install the server's authorization policy; see [`ServerPolicy`], or
    /// [`FnPolicy`](crate::FnPolicy) to build one from closures.
    /// It replaces any policy set before; put every decision in one policy
    /// (one `FnPolicy` chain) rather than calling this twice.
    pub fn policy(mut self, policy: impl ServerPolicy) -> Self {
        self.config.policy = Some(Arc::new(policy));
        self
    }
}

impl BipServerBuilder {
    /// Set the local interface IP.
    pub fn interface(mut self, ip: Ipv4Addr) -> Self {
        self.config.interface = ip;
        self
    }

    /// Set the UDP port.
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

    /// Set the B/IP mode: a normal node (the default), a foreign device or
    /// a BBMD (#938). A foreign device's `build()` doesn't wait for its BBMD
    /// to accept the registration; poll
    /// [`BACnetServer::foreign_registration`] for how it went. A registered
    /// Network Port reports the mode in `BACnet_IP_Mode`.
    ///
    /// ```
    /// use bacnet_server::server::BACnetServer;
    /// use bacnet_transport::bbmd::ForeignDevicePolicy;
    /// use bacnet_transport::bip::{BbmdOptions, BipMode};
    /// let builder = BACnetServer::bip_builder().mode(BipMode::Bbmd(BbmdOptions {
    ///     foreign_device_policy: Some(ForeignDevicePolicy::default()),
    ///     ..BbmdOptions::default()
    /// }));
    /// ```
    pub fn mode(mut self, mode: bacnet_transport::bip::BipMode) -> Self {
        self.mode = mode;
        self
    }

    /// Make the server a B/IP-M node in `multicast`'s group (Annex J.8), or,
    /// with `None` (the default), not: its broadcasts go to the group, and
    /// it takes broadcasts only from the group. Needs an explicit
    /// [`interface`](Self::interface), and a nonzero [`port`](Self::port)
    /// unless the group has its own; `build()` fails on what
    /// [`BipTransport::set_multicast`](bacnet_transport::bip::BipTransport::set_multicast)
    /// refuses. With [`BipMode::Bbmd`]
    /// the server is the BBMD that serves the group (Annex J.8.3), and its
    /// own BDT row must be two-hop. A registered Network Port serves the
    /// group as `BACnet_IP_Multicast_Address`, writable when the server
    /// answers ReinitializeDevice (#941); on a BBMD a written group is
    /// activated together with the BDT, both or neither (#1963).
    pub fn multicast(mut self, multicast: Option<BipMulticast>) -> Self {
        self.multicast = multicast;
        self
    }

    /// Bind the interface address itself, so devices on other addresses of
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

    /// Select local mutation authorization (default: [`MutationPolicy::Permissive`]).
    /// SC mTLS channel/peer authentication is not service authorization.
    ///
    /// ```
    /// use bacnet_server::{mutation::MutationPolicy, server::BACnetServer};
    /// let builder = BACnetServer::bip_builder().mutation_policy(MutationPolicy::DenyAll);
    /// ```
    pub fn mutation_policy(mut self, policy: MutationPolicy) -> Self {
        self.config.mutation_policy = policy;
        self
    }

    /// Install the server's authorization policy; see [`ServerPolicy`], or
    /// [`FnPolicy`](crate::FnPolicy) to build one from closures.
    /// It replaces any policy set before; put every decision in one policy
    /// (one `FnPolicy` chain) rather than calling this twice.
    ///
    /// ```
    /// use bacnet_server::server::BACnetServer;
    /// use bacnet_server::FnPolicy;
    /// // Refuse every remote write; LifeSafety and Audit keep denying.
    /// let builder = BACnetServer::bip_builder().policy(FnPolicy::new().mutation(|_| false));
    /// ```
    pub fn policy(mut self, policy: impl ServerPolicy) -> Self {
        self.config.policy = Some(Arc::new(policy));
        self
    }
}

#[cfg(feature = "sc-tls")]
impl ScServerBuilder {
    /// Select local mutation authorization (default: [`MutationPolicy::Permissive`]).
    /// SC mTLS channel/peer authentication is not service authorization.
    pub fn mutation_policy(mut self, policy: MutationPolicy) -> Self {
        self.config.mutation_policy = policy;
        self
    }

    /// Install the server's authorization policy; see [`ServerPolicy`], or
    /// [`FnPolicy`](crate::FnPolicy) to build one from closures.
    /// It replaces any policy set before; put every decision in one policy
    /// (one `FnPolicy` chain) rather than calling this twice.
    pub fn policy(mut self, policy: impl ServerPolicy) -> Self {
        self.config.policy = Some(Arc::new(policy));
        self
    }
}

impl<T: TransportPort + 'static> BACnetServer<T> {
    /// Start a server builder for a caller-supplied transport type, with default configuration and
    /// stock Device generation unless a database is supplied.
    pub fn generic_builder() -> ServerBuilder<T> {
        ServerBuilder {
            config: ServerConfig::default(),
            db: None,
            transport: None,
            configured_device_bindings: Vec::new(),
            clock_zone: super::ClockConfig::default(),
        }
    }
}
