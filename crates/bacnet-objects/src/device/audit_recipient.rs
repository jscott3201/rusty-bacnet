//! Device-owned recipient state and the synchronous runtime mutation capability.
use super::*;
use crate::audit::ObjectAuditPolicy;
use crate::host::{AuditPolicyAuthority, DeviceRuntime};
use alloc::sync::Weak;
use bacnet_types::bitstring::AuditOperationFlags;
use bacnet_types::constructed::{BACnetAddress, BACnetRecipient};
use bacnet_types::enums::{AuditLevel, AuditOperation};

/// Actual remote requester context, supplied only after service authorization.
#[derive(Clone)]
pub struct AuditWriteSource {
    /// The requester: a Device, or its address.
    pub device: BACnetRecipient,
    /// The request's invoke ID.
    pub invoke_id: u8,
}

/// Installed target runtime. Implementations must prepare both deliveries before
/// changing `current`, then commit and register their owned worker atomically.
pub trait AuditRecipientChangeSink: Send + Sync {
    /// Change `current` to `new`, at `clock`'s time, for `source`'s request
    /// or, with none, the application.
    fn change(
        &self,
        current: &mut BACnetRecipient,
        new: BACnetRecipient,
        source: Option<&AuditWriteSource>,
        clock: Option<ClockFrame>,
    ) -> Result<(), Error>;
    /// Whether the runtime still takes changes: the Device refuses a write
    /// of the recipient when it doesn't.
    fn is_active(&self) -> bool;
}

pub(super) struct RecipientState {
    value: Option<BACnetRecipient>,
    sink: Option<Weak<dyn AuditRecipientChangeSink>>,
    /// Audit_Level and Auditable_Operations, both always set: the Device
    /// serves them beside the recipient (#2960).
    policy: ObjectAuditPolicy,
}

impl Default for RecipientState {
    fn default() -> Self {
        Self {
            value: None,
            sink: None,
            policy: device_audit_policy(ObjectAuditPolicy::default()),
        }
    }
}

/// The Device's own policy from `policy`: a field left `None` takes its
/// default, and the priority filter, which Table 12-13 has no row for, is
/// dropped. The default level, DEFAULT, inherits the Reporter's. The
/// default operations are every standard one but READ, NOTIFICATION and
/// SUBSCRIPTION: the property is served, so it can't inherit the
/// Reporter's, and these are the three Clause 12.11.68 leaves clear in a
/// fixed selection.
fn device_audit_policy(policy: ObjectAuditPolicy) -> ObjectAuditPolicy {
    ObjectAuditPolicy {
        level: Some(policy.level.unwrap_or(AuditLevel::DEFAULT)),
        operations: Some(policy.operations.unwrap_or_else(default_operations)),
        priority_filter: None,
    }
}

fn default_operations() -> AuditOperationFlags {
    let mut operations = AuditOperationFlags::empty();
    for bit in 0..=15 {
        operations.insert(AuditOperation::from_raw(bit));
    }
    for quiet in [
        AuditOperation::READ,
        AuditOperation::NOTIFICATION,
        AuditOperation::SUBSCRIPTION,
    ] {
        operations.remove(quiet);
    }
    operations
}

fn property_error(code: ErrorCode) -> Error {
    Error::protocol(ErrorClass::PROPERTY, code)
}

/// A scoped operation capability for the built-in Device. It deliberately does
/// not expose a mutable Device reference or permit replacing its installed state.
pub struct DeviceAuthority<'a>(pub(super) &'a mut DeviceObject);

impl DeviceAuthority<'_> {
    /// The Device this authority changes.
    pub fn object_identifier(&self) -> ObjectIdentifier {
        self.0.oid
    }
    /// Note whether the database holding this Device holds a BACnet/SC
    /// port, which makes Device_UUID required; the database tells it as
    /// ports come and go (#2852).
    pub(crate) fn set_sc_port_held_internal(&mut self, held: bool) {
        self.0.sc_port_held = held;
    }
    /// Set Protocol_Services_Supported, as
    /// [`DeviceObject::set_services_supported`] does.
    pub fn set_services_supported(&mut self, services: &[ServiceSupported]) {
        self.0.set_services_supported(services);
    }
    /// Set System_Status, as [`DeviceObject::set_system_status`] does.
    pub fn set_system_status(&mut self, status: DeviceStatus) {
        self.0.set_system_status(status);
    }
    /// Set Backup_And_Restore_State, as
    /// [`DeviceObject::set_backup_and_restore_state`] does.
    pub fn set_backup_and_restore_state(&mut self, state: BackupAndRestoreState) {
        self.0.set_backup_and_restore_state(state);
    }
    /// Set Last_Restore_Time, as [`DeviceObject::set_last_restore_time`]
    /// does.
    pub fn set_last_restore_time(&mut self, time: BACnetTimeStamp) {
        self.0.set_last_restore_time(time);
    }
    /// Set Configuration_Files, as
    /// [`DeviceObject::set_configuration_files`] does.
    pub fn set_configuration_files(&mut self, files: Vec<ObjectIdentifier>) {
        self.0.set_configuration_files(files);
    }
    /// Provision the initial target Audit recipient, as
    /// [`DeviceObject::provision_audit_recipient`] does.
    pub fn provision_audit_recipient(&mut self, recipient: BACnetRecipient) -> Result<(), Error> {
        self.0.provision_audit_recipient(recipient)
    }
    /// Set the Device's Audit_Level and Auditable_Operations, as
    /// [`DeviceObject::set_audit_policy`] does.
    pub fn set_audit_policy(&mut self, policy: ObjectAuditPolicy) {
        self.0.set_audit_policy(policy);
    }
    /// The Audit recipient provisioned, or written since.
    pub fn provisioned_audit_recipient(&self) -> Option<&BACnetRecipient> {
        self.0.recipient.value.as_ref()
    }
}

impl DeviceRuntime for DeviceAuthority<'_> {
    fn set_apdu_timing(&mut self, apdu_timeout_ms: u32, apdu_retries: u32) {
        self.0.properties.insert(
            PropertyIdentifier::APDU_TIMEOUT,
            PropertyValue::Unsigned(u64::from(apdu_timeout_ms)),
        );
        self.0.properties.insert(
            PropertyIdentifier::NUMBER_OF_APDU_RETRIES,
            PropertyValue::Unsigned(u64::from(apdu_retries)),
        );
    }

    fn validate_audit_recipient_installation(&self) -> Result<(), Error> {
        if self.0.recipient.value.is_none()
            || self
                .0
                .recipient
                .sink
                .as_ref()
                .and_then(Weak::upgrade)
                .is_some()
        {
            return Err(property_error(ErrorCode::WRITE_ACCESS_DENIED));
        }
        Ok(())
    }

    fn install_audit_recipient(
        &mut self,
        sink: &Arc<dyn AuditRecipientChangeSink>,
    ) -> Result<(), Error> {
        self.validate_audit_recipient_installation()?;
        self.0.recipient.sink = Some(Arc::downgrade(sink));
        Ok(())
    }

    fn uninstall_audit_recipient(&mut self, sink: &Arc<dyn AuditRecipientChangeSink>) {
        if !sink.is_active()
            && self
                .0
                .recipient
                .sink
                .as_ref()
                .and_then(Weak::upgrade)
                .is_some_and(|current| Arc::ptr_eq(&current, sink))
        {
            self.0.recipient.sink = None;
        }
    }

    fn write_audit_recipient(
        &mut self,
        index: Option<u32>,
        value: PropertyValue,
        priority: Option<u8>,
        source: Option<&AuditWriteSource>,
    ) -> Result<(), Error> {
        self.0.write_audit_recipient(index, value, priority, source)
    }

    fn written_zone(&self) -> crate::object_profile::WrittenZone {
        self.0.written_zone()
    }

    fn has_storage(&self) -> bool {
        self.0.profile.has_storage()
    }

    #[cfg(all(feature = "zone-writes", feature = "durable-writes"))]
    fn stage_zone_reset(&mut self) -> crate::durable::StageStep {
        self.0.profile.stage_zone_reset()
    }

    #[cfg(feature = "zone-writes")]
    fn reset_written_zone(&mut self) -> Result<(), Error> {
        self.0.profile.reset_written_zone()
    }

    #[cfg(feature = "durable-writes")]
    fn release_staged(&mut self, staged: &crate::durable::SaveWait) {
        crate::durable::DurableWrites::release_staged_write(&mut self.0.profile, staged);
    }
}

impl DeviceObject {
    /// Provision the initial target Audit recipient before installing a server
    /// runtime. This alone does not expose the network property. Active changes
    /// must use WriteProperty so both old and new recipients are notified.
    pub fn provision_audit_recipient(&mut self, recipient: BACnetRecipient) -> Result<(), Error> {
        validate_recipient(&recipient)?;
        if self
            .recipient
            .sink
            .as_ref()
            .and_then(Weak::upgrade)
            .is_some()
        {
            return Err(property_error(ErrorCode::WRITE_ACCESS_DENIED));
        }
        self.recipient.value = Some(recipient);
        Ok(())
    }

    /// Set the Audit_Level and Auditable_Operations the Device serves while
    /// it serves Audit_Notification_Recipient (Table 12-13 footnote 20,
    /// #2960). Each field left `None` takes its default: level DEFAULT,
    /// which inherits the Reporter's, and every operation but READ,
    /// NOTIFICATION and SUBSCRIPTION. The Device has no
    /// Audit_Priority_Filter, so a priority filter in `policy` is left out.
    /// As on an Analog Value, this configures the object before
    /// registration; a live change goes through WriteProperty.
    pub fn set_audit_policy(&mut self, policy: ObjectAuditPolicy) {
        self.recipient.policy = device_audit_policy(policy);
    }

    /// Audit_Level and Auditable_Operations, or `None` for another property.
    pub(super) fn read_audit_policy(
        &self,
        property: PropertyIdentifier,
        index: Option<u32>,
    ) -> Option<Result<PropertyValue, Error>> {
        let result = self.recipient.policy.read(property, index)?;
        Some(if self.audit_recipient_present() {
            result
        } else {
            Err(property_error(ErrorCode::UNKNOWN_PROPERTY))
        })
    }

    /// A write of Audit_Level or Auditable_Operations, or `None` for another
    /// property.
    pub(super) fn write_audit_policy(
        &mut self,
        property: PropertyIdentifier,
        index: Option<u32>,
        value: &PropertyValue,
        priority: Option<u8>,
    ) -> Option<Result<(), Error>> {
        if !matches!(
            property,
            PropertyIdentifier::AUDIT_LEVEL | PropertyIdentifier::AUDITABLE_OPERATIONS
        ) {
            return None;
        }
        if !self.audit_recipient_present() {
            return Some(Err(property_error(ErrorCode::UNKNOWN_PROPERTY)));
        }
        self.recipient
            .policy
            .write(property, index, value, priority)
    }

    pub(super) fn audit_recipient_present(&self) -> bool {
        self.recipient.value.is_some()
            && self
                .recipient
                .sink
                .as_ref()
                .and_then(Weak::upgrade)
                .is_some()
    }

    pub(super) fn read_audit_recipient(&self, index: Option<u32>) -> Result<PropertyValue, Error> {
        if !self.audit_recipient_present() {
            return Err(property_error(ErrorCode::UNKNOWN_PROPERTY));
        }
        if index.is_some() {
            return Err(property_error(ErrorCode::PROPERTY_IS_NOT_AN_ARRAY));
        }
        let mut bytes = bytes::BytesMut::new();
        bacnet_encoding::constructed::encode_recipient(
            &mut bytes,
            self.recipient.value.as_ref().expect("present"),
        )?;
        Ok(PropertyValue::ApplicationData(bytes.to_vec()))
    }

    pub(super) fn write_audit_recipient(
        &mut self,
        index: Option<u32>,
        value: PropertyValue,
        priority: Option<u8>,
        source: Option<&AuditWriteSource>,
    ) -> Result<(), Error> {
        let sink = self
            .recipient
            .sink
            .as_ref()
            .and_then(Weak::upgrade)
            .ok_or_else(|| property_error(ErrorCode::UNKNOWN_PROPERTY))?;
        if !sink.is_active() {
            return Err(property_error(ErrorCode::WRITE_ACCESS_DENIED));
        }
        if index.is_some() {
            return Err(property_error(ErrorCode::PROPERTY_IS_NOT_AN_ARRAY));
        }
        if priority.is_some_and(|p| !(1..=16).contains(&p)) {
            return Err(Error::protocol(
                ErrorClass::SERVICES,
                ErrorCode::PARAMETER_OUT_OF_RANGE,
            ));
        }
        if value == PropertyValue::Null {
            return Ok(());
        }
        let PropertyValue::ApplicationData(bytes) = value else {
            return Err(property_error(ErrorCode::INVALID_DATA_TYPE));
        };
        let (new, end) = bacnet_encoding::constructed::decode_recipient(&bytes, 0)
            .map_err(|_| property_error(ErrorCode::INVALID_DATA_ENCODING))?;
        if end != bytes.len() {
            return Err(property_error(ErrorCode::INVALID_DATA_ENCODING));
        }
        validate_recipient(&new)?;
        let clock = self.clock_frame();
        let current = self.recipient.value.as_mut().expect("installed recipient");
        if *current == new {
            return Ok(());
        }
        sink.change(current, new, source, clock)
    }
}

/// The Device lends itself as its policy only while it serves the
/// recipient (`BACnetObject::audit_policy` in `device/mod.rs`): otherwise
/// both rows are absent and the Reporter governs (#2960).
impl crate::traits::AuditPolicy for DeviceObject {
    fn object_policy(&self) -> ObjectAuditPolicy {
        self.recipient.policy
    }

    fn policy_authority(&mut self) -> Option<AuditPolicyAuthority<'_>> {
        Some(AuditPolicyAuthority::new(&mut self.recipient.policy))
    }
}

/// A recipient the property can hold: a concrete Device, or an address whose
/// MAC is within the configured-recipient bound. Provisioning checks the MAC
/// here because nothing decodes it on the way in (#1124); a write already has.
fn validate_recipient(recipient: &BACnetRecipient) -> Result<(), Error> {
    match recipient {
        BACnetRecipient::Device(oid)
            if oid.object_type() != ObjectType::DEVICE
                || oid.instance_number() == ObjectIdentifier::MAX_INSTANCE =>
        {
            Err(property_error(ErrorCode::INVALID_DATA_ENCODING))
        }
        BACnetRecipient::Address(address)
            if address.mac_address.len() > BACnetAddress::MAX_MAC_LEN =>
        {
            Err(property_error(ErrorCode::INVALID_DATA_ENCODING))
        }
        _ => Ok(()),
    }
}
