//! Device object (type 8) per ASHRAE 135-2020 Clause 12.11.
//!
//! The Device object is required in every BACnet device and exposes
//! device-level properties such as vendor info, protocol support,
//! and configuration parameters.

use crate::collections::HashMap;
use crate::prelude::*;
use alloc::borrow::Cow;
use alloc::sync::Arc;

use bacnet_encoding::primitives::encode_timestamp_choice;
use bacnet_types::enums::{
    BackupAndRestoreState, DeviceStatus, ErrorClass, ErrorCode, ObjectType, PropertyIdentifier,
    Segmentation, ServiceSupported,
};
use bacnet_types::error::Error;
use bacnet_types::primitives::{BACnetTimeStamp, ObjectIdentifier, PropertyValue};
use bacnet_types::protocol_revision::{ProtocolRevision, SupportedBits};
use bytes::BytesMut;

use crate::clock::{ClockFrame, ClockReader, UNSPECIFIED_DATETIME};
use crate::common::{
    invalid_data_type_error, property_is_not_an_array_error, read_array, value_out_of_range_error,
};
use crate::object_profile::{ObjectProfile, ProfileState, TagsPersistence};
use crate::property_metadata::read_property_list;
use crate::traits::BACnetObject;

mod audit_recipient;
mod metadata;
mod zone;
pub use audit_recipient::{AuditRecipientChangeSink, AuditWriteSource, DeviceAuthority};

/// Every service the bundled `bacnet-server` dispatch executes, as
/// `BACnetServicesSupported` bit positions (Clause 21).
///
/// Default source for `Protocol_Services_Supported`, which Clause 12.11 ties
/// to services *executed* — the server's initiate-only services (I-Am,
/// I-Have, COV/event notifications) are deliberately absent. Kept in lockstep
/// with the dispatch arms by `bacnet-server`'s executed-services cross-check
/// test; deployments with a different dispatch surface override via
/// [`DeviceObject::set_services_supported`].
pub const EXECUTED_SERVICES: &[ServiceSupported] = &[
    ServiceSupported::ACKNOWLEDGE_ALARM,
    // Received notifications go to the Notification Forwarder objects
    // (Clause 12.51); the server acknowledges each confirmed one.
    ServiceSupported::CONFIRMED_EVENT_NOTIFICATION,
    ServiceSupported::GET_ALARM_SUMMARY,
    ServiceSupported::GET_ENROLLMENT_SUMMARY,
    ServiceSupported::SUBSCRIBE_COV,
    ServiceSupported::ATOMIC_READ_FILE,
    ServiceSupported::ATOMIC_WRITE_FILE,
    ServiceSupported::ADD_LIST_ELEMENT,
    ServiceSupported::REMOVE_LIST_ELEMENT,
    ServiceSupported::CREATE_OBJECT,
    ServiceSupported::DELETE_OBJECT,
    ServiceSupported::READ_PROPERTY,
    ServiceSupported::READ_PROPERTY_MULTIPLE,
    ServiceSupported::WRITE_PROPERTY,
    ServiceSupported::WRITE_PROPERTY_MULTIPLE,
    ServiceSupported::DEVICE_COMMUNICATION_CONTROL,
    ServiceSupported::CONFIRMED_TEXT_MESSAGE,
    ServiceSupported::REINITIALIZE_DEVICE,
    ServiceSupported::UNCONFIRMED_EVENT_NOTIFICATION,
    ServiceSupported::UNCONFIRMED_TEXT_MESSAGE,
    ServiceSupported::TIME_SYNCHRONIZATION,
    ServiceSupported::WHO_HAS,
    ServiceSupported::WHO_IS,
    ServiceSupported::READ_RANGE,
    ServiceSupported::UTC_TIME_SYNCHRONIZATION,
    // Executes authorized silence/unsilence operations. Built-in reset execution
    // stays unsupported pending application-executor and replay semantics.
    ServiceSupported::LIFE_SAFETY_OPERATION,
    ServiceSupported::SUBSCRIBE_COV_PROPERTY,
    ServiceSupported::GET_EVENT_INFORMATION,
    // Applied to the local Channel objects (Clause 15.11).
    ServiceSupported::WRITE_GROUP,
    ServiceSupported::SUBSCRIBE_COV_PROPERTY_MULTIPLE,
    ServiceSupported::CONFIRMED_AUDIT_NOTIFICATION,
    ServiceSupported::UNCONFIRMED_AUDIT_NOTIFICATION,
    ServiceSupported::AUDIT_LOG_QUERY,
];

/// A "supported" bit string as the property value a read returns.
pub fn supported_bits_value(bits: SupportedBits) -> PropertyValue {
    PropertyValue::BitString {
        unused_bits: bits.unused_bits(),
        data: bits.octets().to_vec(),
    }
}

/// Every object type with a concrete implementation in this crate, in type
/// order. What a Device lists in `Protocol_Object_Types_Supported` is the
/// part of it its claimed revision defines:
/// [`supported_object_types`].
pub const IMPLEMENTED_OBJECT_TYPES: &[ObjectType] = &[
    ObjectType::ANALOG_INPUT,
    ObjectType::ANALOG_OUTPUT,
    ObjectType::ANALOG_VALUE,
    ObjectType::BINARY_INPUT,
    ObjectType::BINARY_OUTPUT,
    ObjectType::BINARY_VALUE,
    ObjectType::CALENDAR,
    ObjectType::COMMAND,
    ObjectType::DEVICE,
    ObjectType::EVENT_ENROLLMENT,
    ObjectType::FILE,
    ObjectType::GROUP,
    ObjectType::LOOP,
    ObjectType::MULTI_STATE_INPUT,
    ObjectType::MULTI_STATE_OUTPUT,
    ObjectType::NOTIFICATION_CLASS,
    ObjectType::PROGRAM,
    ObjectType::SCHEDULE,
    ObjectType::AVERAGING,
    ObjectType::MULTI_STATE_VALUE,
    ObjectType::TREND_LOG,
    ObjectType::LIFE_SAFETY_POINT,
    ObjectType::LIFE_SAFETY_ZONE,
    ObjectType::ACCUMULATOR,
    ObjectType::PULSE_CONVERTER,
    ObjectType::EVENT_LOG,
    ObjectType::GLOBAL_GROUP,
    ObjectType::TREND_LOG_MULTIPLE,
    ObjectType::LOAD_CONTROL,
    ObjectType::STRUCTURED_VIEW,
    ObjectType::ACCESS_DOOR,
    ObjectType::TIMER,
    ObjectType::ACCESS_CREDENTIAL,
    ObjectType::ACCESS_POINT,
    ObjectType::ACCESS_RIGHTS,
    ObjectType::ACCESS_USER,
    ObjectType::ACCESS_ZONE,
    ObjectType::CREDENTIAL_DATA_INPUT,
    ObjectType::BITSTRING_VALUE,
    ObjectType::CHARACTERSTRING_VALUE,
    ObjectType::DATEPATTERN_VALUE,
    ObjectType::DATE_VALUE,
    ObjectType::DATETIMEPATTERN_VALUE,
    ObjectType::DATETIME_VALUE,
    ObjectType::INTEGER_VALUE,
    ObjectType::LARGE_ANALOG_VALUE,
    ObjectType::OCTETSTRING_VALUE,
    ObjectType::POSITIVE_INTEGER_VALUE,
    ObjectType::TIMEPATTERN_VALUE,
    ObjectType::TIME_VALUE,
    ObjectType::NOTIFICATION_FORWARDER,
    ObjectType::ALERT_ENROLLMENT,
    ObjectType::CHANNEL,
    ObjectType::LIGHTING_OUTPUT,
    ObjectType::BINARY_LIGHTING_OUTPUT,
    ObjectType::NETWORK_PORT,
    ObjectType::ELEVATOR_GROUP,
    ObjectType::ESCALATOR,
    ObjectType::LIFT,
    ObjectType::STAGING,
    ObjectType::AUDIT_LOG,
    ObjectType::AUDIT_REPORTER,
    ObjectType::COLOR,
    ObjectType::COLOR_TEMPERATURE,
];

/// The object types a Device claiming `revision` lists in
/// `Protocol_Object_Types_Supported`: each of [`IMPLEMENTED_OBJECT_TYPES`]
/// that revision defines (#2846). The server's CreateObject handler reads
/// the same list to tell a type it supports but does not create from one it
/// does not support (Clause 15.3.1.3).
pub fn supported_object_types(revision: ProtocolRevision) -> impl Iterator<Item = ObjectType> {
    IMPLEMENTED_OBJECT_TYPES
        .iter()
        .copied()
        .filter(move |object_type| revision.defines_object_type(*object_type))
}

/// Configuration for creating a Device object.
pub struct DeviceConfig {
    /// One source for Device identity and runtime declarations.
    pub identity: crate::DeviceIdentity,
    /// Vendor name string.
    pub vendor_name: String,
    /// Model name string.
    pub model_name: String,
    /// Firmware revision string.
    pub firmware_revision: String,
    /// Application software version string.
    pub application_software_version: String,
    /// APDU timeout in milliseconds.
    pub apdu_timeout: u32,
    /// Number of APDU retries.
    pub apdu_retries: u32,
    /// Whether the device performs the backup and restore procedures (Clause 19.1), which
    /// adds Configuration_Files, Last_Restore_Time, Backup_Failure_Timeout and
    /// Backup_And_Restore_State. The application carries out the procedures themselves.
    pub backup_and_restore: bool,
    /// Initial Backup_Failure_Timeout in seconds. Only served with `backup_and_restore`.
    pub backup_failure_timeout: u16,
}

impl Default for DeviceConfig {
    fn default() -> Self {
        Self {
            identity: crate::DeviceIdentity::default(),
            vendor_name: "Rusty BACnet".into(),
            model_name: "rusty-bacnet".into(),
            firmware_revision: "0.1.0".into(),
            application_software_version: "0.1.0".into(),
            apdu_timeout: 6000,
            apdu_retries: 3,
            backup_and_restore: false,
            backup_failure_timeout: 60,
        }
    }
}

fn timestamp_value(stamp: &BACnetTimeStamp) -> PropertyValue {
    let mut encoded = BytesMut::new();
    encode_timestamp_choice(&mut encoded, stamp)
        .expect("BACnetTimeStamp CHOICE encoding is infallible");
    PropertyValue::ApplicationData(encoded.to_vec())
}

/// BACnet Device object.
pub struct DeviceObject {
    oid: ObjectIdentifier,
    recipient: audit_recipient::RecipientState,
    properties: HashMap<PropertyIdentifier, PropertyValue>,
    profile: ProfileState,
    /// The claimed Protocol_Revision, from the identity (#2846): it sizes
    /// both "supported" bit strings and picks the object types listed.
    protocol_revision: ProtocolRevision,
    /// Configured executed services before clock-availability filtering.
    configured_services_supported: Vec<ServiceSupported>,
    /// Shared dynamic clock sample source. `None` is explicitly clockless.
    clock: Option<Arc<dyn ClockReader>>,
    /// Whether the identity declares a BACnet/SC port, which makes
    /// Device_UUID required (Table 12-13 footnote 21, #2852).
    sc_device: bool,
    /// Whether the database holding this Device holds a BACnet/SC port,
    /// which does the same (#2852): one an application adds, or a
    /// database it supplies.
    sc_port_held: bool,
}

impl DeviceObject {
    /// Create a new Device object from configuration.
    pub fn new(config: DeviceConfig) -> Result<Self, Error> {
        config.identity.validate()?;
        let oid = config.identity.device_oid();
        let mut properties = HashMap::new();

        properties.insert(
            PropertyIdentifier::OBJECT_IDENTIFIER,
            PropertyValue::ObjectIdentifier(oid),
        );
        properties.insert(
            PropertyIdentifier::OBJECT_NAME,
            PropertyValue::CharacterString(config.identity.name().to_owned()),
        );
        properties.insert(
            PropertyIdentifier::OBJECT_TYPE,
            PropertyValue::Enumerated(ObjectType::DEVICE.to_raw()),
        );
        properties.insert(
            PropertyIdentifier::SYSTEM_STATUS,
            PropertyValue::Enumerated(DeviceStatus::OPERATIONAL.to_raw()),
        );
        properties.insert(
            PropertyIdentifier::VENDOR_NAME,
            PropertyValue::CharacterString(config.vendor_name),
        );
        properties.insert(
            PropertyIdentifier::VENDOR_IDENTIFIER,
            PropertyValue::Unsigned(config.identity.vendor_id() as u64),
        );
        properties.insert(
            PropertyIdentifier::MODEL_NAME,
            PropertyValue::CharacterString(config.model_name),
        );
        properties.insert(
            PropertyIdentifier::FIRMWARE_REVISION,
            PropertyValue::CharacterString(config.firmware_revision),
        );
        properties.insert(
            PropertyIdentifier::APPLICATION_SOFTWARE_VERSION,
            PropertyValue::CharacterString(config.application_software_version),
        );
        properties.insert(
            PropertyIdentifier::PROTOCOL_VERSION,
            PropertyValue::Unsigned(u64::from(bacnet_types::PROTOCOL_VERSION)),
        );
        properties.insert(
            PropertyIdentifier::PROTOCOL_REVISION,
            PropertyValue::Unsigned(u64::from(config.identity.protocol_revision().get())),
        );
        properties.insert(
            PropertyIdentifier::MAX_APDU_LENGTH_ACCEPTED,
            PropertyValue::Unsigned(config.identity.max_apdu_length() as u64),
        );
        properties.insert(
            PropertyIdentifier::SEGMENTATION_SUPPORTED,
            PropertyValue::Enumerated(config.identity.segmentation().to_raw() as u32),
        );
        properties.insert(
            PropertyIdentifier::APDU_TIMEOUT,
            PropertyValue::Unsigned(config.apdu_timeout as u64),
        );
        properties.insert(
            PropertyIdentifier::NUMBER_OF_APDU_RETRIES,
            PropertyValue::Unsigned(config.apdu_retries as u64),
        );
        // Database_Revision: 0 on its own. The database keeps the revision
        // and the read services serve it for the local Device (#2669).
        properties.insert(
            PropertyIdentifier::DATABASE_REVISION,
            PropertyValue::Unsigned(0),
        );
        properties.insert(
            PropertyIdentifier::DESCRIPTION,
            PropertyValue::CharacterString(String::new()),
        );

        // Device_Address_Binding: stored empty. A running server serves its
        // device bindings in place of this value (bacnet-server, #1369).
        properties.insert(
            PropertyIdentifier::DEVICE_ADDRESS_BINDING,
            PropertyValue::List(Vec::new()),
        );

        // Last_Restart_Reason: 0=unknown, 1=coldstart, 2=warmstart, etc.
        properties.insert(
            PropertyIdentifier::LAST_RESTART_REASON,
            PropertyValue::Enumerated(0), // unknown
        );

        // Device_UUID: 16-byte UUID stored as OctetString. Default: all zeros.
        properties.insert(
            PropertyIdentifier::DEVICE_UUID,
            PropertyValue::OctetString(config.identity.device_uuid().to_vec()),
        );

        // Table 12-13 footnotes 7 and 8: present only on a device that performs the backup
        // and restore procedures. The application owns the File objects Configuration_Files
        // names, so the list starts empty.
        if config.backup_and_restore {
            if config.backup_failure_timeout == 0 {
                return Err(Error::invalid_config(
                    "Backup_Failure_Timeout must be positive when backup and restore is on",
                ));
            }
            properties.insert(
                PropertyIdentifier::CONFIGURATION_FILES,
                PropertyValue::List(Vec::new()),
            );
            // No restore has happened yet.
            let (date, time) = UNSPECIFIED_DATETIME;
            properties.insert(
                PropertyIdentifier::LAST_RESTORE_TIME,
                timestamp_value(&BACnetTimeStamp::DateTime { date, time }),
            );
            properties.insert(
                PropertyIdentifier::BACKUP_FAILURE_TIMEOUT,
                PropertyValue::Unsigned(u64::from(config.backup_failure_timeout)),
            );
            properties.insert(
                PropertyIdentifier::BACKUP_AND_RESTORE_STATE,
                PropertyValue::Enumerated(BackupAndRestoreState::IDLE.to_raw()),
            );
        }

        // Max_Segments_Accepted — only included when segmentation is supported.
        if config.identity.segmentation() != Segmentation::NO_SEGMENTATION {
            if config.identity.apdu_segment_timeout_ms() == 0 {
                return Err(Error::invalid_config(
                    "APDU_Segment_Timeout must be positive when segmentation is supported",
                ));
            }
            properties.insert(
                PropertyIdentifier::APDU_SEGMENT_TIMEOUT,
                PropertyValue::Unsigned(config.identity.apdu_segment_timeout_ms()),
            );
            let max_segments_accepted =
                if config.identity.segmentation() == Segmentation::SEGMENTED_TRANSMIT {
                    1
                } else {
                    65
                };
            properties.insert(
                PropertyIdentifier::MAX_SEGMENTS_ACCEPTED,
                PropertyValue::Unsigned(max_segments_accepted),
            );
        }

        Ok(Self {
            oid,
            recipient: Default::default(),
            profile: ProfileState::default(),
            properties,
            protocol_revision: config.identity.protocol_revision(),
            configured_services_supported: EXECUTED_SERVICES.to_vec(),
            clock: None,
            sc_device: config
                .identity
                .network_ports()
                .iter()
                .any(crate::device_identity::NetworkPortEntry::is_sc_port),
            sc_port_held: false,
        })
    }

    /// Note whether the database holding this Device holds a BACnet/SC
    /// port; the database tells it as ports come and go (#2852).
    pub(crate) fn set_sc_port_held_internal(&mut self, held: bool) {
        self.sc_port_held = held;
    }

    /// Build with application-owned Tags storage. Saved Tags override configured
    /// Tags only while [`Self::set_profile`] provisions the row. Loaded data must
    /// satisfy the shared Tags rules and opt-in 1 MiB snapshot limit.
    ///
    /// The storage keeps a written Description too (#2364), at most 16 KiB:
    /// it is saved before the write is answered, a write whose save fails
    /// is refused with DEVICE / OPERATIONAL_PROBLEM, and the saved one is
    /// served from the start and wins over
    /// [`set_description`](Self::set_description). It keeps the halves of
    /// the clock's zone a peer writes the same way (#2395; see
    /// [`written_zone`](Self::written_zone)), in a build with the
    /// `zone-writes` feature.
    pub fn with_tags_persistence(
        config: DeviceConfig,
        persistence: Arc<dyn TagsPersistence>,
    ) -> Result<Self, Error> {
        let mut object = Self::new(config)?;
        object.profile = ProfileState::persistent_device(object.oid, persistence)?;
        if let Some(text) = object.profile.saved_description() {
            let saved = PropertyValue::CharacterString(text.to_owned());
            object
                .properties
                .insert(PropertyIdentifier::DESCRIPTION, saved);
        }
        Ok(object)
    }

    /// Drop the Description a write saved (#2364): storage keeps none from
    /// now on, so [`set_description`](Self::set_description) applies again.
    /// The text served now stays until it, or a write, changes it. Saves
    /// before it returns; a save that fails keeps the written Description
    /// and returns storage's error. Does nothing without storage or a
    /// saved Description.
    /// Call it before the object joins the database, as the setters are,
    /// not under the database guard: it waits for its save.
    pub fn clear_written_description(&mut self) -> Result<(), Error> {
        self.profile.clear_written_description()
    }

    /// Provision independent optional Tags, Profile_Location and Profile_Name
    /// rows before registration. A server permits Tags writes as its mutation
    /// policy allows. The profile text is network read-only. Invalid
    /// configuration leaves the old profile unchanged.
    pub fn set_profile(&mut self, profile: ObjectProfile) -> Result<(), Error> {
        self.profile.provision(profile)
    }

    /// Wait for queued save attempts; each write reports its own outcome.
    /// This is not a success receipt. Unstaged synchronous writes block their caller.
    pub fn wait_for_tag_saves(&self) {
        self.profile.wait_for_saves();
    }

    /// Set `System_Status`, the device's reported operating state.
    pub fn set_system_status(&mut self, status: DeviceStatus) {
        self.properties.insert(
            PropertyIdentifier::SYSTEM_STATUS,
            PropertyValue::Enumerated(status.to_raw()),
        );
    }

    /// Name the File objects that hold this device's configuration (`Configuration_Files`).
    /// Ignored unless the device was built with [`DeviceConfig::backup_and_restore`].
    pub fn set_configuration_files(&mut self, files: Vec<ObjectIdentifier>) {
        self.set_backup_property(
            PropertyIdentifier::CONFIGURATION_FILES,
            PropertyValue::List(
                files
                    .into_iter()
                    .map(PropertyValue::ObjectIdentifier)
                    .collect(),
            ),
        );
    }

    /// Set `Backup_And_Restore_State`, where the device is in a backup or restore.
    /// Ignored unless the device was built with [`DeviceConfig::backup_and_restore`].
    pub fn set_backup_and_restore_state(&mut self, state: BackupAndRestoreState) {
        self.set_backup_property(
            PropertyIdentifier::BACKUP_AND_RESTORE_STATE,
            PropertyValue::Enumerated(state.to_raw()),
        );
    }

    /// Set `Last_Restore_Time`, when the last restore completed.
    /// Ignored unless the device was built with [`DeviceConfig::backup_and_restore`].
    pub fn set_last_restore_time(&mut self, time: BACnetTimeStamp) {
        self.set_backup_property(
            PropertyIdentifier::LAST_RESTORE_TIME,
            timestamp_value(&time),
        );
    }

    fn set_backup_property(&mut self, property: PropertyIdentifier, value: PropertyValue) {
        if let Some(current) = self.properties.get_mut(&property) {
            *current = value;
        }
    }

    fn write_backup_failure_timeout(
        &mut self,
        array_index: Option<u32>,
        value: PropertyValue,
    ) -> Result<(), Error> {
        if array_index.is_some() {
            return Err(property_is_not_an_array_error());
        }
        // Clause 15.9: relinquishing a non-commandable writable property
        // succeeds without changing its value when no other error exists.
        match value {
            PropertyValue::Null => Ok(()),
            PropertyValue::Unsigned(seconds) if (1..=u64::from(u16::MAX)).contains(&seconds) => {
                self.properties.insert(
                    PropertyIdentifier::BACKUP_FAILURE_TIMEOUT,
                    PropertyValue::Unsigned(seconds),
                );
                Ok(())
            }
            PropertyValue::Unsigned(_) => Err(value_out_of_range_error()),
            _ => Err(invalid_data_type_error()),
        }
    }

    /// Replace the advertised executed-service set (`Protocol_Services_Supported`,
    /// Clause 12.11). For deployments whose dispatch surface differs from the
    /// bundled server's [`EXECUTED_SERVICES`]. This is a standalone declaration,
    /// not a runtime dispatch switch. Raw COV presence follows these services;
    /// a running server overrides served Device data with its own execution view.
    ///
    /// A service the claimed revision's production has no bit for (past
    /// you-Are, bit 48, on today's ladder) is not representable and is
    /// dropped.
    pub fn set_services_supported(&mut self, services: &[ServiceSupported]) {
        self.configured_services_supported = services.to_vec();
    }

    /// The Protocol_Revision this Device claims, from its identity.
    pub fn protocol_revision(&self) -> ProtocolRevision {
        self.protocol_revision
    }

    /// Get the device instance number.
    pub fn instance(&self) -> u32 {
        self.oid.instance_number()
    }

    /// Set the description string. Once storage holds a Description a
    /// write set ([`with_tags_persistence`](Self::with_tags_persistence)),
    /// that one wins and this leaves it alone (#2364), until
    /// [`clear_written_description`](Self::clear_written_description).
    pub fn set_description(&mut self, desc: impl Into<String>) {
        if self.profile.saved_description().is_some() {
            return;
        }
        self.properties.insert(
            PropertyIdentifier::DESCRIPTION,
            PropertyValue::CharacterString(desc.into()),
        );
    }

    /// Sync the durable Device UUID (Clause 12.11 DEVICE_UUID).
    ///
    /// RB-16 endpoint sync (not a fork): the caller owns the 16-byte UUID
    /// durably (Annex AB.1.5.3); this setter only stores the supplied bytes
    /// as an OctetString. No generation, no persistence, no version/variant
    /// checks — startup validation elsewhere rejects only all-zero where a
    /// real SC identity is required.
    pub fn set_device_uuid(&mut self, uuid: [u8; 16]) {
        self.properties.insert(
            PropertyIdentifier::DEVICE_UUID,
            PropertyValue::OctetString(uuid.to_vec()),
        );
    }

    fn clock_frame(&self) -> Option<ClockFrame> {
        self.clock.as_ref()?.read_clock()
    }

    /// Whether the configured service set lists `service`.
    fn executes(&self, service: ServiceSupported) -> bool {
        self.configured_services_supported.contains(&service)
    }

    fn cov_property_present(&self, property: PropertyIdentifier) -> bool {
        match property {
            PropertyIdentifier::ACTIVE_COV_SUBSCRIPTIONS => {
                self.executes(ServiceSupported::SUBSCRIBE_COV)
                    || self.executes(ServiceSupported::SUBSCRIBE_COV_PROPERTY)
            }
            PropertyIdentifier::ACTIVE_COV_MULTIPLE_SUBSCRIPTIONS => {
                self.executes(ServiceSupported::SUBSCRIBE_COV_PROPERTY_MULTIPLE)
            }
            _ => true,
        }
    }

    fn services_supported(&self) -> SupportedBits {
        let clock_available = self.clock_frame().is_some();
        let services = self
            .configured_services_supported
            .iter()
            .copied()
            .filter(|service| {
                clock_available
                    || (*service != ServiceSupported::TIME_SYNCHRONIZATION
                        && *service != ServiceSupported::UTC_TIME_SYNCHRONIZATION)
            });
        self.protocol_revision.services_supported(services)
    }
}

impl BACnetObject for DeviceObject {
    crate::traits::no_event_standing!();

    fn device_authority_internal(&mut self) -> Option<DeviceAuthority<'_>> {
        Some(DeviceAuthority(self))
    }

    // Lent only while Audit_Notification_Recipient is served (#2960).
    fn audit_policy(&self) -> Option<&dyn crate::traits::AuditPolicy> {
        if self.audit_recipient_present() {
            Some(self)
        } else {
            None
        }
    }

    fn audit_policy_mut(&mut self) -> Option<&mut dyn crate::traits::AuditPolicy> {
        if self.audit_recipient_present() {
            Some(self)
        } else {
            None
        }
    }

    fn object_identifier(&self) -> ObjectIdentifier {
        self.oid
    }

    fn object_name(&self) -> &str {
        match self.properties.get(&PropertyIdentifier::OBJECT_NAME) {
            Some(PropertyValue::CharacterString(s)) => s,
            _ => "Unknown",
        }
    }

    fn read_property(
        &self,
        property: PropertyIdentifier,
        array_index: Option<u32>,
    ) -> Result<PropertyValue, Error> {
        crate::property_metadata::check_read_array_index(self, property, array_index)?;
        if property == PropertyIdentifier::AUDIT_NOTIFICATION_RECIPIENT {
            return self.read_audit_recipient(array_index);
        }
        if let Some(result) = self.read_audit_policy(property, array_index) {
            return result;
        }
        if property == PropertyIdentifier::OBJECT_LIST {
            // On its own the Device knows only itself. The database keeps
            // the list of every object, and the read services serve that
            // for the local Device (`ObjectDatabase::object_list`, #2669).
            return read_array(vec![PropertyValue::ObjectIdentifier(self.oid)], array_index);
        }

        if property == PropertyIdentifier::PROPERTY_LIST {
            return read_property_list(&self.property_metadata(), array_index);
        }

        if property == PropertyIdentifier::CONFIGURATION_FILES
            && let Some(PropertyValue::List(files)) = self.properties.get(&property)
        {
            return read_array(files.clone(), array_index);
        }

        if matches!(
            property,
            PropertyIdentifier::LOCAL_DATE
                | PropertyIdentifier::LOCAL_TIME
                | PropertyIdentifier::UTC_OFFSET
                | PropertyIdentifier::DAYLIGHT_SAVINGS_STATUS
        ) {
            let frame = self.clock_frame().ok_or(Error::protocol(
                ErrorClass::PROPERTY,
                ErrorCode::UNKNOWN_PROPERTY,
            ))?;
            return Ok(match property {
                PropertyIdentifier::LOCAL_DATE => PropertyValue::Date(frame.local_date),
                PropertyIdentifier::LOCAL_TIME => PropertyValue::Time(frame.local_time),
                PropertyIdentifier::UTC_OFFSET => {
                    PropertyValue::Signed(i32::from(frame.utc_offset))
                }
                PropertyIdentifier::DAYLIGHT_SAVINGS_STATUS => {
                    PropertyValue::Boolean(frame.daylight_savings_status)
                }
                _ => unreachable!(),
            });
        }

        if property == PropertyIdentifier::PROTOCOL_OBJECT_TYPES_SUPPORTED {
            let revision = self.protocol_revision;
            return Ok(supported_bits_value(
                revision.object_types_supported(supported_object_types(revision)),
            ));
        }

        if property == PropertyIdentifier::PROTOCOL_SERVICES_SUPPORTED {
            return Ok(supported_bits_value(self.services_supported()));
        }

        if matches!(
            property,
            PropertyIdentifier::ACTIVE_COV_SUBSCRIPTIONS
                | PropertyIdentifier::ACTIVE_COV_MULTIPLE_SUBSCRIPTIONS
        ) {
            // Standalone default: the object holds no subscription state. A
            // running `BACnetServer` owns both live lists in its COV
            // subscription table and projects them for network reads and
            // `read_local`.
            return if self.cov_property_present(property) {
                Ok(PropertyValue::ApplicationData(Vec::new()))
            } else {
                Err(Error::protocol(
                    ErrorClass::PROPERTY,
                    ErrorCode::UNKNOWN_PROPERTY,
                ))
            };
        }

        if let Some(value) = self.profile.read(property, array_index) {
            return value;
        }
        self.properties
            .get(&property)
            .cloned()
            .ok_or(Error::protocol(
                ErrorClass::PROPERTY,
                ErrorCode::UNKNOWN_PROPERTY,
            ))
    }

    fn write_property(
        &mut self,
        property: PropertyIdentifier,
        array_index: Option<u32>,
        value: PropertyValue,
        _priority: Option<u8>,
    ) -> Result<(), Error> {
        crate::property_metadata::check_write_array_index(&*self, property, array_index)?;
        if property == PropertyIdentifier::AUDIT_NOTIFICATION_RECIPIENT {
            return self.write_audit_recipient(array_index, value, _priority, None);
        }
        if let Some(result) = self.write_audit_policy(property, array_index, &value, _priority) {
            return result;
        }
        if let Some(result) = self.profile.write(property, array_index, &value) {
            return result;
        }
        #[cfg(feature = "zone-writes")]
        if let Some(result) = self.write_zone(property, &value) {
            return result;
        }
        if property == PropertyIdentifier::DESCRIPTION {
            if array_index.is_some() {
                return Err(Error::protocol(
                    ErrorClass::PROPERTY,
                    ErrorCode::PROPERTY_IS_NOT_AN_ARRAY,
                ));
            }
            // Clause 15.9: relinquishing a non-commandable writable property
            // succeeds without changing its value when no other error exists.
            if value == PropertyValue::Null {
                return Ok(());
            }
            // With storage the text is saved before it is served (#2364).
            let mut kept = String::new();
            if let Some(result) = self.profile.write_description(&mut kept, &value) {
                result?;
                self.properties
                    .insert(property, PropertyValue::CharacterString(kept));
                return Ok(());
            }
            if let PropertyValue::CharacterString(_) = &value {
                self.properties.insert(property, value);
                return Ok(());
            }
            return Err(Error::protocol(
                ErrorClass::PROPERTY,
                ErrorCode::INVALID_DATA_TYPE,
            ));
        }
        if property == PropertyIdentifier::BACKUP_FAILURE_TIMEOUT
            && self.properties.contains_key(&property)
        {
            return self.write_backup_failure_timeout(array_index, value);
        }
        Err(crate::common::unhandled_write_error(
            self.property_metadata().as_ref(),
            property,
        ))
    }

    #[cfg(feature = "durable-writes")]
    fn durable_writes(&mut self) -> Option<&mut dyn crate::durable::DurableWrites> {
        self.profile.capability()
    }

    fn property_metadata(&self) -> Cow<'_, [crate::property_metadata::PropertyMetadata]> {
        metadata::for_object(self)
    }

    fn timed(&mut self) -> Option<&mut dyn crate::traits::Timed> {
        Some(self)
    }
}

impl crate::traits::Timed for DeviceObject {
    fn bind_clocks(&mut self, clocks: &crate::traits::Clocks) {
        self.clock = clocks.clock.clone();
        #[cfg(feature = "zone-writes")]
        self.profile.take_zone_writes(self.zone_writable());
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod service_profile_tests;
