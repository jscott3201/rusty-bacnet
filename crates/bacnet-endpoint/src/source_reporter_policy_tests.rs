use super::*;

#[test]
fn object_audit_policy_snapshot_is_forwarded_from_the_original_instance() {
    use bacnet_objects::{
        analog::AnalogValueObject,
        audit::{AuditPriorityPolicy, ObjectAuditPolicy},
    };
    use bacnet_types::enums::EngineeringUnits;
    let policy = ObjectAuditPolicy {
        level: Some(AuditLevel::NONE),
        operations: Some(AuditOperationFlags::empty()),
        priority_filter: Some(AuditPriorityPolicy::Inherit),
    };
    let mut value =
        AnalogValueObject::new(7, "wrapped AV", EngineeringUnits::DEGREES_CELSIUS).unwrap();
    value.set_audit_policy(policy);
    let mut object: Box<dyn BACnetObject> = Box::new(value);
    let owner = bacnet_objects::database::AuditOwnership::for_source(
        oid(ObjectType::DEVICE, 123),
        selected(),
    );
    source_reporter::install(
        &mut object,
        &owner,
        bacnet_types::protocol_revision::ProtocolRevision::HIGHEST,
    )
    .unwrap();
    assert_eq!(
        object
            .audit_policy()
            .map(|policy| policy.object_policy())
            .unwrap_or_default(),
        policy
    );
    object
        .write_property(
            PropertyIdentifier::AUDIT_LEVEL,
            None,
            PropertyValue::Enumerated(AuditLevel::AUDIT_ALL.to_raw()),
            None,
        )
        .unwrap();
    assert_eq!(
        object
            .audit_policy()
            .map(|policy| policy.object_policy())
            .unwrap_or_default()
            .level,
        Some(AuditLevel::AUDIT_ALL)
    );
    assert_eq!(
        object
            .read_property(PropertyIdentifier::AUDIT_LEVEL, None)
            .unwrap(),
        PropertyValue::Enumerated(AuditLevel::AUDIT_ALL.to_raw())
    );
    owner.seal();
    assert_eq!(
        object
            .audit_policy()
            .map(|policy| policy.object_policy())
            .unwrap_or_default()
            .level,
        Some(AuditLevel::AUDIT_ALL)
    );
}

#[test]
fn sealed_policy_authority_forwards_assignment_and_dropped_preparation() {
    use bacnet_objects::{analog::AnalogValueObject, audit::ObjectAuditPolicy};
    use bacnet_types::enums::EngineeringUnits;
    let mut value =
        AnalogValueObject::new(7, "wrapped", EngineeringUnits::DEGREES_CELSIUS).unwrap();
    value.set_audit_policy(ObjectAuditPolicy {
        level: Some(AuditLevel::NONE),
        ..Default::default()
    });
    let mut object: Box<dyn BACnetObject> = Box::new(value);
    let owner = bacnet_objects::database::AuditOwnership::for_source(
        oid(ObjectType::DEVICE, 123),
        selected(),
    );
    source_reporter::install(
        &mut object,
        &owner,
        bacnet_types::protocol_revision::ProtocolRevision::HIGHEST,
    )
    .unwrap();
    let value = PropertyValue::Enumerated(AuditLevel::AUDIT_ALL.to_raw());
    object
        .audit_policy_mut()
        .and_then(|policy| policy.policy_authority())
        .unwrap()
        .prepare(PropertyIdentifier::AUDIT_LEVEL, None, &value, None)
        .unwrap()
        .unwrap();
    assert_eq!(
        object
            .audit_policy()
            .map(|policy| policy.object_policy())
            .unwrap_or_default()
            .level,
        Some(AuditLevel::NONE)
    );
    object
        .audit_policy_mut()
        .and_then(|policy| policy.policy_authority())
        .unwrap()
        .prepare(PropertyIdentifier::AUDIT_LEVEL, None, &value, None)
        .unwrap()
        .unwrap()
        .commit();
    assert_eq!(
        object
            .audit_policy()
            .map(|policy| policy.object_policy())
            .unwrap_or_default()
            .level,
        Some(AuditLevel::AUDIT_ALL)
    );
}
