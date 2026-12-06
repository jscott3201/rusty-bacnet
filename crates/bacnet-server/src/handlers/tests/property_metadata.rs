use super::*;

mod access_identity;
mod access_topology;
mod accumulator;
mod audit_log;
mod averaging;
mod calendar;
mod channel;
mod color;
mod command;
mod device;
mod elevator;
mod event_enrollment;
mod file;
mod group;
mod life_safety;
mod lighting;
mod load_control;
mod log;
mod network_port;
mod notification_class;
mod schedule;
mod timer;
mod value_units;

use bacnet_objects::audit::AuditReporterObject;
use bacnet_objects::binary::{BinaryInputObject, BinaryOutputObject, BinaryValueObject};
use bacnet_objects::event_enrollment::{AlertEnrollmentObject, EventEnrollmentObject};
use bacnet_objects::value_types::TimeValueObject;
use bacnet_services::rpm::ReadPropertyMultipleACK;
use bacnet_types::constructed::{PropertyReference, ReadAccessSpecification};

fn make_metadata_db() -> ObjectDatabase {
    let mut db = ObjectDatabase::new();
    db.add(Box::new(TimeValueObject::new(1, "TV-1").unwrap()))
        .unwrap();
    db.add(Box::new(BinaryInputObject::new(1, "BI-1").unwrap()))
        .unwrap();
    db.add(Box::new(
        EventEnrollmentObject::new(1, "EE-1", EventType::CHANGE_OF_BITSTRING).unwrap(),
    ))
    .unwrap();
    let alert_source = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap();
    db.add(Box::new(
        AlertEnrollmentObject::new(1, "AE-1", alert_source).unwrap(),
    ))
    .unwrap();
    db.add(Box::new(AuditReporterObject::new(1, "AR-1").unwrap()))
        .unwrap();
    db
}

fn rpm_property_ids(
    db: &ObjectDatabase,
    object_identifier: ObjectIdentifier,
    selector: PropertyIdentifier,
) -> Vec<PropertyIdentifier> {
    let request = ReadPropertyMultipleRequest {
        list_of_read_access_specs: vec![ReadAccessSpecification {
            object_identifier,
            list_of_property_references: vec![PropertyReference {
                property_identifier: selector,
                property_array_index: None,
            }],
        }],
    };
    let mut request_bytes = BytesMut::new();
    request.encode(&mut request_bytes).unwrap();

    let mut response_bytes = BytesMut::new();
    handle_read_property_multiple(db, &request_bytes, &mut response_bytes).unwrap();
    let ack =
        ReadPropertyMultipleACK::decode(&bytes::Bytes::copy_from_slice(&response_bytes)).unwrap();
    let results = &ack.list_of_read_access_results[0].list_of_results;
    for result in results {
        // A log's Log_Buffer is present, but only ReadRange (and, for an
        // Audit Log, AuditLogQuery) reads it (Clauses 12.25.14, 12.27.13,
        // 12.30.19 and 12.64.10), so a selector naming it carries an inline
        // READ_ACCESS_DENIED (Clause 15.7.3.1.2).
        if matches!(
            object_identifier.object_type(),
            ObjectType::AUDIT_LOG
                | ObjectType::EVENT_LOG
                | ObjectType::TREND_LOG
                | ObjectType::TREND_LOG_MULTIPLE
        ) && result.property_identifier == PropertyIdentifier::LOG_BUFFER
        {
            assert_eq!(
                result.error,
                Some((ErrorClass::PROPERTY, ErrorCode::READ_ACCESS_DENIED))
            );
            assert!(result.property_value.is_none());
            continue;
        }
        assert!(
            result.error.is_none(),
            "RPM {selector:?} returned an inline error for {:?}: {:?}",
            result.property_identifier,
            result.error
        );
        assert!(
            result.property_value.is_some(),
            "RPM {selector:?} omitted encoded value for {:?}",
            result.property_identifier
        );
    }
    results
        .iter()
        .map(|result| result.property_identifier)
        .collect()
}

pub(super) fn assert_rpm_selector_bytes(
    db: &ObjectDatabase,
    oid: ObjectIdentifier,
    selector: PropertyIdentifier,
    expected: &[PropertyIdentifier],
) {
    assert_eq!(rpm_property_ids(db, oid, selector), expected);
    let encode_request = |properties: &[PropertyIdentifier]| {
        let request = ReadPropertyMultipleRequest {
            list_of_read_access_specs: vec![ReadAccessSpecification {
                object_identifier: oid,
                list_of_property_references: properties
                    .iter()
                    .map(|&property_identifier| PropertyReference {
                        property_identifier,
                        property_array_index: None,
                    })
                    .collect(),
            }],
        };
        let mut bytes = BytesMut::new();
        request.encode(&mut bytes).unwrap();
        bytes
    };
    let request_bytes = encode_request(&[selector]);
    let mut legacy = BytesMut::new();
    handle_read_property_multiple(db, &request_bytes, &mut legacy).unwrap();
    // Explicit reads independently check selector expansion and encoded values.
    let mut explicit_ack = BytesMut::new();
    handle_read_property_multiple(db, &encode_request(expected), &mut explicit_ack).unwrap();
    assert_eq!(legacy, explicit_ack);
    let mut bounded = BytesMut::new();
    let budget = bacnet_device_core::read::ReadPropertyMultipleBudget {
        max_result_elements: expected.len()
            + group_member_rows(db, oid, expected.iter().map(|&p| (p, None))),
        max_service_ack_bytes: legacy.len(),
    };
    super::super::rpm_budget::handle_rpm_budgeted(db, &request_bytes, &mut bounded, budget)
        .unwrap();
    assert_eq!(bounded, legacy, "{oid:?} {selector:?}");
    let mut prefix = BytesMut::from(&b"prefix"[..]);
    assert!(matches!(
        super::super::rpm_budget::handle_rpm_budgeted(
            db,
            &request_bytes,
            &mut prefix,
            bacnet_device_core::read::ReadPropertyMultipleBudget {
                max_result_elements: budget.max_result_elements - 1,
                ..budget
            }
        ),
        Err(bacnet_device_core::read::ReadFailure::Work)
    ));
    assert_eq!(&prefix[..], b"prefix");
    assert!(matches!(
        super::super::rpm_budget::handle_rpm_budgeted(
            db,
            &request_bytes,
            &mut prefix,
            bacnet_device_core::read::ReadPropertyMultipleBudget {
                max_service_ack_bytes: legacy.len() - 1,
                ..budget
            }
        ),
        Err(bacnet_device_core::read::ReadFailure::Bytes)
    ));
    assert_eq!(&prefix[..], b"prefix");
}

#[test]
fn rpm_metadata_selectors_are_exact_for_time_value() {
    let db = make_metadata_db();
    let oid = ObjectIdentifier::new(ObjectType::TIME_VALUE, 1).unwrap();

    assert_eq!(
        rpm_property_ids(&db, oid, PropertyIdentifier::ALL),
        vec![
            PropertyIdentifier::OBJECT_IDENTIFIER,
            PropertyIdentifier::OBJECT_NAME,
            PropertyIdentifier::DESCRIPTION,
            PropertyIdentifier::OBJECT_TYPE,
            PropertyIdentifier::PRESENT_VALUE,
            PropertyIdentifier::STATUS_FLAGS,
            PropertyIdentifier::OUT_OF_SERVICE,
            PropertyIdentifier::RELIABILITY,
            PropertyIdentifier::PRIORITY_ARRAY,
            PropertyIdentifier::RELINQUISH_DEFAULT,
            PropertyIdentifier::CURRENT_COMMAND_PRIORITY,
        ]
    );
    // A commandable Value requires its command rows (#2959).
    assert_eq!(
        rpm_property_ids(&db, oid, PropertyIdentifier::REQUIRED),
        vec![
            PropertyIdentifier::OBJECT_IDENTIFIER,
            PropertyIdentifier::OBJECT_NAME,
            PropertyIdentifier::OBJECT_TYPE,
            PropertyIdentifier::PRESENT_VALUE,
            PropertyIdentifier::STATUS_FLAGS,
            PropertyIdentifier::PRIORITY_ARRAY,
            PropertyIdentifier::RELINQUISH_DEFAULT,
            PropertyIdentifier::CURRENT_COMMAND_PRIORITY,
        ]
    );
    assert_eq!(
        rpm_property_ids(&db, oid, PropertyIdentifier::OPTIONAL),
        vec![
            PropertyIdentifier::DESCRIPTION,
            PropertyIdentifier::OUT_OF_SERVICE,
            PropertyIdentifier::RELIABILITY,
        ]
    );
}

#[test]
fn rpm_metadata_selectors_are_exact_for_binary_input() {
    let db = make_metadata_db();
    let oid = ObjectIdentifier::new(ObjectType::BINARY_INPUT, 1).unwrap();

    assert_eq!(
        rpm_property_ids(&db, oid, PropertyIdentifier::ALL),
        vec![
            PropertyIdentifier::OBJECT_IDENTIFIER,
            PropertyIdentifier::OBJECT_NAME,
            PropertyIdentifier::DESCRIPTION,
            PropertyIdentifier::OBJECT_TYPE,
            PropertyIdentifier::PRESENT_VALUE,
            PropertyIdentifier::STATUS_FLAGS,
            PropertyIdentifier::EVENT_STATE,
            PropertyIdentifier::EVENT_DETECTION_ENABLE,
            PropertyIdentifier::EVENT_ENABLE,
            PropertyIdentifier::TIME_DELAY,
            PropertyIdentifier::TIME_DELAY_NORMAL,
            PropertyIdentifier::NOTIFY_TYPE,
            PropertyIdentifier::NOTIFICATION_CLASS,
            PropertyIdentifier::ACKED_TRANSITIONS,
            PropertyIdentifier::EVENT_TIME_STAMPS,
            PropertyIdentifier::EVENT_MESSAGE_TEXTS,
            PropertyIdentifier::EVENT_MESSAGE_TEXTS_CONFIG,
            PropertyIdentifier::EVENT_ALGORITHM_INHIBIT_REF,
            PropertyIdentifier::EVENT_ALGORITHM_INHIBIT,
            PropertyIdentifier::OUT_OF_SERVICE,
            PropertyIdentifier::POLARITY,
            PropertyIdentifier::RELIABILITY,
            PropertyIdentifier::RELIABILITY_EVALUATION_INHIBIT,
            PropertyIdentifier::ACTIVE_TEXT,
            PropertyIdentifier::INACTIVE_TEXT,
            PropertyIdentifier::ALARM_VALUE,
        ]
    );
    assert_eq!(
        rpm_property_ids(&db, oid, PropertyIdentifier::REQUIRED),
        vec![
            PropertyIdentifier::OBJECT_IDENTIFIER,
            PropertyIdentifier::OBJECT_NAME,
            PropertyIdentifier::OBJECT_TYPE,
            PropertyIdentifier::PRESENT_VALUE,
            PropertyIdentifier::STATUS_FLAGS,
            PropertyIdentifier::EVENT_STATE,
            // Table 12-6 footnote 5 requires these of a Binary Input that
            // reports intrinsically (#1485).
            PropertyIdentifier::EVENT_DETECTION_ENABLE,
            PropertyIdentifier::EVENT_ENABLE,
            PropertyIdentifier::TIME_DELAY,
            PropertyIdentifier::NOTIFY_TYPE,
            PropertyIdentifier::NOTIFICATION_CLASS,
            PropertyIdentifier::ACKED_TRANSITIONS,
            PropertyIdentifier::EVENT_TIME_STAMPS,
            PropertyIdentifier::OUT_OF_SERVICE,
            PropertyIdentifier::POLARITY,
            PropertyIdentifier::ALARM_VALUE,
        ]
    );
    assert_eq!(
        rpm_property_ids(&db, oid, PropertyIdentifier::OPTIONAL),
        vec![
            PropertyIdentifier::DESCRIPTION,
            // Footnote 7 alone only permits these two.
            PropertyIdentifier::TIME_DELAY_NORMAL,
            PropertyIdentifier::EVENT_MESSAGE_TEXTS,
            PropertyIdentifier::EVENT_MESSAGE_TEXTS_CONFIG,
            PropertyIdentifier::EVENT_ALGORITHM_INHIBIT_REF,
            PropertyIdentifier::EVENT_ALGORITHM_INHIBIT,
            PropertyIdentifier::RELIABILITY,
            PropertyIdentifier::RELIABILITY_EVALUATION_INHIBIT,
            PropertyIdentifier::ACTIVE_TEXT,
            PropertyIdentifier::INACTIVE_TEXT,
        ]
    );
}

#[test]
fn rpm_metadata_selectors_are_exact_for_audit_reporter() {
    let db = make_metadata_db();
    let oid = ObjectIdentifier::new(ObjectType::AUDIT_REPORTER, 1).unwrap();

    assert_eq!(
        rpm_property_ids(&db, oid, PropertyIdentifier::ALL),
        vec![
            PropertyIdentifier::OBJECT_IDENTIFIER,
            PropertyIdentifier::OBJECT_NAME,
            PropertyIdentifier::OBJECT_TYPE,
            PropertyIdentifier::DESCRIPTION,
            PropertyIdentifier::STATUS_FLAGS,
            PropertyIdentifier::RELIABILITY,
            PropertyIdentifier::EVENT_STATE,
            PropertyIdentifier::AUDIT_LEVEL,
            PropertyIdentifier::AUDIT_SOURCE_REPORTER,
            PropertyIdentifier::AUDITABLE_OPERATIONS,
            PropertyIdentifier::AUDIT_PRIORITY_FILTER,
            PropertyIdentifier::ISSUE_CONFIRMED_NOTIFICATIONS,
        ]
    );
    assert_eq!(
        rpm_property_ids(&db, oid, PropertyIdentifier::REQUIRED),
        vec![
            PropertyIdentifier::OBJECT_IDENTIFIER,
            PropertyIdentifier::OBJECT_NAME,
            PropertyIdentifier::OBJECT_TYPE,
            PropertyIdentifier::STATUS_FLAGS,
            PropertyIdentifier::RELIABILITY,
            PropertyIdentifier::EVENT_STATE,
            PropertyIdentifier::AUDIT_LEVEL,
            PropertyIdentifier::AUDIT_SOURCE_REPORTER,
            PropertyIdentifier::AUDITABLE_OPERATIONS,
            PropertyIdentifier::AUDIT_PRIORITY_FILTER,
            PropertyIdentifier::ISSUE_CONFIRMED_NOTIFICATIONS,
        ]
    );
    assert_eq!(
        rpm_property_ids(&db, oid, PropertyIdentifier::OPTIONAL),
        vec![PropertyIdentifier::DESCRIPTION]
    );
}

#[test]
fn rpm_metadata_analog_required_optional_and_budgeted_bytes_agree() {
    use PropertyIdentifier as P;
    use bacnet_objects::analog::{AnalogInputObject, AnalogOutputObject, AnalogValueObject};
    use bacnet_objects::traits::BACnetObject;
    use bacnet_types::enums::EngineeringUnits;

    let required = vec![
        P::OBJECT_IDENTIFIER,
        P::OBJECT_NAME,
        P::OBJECT_TYPE,
        P::PRESENT_VALUE,
        P::STATUS_FLAGS,
        P::EVENT_STATE,
        P::OUT_OF_SERVICE,
        P::UNITS,
    ];
    // Tables 12-2, 12-3 and 12-4 require these of an analog object that
    // reports intrinsically (#1485).
    let intrinsic = [
        P::EVENT_DETECTION_ENABLE,
        P::HIGH_LIMIT,
        P::LOW_LIMIT,
        P::DEADBAND,
        P::LIMIT_ENABLE,
        P::EVENT_ENABLE,
        P::NOTIFY_TYPE,
        P::NOTIFICATION_CLASS,
        P::TIME_DELAY,
        P::ACKED_TRANSITIONS,
        P::EVENT_TIME_STAMPS,
    ];
    // COV_Increment isn't here: these objects report COV, which makes it
    // required (Tables 12-2 and 12-4 footnote 2, 12-3 footnote 1, #2193).
    let optional = vec![
        P::DESCRIPTION,
        P::TIME_DELAY_NORMAL,
        P::RELIABILITY,
        P::RELIABILITY_EVALUATION_INHIBIT,
        P::EVENT_MESSAGE_TEXTS,
        P::EVENT_MESSAGE_TEXTS_CONFIG,
        P::EVENT_ALGORITHM_INHIBIT_REF,
        P::EVENT_ALGORITHM_INHIBIT,
    ];
    for configuration in 0..8 {
        let mut ai = AnalogInputObject::new(1, "AI-1", EngineeringUnits::DEGREES_CELSIUS).unwrap();
        let mut av = AnalogValueObject::new(1, "AV-1", EngineeringUnits::DEGREES_CELSIUS).unwrap();
        let mut ao = AnalogOutputObject::new(1, "AO-1", EngineeringUnits::DEGREES_CELSIUS).unwrap();
        if configuration & 1 != 0 {
            ai.configure_fault_out_of_range(-10.0, 100.0).unwrap();
            av.configure_fault_out_of_range(-10.0, 100.0).unwrap();
        }
        macro_rules! bounds {
            ($object:ident) => {
                if configuration & 2 != 0 {
                    $object.set_min_pres_value(-20.0);
                }
                if configuration & 4 != 0 {
                    $object.set_max_pres_value(120.0);
                }
            };
        }
        bounds!(ai);
        bounds!(av);
        bounds!(ao);
        let objects: [Box<dyn BACnetObject>; 3] = [Box::new(ai), Box::new(av), Box::new(ao)];
        for object in objects {
            let oid = object.object_identifier();
            let kind = oid.object_type();
            let mut requires = required.clone();
            requires.extend(intrinsic);
            requires.push(P::COV_INCREMENT);
            let mut expected_optional = optional.clone();
            let commandable = [
                P::PRIORITY_ARRAY,
                P::RELINQUISH_DEFAULT,
                P::CURRENT_COMMAND_PRIORITY,
            ];
            // A commandable Value requires the command rows as an Output
            // does, and FAULT_OUT_OF_RANGE its limits (#2959).
            if kind != ObjectType::ANALOG_INPUT {
                requires.extend(commandable);
                requires.extend([P::VALUE_SOURCE, P::VALUE_SOURCE_ARRAY, P::LAST_COMMAND_TIME]);
            }
            if configuration & 1 != 0 && kind != ObjectType::ANALOG_OUTPUT {
                requires.extend([P::FAULT_HIGH_LIMIT, P::FAULT_LOW_LIMIT]);
            }
            if configuration & 2 != 0 {
                expected_optional.push(P::MIN_PRES_VALUE);
            }
            if configuration & 4 != 0 {
                expected_optional.push(P::MAX_PRES_VALUE);
            }
            let metadata = object.property_metadata().into_owned();
            let ids = metadata.iter().map(|row| row.property_identifier);
            let all: Vec<_> = ids.filter(|&p| p != P::PROPERTY_LIST).collect();
            // RPM lists the required rows in metadata order.
            let expected_required: Vec<_> = all
                .iter()
                .copied()
                .filter(|p| requires.contains(p))
                .collect();
            let mut db = ObjectDatabase::new();
            db.add(object).unwrap();

            for (selector, expected) in [
                (P::REQUIRED, &expected_required),
                (P::OPTIONAL, &expected_optional),
                (P::ALL, &all),
            ] {
                assert_eq!(rpm_property_ids(&db, oid, selector), *expected);
                let projected: Vec<_> = metadata
                    .iter()
                    .filter_map(|row| {
                        let selected = row.property_identifier != P::PROPERTY_LIST
                            && match selector {
                                P::REQUIRED => row.is_required(),
                                P::OPTIONAL => !row.is_required(),
                                _ => true,
                            };
                        selected.then_some(row.property_identifier)
                    })
                    .collect();
                assert_eq!(projected, *expected);

                assert_rpm_selector_bytes(&db, oid, selector, expected);
            }
        }
    }
}

/// The event rows the binary and multi-state tables require of an object
/// that reports intrinsically, besides its watched or fed-back value (#1485).
const INTRINSIC_REQUIRED: [PropertyIdentifier; 7] = [
    PropertyIdentifier::EVENT_DETECTION_ENABLE,
    PropertyIdentifier::EVENT_ENABLE,
    PropertyIdentifier::TIME_DELAY,
    PropertyIdentifier::NOTIFY_TYPE,
    PropertyIdentifier::NOTIFICATION_CLASS,
    PropertyIdentifier::ACKED_TRANSITIONS,
    PropertyIdentifier::EVENT_TIME_STAMPS,
];

#[test]
fn rpm_metadata_binary_required_optional_and_budgeted_bytes_agree() {
    use PropertyIdentifier as P;
    use bacnet_objects::traits::BACnetObject;
    use bacnet_types::primitives::PropertyValue;

    let base = [
        P::OBJECT_IDENTIFIER,
        P::OBJECT_NAME,
        P::DESCRIPTION,
        P::OBJECT_TYPE,
        P::PRESENT_VALUE,
        P::STATUS_FLAGS,
        P::EVENT_STATE,
        P::EVENT_DETECTION_ENABLE,
        P::EVENT_ENABLE,
        P::TIME_DELAY,
        P::TIME_DELAY_NORMAL,
        P::NOTIFY_TYPE,
        P::NOTIFICATION_CLASS,
        P::ACKED_TRANSITIONS,
        P::EVENT_TIME_STAMPS,
        P::EVENT_MESSAGE_TEXTS,
        P::EVENT_MESSAGE_TEXTS_CONFIG,
        P::EVENT_ALGORITHM_INHIBIT_REF,
        P::EVENT_ALGORITHM_INHIBIT,
        P::OUT_OF_SERVICE,
        P::PRIORITY_ARRAY,
        P::RELINQUISH_DEFAULT,
        P::CURRENT_COMMAND_PRIORITY,
        P::RELIABILITY,
        P::RELIABILITY_EVALUATION_INHIBIT,
        P::ACTIVE_TEXT,
        P::INACTIVE_TEXT,
    ];
    for out_of_service in [false, true] {
        for detection_enabled in [false, true] {
            let objects: [Box<dyn BACnetObject>; 2] = [
                Box::new(BinaryValueObject::new(1, "BV-1").unwrap()),
                Box::new(BinaryOutputObject::new(1, "BO-1").unwrap()),
            ];
            for mut object in objects {
                let oid = object.object_identifier();
                let mut all = base.to_vec();
                let mut requires = vec![
                    P::OBJECT_IDENTIFIER,
                    P::OBJECT_NAME,
                    P::OBJECT_TYPE,
                    P::PRESENT_VALUE,
                    P::STATUS_FLAGS,
                    P::EVENT_STATE,
                    P::OUT_OF_SERVICE,
                ];
                requires.extend(INTRINSIC_REQUIRED);
                // Both are commandable, which requires the command rows
                // (#2959).
                requires.extend([
                    P::PRIORITY_ARRAY,
                    P::RELINQUISH_DEFAULT,
                    P::CURRENT_COMMAND_PRIORITY,
                ]);
                if oid.object_type() == ObjectType::BINARY_OUTPUT {
                    all.insert(23, P::POLARITY);
                    all.insert(5, P::FEEDBACK_VALUE);
                    requires.extend([P::POLARITY, P::FEEDBACK_VALUE]);
                } else {
                    all.push(P::ALARM_VALUE);
                    requires.push(P::ALARM_VALUE);
                }
                all.extend([P::VALUE_SOURCE, P::VALUE_SOURCE_ARRAY, P::LAST_COMMAND_TIME]);
                requires.extend([P::VALUE_SOURCE, P::VALUE_SOURCE_ARRAY, P::LAST_COMMAND_TIME]);
                let required: Vec<_> = all
                    .iter()
                    .copied()
                    .filter(|p| requires.contains(p))
                    .collect();
                let optional: Vec<_> = all
                    .iter()
                    .copied()
                    .filter(|p| !required.contains(p))
                    .collect();
                for (p, enabled) in [
                    (P::OUT_OF_SERVICE, out_of_service),
                    (P::EVENT_DETECTION_ENABLE, detection_enabled),
                ] {
                    object
                        .write_property_from(
                            p,
                            None,
                            PropertyValue::Boolean(enabled),
                            None,
                            &crate::command_source::test_origin(),
                        )
                        .unwrap();
                }
                object
                    .write_property_from(
                        P::PRESENT_VALUE,
                        None,
                        PropertyValue::Enumerated(1),
                        Some(8),
                        &crate::command_source::test_origin(),
                    )
                    .unwrap();
                let mut db = ObjectDatabase::new();
                db.add(object).unwrap();
                for (selector, expected) in [
                    (P::ALL, all.as_slice()),
                    (P::REQUIRED, required.as_slice()),
                    (P::OPTIONAL, optional.as_slice()),
                    (P::PROPERTY_LIST, &[P::PROPERTY_LIST]),
                ] {
                    assert_rpm_selector_bytes(&db, oid, selector, expected);
                }
            }
        }
    }
}

pub(super) fn multistate_objects() -> [Box<dyn bacnet_objects::traits::BACnetObject>; 3] {
    use bacnet_objects::multistate::{
        MultiStateInputObject, MultiStateOutputObject, MultiStateValueObject,
    };
    [
        Box::new(MultiStateInputObject::new(1, "MSI-1", 3).unwrap()),
        Box::new(MultiStateValueObject::new(1, "MSV-1", 3).unwrap()),
        Box::new(MultiStateOutputObject::new(1, "MSO-1", 3).unwrap()),
    ]
}

#[test]
fn rpm_metadata_multistate_required_optional_and_budgeted_bytes_agree() {
    use PropertyIdentifier as P;
    use bacnet_types::primitives::PropertyValue;
    let base = [
        P::OBJECT_IDENTIFIER,
        P::OBJECT_NAME,
        P::DESCRIPTION,
        P::OBJECT_TYPE,
        P::PRESENT_VALUE,
        P::STATUS_FLAGS,
        P::EVENT_STATE,
        P::EVENT_DETECTION_ENABLE,
        P::EVENT_ENABLE,
        P::TIME_DELAY,
        P::TIME_DELAY_NORMAL,
        P::NOTIFY_TYPE,
        P::NOTIFICATION_CLASS,
        P::ACKED_TRANSITIONS,
        P::EVENT_TIME_STAMPS,
        P::EVENT_MESSAGE_TEXTS,
        P::EVENT_MESSAGE_TEXTS_CONFIG,
        P::EVENT_ALGORITHM_INHIBIT_REF,
        P::EVENT_ALGORITHM_INHIBIT,
        P::OUT_OF_SERVICE,
        P::NUMBER_OF_STATES,
        P::RELIABILITY,
        P::RELIABILITY_EVALUATION_INHIBIT,
        P::STATE_TEXT,
    ];
    for enabled in [false, true] {
        for mut object in multistate_objects() {
            let oid = object.object_identifier();
            let kind = oid.object_type();
            let mut all = base.to_vec();
            let mut requires = vec![
                P::OBJECT_IDENTIFIER,
                P::OBJECT_NAME,
                P::OBJECT_TYPE,
                P::PRESENT_VALUE,
                P::STATUS_FLAGS,
                P::EVENT_STATE,
                P::OUT_OF_SERVICE,
                P::NUMBER_OF_STATES,
            ];
            requires.extend(INTRINSIC_REQUIRED);
            let commands = [
                P::PRIORITY_ARRAY,
                P::RELINQUISH_DEFAULT,
                P::CURRENT_COMMAND_PRIORITY,
            ];
            // Required on a commandable Value as on an Output (#2959).
            if kind != ObjectType::MULTI_STATE_INPUT {
                all.splice(21..21, commands);
                requires.extend(commands);
            }
            if kind == ObjectType::MULTI_STATE_OUTPUT {
                all.insert(5, P::FEEDBACK_VALUE);
                requires.push(P::FEEDBACK_VALUE);
            } else {
                all.push(P::ALARM_VALUES);
                requires.push(P::ALARM_VALUES);
                object
                    .write_property(
                        P::ALARM_VALUES,
                        None,
                        PropertyValue::List(vec![PropertyValue::Unsigned(2); 1024]),
                        None,
                    )
                    .unwrap();
            }
            if kind != ObjectType::MULTI_STATE_INPUT {
                all.extend([P::VALUE_SOURCE, P::VALUE_SOURCE_ARRAY, P::LAST_COMMAND_TIME]);
                requires.extend([P::VALUE_SOURCE, P::VALUE_SOURCE_ARRAY, P::LAST_COMMAND_TIME]);
            }
            let required: Vec<_> = all
                .iter()
                .copied()
                .filter(|p| requires.contains(p))
                .collect();
            let optional: Vec<_> = all
                .iter()
                .copied()
                .filter(|p| !required.contains(p))
                .collect();
            object
                .write_property(
                    P::EVENT_DETECTION_ENABLE,
                    None,
                    PropertyValue::Boolean(enabled),
                    None,
                )
                .unwrap();
            object
                .write_property(
                    P::STATE_TEXT,
                    Some(2),
                    PropertyValue::CharacterString("long label".repeat(100)),
                    None,
                )
                .unwrap();
            let mut db = ObjectDatabase::new();
            db.add(object).unwrap();
            for (selector, expected) in [
                (P::ALL, all.as_slice()),
                (P::REQUIRED, required.as_slice()),
                (P::OPTIONAL, optional.as_slice()),
                (P::PROPERTY_LIST, &[P::PROPERTY_LIST]),
            ] {
                assert_rpm_selector_bytes(&db, oid, selector, expected);
            }
        }
    }
}
