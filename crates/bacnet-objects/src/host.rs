//! What the workspace's own crates use of the object layer to serve a
//! database (#2929): `bacnet-server`, `bacnet-device-core` and
//! `bacnet-endpoint` mark a database as served, take the work its changes
//! leave them, number its event notifications and install their Audit on
//! it.
//!
//! **Not a supported API.** Everything here is outside this crate's semver
//! promise: it changes with the crates that use it, in any release.
//! Applications use [`ObjectDatabase`](crate::database::ObjectDatabase) and
//! the object types' own methods, and serve a database with
//! `bacnet-server`, `bacnet-endpoint` or `bacnet-device-core`.
//!
//! The traits with methods to call are sealed: they are implemented for this
//! crate's own types only, and run where those types keep their state. Two
//! traits are callbacks instead, which the server and the endpoint
//! implement: [`AuditReporterChangeSink`] and [`AuditRecipientChangeSink`].
//!
//! A type of another crate can hold a database and call a sealed trait's
//! methods on it:
//!
//! ```
//! use bacnet_objects::database::ObjectDatabase;
//! use bacnet_objects::host::{HostedDatabase, Serving};
//!
//! struct Mine(ObjectDatabase);
//!
//! let mine = Mine(ObjectDatabase::new());
//! let serving: Serving = mine.0.serve();
//! assert!(mine.0.is_served());
//! ```
//!
//! but it can't implement one. This is the same example with that `impl`
//! added:
//!
//! ```compile_fail,E0277
//! use bacnet_objects::database::ObjectDatabase;
//! use bacnet_objects::host::{HostedDatabase, Serving};
//!
//! struct Mine(ObjectDatabase);
//!
//! impl HostedDatabase for Mine {
//!     fn bind_local_device(
//!         &mut self,
//!         device: Option<bacnet_types::primitives::ObjectIdentifier>,
//!     ) {
//!         self.0.bind_local_device(device);
//!     }
//!     fn serve(&self) -> Serving {
//!         self.0.serve()
//!     }
//!     fn undo_refused_start(&mut self) {
//!         self.0.undo_refused_start();
//!     }
//! }
//!
//! let mine = Mine(ObjectDatabase::new());
//! let serving: Serving = mine.0.serve();
//! assert!(mine.0.is_served());
//! ```
//!
//! - [`HostedDatabase`] and [`Serving`]: the Device a database speaks for
//!   while it is served, and the mark that it is.
//! - [`DeviceListReads`]: the two properties of the local Device the
//!   database keeps.
//! - [`ForwarderPorts`] and [`check_forwarder_ports`]: the Port_Filter of the
//!   Notification Forwarders on a router.
//! - [`EventNumbers`], [`EventSequence`] and [`EventSequenceReservation`]:
//!   the sequence numbers that stand in for times on a clockless device.
//! - [`MembershipChanges`], [`MembershipWork`] and [`MembershipWaker`]: what
//!   adding and removing objects leaves for the server.
//! - [`AuditProtection`] and [`AuditOwnership`]: an installed Audit
//!   runtime's hold on its Device and Audit Reporters.
//! - [`AuditReporterState`], [`AuditReporterRuntime`] and the Reporter's
//!   [status](AuditReporterStatus), [configuration](AuditReporterConfiguration),
//!   [delivery token](AuditDeliveryToken) and
//!   [change sink](AuditReporterChangeSink): what a runtime reads of a
//!   Reporter, and how it takes the changes to one.
//!   [`AuditStatusUpdates`] is how it changes the status.
//! - [`TargetAuditAssociation`], [`SelectedAuditReporter`],
//!   [`AuditPolicyResolution`] and [`EffectiveAuditPolicy`]: which Reporter
//!   reports an operation, and whether it does.
//!   [`AuditPolicyAuthority`] and [`PreparedAuditPolicyWrite`] check a
//!   write of an object's own policy before it is made.
//! - [`DeviceRuntime`], [`AuditRecipientChangeSink`] and
//!   [`AuditWriteSource`]: what a runtime does to the served Device, and how
//!   it takes the changes of the Audit recipient.
//! - [`AuditLogForwarding`], [`OwedForwards`] and [`OwedForward`]: what an
//!   Audit Log owes its parent log. Only the built-in Audit Log lends a
//!   forwarding profile, through [`BACnetObject::audit_log_forwarding`].
//! - [`CommandRun`], [`RunPlan`], [`WriteFailure`], [`ChannelDistribution`]
//!   and [`ChannelMember`]: the writes a Command, Channel or Timer queues
//!   for the server, and how one failed.
//! - [`StagingWritePlan`] and [`StagingTargetWrite`]: the target writes a
//!   Staging object's stage change queues.
//! - [`resolve_enrollment_summary_class`] and its
//!   [projection](EnrollmentSummaryClassProjection): the Notification Class
//!   values GetEnrollmentSummary reports for an enrollment.
//! - [`InitialValues`]: CreateObject's initial values, applied to the object
//!   it created.
//! - [`NetworkPorts`] and [`IdentityRegistration`]: the B/IP or B/IPv6
//!   Network Port a server or a node registers for its link, in the
//!   database and in the identity.
//! - [`ScPortPublication`], [`ScPortStartup`], [`ScPortChangeSteps`],
//!   [`ScCertificateFileSteps`] and [`ScPortReads`]: a server's BACnet/SC
//!   ports, from the start's checks to the activation of a change, with the
//!   [token](ScPortChange) a change takes, what it
//!   [targets](ScPortTarget), the copies of what [waits](ScPortPending)
//!   and what the link [judged](ScPortVerdict) and
//!   [prepared](ScPortPrepared) of it, a [write](ScCertificateWrite) to a
//!   certificate File, and the [certificates](ScCertificatePems) a link
//!   publishes.
//! - The capabilities only the built-in types and the bundled server use,
//!   lent by [`BACnetObject`]'s accessors of the same names:
//!   [`AuditPolicy`], [`StagingSource`], [`CommandRunner`],
//!   [`AccessEvents`], [`EnrollmentEval`] and [`CalendarState`]. An
//!   application's own object type leaves those accessors' defaults.
//! - [`NotificationLogger`]: the step every log buffer carries, the same
//!   for every log.

use alloc::sync::Arc;

use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::error::Error;
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};

mod audit;
mod ports;

pub use crate::audit::association::{SelectedAuditReporter, TargetAuditAssociation};
pub use crate::audit::forwarding::{AuditLogForwarding, OwedForward, OwedForwards};
pub use crate::audit::object_policy::EffectiveAuditPolicy;
pub use crate::audit::policy_authority::{AuditPolicyAuthority, PreparedAuditPolicyWrite};
pub use crate::audit::reporter_change::{AuditReporterChangeSink, AuditReporterConfiguration};
pub use crate::audit::reporter_status::{AuditDeliveryToken, AuditReporterStatus};
pub use crate::channel::distribution::{ChannelDistribution, ChannelMember};
pub use crate::command::run::{CommandRun, RunPlan, WriteFailure};
pub use crate::database::audit_ownership::AuditOwnership;
pub use crate::database::event_sequence::{EventSequence, EventSequenceReservation};
pub use crate::database::membership::{MembershipWaker, MembershipWork};
pub use crate::database::revision::Serving;
pub use crate::database::sc_port::ScCertificatePems;
pub use crate::device::audit_recipient::{AuditRecipientChangeSink, AuditWriteSource};
pub use crate::network_port::certificate_file::ScCertificateWrite;
pub use crate::network_port::sc_change::{
    ScPortChange, ScPortPending, ScPortPrepared, ScPortTarget, ScPortVerdict,
};
pub use crate::notification_class::enrollment_summary::{
    EnrollmentSummaryClassProjection, EnrollmentSummaryClassProjectionError,
    resolve_enrollment_summary_class,
};
pub use crate::notification_forwarder::router_ports::check_forwarder_ports;
pub use crate::staging::plan::{StagingTargetWrite, StagingWritePlan};
use crate::traits::BACnetObject;
pub use crate::traits::capabilities::access_events::AccessEvents;
pub use crate::traits::capabilities::audit_policy::AuditPolicy;
pub use crate::traits::capabilities::calendar_state::CalendarState;
pub use crate::traits::capabilities::command_runner::CommandRunner;
pub use crate::traits::capabilities::enrollment_eval::EnrollmentEval;
pub use crate::traits::capabilities::log_buffer::NotificationLogger;
pub use crate::traits::capabilities::staging_source::StagingSource;
pub use audit::{
    AuditPolicyResolution, AuditReporterRuntime, AuditReporterState, AuditStatusUpdates,
    DeviceRuntime,
};
pub use ports::{
    IdentityRegistration, NetworkPorts, ScCertificateFileSteps, ScPortChangeSteps,
    ScPortPublication, ScPortReads, ScPortStartup,
};

/// Keeps the host traits to this crate's own types.
pub(crate) mod sealed {
    /// Implemented once for each type a host trait extends.
    pub trait Sealed {}

    // `DeviceIdentity`'s is in `ports`, beside the trait it seals for it.

    impl Sealed for crate::database::ObjectDatabase {}
    impl Sealed for crate::creation::CreationOnly {}
}

/// Serving a database: whose Device it speaks for, the mark that it is
/// served, and the way back from a refused start.
pub trait HostedDatabase: sealed::Sealed {
    /// Bind [`local_device`](crate::database::ObjectDatabase::local_device)
    /// to `device`, or with `None` release it to the lowest Device. The
    /// server and the endpoint call this at start with their frozen
    /// identity's Device; nothing else should.
    fn bind_local_device(&mut self, device: Option<ObjectIdentifier>);

    /// Mark the database as served for as long as the returned value
    /// lives. The server takes one once its start can no longer be
    /// refused, the endpoint at its preflight's bind (a preflight that
    /// fails or is cancelled lets go of it), and both let go as they stop;
    /// nothing else should.
    fn serve(&self) -> Serving;

    /// Undo what a refused start began, before the database goes back to
    /// its caller: the outputs it drove
    /// ([`release_outputs`](crate::database::ObjectDatabase::release_outputs)),
    /// and a registered Network Port it published, once the port's owner
    /// has gone. The server's refused start and the endpoint's both take
    /// this one step (#2752, #2766).
    fn undo_refused_start(&mut self);
}

/// The Port_Filter of a database's Notification Forwarders when its device
/// is a router (Clause 12.51.11, #3379). A router's Port IDs count from 1 in
/// port order, so the number of `ports` gives them all; 0 is a device that
/// does not route.
pub trait ForwarderPorts: sealed::Sealed {
    /// Refuse, as [`Error::InvalidConfig`] naming the forwarder and the
    /// ports, a forwarder whose Port_Filter doesn't name each of `ports`
    /// router ports exactly once. One without the property passes, and so
    /// does one a start filled in. An application's own forwarder type is
    /// judged by the property it serves. It changes nothing, and on a
    /// device that does not route it refuses nothing.
    fn check_forwarder_ports(&self, ports: u8) -> Result<(), Error>;

    /// Give each built-in forwarder without a Port_Filter of its own one
    /// element for each of `ports` router ports, all enabled, and make the
    /// row required. For 0 ports, take out what a start on a router filled
    /// in. The server calls it once nothing can refuse its start, so a
    /// refused start leaves the forwarders as they were.
    fn set_forwarder_ports(&mut self, ports: u8);
}

/// Reading the two properties of the local Device that the database keeps,
/// its Object_List and Database_Revision (#2669), for a read plan. An
/// application reads with
/// [`read_object_property`](crate::database::ObjectDatabase::read_object_property).
pub trait DeviceListReads: sealed::Sealed {
    /// Whether the read services serve `property` of `object` from the
    /// database rather than the object: Object_List and Database_Revision
    /// of the [local Device](crate::database::ObjectDatabase::local_device).
    /// Read the value with
    /// [`read_device_property`](Self::read_device_property). Any other
    /// property is answered without asking `object` anything.
    fn keeps_device_property(
        &self,
        object: &dyn BACnetObject,
        property: PropertyIdentifier,
    ) -> bool;

    /// The local Device's Object_List or Database_Revision as a read of it
    /// answers. Object_List whole lists
    /// [`object_list`](crate::database::ObjectDatabase::object_list);
    /// index 0 is its length and index `n` its `n`th entry, neither of
    /// which builds the list; past the end is PROPERTY /
    /// INVALID_ARRAY_INDEX. Database_Revision takes no index. Any other
    /// property is PROPERTY / UNKNOWN_PROPERTY.
    fn read_device_property(
        &self,
        property: PropertyIdentifier,
        array_index: Option<u32>,
    ) -> Result<PropertyValue, Error>;
}

/// The sequence numbers a database's event notifications carry when its
/// Device has no clock to time them with.
pub trait EventNumbers: sealed::Sealed {
    /// The database's source of sequence numbers, to hold and number from
    /// without the database's lock.
    fn event_sequence(&self) -> Arc<EventSequence>;

    /// Consume the next Device-local EventNotification sequence number.
    ///
    /// The counter wraps modulo 65536 as required by the timestamp production.
    fn next_event_sequence_number(&mut self) -> u16;

    /// Reserve the current sequence number without consuming it.
    fn reserve_event_sequence_number(&self) -> EventSequenceReservation;

    /// Consume an exact reservation if it is still current.
    fn confirm_event_sequence_number(&mut self, reservation: EventSequenceReservation) -> bool;
}

/// Taking the work that adding, replacing and removing objects leaves for
/// the server (#1341, #1440).
pub trait MembershipChanges: sealed::Sealed {
    /// Install the callback a change of membership that queues work calls,
    /// or remove it with `None`. The bundled server installs one at start.
    fn set_membership_waker(&mut self, waker: Option<Arc<MembershipWaker>>);

    /// Take the work changes of membership queued since the last call.
    fn take_membership_work(&mut self) -> MembershipWork;
}

/// Protecting the Device and the Audit Reporters of an installed Audit
/// runtime from removal and replacement.
pub trait AuditProtection: sealed::Sealed {
    /// Install one runtime lifetime guard; an existing live owner rejects
    /// replacement.
    fn protect_audit(&mut self, owner: &Arc<AuditOwnership>) -> Result<(), Error>;

    /// Reject installation while any previous runtime frame still owns the
    /// database.
    fn validate_audit_installation(&self) -> Result<(), Error>;

    /// Release the matching sealed owner after its runtime has joined all
    /// tasks.
    fn release_audit(&mut self, owner: &Arc<AuditOwnership>);
}

/// Applying CreateObject's initial values to the object it created, which
/// the server's CreateObject does through the type's
/// [`Creatable`](crate::creation::Creatable) answers rather than the write
/// route, so a property set only at creation takes its value.
pub trait InitialValues: sealed::Sealed {
    /// Apply an initial value to the object `oid` names in `db`, through
    /// [`Creatable::initialize_property`](crate::creation::Creatable::initialize_property).
    /// An object that isn't of the type these answers came from, or isn't
    /// there, is refused with PROPERTY / WRITE_ACCESS_DENIED, as the
    /// default refuses.
    fn initialize(
        &self,
        db: &mut crate::database::ObjectDatabase,
        oid: &ObjectIdentifier,
        property: PropertyIdentifier,
        value: PropertyValue,
    ) -> Result<(), Error>;
}
