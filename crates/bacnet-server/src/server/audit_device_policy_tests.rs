//! The Device's own Audit_Level and Auditable_Operations, served beside its
//! recipient, govern the records of operations on the Device, and a change
//! of either is itself recorded (Clause 19.6.3, #2960). The tests after the
//! first leave the Device at its default selection: every operation but
//! READ, NOTIFICATION and SUBSCRIPTION.
use super::*;
use bacnet_objects::audit::AuditReporterObject;
use bacnet_services::{
    device_mgmt::DeviceCommunicationControlRequest, read_property::ReadPropertyRequest,
};
use bacnet_types::enums::EnableDisable;

/// The operation of each audit record sent so far.
fn operations(f: &Fixture) -> Vec<AuditOperation> {
    notifications(&f.transport.sent)
        .iter()
        .flat_map(|request| request.notifications.iter().map(|record| record.operation))
        .collect()
}

/// A Reporter that selects `operations` only.
fn reporter_selecting(operations: &[AuditOperation]) -> AuditReporterObject {
    let mut reporter = reporter();
    let mut flags = AuditOperationFlags::empty();
    for &operation in operations {
        flags.insert(operation);
    }
    reporter.set_auditable_operations(flags).unwrap();
    reporter
}

/// Set the audit policy of `device`, as its application would.
async fn select(f: &Fixture, device: ObjectIdentifier, policy: ObjectAuditPolicy) {
    f.server
        .db
        .write()
        .await
        .get_mut(&device)
        .unwrap()
        .device_authority_internal()
        .unwrap()
        .set_audit_policy(policy);
}

#[tokio::test]
async fn the_devices_audit_level_governs_its_write_records() {
    let mut f = server(reporter()).await;
    let device = oid(ObjectType::DEVICE, 10);
    let quiet = ObjectAuditPolicy {
        level: Some(AuditLevel::NONE),
        ..Default::default()
    };
    select(&f, device, quiet).await;
    let write = |property, value: PropertyValue| {
        dispatch(
            &f.server,
            ConfirmedServiceChoice::WRITE_PROPERTY,
            wp(device, property, encoded(&value), None),
        )
    };
    let description = PropertyIdentifier::DESCRIPTION;
    let text = |text: &str| PropertyValue::CharacterString(text.into());
    assert!(matches!(
        write(description, text("quiet")).await,
        Apdu::SimpleAck(_)
    ));
    settle().await;
    assert_eq!(count(&f), 0, "level NONE records nothing");
    let level = PropertyIdentifier::AUDIT_LEVEL;
    let all = PropertyValue::Enumerated(AuditLevel::AUDIT_ALL.to_raw());
    assert!(matches!(
        write(level, all.clone()).await,
        Apdu::SimpleAck(_)
    ));
    settle().await;
    assert_eq!(count(&f), 1, "the level change is recorded");
    assert!(matches!(
        write(description, text("heard")).await,
        Apdu::SimpleAck(_)
    ));
    settle().await;
    let records = notifications(&f.transport.sent);
    assert_eq!(records.len(), 2);
    let targets: Vec<_> = records
        .iter()
        .map(|request| {
            let record = &request.notifications[0];
            (
                record.target_object,
                record
                    .target_property
                    .as_ref()
                    .map(|p| p.property_identifier),
            )
        })
        .collect();
    assert_eq!(
        targets,
        [
            (Some(device), Some(level)),
            (Some(device), Some(description))
        ]
    );
    assert_eq!(
        f.server
            .db
            .read()
            .await
            .get(&device)
            .unwrap()
            .read_property(level, None)
            .unwrap(),
        all
    );
    f.server.stop().await.unwrap();
}

/// Broader: a Reporter that selects WRITE only no longer decides for the
/// Device, whose default selection records a DCC.
#[tokio::test(start_paused = true)]
async fn the_devices_default_selection_records_a_dcc_the_reporter_leaves_out() {
    let mut f = server_at_device_default(reporter_selecting(&[AuditOperation::WRITE])).await;
    f.server.config_mut().dcc_policy = DccPolicy::LegacyPermissive;
    let mut data = BytesMut::new();
    DeviceCommunicationControlRequest {
        time_duration: Some(5),
        enable_disable: EnableDisable::DISABLE_INITIATION,
        password: None,
    }
    .encode(&mut data)
    .unwrap();
    assert!(matches!(
        dispatch(
            &f.server,
            ConfirmedServiceChoice::DEVICE_COMMUNICATION_CONTROL,
            data.freeze()
        )
        .await,
        Apdu::SimpleAck(_)
    ));
    settle().await;
    assert_eq!(operations(&f), [AuditOperation::DEVICE_DISABLE_COMM]);
    f.server.stop().await.unwrap();
}

/// Narrower: a Reporter that selects READ no longer gets reads of the
/// Device, whose default selection leaves READ out, until the Device's own
/// selection adds it.
#[tokio::test(start_paused = true)]
async fn the_devices_default_selection_leaves_out_reads_the_reporter_selects() {
    let mut f = server_at_device_default(reporter_selecting(&[AuditOperation::READ])).await;
    let device = oid(ObjectType::DEVICE, 10);
    let read = || {
        let mut data = BytesMut::new();
        ReadPropertyRequest {
            object_identifier: device,
            property_identifier: PropertyIdentifier::OBJECT_NAME,
            property_array_index: None,
        }
        .encode(&mut data);
        dispatch(
            &f.server,
            ConfirmedServiceChoice::READ_PROPERTY,
            data.freeze(),
        )
    };
    assert!(matches!(read().await, Apdu::ComplexAck(_)));
    settle().await;
    assert!(operations(&f).is_empty(), "the Device leaves READ out");
    let mut reads = AuditOperationFlags::empty();
    reads.insert(AuditOperation::READ);
    let reads = ObjectAuditPolicy {
        operations: Some(reads),
        ..Default::default()
    };
    select(&f, device, reads).await;
    assert!(matches!(read().await, Apdu::ComplexAck(_)));
    settle().await;
    assert_eq!(operations(&f), [AuditOperation::READ]);
    f.server.stop().await.unwrap();
}

/// A write of the Device's Auditable_Operations is itself recorded, even one
/// that drops WRITE, and the new selection holds from then on.
#[tokio::test(start_paused = true)]
async fn a_write_of_the_devices_auditable_operations_is_recorded() {
    let mut f = server_at_device_default(reporter()).await;
    let device = oid(ObjectType::DEVICE, 10);
    let write = |property, value: PropertyValue| {
        dispatch(
            &f.server,
            ConfirmedServiceChoice::WRITE_PROPERTY,
            wp(device, property, encoded(&value), None),
        )
    };
    let selection = PropertyIdentifier::AUDITABLE_OPERATIONS;
    let (unused_bits, data) = AuditOperationFlags::empty().to_bacnet();
    let none = PropertyValue::BitString { unused_bits, data };
    assert!(matches!(write(selection, none).await, Apdu::SimpleAck(_)));
    settle().await;
    let records = notifications(&f.transport.sent);
    assert_eq!(records.len(), 1, "the selection change is recorded");
    let record = &records[0].notifications[0];
    assert_eq!(record.operation, AuditOperation::WRITE);
    assert_eq!(record.target_object, Some(device));
    assert_eq!(
        record
            .target_property
            .as_ref()
            .map(|p| p.property_identifier),
        Some(selection)
    );
    let description = PropertyIdentifier::DESCRIPTION;
    let text = PropertyValue::CharacterString("quiet".into());
    assert!(matches!(write(description, text).await, Apdu::SimpleAck(_)));
    settle().await;
    assert_eq!(count(&f), 1, "WRITE is no longer selected");
    f.server.stop().await.unwrap();
}
