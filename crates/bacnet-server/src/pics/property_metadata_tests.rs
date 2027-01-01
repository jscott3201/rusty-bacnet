use bacnet_objects::{
    analog::{AnalogInputObject, AnalogOutputObject, AnalogValueObject},
    audit::AuditReporterObject,
    binary::{BinaryInputObject, BinaryOutputObject, BinaryValueObject},
    device::DeviceObject,
    event_enrollment::{AlertEnrollmentObject, EventEnrollmentObject},
    multistate::{MultiStateInputObject, MultiStateOutputObject, MultiStateValueObject},
    staging::{StagingConfig, StagingObject},
    value_types::TimeValueObject,
};
use bacnet_types::constructed::BACnetStageLimitValue;
use bacnet_types::enums::{EngineeringUnits, EventType, ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;

use super::*;

mod access_identity;
mod access_topology;
mod accumulator;
mod audit_log;
mod audit_reporter;
mod averaging;
mod channel;
mod color;
mod command;
mod elevator;
mod group;
mod life_safety;
mod lighting;
mod load_control;
mod loop_program;
mod network_port;
mod schedule;
mod tags_profile;
mod timer;
mod value_source;

/// Expected (identifier, optional, writable) row for one property.
type PropertyRow = (PropertyIdentifier, bool, bool);

/// Constructor for a fresh object of a type, paired with that type.
type FreshObject = fn() -> (Box<dyn bacnet_objects::traits::BACnetObject>, ObjectType);

// Expected fixtures retain readable declaration order while the PICS contract
// orders every type's output by raw property ID, including single instances.
fn sorted_rows(rows: &[PropertyRow]) -> Vec<PropertyRow> {
    let mut rows = rows.to_vec();
    rows.sort_by_key(|row| row.0.to_raw());
    rows
}
fn sorted_required(properties: &[PropertyIdentifier]) -> Vec<PropertyIdentifier> {
    let mut properties = properties.to_vec();
    properties.sort_by_key(|property| property.to_raw());
    properties
}

fn property_support(
    pics: &Pics,
    object_type: ObjectType,
    property_id: PropertyIdentifier,
) -> &PropertySupport {
    pics.supported_object_types
        .iter()
        .find(|support| support.object_type == object_type)
        .and_then(|support| {
            support
                .supported_properties
                .iter()
                .find(|property| property.property_id == property_id)
        })
        .expect("property should be in the PICS list")
}

#[test]
fn pics_projects_migrated_property_metadata() {
    let mut db = ObjectDatabase::new();
    db.add(Box::new(DeviceObject::new(Default::default()).unwrap()))
        .unwrap();
    db.add(Box::new(TimeValueObject::new(1, "tv-1").unwrap()))
        .unwrap();
    db.add(Box::new(BinaryInputObject::new(1, "bi-1").unwrap()))
        .unwrap();
    db.add(Box::new(
        EventEnrollmentObject::new(1, "ee-1", EventType::CHANGE_OF_BITSTRING).unwrap(),
    ))
    .unwrap();
    let alert_source = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap();
    db.add(Box::new(
        AlertEnrollmentObject::new(1, "ae-1", alert_source).unwrap(),
    ))
    .unwrap();
    db.add(Box::new(
        StagingObject::new(
            1,
            "stg-1",
            StagingConfig {
                present_value: 0.0,
                min_present_value: -1.0,
                units: EngineeringUnits::DEGREES_CELSIUS,
                priority_for_writing: 8,
                stages: vec![
                    BACnetStageLimitValue {
                        limit: 1.0,
                        values: vec![],
                        deadband: 0.0,
                    },
                    BACnetStageLimitValue {
                        limit: 2.0,
                        values: vec![],
                        deadband: 0.0,
                    },
                ],
                target_references: vec![],
                stage_names: Some(vec!["Low".into(), "High".into()]),
            },
        )
        .unwrap(),
    ))
    .unwrap();
    let pics = generate_pics(&db, &ServerConfig::default(), &PicsConfig::default())
        .instance_types_only(&db);

    for (object_type, property_id, optional, writable) in [
        (
            ObjectType::TIME_VALUE,
            PropertyIdentifier::PRESENT_VALUE,
            false,
            true,
        ),
        // Required of a commandable Value (#2959).
        (
            ObjectType::TIME_VALUE,
            PropertyIdentifier::PRIORITY_ARRAY,
            false,
            false,
        ),
        (
            ObjectType::TIME_VALUE,
            PropertyIdentifier::STATUS_FLAGS,
            false,
            false,
        ),
        (
            ObjectType::BINARY_INPUT,
            PropertyIdentifier::EVENT_STATE,
            false,
            false,
        ),
        (
            ObjectType::BINARY_INPUT,
            PropertyIdentifier::PRESENT_VALUE,
            false,
            true,
        ),
        (
            ObjectType::BINARY_INPUT,
            PropertyIdentifier::RELIABILITY,
            true,
            true,
        ),
        // Table 12-6 requires Acked_Transitions of a Binary Input that
        // reports intrinsically, and only permits Event_Message_Texts (#1485).
        (
            ObjectType::BINARY_INPUT,
            PropertyIdentifier::ACKED_TRANSITIONS,
            false,
            false,
        ),
        (
            ObjectType::BINARY_INPUT,
            PropertyIdentifier::EVENT_MESSAGE_TEXTS,
            true,
            false,
        ),
        // Only permitted too, and writable (#1329).
        (
            ObjectType::BINARY_INPUT,
            PropertyIdentifier::EVENT_ALGORITHM_INHIBIT,
            true,
            true,
        ),
        (
            ObjectType::EVENT_ENROLLMENT,
            PropertyIdentifier::EVENT_TIME_STAMPS,
            false,
            false,
        ),
        (
            ObjectType::ALERT_ENROLLMENT,
            PropertyIdentifier::EVENT_TIME_STAMPS,
            false,
            false,
        ),
        (
            ObjectType::STAGING,
            PropertyIdentifier::PRESENT_VALUE,
            false,
            true,
        ),
        (
            ObjectType::STAGING,
            PropertyIdentifier::PRESENT_STAGE,
            false,
            false,
        ),
        (ObjectType::STAGING, PropertyIdentifier::STAGES, false, true),
        (
            ObjectType::STAGING,
            PropertyIdentifier::STAGE_NAMES,
            true,
            true,
        ),
        (
            ObjectType::STAGING,
            PropertyIdentifier::TARGET_REFERENCES,
            false,
            true,
        ),
        (
            ObjectType::STAGING,
            PropertyIdentifier::RELIABILITY,
            false,
            true,
        ),
        (
            ObjectType::STAGING,
            PropertyIdentifier::PRIORITY_FOR_WRITING,
            false,
            true,
        ),
        (
            ObjectType::STAGING,
            PropertyIdentifier::MIN_PRES_VALUE,
            false,
            true,
        ),
        (
            ObjectType::STAGING,
            PropertyIdentifier::MAX_PRES_VALUE,
            false,
            false,
        ),
    ] {
        let support = property_support(&pics, object_type, property_id);
        assert_eq!(
            support.access.optional, optional,
            "{object_type:?} {property_id:?}"
        );
        assert_eq!(
            support.access.writable, writable,
            "{object_type:?} {property_id:?}"
        );
    }

    for object_type in [
        ObjectType::DEVICE,
        ObjectType::TIME_VALUE,
        ObjectType::BINARY_INPUT,
        ObjectType::EVENT_ENROLLMENT,
        ObjectType::ALERT_ENROLLMENT,
        ObjectType::STAGING,
    ] {
        let property_list = property_support(&pics, object_type, PropertyIdentifier::PROPERTY_LIST);
        assert!(!property_list.access.optional);
        assert!(!property_list.access.writable);
    }

    let alert = pics
        .supported_object_types
        .iter()
        .find(|support| support.object_type == ObjectType::ALERT_ENROLLMENT)
        .expect("Alert Enrollment support");
    let alert_rows: Vec<_> = alert
        .supported_properties
        .iter()
        .map(|property| {
            (
                property.property_id,
                property.access.optional,
                property.access.writable,
            )
        })
        .collect();
    assert_eq!(
        alert_rows,
        sorted_rows(&[
            (PropertyIdentifier::OBJECT_IDENTIFIER, false, false),
            (PropertyIdentifier::OBJECT_NAME, false, false),
            (PropertyIdentifier::DESCRIPTION, true, true),
            (PropertyIdentifier::OBJECT_TYPE, false, false),
            (PropertyIdentifier::PRESENT_VALUE, false, false),
            (PropertyIdentifier::EVENT_STATE, false, false),
            (PropertyIdentifier::EVENT_DETECTION_ENABLE, false, true,),
            (PropertyIdentifier::NOTIFICATION_CLASS, false, true),
            (PropertyIdentifier::EVENT_ENABLE, false, true),
            (PropertyIdentifier::ACKED_TRANSITIONS, false, false),
            (PropertyIdentifier::NOTIFY_TYPE, false, true),
            (PropertyIdentifier::EVENT_TIME_STAMPS, false, false),
            (PropertyIdentifier::EVENT_MESSAGE_TEXTS, true, false),
            (PropertyIdentifier::EVENT_MESSAGE_TEXTS_CONFIG, true, true),
            (PropertyIdentifier::EVENT_ALGORITHM_INHIBIT_REF, true, true),
            (PropertyIdentifier::EVENT_ALGORITHM_INHIBIT, true, true),
            (PropertyIdentifier::PROPERTY_LIST, false, false),
        ])
    );
}

#[test]
fn pics_audit_reporter_metadata_is_complete_and_exact() {
    let mut db = ObjectDatabase::new();
    db.add(Box::new(AuditReporterObject::new(1, "ar-1").unwrap()))
        .unwrap();
    let pics = generate_pics(&db, &ServerConfig::default(), &PicsConfig::default())
        .instance_types_only(&db);
    let reporter = pics
        .supported_object_types
        .iter()
        .find(|support| support.object_type == ObjectType::AUDIT_REPORTER)
        .expect("Audit Reporter support");
    let rows = reporter
        .supported_properties
        .iter()
        .map(|property| {
            (
                property.property_id,
                property.access.readable,
                property.access.optional,
                property.access.writable,
            )
        })
        .collect::<Vec<_>>();

    let mut expected = vec![
        (PropertyIdentifier::OBJECT_IDENTIFIER, true, false, false),
        (PropertyIdentifier::OBJECT_NAME, true, false, false),
        (PropertyIdentifier::OBJECT_TYPE, true, false, false),
        (PropertyIdentifier::DESCRIPTION, true, true, true),
        (PropertyIdentifier::STATUS_FLAGS, true, false, false),
        (PropertyIdentifier::RELIABILITY, true, false, false),
        (PropertyIdentifier::EVENT_STATE, true, false, false),
        (PropertyIdentifier::AUDIT_LEVEL, true, false, false),
        (
            PropertyIdentifier::AUDIT_SOURCE_REPORTER,
            true,
            false,
            false,
        ),
        (PropertyIdentifier::AUDITABLE_OPERATIONS, true, false, false),
        (
            PropertyIdentifier::AUDIT_PRIORITY_FILTER,
            true,
            false,
            false,
        ),
        (
            PropertyIdentifier::ISSUE_CONFIRMED_NOTIFICATIONS,
            true,
            false,
            false,
        ),
        (PropertyIdentifier::PROPERTY_LIST, true, false, false),
    ];
    expected.sort_by_key(|row| row.0.to_raw());
    assert_eq!(rows, expected);
}

#[test]
fn pics_analog_property_metadata_is_exact_for_each_configuration() {
    use PropertyIdentifier as P;
    use bacnet_objects::traits::BACnetObject;
    use bacnet_types::enums::EngineeringUnits;

    // Expected (identifier, optional, writable) rows, not generated from metadata.
    // The event rows Tables 12-2, 12-3 and 12-4 require of an intrinsic
    // reporter are not optional; Time_Delay_Normal and Event_Message_Texts,
    // which they only permit, are (#1485).
    let base = [
        (P::OBJECT_IDENTIFIER, false, false),
        (P::OBJECT_NAME, false, true),
        (P::DESCRIPTION, true, true),
        (P::OBJECT_TYPE, false, false),
        (P::PRESENT_VALUE, false, true),
        (P::STATUS_FLAGS, false, false),
        (P::EVENT_STATE, false, false),
        (P::EVENT_DETECTION_ENABLE, false, true),
        (P::OUT_OF_SERVICE, false, true),
        (P::UNITS, false, false),
        // Tables 12-2 and 12-4 footnote 2, 12-3 footnote 1 (#2193).
        (P::COV_INCREMENT, false, true),
        (P::HIGH_LIMIT, false, true),
        (P::LOW_LIMIT, false, true),
        (P::DEADBAND, false, true),
        (P::LIMIT_ENABLE, false, true),
        (P::EVENT_ENABLE, false, true),
        (P::NOTIFY_TYPE, false, true),
        (P::NOTIFICATION_CLASS, false, true),
        (P::TIME_DELAY, false, true),
        (P::TIME_DELAY_NORMAL, true, true),
        (P::RELIABILITY, true, true),
        (P::RELIABILITY_EVALUATION_INHIBIT, true, true),
        (P::ACKED_TRANSITIONS, false, false),
        (P::EVENT_TIME_STAMPS, false, false),
        (P::EVENT_MESSAGE_TEXTS, true, false),
        (P::EVENT_MESSAGE_TEXTS_CONFIG, true, true),
        (P::EVENT_ALGORITHM_INHIBIT_REF, true, true),
        (P::EVENT_ALGORITHM_INHIBIT, true, true),
        (P::PROPERTY_LIST, false, false),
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
            let kind = object.object_identifier().object_type();
            let mut expected = base.to_vec();
            // A commandable Value requires the three rows (#2959).
            if kind != ObjectType::ANALOG_INPUT {
                expected.splice(
                    10..10,
                    [
                        (P::PRIORITY_ARRAY, false, false),
                        (P::RELINQUISH_DEFAULT, false, true),
                        (P::CURRENT_COMMAND_PRIORITY, false, false),
                    ],
                );
            }
            // FAULT_OUT_OF_RANGE requires its limits (#2959).
            if configuration & 1 != 0 && kind != ObjectType::ANALOG_OUTPUT {
                expected.extend([
                    (P::FAULT_HIGH_LIMIT, false, false),
                    (P::FAULT_LOW_LIMIT, false, false),
                ]);
            }
            if configuration & 2 != 0 {
                expected.push((P::MIN_PRES_VALUE, true, false));
            }
            if configuration & 4 != 0 {
                expected.push((P::MAX_PRES_VALUE, true, false));
            }
            if kind != ObjectType::ANALOG_INPUT {
                expected.extend([
                    (P::VALUE_SOURCE, false, true),
                    (P::VALUE_SOURCE_ARRAY, false, false),
                    (P::LAST_COMMAND_TIME, false, false),
                ]);
            }
            let required: Vec<_> =
                bacnet_objects::property_metadata::required_properties(&object.property_metadata())
                    .collect();
            let mut db = ObjectDatabase::new();
            db.add(object).unwrap();
            let pics = generate_pics(&db, &ServerConfig::default(), &PicsConfig::default())
                .instance_types_only(&db);
            let support = &pics.supported_object_types[0];
            assert_eq!(support.object_type, kind);
            // Every analog type is createable since #2172.
            assert!(support.createable);
            let rows: Vec<_> = support
                .supported_properties
                .iter()
                .map(|row| {
                    assert!(row.access.readable);
                    (row.property_id, row.access.optional, row.access.writable)
                })
                .collect();
            assert_eq!(
                rows,
                sorted_rows(&expected),
                "configuration {configuration}"
            );
            assert_eq!(
                rows.iter()
                    .filter_map(|&(p, optional, _)| (!optional).then_some(p))
                    .collect::<Vec<_>>(),
                sorted_required(required.as_ref())
            );
        }
    }
}

#[test]
fn pics_binary_commandable_property_metadata_is_exact() {
    use PropertyIdentifier as P;
    use bacnet_objects::traits::BACnetObject;
    use bacnet_types::primitives::PropertyValue;

    // Independent (identifier, optional, writable) fixture in legacy order.
    // Tables 12-8 and 12-10 require the event rows of an intrinsic reporter
    // but Time_Delay_Normal and Event_Message_Texts (#1485).
    let base = [
        (P::OBJECT_IDENTIFIER, false, false),
        (P::OBJECT_NAME, false, true),
        (P::DESCRIPTION, true, true),
        (P::OBJECT_TYPE, false, false),
        (P::PRESENT_VALUE, false, true),
        (P::STATUS_FLAGS, false, false),
        (P::EVENT_STATE, false, false),
        (P::EVENT_DETECTION_ENABLE, false, true),
        (P::EVENT_ENABLE, false, true),
        (P::TIME_DELAY, false, true),
        (P::TIME_DELAY_NORMAL, true, true),
        (P::NOTIFY_TYPE, false, true),
        (P::NOTIFICATION_CLASS, false, true),
        (P::ACKED_TRANSITIONS, false, false),
        (P::EVENT_TIME_STAMPS, false, false),
        (P::EVENT_MESSAGE_TEXTS, true, false),
        (P::EVENT_MESSAGE_TEXTS_CONFIG, true, true),
        (P::EVENT_ALGORITHM_INHIBIT_REF, true, true),
        (P::EVENT_ALGORITHM_INHIBIT, true, true),
        (P::OUT_OF_SERVICE, false, true),
        (P::RELIABILITY, true, true),
        (P::RELIABILITY_EVALUATION_INHIBIT, true, true),
        (P::ACTIVE_TEXT, true, true),
        (P::INACTIVE_TEXT, true, true),
    ];
    for out_of_service in [false, true] {
        for detection_enabled in [false, true] {
            let objects: [Box<dyn BACnetObject>; 2] = [
                Box::new(BinaryValueObject::new(1, "BV-1").unwrap()),
                Box::new(BinaryOutputObject::new(1, "BO-1").unwrap()),
            ];
            for mut object in objects {
                let kind = object.object_identifier().object_type();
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
                let value = kind == ObjectType::BINARY_VALUE;
                let mut expected = base.to_vec();
                // Required on a commandable Value as on an Output (#2959).
                expected.splice(
                    17..17,
                    [
                        (P::PRIORITY_ARRAY, false, false),
                        (P::RELINQUISH_DEFAULT, false, true),
                        (P::CURRENT_COMMAND_PRIORITY, false, false),
                    ],
                );
                if value {
                    expected.push((P::ALARM_VALUE, false, true));
                } else {
                    expected.insert(20, (P::POLARITY, false, false));
                    expected.insert(5, (P::FEEDBACK_VALUE, false, true));
                }
                expected.extend([
                    (P::VALUE_SOURCE, false, true),
                    (P::VALUE_SOURCE_ARRAY, false, false),
                    (P::LAST_COMMAND_TIME, false, false),
                ]);
                expected.push((P::PROPERTY_LIST, false, false));
                let required: Vec<_> = bacnet_objects::property_metadata::required_properties(
                    &object.property_metadata(),
                )
                .collect();
                let mut db = ObjectDatabase::new();
                db.add(object).unwrap();
                let pics = generate_pics(&db, &ServerConfig::default(), &PicsConfig::default())
                    .instance_types_only(&db);
                assert_eq!(pics.supported_object_types.len(), 1);
                let support = &pics.supported_object_types[0];
                assert_eq!(support.object_type, kind);
                assert!(support.createable);
                let rows: Vec<_> = support
                    .supported_properties
                    .iter()
                    .map(|row| {
                        assert!(row.access.readable);
                        (row.property_id, row.access.optional, row.access.writable)
                    })
                    .collect();
                assert_eq!(
                    rows,
                    sorted_rows(&expected),
                    "{kind:?}, OOS={out_of_service}, detection={detection_enabled}"
                );
                assert_eq!(
                    rows.iter()
                        .filter_map(|&(p, optional, _)| (!optional).then_some(p))
                        .collect::<Vec<_>>(),
                    sorted_required(required.as_ref())
                );
            }
        }
    }
}

#[test]
fn pics_multistate_property_metadata_is_exact() {
    use PropertyIdentifier as P;
    use bacnet_objects::traits::BACnetObject;
    use bacnet_types::primitives::PropertyValue;

    let base = [
        (P::OBJECT_IDENTIFIER, false, false),
        (P::OBJECT_NAME, false, true),
        (P::DESCRIPTION, true, true),
        (P::OBJECT_TYPE, false, false),
        (P::PRESENT_VALUE, false, true),
        (P::STATUS_FLAGS, false, false),
        (P::EVENT_STATE, false, false),
        (P::EVENT_DETECTION_ENABLE, false, true),
        (P::EVENT_ENABLE, false, true),
        (P::TIME_DELAY, false, true),
        (P::TIME_DELAY_NORMAL, true, true),
        (P::NOTIFY_TYPE, false, true),
        (P::NOTIFICATION_CLASS, false, true),
        (P::ACKED_TRANSITIONS, false, false),
        (P::EVENT_TIME_STAMPS, false, false),
        (P::EVENT_MESSAGE_TEXTS, true, false),
        (P::EVENT_MESSAGE_TEXTS_CONFIG, true, true),
        (P::EVENT_ALGORITHM_INHIBIT_REF, true, true),
        (P::EVENT_ALGORITHM_INHIBIT, true, true),
        (P::OUT_OF_SERVICE, false, true),
        // A whole State_Text write resizes it, but it takes no write of its
        // own (#1443).
        (P::NUMBER_OF_STATES, false, false),
        (P::RELIABILITY, true, true),
        (P::RELIABILITY_EVALUATION_INHIBIT, true, true),
        (P::STATE_TEXT, true, true),
    ];
    for out_of_service in [false, true] {
        for detection_enabled in [false, true] {
            let objects: [Box<dyn BACnetObject>; 3] = [
                Box::new(MultiStateInputObject::new(1, "MSI-1", 3).unwrap()),
                Box::new(MultiStateValueObject::new(1, "MSV-1", 3).unwrap()),
                Box::new(MultiStateOutputObject::new(1, "MSO-1", 3).unwrap()),
            ];
            for mut object in objects {
                let kind = object.object_identifier().object_type();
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
                let mut expected = base.to_vec();
                // Required on a commandable Value as on an Output (#2959).
                if kind != ObjectType::MULTI_STATE_INPUT {
                    expected.splice(
                        18..18,
                        [
                            (P::PRIORITY_ARRAY, false, false),
                            (P::RELINQUISH_DEFAULT, false, true),
                            (P::CURRENT_COMMAND_PRIORITY, false, false),
                        ],
                    );
                }
                if kind == ObjectType::MULTI_STATE_OUTPUT {
                    expected.insert(5, (P::FEEDBACK_VALUE, false, true));
                } else {
                    expected.push((P::ALARM_VALUES, false, true));
                }
                if kind != ObjectType::MULTI_STATE_INPUT {
                    expected.extend([
                        (P::VALUE_SOURCE, false, true),
                        (P::VALUE_SOURCE_ARRAY, false, false),
                        (P::LAST_COMMAND_TIME, false, false),
                    ]);
                }
                expected.push((P::PROPERTY_LIST, false, false));
                let required: Vec<_> = bacnet_objects::property_metadata::required_properties(
                    &object.property_metadata(),
                )
                .collect();
                let mut db = ObjectDatabase::new();
                db.add(object).unwrap();
                let pics = generate_pics(&db, &ServerConfig::default(), &PicsConfig::default())
                    .instance_types_only(&db);
                assert_eq!(pics.supported_object_types.len(), 1);
                let support = &pics.supported_object_types[0];
                assert_eq!(support.object_type, kind);
                assert!(support.createable);
                let rows: Vec<_> = support
                    .supported_properties
                    .iter()
                    .map(|row| {
                        assert!(row.access.readable);
                        (row.property_id, row.access.optional, row.access.writable)
                    })
                    .collect();
                assert_eq!(
                    rows,
                    sorted_rows(&expected),
                    "{kind:?}, OOS={out_of_service}, detection={detection_enabled}"
                );
                assert_eq!(
                    rows.iter()
                        .filter_map(|&(p, optional, _)| (!optional).then_some(p))
                        .collect::<Vec<_>>(),
                    sorted_required(required.as_ref())
                );
            }
        }
    }
}
