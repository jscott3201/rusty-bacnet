//! The host traits of the Audit types: what a target or source Audit
//! runtime does with a Reporter, an object's policy and the Device.

use alloc::sync::{Arc, Weak};

use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::error::Error;
use bacnet_types::primitives::PropertyValue;

use super::sealed::Sealed;
use super::{
    AuditDeliveryToken, AuditOwnership, AuditRecipientChangeSink, AuditReporterChangeSink,
    AuditReporterConfiguration, AuditReporterStatus, AuditWriteSource, EffectiveAuditPolicy,
};
use crate::audit::{AuditReporterAuthority, AuditReporterObject, ObjectAuditPolicy};
use crate::device::DeviceAuthority;

impl Sealed for AuditReporterObject {}
impl Sealed for AuditReporterAuthority<'_> {}
impl Sealed for AuditReporterStatus {}
impl Sealed for ObjectAuditPolicy {}
impl Sealed for DeviceAuthority<'_> {}

/// Reading an Audit Reporter's shared state.
pub trait AuditReporterState: Sealed {
    /// The Reporter's configuration and delivery health, which it shares
    /// with the runtime that reports for it.
    fn status(&self) -> Arc<AuditReporterStatus>;

    /// Whether its notifications go out confirmed
    /// (Issue_Confirmed_Notifications), without copying the rest of its
    /// configuration.
    fn confirmed(&self) -> bool;

    /// A copy of its configuration.
    fn configuration(&self) -> AuditReporterConfiguration;

    /// Whether an active runtime takes the changes to its configuration,
    /// to report them, before they are made.
    fn captures_changes(&self) -> bool;
}

/// Changing an Audit Reporter's [status](AuditReporterStatus): what the
/// Audit runtime that reports for the Reporter, and the Reporter's own
/// writes, commit to it. Reading the status is its own methods.
///
/// A configuration or recipient commit moves the status to a new epoch, and
/// a [delivery token](AuditDeliveryToken) taken under an older one no longer
/// counts: a delivery that completes after a change says nothing of the
/// Reporter's health under the new settings.
pub trait AuditStatusUpdates: Sealed {
    /// Commit `next` as the Reporter's configuration, once `prepare` has
    /// readied everything that follows from it with the token of the epoch
    /// `next` starts. An error from `prepare`, or an exhausted epoch or
    /// capture revision, leaves the status as it was. A configuration equal
    /// to the current one keeps its epoch and only runs `prepare`.
    fn commit_configuration<R>(
        &self,
        next: AuditReporterConfiguration,
        prepare: impl FnOnce(AuditDeliveryToken) -> Result<R, Error>,
    ) -> Result<R, Error>;

    /// Note whether another enabled Reporter monitors an object this one
    /// does, which is a configuration error.
    fn set_overlap(&self, overlap: bool);

    /// Commit a change of the Device's Audit recipient for this Reporter:
    /// `commit` runs with whether its notifications go out confirmed and
    /// the token of the next epoch, and once it succeeds the Reporter is
    /// configured, its communication failure cleared and the epoch taken. A
    /// failed `commit` changes nothing. `commit` must not reach this status
    /// or a delivery queue again.
    fn commit_recipient_change<R>(
        &self,
        commit: impl FnOnce(bool, AuditDeliveryToken) -> Result<R, Error>,
    ) -> Result<R, Error>;

    /// Take the epoch [`next_configuration_epoch`](AuditReporterStatus::next_configuration_epoch)
    /// gave, for a recipient change checked across every Reporter first,
    /// under the lock of the change's owner: the Reporter is configured
    /// and its communication failure cleared.
    ///
    /// # Panics
    ///
    /// When `next` is not the epoch after the current one.
    fn commit_recipient_epoch(&self, next: u64);

    /// Say whether the Reporter has somewhere to send to. A communication
    /// failure stays as it is.
    fn set_configured(&self, configured: bool);

    /// Record how a delivery begun with `epoch` ended. A failure marks a
    /// communication failure; a success clears one only when no delivery
    /// has failed since `epoch` was taken. A token of an older epoch
    /// changes nothing.
    fn complete_delivery(&self, epoch: AuditDeliveryToken, success: bool);
}

/// Resolving an object's Audit settings against its Reporter's.
pub trait AuditPolicyResolution: Sealed {
    /// What applies to an operation on the object: each setting it leaves
    /// out, and a level of DEFAULT, comes from `reporter`.
    fn effective(self, reporter: &AuditReporterConfiguration) -> EffectiveAuditPolicy;
}

/// What an Audit runtime and a write path do through an Audit Reporter's
/// mutation authority. Its `configure` is the application's.
pub trait AuditReporterRuntime<'a>: Sealed + Sized {
    /// The same authority answering to a source Audit owner: while `owner`
    /// is active,
    /// [`configure`](AuditReporterAuthority::configure) refuses
    /// Monitored_Objects and a send delay, which source Audit doesn't
    /// support. Only that check changes.
    fn with_source_owner(self, owner: &'a Weak<AuditOwnership>) -> Self;

    /// Have `sink` take the Reporter's changes for as long as `owner`
    /// lives. Both are held weakly. Refuses, with WRITE_ACCESS_DENIED, a
    /// Reporter another runtime still holds
    /// ([`validate_installation`](AuditReporterAuthority::validate_installation)).
    fn install(
        &mut self,
        sink: &Arc<dyn AuditReporterChangeSink>,
        owner: &Arc<AuditOwnership>,
    ) -> Result<(), Error>;

    /// Take `sink` off again, once it is no longer active. Another sink
    /// stays.
    fn uninstall(&mut self, sink: &Arc<dyn AuditReporterChangeSink>);

    /// Write one of the Reporter's writable properties (Description,
    /// Maximum_Send_Delay, Send_Now) for a request, whose sender `source`
    /// names for the record of the change.
    fn write_property(
        &mut self,
        property: PropertyIdentifier,
        value: PropertyValue,
        index: Option<u32>,
        source: Option<&AuditWriteSource>,
    ) -> Result<(), Error>;
}

/// What a server or a node does to its own Device through the Device's
/// authority, beside the settings an application makes there.
pub trait DeviceRuntime: Sealed {
    /// Declare the APDU_Timeout and Number_Of_APDU_Retries the device runs
    /// with, which are read-only to the network: a node whose client and
    /// server share one pair states that pair (#2617).
    fn set_apdu_timing(&mut self, apdu_timeout_ms: u32, apdu_retries: u32);

    /// Refuse, with WRITE_ACCESS_DENIED, a Device without a provisioned
    /// Audit recipient, or one whose recipient another runtime still
    /// holds.
    fn validate_audit_recipient_installation(&self) -> Result<(), Error>;

    /// Have `sink`, held weakly, take the changes of the Device's Audit
    /// recipient. The Device serves Audit_Notification_Recipient while it
    /// is there. Refuses what
    /// [`validate_audit_recipient_installation`](Self::validate_audit_recipient_installation)
    /// does.
    fn install_audit_recipient(
        &mut self,
        sink: &Arc<dyn AuditRecipientChangeSink>,
    ) -> Result<(), Error>;

    /// Take `sink` off again, once it is no longer active. Another sink
    /// stays.
    fn uninstall_audit_recipient(&mut self, sink: &Arc<dyn AuditRecipientChangeSink>);

    /// Write Audit_Notification_Recipient for a request, whose sender
    /// `source` names for the records of the change.
    fn write_audit_recipient(
        &mut self,
        index: Option<u32>,
        value: PropertyValue,
        priority: Option<u8>,
        source: Option<&AuditWriteSource>,
    ) -> Result<(), Error>;

    /// The zone halves a peer wrote that the Device's storage keeps
    /// (#2395), for the server to put over the zone it gives its clock.
    fn written_zone(&self) -> crate::object_profile::WrittenZone;

    /// Whether the Device was built with storage
    /// ([`with_tags_persistence`](crate::device::DeviceObject::with_tags_persistence)),
    /// which keeps what a peer writes to it across a restart (#2730).
    fn has_storage(&self) -> bool;

    /// Stage the drop of the kept zone halves for the host's own zone
    /// change (#2395), to save off the database guard.
    #[cfg(all(feature = "zone-writes", feature = "durable-writes"))]
    fn stage_zone_reset(&mut self) -> crate::durable::StageStep;

    /// Drop the kept zone halves: take the staged save, or save in place.
    /// A failed save keeps them and returns storage's error.
    #[cfg(feature = "zone-writes")]
    fn reset_written_zone(&mut self) -> Result<(), Error>;

    /// Let go of a staged zone reset its caller no longer takes.
    #[cfg(feature = "durable-writes")]
    fn release_staged(&mut self, staged: &crate::durable::SaveWait);
}
