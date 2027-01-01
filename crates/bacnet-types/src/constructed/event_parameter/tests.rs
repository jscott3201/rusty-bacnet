//! Round-trip tests for [`BACnetEventParameter`] and [`FaultParameters`]
//! encode/decode.

use super::*;
use crate::constructed::FaultParameters;
use crate::enums::LifeSafetyState;
use crate::primitives::ObjectIdentifier;

/// Build a local BACnetDeviceObjectPropertyReference for tests.
fn dopr(instance: u32) -> BACnetDeviceObjectPropertyReference {
    BACnetDeviceObjectPropertyReference::new_local(
        ObjectIdentifier::new(crate::enums::ObjectType::ANALOG_INPUT, instance).unwrap(),
        crate::enums::PropertyIdentifier::PRESENT_VALUE.to_raw(),
    )
}

#[test]
fn out_of_range_round_trip() {
    let p = BACnetEventParameter::OutOfRange {
        time_delay: 7,
        low_limit: 10.0,
        high_limit: 90.0,
        deadband: 2.0,
    };
    assert_eq!(p.tag(), event_parameter_tag::OUT_OF_RANGE);
    assert_eq!(BACnetEventParameter::decode(&p.encode()).unwrap(), p);
}

#[test]
fn floating_limit_round_trip() {
    let p = BACnetEventParameter::FloatingLimit {
        time_delay: 3,
        setpoint_reference: dopr(5),
        low_diff_limit: 1.0,
        high_diff_limit: 2.0,
        deadband: 0.5,
    };
    assert_eq!(p.tag(), event_parameter_tag::FLOATING_LIMIT);
    assert_eq!(BACnetEventParameter::decode(&p.encode()).unwrap(), p);
}

#[test]
fn change_of_state_round_trip() {
    let p = BACnetEventParameter::ChangeOfState {
        time_delay: 0,
        list_of_values: vec![BACnetPropertyStates::UnsignedValue(1)],
    };
    assert_eq!(p.tag(), event_parameter_tag::CHANGE_OF_STATE);
    assert_eq!(BACnetEventParameter::decode(&p.encode()).unwrap(), p);
}

#[test]
fn change_of_state_legacy_form_preserves_corrected_property_states() {
    let states = vec![
        BACnetPropertyStates::RestartReason(1),
        BACnetPropertyStates::DoorAlarmState(2),
        BACnetPropertyStates::Action(3),
        BACnetPropertyStates::DoorSecuredStatus(4),
        BACnetPropertyStates::DoorStatus(5),
        BACnetPropertyStates::DoorValue(6),
        BACnetPropertyStates::LightingInProgress(7),
        BACnetPropertyStates::LightingOperation(8),
        BACnetPropertyStates::LightingTransition(9),
        BACnetPropertyStates::IntegerValue(-10),
        BACnetPropertyStates::BinaryLightingValue(11),
        BACnetPropertyStates::TimerState(12),
        BACnetPropertyStates::TimerTransition(13),
        BACnetPropertyStates::LiftCarDirection(14),
        BACnetPropertyStates::LiftCarDoorCommand(15),
        BACnetPropertyStates::AuditOperation(16),
        BACnetPropertyStates::ExtendedValue(
            BACnetExtendedPropertyState::from_encoded(25_500_008).unwrap(),
        ),
        BACnetPropertyStates::Other(
            BACnetProprietaryPropertyState::primitive(64, vec![0xde, 0xad]).unwrap(),
        ),
        BACnetPropertyStates::Other(
            BACnetProprietaryPropertyState::constructed(65, vec![0x21, 0x07]).unwrap(),
        ),
    ];
    let parameters = BACnetEventParameter::ChangeOfState {
        time_delay: 0,
        list_of_values: states,
    };
    assert_eq!(
        BACnetEventParameter::decode(&parameters.encode()).unwrap(),
        parameters
    );
}

#[test]
fn change_of_state_accepts_every_base_flat_property_state() {
    let base_states = [
        (0, BACnetPropertyStates::BooleanValue(true)),
        (1, BACnetPropertyStates::BinaryValue(7)),
        (2, BACnetPropertyStates::EventType(7)),
        (3, BACnetPropertyStates::Polarity(7)),
        (4, BACnetPropertyStates::ProgramChange(7)),
        (5, BACnetPropertyStates::ProgramState(7)),
        (6, BACnetPropertyStates::ReasonForHalt(7)),
        (7, BACnetPropertyStates::Reliability(7)),
        (8, BACnetPropertyStates::State(7)),
        (9, BACnetPropertyStates::SystemStatus(7)),
        (10, BACnetPropertyStates::Units(7)),
        (11, BACnetPropertyStates::UnsignedValue(7)),
        (12, BACnetPropertyStates::LifeSafetyMode(7)),
        (13, BACnetPropertyStates::LifeSafetyState(7)),
        (14, BACnetPropertyStates::DoorAlarmState(7)),
        (15, BACnetPropertyStates::Action(7)),
        (16, BACnetPropertyStates::DoorSecuredStatus(7)),
        (17, BACnetPropertyStates::DoorStatus(7)),
        (18, BACnetPropertyStates::DoorValue(7)),
        (38, BACnetPropertyStates::TimerState(7)),
        (39, BACnetPropertyStates::TimerTransition(7)),
        (40, BACnetPropertyStates::LiftCarDirection(7)),
        (42, BACnetPropertyStates::LiftCarDoorCommand(7)),
    ];

    for (tag, expected) in base_states {
        let data = if tag == 0 {
            vec![1]
        } else {
            7u32.to_le_bytes().to_vec()
        };
        let flat = PropertyValue::List(vec![
            PropertyValue::Unsigned(tag),
            PropertyValue::OctetString(data),
        ]);
        assert_eq!(property_state_from_pv(&flat).unwrap(), expected);
    }
}

/// Every enumerated property state keeps the choice tag Clause 21 gives it
/// and its value, and a tag with no choice is refused.
#[test]
fn every_enumerated_property_state_keeps_its_tag_and_value() {
    use BACnetPropertyStates as S;
    type Kind = fn(u32) -> BACnetPropertyStates;
    let kinds: &[(u64, Kind)] = &[
        (1, S::BinaryValue),
        (2, S::EventType),
        (3, S::Polarity),
        (4, S::ProgramChange),
        (5, S::ProgramState),
        (6, S::ReasonForHalt),
        (7, S::Reliability),
        (8, S::State),
        (9, S::SystemStatus),
        (10, S::Units),
        (11, S::UnsignedValue),
        (12, S::LifeSafetyMode),
        (13, S::LifeSafetyState),
        (14, S::RestartReason),
        (15, S::DoorAlarmState),
        (16, S::Action),
        (17, S::DoorSecuredStatus),
        (18, S::DoorStatus),
        (19, S::DoorValue),
        (20, S::FileAccessMethod),
        (21, S::LockStatus),
        (22, S::LifeSafetyOperation),
        (23, S::Maintenance),
        (24, S::NodeType),
        (25, S::NotifyType),
        (27, S::ShedState),
        (28, S::SilencedState),
        (30, S::AccessEvent),
        (31, S::ZoneOccupancyState),
        (32, S::AccessCredentialDisableReason),
        (33, S::AccessCredentialDisable),
        (34, S::AuthenticationStatus),
        (36, S::BackupState),
        (37, S::WriteStatus),
        (38, S::LightingInProgress),
        (39, S::LightingOperation),
        (40, S::LightingTransition),
        (42, S::BinaryLightingValue),
        (43, S::TimerState),
        (44, S::TimerTransition),
        (45, S::BacnetIpMode),
        (46, S::NetworkPortCommand),
        (47, S::NetworkType),
        (48, S::NetworkNumberQuality),
        (49, S::EscalatorOperationDirection),
        (50, S::EscalatorFault),
        (51, S::EscalatorMode),
        (52, S::LiftCarDirection),
        (53, S::LiftCarDoorCommand),
        (54, S::LiftCarDriveStatus),
        (55, S::LiftCarMode),
        (56, S::LiftGroupMode),
        (57, S::LiftFault),
        (58, S::ProtocolLevel),
        (59, S::AuditLevel),
        (60, S::AuditOperation),
    ];
    for (tag, kind) in kinds {
        for value in [0, 7, 0x0102_0304, u32::MAX] {
            let state = kind(value);
            let flat = property_state_pv(&state);
            let PropertyValue::List(members) = &flat else {
                panic!("{state:?}: {flat:?}");
            };
            assert_eq!(members[0], PropertyValue::Unsigned(*tag), "{state:?}");
            assert_eq!(property_state_from_pv(&flat).unwrap(), state);
        }
    }
    for reserved in [26, 29, 35, 61, 62, 255] {
        let PropertyValue::List(mut members) = property_state_pv(&S::BinaryValue(7)) else {
            unreachable!();
        };
        members[0] = PropertyValue::Unsigned(reserved);
        assert!(
            property_state_from_pv(&PropertyValue::List(members)).is_err(),
            "{reserved}"
        );
    }
}

#[test]
fn change_of_state_accepts_base_flat_integer_state() {
    let legacy = PropertyValue::List(vec![
        PropertyValue::Unsigned(event_parameter_tag::CHANGE_OF_STATE as u64),
        PropertyValue::Unsigned(0),
        PropertyValue::List(vec![PropertyValue::List(vec![
            PropertyValue::Unsigned(41),
            PropertyValue::OctetString(vec![0xFD]),
        ])]),
    ]);
    let expected = BACnetEventParameter::ChangeOfState {
        time_delay: 0,
        list_of_values: vec![BACnetPropertyStates::IntegerValue(-3)],
    };

    assert_eq!(BACnetEventParameter::decode(&legacy).unwrap(), expected);
    let PropertyValue::List(encoded) = expected.encode() else {
        unreachable!();
    };
    let PropertyValue::List(states) = &encoded[2] else {
        unreachable!();
    };
    let PropertyValue::List(integer) = &states[0] else {
        unreachable!();
    };
    assert_eq!(integer.last(), Some(&PropertyValue::Boolean(false)));
}

#[test]
fn change_of_bitstring_round_trip() {
    let p = BACnetEventParameter::ChangeOfBitstring {
        time_delay: 4,
        bitmask: (0, vec![0xFF]),
        list_of_values: vec![(0, vec![0xE0])],
    };
    assert_eq!(p.tag(), event_parameter_tag::CHANGE_OF_BITSTRING);
    assert_eq!(BACnetEventParameter::decode(&p.encode()).unwrap(), p);
}

#[test]
fn change_of_value_increment_round_trip() {
    let p = BACnetEventParameter::ChangeOfValue {
        time_delay: 2,
        criteria: ChangeOfValueCriteria::ReferencedPropertyIncrement(5.0),
    };
    assert_eq!(p.tag(), event_parameter_tag::CHANGE_OF_VALUE);
    assert_eq!(BACnetEventParameter::decode(&p.encode()).unwrap(), p);
}

#[test]
fn change_of_value_bitmask_round_trip() {
    let p = BACnetEventParameter::ChangeOfValue {
        time_delay: 2,
        criteria: ChangeOfValueCriteria::Bitmask {
            unused_bits: 5,
            data: vec![0x80],
        },
    };
    assert_eq!(BACnetEventParameter::decode(&p.encode()).unwrap(), p);
}

#[test]
fn extended_round_trip() {
    let p = BACnetEventParameter::Extended {
        vendor_id: 42,
        extended_event_type: 99,
        parameters: vec![0x21, 0x07],
    };
    assert_eq!(p.tag(), event_parameter_tag::EXTENDED);
    assert_eq!(BACnetEventParameter::decode(&p.encode()).unwrap(), p);
}

#[test]
fn opaque_unknown_tag_preserved() {
    // An unknown algorithm tag round-trips through the Opaque catch-all.
    let p = BACnetEventParameter::Opaque {
        tag: 0x6F,
        data: vec![0x21, 0x03],
    };
    assert_eq!(p.tag(), 0x6F);
    assert_eq!(BACnetEventParameter::decode(&p.encode()).unwrap(), p);
}

/// Every algorithm #2090 modelled survives the legacy flat form, and keeps
/// its tag.
#[test]
fn new_algorithms_round_trip_the_legacy_form() {
    use crate::enums::{AccessEvent, TimerState};
    use BACnetEventParameter as EP;
    let cases = [
        (
            EP::CommandFailure {
                time_delay: 4,
                feedback_property_reference: dopr(3),
            },
            event_parameter_tag::COMMAND_FAILURE,
        ),
        (
            EP::ChangeOfLifeSafety {
                time_delay: 10,
                list_of_life_safety_alarm_values: vec![LifeSafetyState::from_raw(2)],
                list_of_alarm_values: vec![LifeSafetyState::from_raw(1)],
                mode_property_reference: dopr(1),
            },
            event_parameter_tag::CHANGE_OF_LIFE_SAFETY,
        ),
        (
            EP::BufferReady {
                notification_threshold: 50,
                previous_notification_count: 7,
            },
            event_parameter_tag::BUFFER_READY,
        ),
        (
            EP::UnsignedRange {
                time_delay: 1,
                low_limit: 10,
                high_limit: u64::MAX,
            },
            event_parameter_tag::UNSIGNED_RANGE,
        ),
        (
            EP::AccessEvent {
                list_of_access_events: vec![AccessEvent::from_raw(129)],
                access_event_time_reference: dopr(7),
            },
            event_parameter_tag::ACCESS_EVENT,
        ),
        (
            EP::DoubleOutOfRange {
                time_delay: 0,
                low_limit: -1.5,
                high_limit: 1e300,
                deadband: 0.5,
            },
            event_parameter_tag::DOUBLE_OUT_OF_RANGE,
        ),
        (
            EP::SignedOutOfRange {
                time_delay: 3,
                low_limit: i32::MIN,
                high_limit: 40,
                deadband: 2,
            },
            event_parameter_tag::SIGNED_OUT_OF_RANGE,
        ),
        (
            EP::UnsignedOutOfRange {
                time_delay: 5,
                low_limit: 10,
                high_limit: 300,
                deadband: 1,
            },
            event_parameter_tag::UNSIGNED_OUT_OF_RANGE,
        ),
        (
            EP::ChangeOfCharacterstring {
                time_delay: 2,
                list_of_alarm_values: vec!["FIRE".into(), String::new()],
            },
            event_parameter_tag::CHANGE_OF_CHARACTERSTRING,
        ),
        (
            EP::ChangeOfStatusFlags {
                time_delay: 1,
                selected_flags: crate::primitives::StatusFlags::FAULT,
            },
            event_parameter_tag::CHANGE_OF_STATUS_FLAGS,
        ),
        (EP::None, event_parameter_tag::NONE),
        (
            EP::ChangeOfDiscreteValue { time_delay: 9 },
            event_parameter_tag::CHANGE_OF_DISCRETE_VALUE,
        ),
        (
            EP::ChangeOfTimer {
                time_delay: 3,
                alarm_values: vec![TimerState::from_raw(2)],
                update_time_reference: dopr(2),
            },
            event_parameter_tag::CHANGE_OF_TIMER,
        ),
    ];
    for (parameter, tag) in cases {
        assert_eq!(parameter.tag(), tag);
        assert_eq!(
            BACnetEventParameter::decode(&parameter.encode()).unwrap(),
            parameter
        );
    }
    // `none` as it was written while it was opaque: an empty octet string
    // after the tag.
    let old_none = PropertyValue::List(vec![
        PropertyValue::Unsigned(20),
        PropertyValue::OctetString(Vec::new()),
    ]);
    assert_eq!(BACnetEventParameter::decode(&old_none).unwrap(), EP::None);
}

#[test]
fn decode_rejects_non_list() {
    assert!(BACnetEventParameter::decode(&PropertyValue::Null).is_err());
}

#[test]
fn decode_rejects_empty_list() {
    assert!(BACnetEventParameter::decode(&PropertyValue::List(Vec::new())).is_err());
}

#[test]
fn decode_rejects_non_unsigned_tag() {
    assert!(
        BACnetEventParameter::decode(&PropertyValue::List(vec![PropertyValue::Boolean(true)]))
            .is_err()
    );
}

#[test]
fn decode_rejects_truncated_out_of_range() {
    // tag + time_delay only — missing the three REAL limits.
    assert!(
        BACnetEventParameter::decode(&PropertyValue::List(vec![
            PropertyValue::Unsigned(event_parameter_tag::OUT_OF_RANGE as u64),
            PropertyValue::Unsigned(0),
        ]))
        .is_err()
    );
}

#[test]
fn decode_rejects_out_of_range_tags_and_trailing_values() {
    let valid = BACnetEventParameter::ChangeOfState {
        time_delay: 0,
        list_of_values: vec![BACnetPropertyStates::BinaryValue(1)],
    }
    .encode();
    let PropertyValue::List(mut items) = valid else {
        unreachable!();
    };
    items[0] = PropertyValue::Unsigned(257);
    assert!(BACnetEventParameter::decode(&PropertyValue::List(items)).is_err());

    let PropertyValue::List(mut items) = BACnetEventParameter::ChangeOfState {
        time_delay: 0,
        list_of_values: vec![BACnetPropertyStates::BinaryValue(1)],
    }
    .encode() else {
        unreachable!();
    };
    items.push(PropertyValue::Boolean(true));
    assert!(BACnetEventParameter::decode(&PropertyValue::List(items)).is_err());
}

#[test]
fn flat_references_reject_overflow_and_extra_members() {
    let PropertyValue::List(items) = (BACnetEventParameter::FloatingLimit {
        time_delay: 1,
        setpoint_reference: dopr(1),
        low_diff_limit: 1.0,
        high_diff_limit: 2.0,
        deadband: 0.5,
    })
    .encode() else {
        unreachable!();
    };

    for field in [1, 2] {
        let mut malformed = items.clone();
        let PropertyValue::List(reference) = &mut malformed[2] else {
            unreachable!();
        };
        reference[field] = PropertyValue::Unsigned(u64::MAX);
        assert!(BACnetEventParameter::decode(&PropertyValue::List(malformed)).is_err());
    }

    let mut malformed = items;
    let PropertyValue::List(reference) = &mut malformed[2] else {
        unreachable!();
    };
    reference.push(PropertyValue::Boolean(true));
    assert!(BACnetEventParameter::decode(&PropertyValue::List(malformed)).is_err());
}

#[test]
fn flat_fault_life_safety_values_reject_u32_overflow() {
    let PropertyValue::List(mut items) = (FaultParameters::FaultLifeSafety {
        fault_values: vec![LifeSafetyState::PRE_ALARM],
        mode_property_reference: dopr(1),
    })
    .encode_property_value() else {
        unreachable!();
    };
    let PropertyValue::List(values) = &mut items[1] else {
        unreachable!();
    };
    values[0] = PropertyValue::Unsigned(u64::from(u32::MAX) + 1);
    assert!(FaultParameters::decode_property_value(&PropertyValue::List(items)).is_err());
}

#[test]
fn fault_parameters_round_trip() {
    let fp = FaultParameters::FaultOutOfRange {
        min_normal: 10.0,
        max_normal: 20.0,
    };
    assert_eq!(
        FaultParameters::decode_property_value(&fp.encode_property_value()).unwrap(),
        fp
    );
}

#[test]
fn fault_parameters_none_round_trip() {
    let fp = FaultParameters::FaultNone;
    assert_eq!(
        FaultParameters::decode_property_value(&fp.encode_property_value()).unwrap(),
        fp
    );
}

#[test]
fn fault_parameters_reject_out_of_range_legacy_tags() {
    for tag in [8, 255, 256, u64::MAX] {
        assert!(
            FaultParameters::decode_property_value(&PropertyValue::List(vec![
                PropertyValue::Unsigned(tag),
            ]))
            .is_err()
        );
    }
}

#[test]
fn fault_parameters_legacy_alternatives_require_exact_members() {
    let reference = dopr(1);
    let alternatives = vec![
        FaultParameters::FaultNone,
        FaultParameters::FaultCharacterString {
            fault_values: vec!["fault".to_string()],
        },
        FaultParameters::FaultExtended {
            vendor_id: 1,
            extended_fault_type: 2,
            parameters: vec![0x21, 0x03],
        },
        FaultParameters::FaultLifeSafety {
            fault_values: vec![LifeSafetyState::PRE_ALARM],
            mode_property_reference: reference.clone(),
        },
        FaultParameters::FaultState {
            fault_values: vec![BACnetPropertyStates::BooleanValue(true)],
        },
        FaultParameters::FaultStatusFlags {
            reference: reference.clone(),
        },
        FaultParameters::FaultOutOfRange {
            min_normal: 0.0,
            max_normal: 1.0,
        },
        FaultParameters::FaultListed { reference },
    ];

    for parameters in alternatives {
        let encoded = parameters.encode_property_value();
        assert_eq!(
            FaultParameters::decode_property_value(&encoded).unwrap(),
            parameters
        );

        let PropertyValue::List(mut items) = encoded else {
            unreachable!();
        };
        items.push(PropertyValue::Boolean(true));
        assert!(FaultParameters::decode_property_value(&PropertyValue::List(items)).is_err());
    }
}
