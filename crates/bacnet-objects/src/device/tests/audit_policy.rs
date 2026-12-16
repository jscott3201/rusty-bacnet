//! The Device serves Audit_Level and Auditable_Operations exactly while it
//! serves Audit_Notification_Recipient, both required and writable, and
//! lends them to the audit paths as its own policy (#2960).
use super::*;
use crate::audit::{AuditPriorityPolicy, ObjectAuditPolicy};
use crate::host::{AuditRecipientChangeSink, AuditWriteSource, DeviceRuntime};
use crate::property_metadata::{PropertyMetadata, PropertyWriteCapability};
use bacnet_types::bitstring::{AuditOperationFlags, BACnetPriorityFilter};
use bacnet_types::constructed::BACnetRecipient;
use bacnet_types::enums::{AuditLevel, AuditOperation};

const POLICY: [PropertyIdentifier; 2] = [
    PropertyIdentifier::AUDIT_LEVEL,
    PropertyIdentifier::AUDITABLE_OPERATIONS,
];

struct Sink;

impl AuditRecipientChangeSink for Sink {
    fn change(
        &self,
        current: &mut BACnetRecipient,
        new: BACnetRecipient,
        _: Option<&AuditWriteSource>,
        _: Option<ClockFrame>,
    ) -> Result<(), Error> {
        *current = new;
        Ok(())
    }

    fn is_active(&self) -> bool {
        true
    }
}

fn provision(device: &mut DeviceObject) {
    device
        .provision_audit_recipient(BACnetRecipient::Device(
            ObjectIdentifier::new(ObjectType::DEVICE, 99).unwrap(),
        ))
        .unwrap();
}

/// Install a live sink, which the caller keeps alive while it holds it.
fn install(device: &mut DeviceObject) -> Arc<dyn AuditRecipientChangeSink> {
    let sink: Arc<dyn AuditRecipientChangeSink> = Arc::new(Sink);
    device
        .device_authority_internal()
        .unwrap()
        .install_audit_recipient(&sink)
        .unwrap();
    sink
}

fn row(device: &DeviceObject, property: PropertyIdentifier) -> Option<PropertyMetadata> {
    device
        .property_metadata()
        .iter()
        .find(|row| row.property_identifier == property)
        .copied()
}

fn code(result: Result<impl core::fmt::Debug, Error>) -> ErrorCode {
    match result {
        Err(Error::Remote(RemoteError::Error { code, .. })) => code,
        other => panic!("expected an error, got {other:?}"),
    }
}

fn bits(operations: AuditOperationFlags) -> PropertyValue {
    let (unused_bits, data) = operations.to_bacnet();
    PropertyValue::BitString { unused_bits, data }
}

fn default_operations() -> AuditOperationFlags {
    let mut operations = AuditOperationFlags::empty();
    for bit in (0..=15).filter(|bit| ![0, 11, 12].contains(bit)) {
        operations.insert(AuditOperation::from_raw(bit));
    }
    operations
}

#[test]
fn the_policy_rows_follow_the_served_recipient() {
    let mut device = make_device();
    provision(&mut device);
    // Provisioned but not yet installed: nothing is served.
    for property in POLICY {
        assert_eq!(row(&device, property), None, "{property:?}");
        assert_eq!(
            code(device.read_property(property, None)),
            ErrorCode::UNKNOWN_PROPERTY
        );
        assert_eq!(
            code(device.write_property(
                property,
                None,
                PropertyValue::Enumerated(AuditLevel::AUDIT_ALL.to_raw()),
                None,
            )),
            ErrorCode::UNKNOWN_PROPERTY
        );
    }
    assert!(device.audit_policy().is_none());

    let sink = install(&mut device);
    for property in POLICY {
        let row = row(&device, property).expect("served beside the recipient");
        assert!(row.is_required(), "{property:?}");
        assert_eq!(row.write_capability, PropertyWriteCapability::Always);
        assert!(is_writable_property(&device, property));
    }
    assert_eq!(
        device
            .read_property(PropertyIdentifier::AUDIT_LEVEL, None)
            .unwrap(),
        PropertyValue::Enumerated(AuditLevel::DEFAULT.to_raw())
    );
    assert_eq!(
        device
            .read_property(PropertyIdentifier::AUDITABLE_OPERATIONS, None)
            .unwrap(),
        bits(default_operations())
    );
    assert_eq!(
        device.audit_policy().unwrap().object_policy(),
        ObjectAuditPolicy {
            level: Some(AuditLevel::DEFAULT),
            operations: Some(default_operations()),
            priority_filter: None,
        }
    );
    assert!(device.audit_policy_mut().is_some());
    assert_eq!(
        row(&device, PropertyIdentifier::AUDIT_PRIORITY_FILTER),
        None
    );

    // Dropping the runtime takes the rows away again.
    drop(sink);
    for property in POLICY {
        assert_eq!(row(&device, property), None, "{property:?}");
    }
    assert!(device.audit_policy().is_none());
}

#[test]
fn the_policy_rows_take_writes_as_an_analog_value_does() {
    let mut device = make_device();
    provision(&mut device);
    let _sink = install(&mut device);
    device
        .write_property(
            PropertyIdentifier::AUDIT_LEVEL,
            None,
            PropertyValue::Enumerated(AuditLevel::AUDIT_CONFIG.to_raw()),
            None,
        )
        .unwrap();
    let mut operations = AuditOperationFlags::empty();
    operations.insert(AuditOperation::DEVICE_RESET);
    device
        .write_property(
            PropertyIdentifier::AUDITABLE_OPERATIONS,
            None,
            bits(operations),
            None,
        )
        .unwrap();
    // NULL relinquishes nothing on these noncommandable rows.
    device
        .write_property(
            PropertyIdentifier::AUDIT_LEVEL,
            None,
            PropertyValue::Null,
            None,
        )
        .unwrap();
    assert_eq!(
        device.audit_policy().unwrap().object_policy(),
        ObjectAuditPolicy {
            level: Some(AuditLevel::AUDIT_CONFIG),
            operations: Some(operations),
            priority_filter: None,
        }
    );
    assert_eq!(
        code(device.write_property(
            PropertyIdentifier::AUDIT_LEVEL,
            None,
            PropertyValue::Boolean(true),
            None,
        )),
        ErrorCode::INVALID_DATA_TYPE
    );
    for property in POLICY {
        assert_eq!(
            code(device.read_property(property, Some(1))),
            ErrorCode::PROPERTY_IS_NOT_AN_ARRAY
        );
    }
}

#[test]
fn set_audit_policy_fills_unset_fields_and_drops_the_priority_filter() {
    let mut device = make_device();
    device.set_audit_policy(ObjectAuditPolicy {
        level: Some(AuditLevel::AUDIT_ALL),
        operations: None,
        priority_filter: Some(AuditPriorityPolicy::Filter(BACnetPriorityFilter::all())),
    });
    provision(&mut device);
    let _sink = install(&mut device);
    assert_eq!(
        device.audit_policy().unwrap().object_policy(),
        ObjectAuditPolicy {
            level: Some(AuditLevel::AUDIT_ALL),
            operations: Some(default_operations()),
            priority_filter: None,
        }
    );
    device
        .device_authority_internal()
        .unwrap()
        .set_audit_policy(ObjectAuditPolicy {
            operations: Some(AuditOperationFlags::empty()),
            ..Default::default()
        });
    assert_eq!(
        device
            .read_property(PropertyIdentifier::AUDIT_LEVEL, None)
            .unwrap(),
        PropertyValue::Enumerated(AuditLevel::DEFAULT.to_raw())
    );
    assert_eq!(
        device
            .read_property(PropertyIdentifier::AUDITABLE_OPERATIONS, None)
            .unwrap(),
        bits(AuditOperationFlags::empty())
    );
}
